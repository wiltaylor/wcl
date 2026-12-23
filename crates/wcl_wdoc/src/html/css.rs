//! CSS for a document: the paint of `class` blocks, and the rules that
//! `css { … }` literals build in `stylesheet` and `style` blocks.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use miette::Report;
use wcl_lang::{Block, Document, Value};

use crate::kits::{Kits, Rank};
use crate::render::*;

/// One rendered chunk of CSS: the text a page embeds, plus every class name
/// its selectors target. The two travel together because the class lint
/// ([`crate::css_lint`]) needs the names this crate *generated* — reading
/// them back out of the finished stylesheet would mean parsing CSS, and a
/// declaration body is opaque text that may hold a `.` of its own.
///
/// `text` is empty for a rule that emits nothing: an empty `class "name" {}`
/// still declares its name, which is how an author says a hook is deliberate.
#[derive(Default)]
pub(crate) struct RenderedCss {
    /// The rendered CSS.
    pub(crate) text: String,
    /// Class names these rules select.
    pub(crate) classes: BTreeSet<String>,
}

impl RenderedCss {
    /// Pair rendered CSS with the classes it selects.
    fn of(text: String, classes: BTreeSet<String>) -> Self {
        RenderedCss { text, classes }
    }

    /// Fold another chunk in, joining the texts with a newline.
    fn absorb(&mut self, other: RenderedCss) {
        if !other.text.is_empty() {
            if !self.text.is_empty() {
                self.text.push('\n');
            }
            self.text.push_str(&other.text);
        }
        self.classes.extend(other.classes);
    }
}

/// The class names a selector targets. Quoted text is skipped, so the `.`
/// inside `[data-x=".foo"]` or `content: "…"` is not a class; everything
/// else — descendant, compound, and functional-pseudo-class positions —
/// counts, because a rule that mentions a name depends on that name.
pub(crate) fn selector_classes(selector: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut scan = SelectorScan::default();
    for (index, ch) in selector.char_indices() {
        // A name's own characters are inert to the scan, so reading them
        // twice (once here, once as the next chars) changes nothing.
        if !scan.observe(ch) || ch != '.' {
            continue;
        }
        let tail = &selector[index + 1..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(tail.len());
        if end > 0 {
            out.insert(tail[..end].to_string());
        }
    }
    out
}

/// At-rules whose body is a list of rules, so the selectors inside still
/// declare class names. Every other at-rule body (`@font-face`, `@page`,
/// `@keyframes` with its `12.5%` steps) holds no selector and is skipped.
const GROUPING_AT_RULES: &[&str] = &[
    "media",
    "supports",
    "container",
    "layer",
    "scope",
    "document",
    "-moz-document",
    "starting-style",
];

/// Every class name a whole stylesheet's selectors target — the class-lint
/// reading of CSS the build did not generate: a file a `<link>` names, or a
/// raw `<style>` body. Comments are dropped, each rule's selector prelude
/// goes through [`selector_classes`], and an at-rule prelude never does, so
/// `@media (min-width: 1.5em)` names no class `5em`. Nested rules count.
pub(crate) fn stylesheet_classes(css: &str) -> BTreeSet<String> {
    /// What the innermost open `{` holds.
    #[derive(Clone, Copy, PartialEq)]
    enum Body {
        /// Rules: the top level, or a grouping at-rule's body.
        Rules,
        /// A style rule's declarations, which may nest further rules.
        Declarations,
        /// An at-rule body with no selectors in it, to its matching `}`.
        Opaque,
    }
    let mut out = BTreeSet::new();
    let mut stack: Vec<Body> = Vec::new();
    let mut prelude = String::new();
    let mut lex = SelectorScan::default();
    let mut i = 0;
    while let Some(ch) = css[i..].chars().next() {
        let at = i;
        i += ch.len_utf8();
        if lex.quote.is_none() && !lex.escaped && css[at..].starts_with("/*") {
            i = css[at + 2..]
                .find("*/")
                .map_or(css.len(), |end| at + 2 + end + 2);
            continue;
        }
        if !lex.observe(ch) || !matches!(ch, '{' | '}' | ';') {
            prelude.push(ch);
            continue;
        }
        if ch == '{' {
            let context = stack.last().copied().unwrap_or(Body::Rules);
            let head = prelude.trim();
            let body = if context == Body::Opaque {
                Body::Opaque
            } else if let Some(at_rule) = head.strip_prefix('@') {
                let name = at_rule
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if GROUPING_AT_RULES.contains(&name.as_str()) {
                    Body::Rules
                } else {
                    Body::Opaque
                }
            } else {
                out.extend(selector_classes(head));
                Body::Declarations
            };
            stack.push(body);
        } else if ch == '}' {
            stack.pop();
        }
        // `;` ends a declaration or a statement at-rule (`@import`).
        prelude.clear();
        lex = SelectorScan::default();
    }
    out
}

/// The paint a `class` block may set: its field, and the CSS property that
/// field writes. An SVG fill or stroke reaches diagram shapes and chart
/// series, and `accent` the box of a callout.
const CLASS_PAINT: &[(&str, &str)] = &[
    ("color", "color"),
    ("background", "background"),
    ("fill", "fill"),
    ("stroke", "stroke"),
    ("stroke_width", "stroke-width"),
    ("opacity", "opacity"),
    ("accent", "--callout-accent"),
];

/// The declarations of a `class` block, or of its `dark` or `light` part.
fn class_declarations(block: &Block<'_>) -> String {
    CLASS_PAINT
        .iter()
        .filter_map(|(field, property)| Some(format!("{property}: {};", field_utf8(block, field)?)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Emit the rules of a `class` block. Its own fields hold in both colour
/// modes, and its `dark {}` and `light {}` parts each under [`mode_scopes`].
pub(crate) fn render_class(block: &Block<'_>) -> Option<RenderedCss> {
    let name = label_string(block)?;
    let mut rules = Vec::new();
    let base = class_declarations(block);
    if !base.is_empty() {
        rules.push(format!(".{name} {{ {base} }}"));
    }
    for mode in ["dark", "light"] {
        let paint = block
            .block(mode)
            .map_or_else(String::new, |part| class_declarations(&part));
        for (group, root) in mode_scopes(mode).into_iter().flatten() {
            let rule = format!("{root} .{name} {{ {paint} }}");
            match (paint.is_empty(), group) {
                (true, _) => {}
                (false, "") => rules.push(rule),
                (false, group) => rules.push(format!("{group} {{ {rule} }}")),
            }
        }
    }
    // An empty `class "name" {}` emits nothing and still declares its name:
    // that is how an author says an unstyled hook is deliberate.
    Some(RenderedCss::of(rules.join("\n"), BTreeSet::from([name])))
}

/// Apply each branch of the `parent` selector list to each branch of
/// `fragment`: `&:hover` in `.a, .b` is `.a:hover, .b:hover`.
fn nested_selectors(parent: &str, fragment: &str) -> String {
    let parents = selector_branches(parent);
    selector_branches(fragment)
        .into_iter()
        .flat_map(|branch| {
            parents
                .iter()
                .map(move |parent| expand_selector_branch(parent, branch))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The top-level branches of a selector list. Commas inside functional
/// pseudo-classes, attribute selectors, or quoted values stay inside their
/// branch.
fn selector_branches(selector: &str) -> Vec<&str> {
    let mut branches = Vec::new();
    let mut start = 0;
    let mut scan = SelectorScan::default();
    for (index, ch) in selector.char_indices() {
        if scan.observe(ch) && ch == ',' && scan.at_top_level() {
            branches.push(selector[start..index].trim());
            start = index + ch.len_utf8();
        }
    }
    branches.push(selector[start..].trim());
    branches
}

/// Replace active parent references while leaving ampersands in quoted,
/// escaped, or attribute-selector text alone.
fn expand_selector_branch(parent: &str, branch: &str) -> String {
    let mut out = String::with_capacity(branch.len() + parent.len());
    let mut scan = SelectorScan::default();
    let mut replaced_parent = false;

    for ch in branch.chars() {
        if scan.observe(ch) && ch == '&' && scan.outside_attribute() {
            out.push_str(parent);
            replaced_parent = true;
        } else {
            out.push(ch);
        }
    }

    if replaced_parent {
        out
    } else if branch.is_empty() {
        parent.to_string()
    } else {
        format!("{parent} {branch}")
    }
}

#[derive(Default)]
/// Nesting state for a left-to-right scan of a selector, so a comma
/// inside brackets or quotes is not mistaken for a selector break.
struct SelectorScan {
    /// Open parenthesis depth.
    parentheses: u32,
    /// Open square-bracket depth.
    brackets: u32,
    /// The quote character currently open, if any.
    quote: Option<char>,
    /// Whether the previous character was a backslash.
    escaped: bool,
}

impl SelectorScan {
    /// Advance the shared selector lexical state. Returns whether `ch` is
    /// active selector syntax rather than quoted or escaped text.
    fn observe(&mut self, ch: char) -> bool {
        if self.escaped {
            self.escaped = false;
            return false;
        }
        if ch == '\\' {
            self.escaped = true;
            return false;
        }
        if let Some(delimiter) = self.quote {
            if ch == delimiter {
                self.quote = None;
            }
            return false;
        }
        match ch {
            '\'' | '"' => {
                self.quote = Some(ch);
                false
            }
            '(' => {
                self.parentheses += 1;
                true
            }
            ')' => {
                self.parentheses = self.parentheses.saturating_sub(1);
                true
            }
            '[' => {
                self.brackets += 1;
                true
            }
            ']' => {
                self.brackets = self.brackets.saturating_sub(1);
                true
            }
            _ => true,
        }
    }

    /// Whether the scan is outside every bracket and quote.
    fn at_top_level(&self) -> bool {
        self.parentheses == 0 && self.brackets == 0
    }

    /// Whether the scan is outside an attribute selector.
    fn outside_attribute(&self) -> bool {
        self.brackets == 0
    }
}

/// The CSS of the document's classes for a drawing in a PDF: the paint of each
/// `class` block, and every top-level rule for bare classes alone, the kind of
/// selector an SVG renderer reads. A PDF is always light.
pub(crate) fn drawing_css(doc: &Document) -> String {
    let mut out = String::new();
    for block in doc.blocks() {
        match block.kind() {
            "class" => {
                if let Some(name) = label_string(&block) {
                    let base = class_declarations(&block);
                    let light = block
                        .block("light")
                        .map_or_else(String::new, |part| class_declarations(&part));
                    write!(out, ".{name} {{ {base} {light} }}").expect("write to String");
                }
            }
            "stylesheet" => {
                for (_, rule) in block_rules(&block).iter().filter_map(as_record_variant) {
                    let selector = map_utf8(rule, "tag").unwrap_or_default();
                    let mut props = declarations(rule);
                    for (_, child) in map_list(rule, "children")
                        .iter()
                        .filter_map(as_record_variant)
                    {
                        if map_utf8(child, "tag").as_deref() == Some("light") {
                            write!(props, " {}", declarations(child)).expect("write to String");
                        }
                    }
                    let bare = selector_branches(&selector).iter().all(|branch| {
                        branch.strip_prefix('.').is_some_and(|name| {
                            name.chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                        })
                    });
                    if bare && !props.is_empty() {
                        write!(out, "{selector} {{ {props} }}").expect("write to String");
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A named `style` block, ready to be written to a file of its own.
pub(crate) struct NamedStyle {
    /// The rendered rules and the classes they select.
    pub(crate) css: RenderedCss,
    /// Whether the wdoc library declares it, and not the document.
    pub(crate) library: bool,
}

/// Render every named style once for reuse across a site's page loop: of two
/// with one name, the one that ranks higher.
pub(crate) fn render_styles(doc: &Document, kits: &Kits) -> BTreeMap<String, NamedStyle> {
    let mut found: BTreeMap<String, (Rank, Block<'_>)> = BTreeMap::new();
    for (origin, block) in doc.blocks_with_source() {
        if block.kind() != "style" {
            continue;
        }
        let Some(name) = label_string(&block) else {
            continue;
        };
        let Some(rank) = kits.rank(origin) else {
            continue;
        };
        if found.get(&name).is_none_or(|(best, _)| rank < *best) {
            found.insert(name, (rank, block));
        }
    }
    found
        .into_iter()
        .map(|(name, (rank, block))| {
            let css = render_rules(&block, |_| true);
            let library = rank == Rank::Library;
            (name, NamedStyle { css, library })
        })
        .collect()
}

/// At-rules that hold other rules, so inside a rule they wrap it.
const GROUPS: &[&str] = &["media", "supports", "container", "layer"];

/// The `Css` values in the `rules` of a `stylesheet` or `style` block.
fn block_rules<'b>(block: &'b Block<'_>) -> &'b [Value] {
    match block.field("rules").map(|field| field.value()) {
        Some(Ok(Value::List(rules))) => rules,
        _ => &[],
    }
}

/// Render the `rules` of a `stylesheet` or `style` block: the `Css` values a
/// `css { … }` literal builds. A `font_face` whose `src` the caller's
/// `keep_face` refuses is left out.
pub(crate) fn render_rules(block: &Block<'_>, keep_face: impl Fn(&str) -> bool) -> RenderedCss {
    let mut out = RenderedCss::default();
    for rule in block_rules(block) {
        let dropped = as_record_variant(rule).is_some_and(|(_, map)| {
            map_utf8(map, "tag").as_deref() == Some("font-face") && !keep_face(&declarations(map))
        });
        if !dropped {
            render_rule(rule, None, "", &mut out);
        }
    }
    out
}

/// The two places a `dark { … }` or `light { … }` rule holds: under the
/// reader's system preference unless the page says otherwise, and under the
/// page's own choice, which the theme toggle sets. A reader with no
/// preference gets `dark`, as the theme's palette does.
fn mode_scopes(mode: &str) -> Option<[(&'static str, &'static str); 2]> {
    match mode {
        "light" => Some([
            (
                "@media (prefers-color-scheme: light)",
                ":root:not([data-theme=\"dark\"])",
            ),
            ("", ":root[data-theme=\"light\"]"),
        ]),
        "dark" => Some([
            (
                "@media not all and (prefers-color-scheme: light)",
                ":root:not([data-theme=\"light\"])",
            ),
            ("", ":root[data-theme=\"dark\"]"),
        ]),
        _ => None,
    }
}

/// `selector` below `root`, a `:root` with a condition on it. A selector that
/// starts at the root itself takes the condition there.
fn under_root(root: &str, selector: &str) -> String {
    if root.is_empty() {
        return selector.to_string();
    }
    let condition = root.trim_start_matches(":root");
    selector_branches(selector)
        .into_iter()
        .map(|branch| {
            for start in [":root", "html"] {
                if let Some(rest) = branch.strip_prefix(start)
                    && !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
                {
                    return format!("{start}{condition}{rest}");
                }
            }
            format!("{root} {branch}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Render one `Css::Element` inside `parent`, the selector around it, for a
/// page whose root matches `root` (empty for every page).
fn render_rule(rule: &Value, parent: Option<&str>, root: &str, out: &mut RenderedCss) {
    let Some((_, map)) = as_record_variant(rule) else {
        return;
    };
    let tag = map_utf8(map, "tag").unwrap_or_default();
    let label = map_utf8(map, "label");
    let children = map_list(map, "children");
    let head = |name: &str| match &label {
        Some(label) => format!("@{name} {label}"),
        None => format!("@{name}"),
    };
    let declarations = declarations(map);
    let mut push = |text: String, classes: BTreeSet<String>| {
        out.absorb(RenderedCss::of(text, classes));
    };
    if let Some(scopes) = mode_scopes(&tag) {
        for (group, root) in scopes {
            let mut inner = RenderedCss::default();
            if let Some(parent) = parent.filter(|_| !declarations.is_empty()) {
                let selector = under_root(root, parent);
                inner.absorb(RenderedCss::of(
                    format!("{selector} {{ {declarations} }}"),
                    BTreeSet::new(),
                ));
            }
            for child in children {
                render_rule(child, parent, root, &mut inner);
            }
            if !group.is_empty() && !inner.text.is_empty() {
                inner.text = format!("{group} {{ {} }}", inner.text);
            }
            push(inner.text, inner.classes);
        }
    } else if GROUPS.contains(&tag.as_str()) {
        let mut inner = RenderedCss::default();
        if let Some(parent) = parent.filter(|_| !declarations.is_empty()) {
            inner.absorb(RenderedCss::of(
                format!("{} {{ {declarations} }}", under_root(root, parent)),
                BTreeSet::new(),
            ));
        }
        for child in children {
            render_rule(child, parent, root, &mut inner);
        }
        let text = match inner.text.as_str() {
            "" => String::new(),
            text => format!("{} {{ {text} }}", head(&tag)),
        };
        push(text, inner.classes);
    } else if tag == "keyframes" {
        let frames: Vec<String> = children
            .iter()
            .filter_map(as_record_variant)
            .map(|(_, frame)| {
                format!(
                    "{} {{ {} }}",
                    map_utf8(frame, "tag").unwrap_or_default(),
                    self::declarations(frame)
                )
            })
            .collect();
        push(
            format!("{} {{ {} }}", head(&tag), frames.join(" ")),
            BTreeSet::new(),
        );
    } else if tag == "font-face" || tag == "page" {
        push(
            format!("{} {{ {declarations} }}", head(&tag)),
            BTreeSet::new(),
        );
    } else {
        let selector = match parent {
            Some(parent) => nested_selectors(parent, &tag),
            None => tag,
        };
        // A rule with no declarations emits nothing and still declares its
        // classes, as an empty `class` block does.
        let text = if declarations.is_empty() {
            String::new()
        } else {
            format!("{} {{ {declarations} }}", under_root(root, &selector))
        };
        push(text, selector_classes(&selector));
        for child in children {
            render_rule(child, Some(&selector), root, out);
        }
    }
}

/// The declarations of a `Css::Element`, in source order.
fn declarations(map: &BTreeMap<String, Value>) -> String {
    map_list(map, "attrs")
        .iter()
        .filter_map(|pair| match pair {
            Value::List(pair) => Some(format!(
                "{}: {};",
                value_as_str(pair.first()?)?,
                value_as_str(pair.get(1)?)?
            )),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Errors for `css { … }` that is well typed and still not CSS: a group at
/// the top of a stylesheet with declarations and no selector to apply to,
/// and a value whose text does not stay inside its own declaration.
pub(crate) fn rule_errors(doc: &Document) -> Vec<Report> {
    let mut out = Vec::new();
    for (origin, block) in doc.blocks_with_source() {
        if !matches!(block.kind(), "stylesheet" | "style") {
            continue;
        }
        let file = origin.map_or_else(
            || "this document".to_string(),
            |path| path.display().to_string(),
        );
        for (_, map) in block_rules(&block).iter().filter_map(as_record_variant) {
            let tag = map_utf8(map, "tag").unwrap_or_default();
            let holds_rules = GROUPS.contains(&tag.as_str()) || mode_scopes(&tag).is_some();
            if holds_rules && !map_list(map, "attrs").is_empty() {
                out.push(miette::miette!(
                    code = "wdoc::css_without_selector",
                    "a `{tag}` in {file} sets `{}` with no selector around it; put it in a \
                     rule, or put the `{tag}` inside one",
                    declarations(map)
                ));
            }
            check_values(map, &file, &mut out);
        }
    }
    out
}

/// Check the value of every declaration in a rule and the rules inside it.
fn check_values(rule: &BTreeMap<String, Value>, file: &str, out: &mut Vec<Report>) {
    let tag = map_utf8(rule, "tag").unwrap_or_default();
    for pair in map_list(rule, "attrs") {
        let Value::List(pair) = pair else { continue };
        let (Some(name), Some(value)) = (
            pair.first().and_then(value_as_str),
            pair.get(1).and_then(value_as_str),
        ) else {
            continue;
        };
        if has_line_comment(&value) {
            out.push(miette::miette!(
                code = "wdoc::css_line_comment",
                "`{tag}` in {file}: the value of `{name}` contains a `//` line comment — CSS \
                 has no line comments, so a browser discards the rest of the rule; use \
                 `/* … */` or delete it",
            ));
        } else if leaves_declaration(&value) {
            out.push(miette::miette!(
                code = "wdoc::css_value",
                "`{tag}` in {file}: the value of `{name}` is `{value}`, which holds more than \
                 one value; write each declaration as its own `name = value`",
            ));
        }
    }
    for (_, child) in map_list(rule, "children")
        .iter()
        .filter_map(as_record_variant)
    {
        check_values(child, file, out);
    }
}

/// Whether a value holds a `;` or a brace that would end its declaration.
fn leaves_declaration(value: &str) -> bool {
    let mut scan = SelectorScan::default();
    value
        .chars()
        .any(|ch| scan.observe(ch) && scan.at_top_level() && matches!(ch, ';' | '{' | '}'))
}

/// Whether `css` holds a `//` outside a quoted string and outside an
/// unquoted `url(…)`. CSS has no such comment, and a browser that meets one
/// drops the rest of the rule.
fn has_line_comment(css: &str) -> bool {
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_quoted(bytes, i);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => return true,
            _ => {}
        }
        // Byte-wise, because a declaration body is arbitrary UTF-8 and a
        // slice by index would land mid-character.
        if bytes[i..]
            .get(..4)
            .is_some_and(|head| head.eq_ignore_ascii_case(b"url("))
        {
            i = skip_url(bytes, i + 4);
            continue;
        }
        i += 1;
    }
    false
}

/// Index just past the string starting at `open`, honouring backslash
/// escapes. An unterminated string ends the scan.
fn skip_quoted(bytes: &[u8], open: usize) -> usize {
    let quote = bytes[open];
    let mut i = open + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b if b == quote => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Index just past the `url(…)` whose contents start at `start`.
fn skip_url(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => i = skip_quoted(bytes, i),
            b')' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::{has_line_comment, selector_classes, stylesheet_classes};

    fn classes(selector: &str) -> Vec<String> {
        selector_classes(selector).into_iter().collect()
    }

    #[test]
    fn selector_classes_reads_every_position_a_name_appears_in() {
        assert_eq!(classes(".card .title"), ["card", "title"]);
        assert_eq!(classes(".card:is(.wide, .tall)"), ["card", "tall", "wide"]);
        assert_eq!(classes("a.link::before"), ["link"]);
    }

    #[test]
    fn selector_classes_skips_quoted_text_and_bare_dots() {
        // The `.` inside a quoted attribute value is not a class, and a `.`
        // that starts no name (a decimal, a stray) yields nothing.
        assert_eq!(classes("[data-x=\".ghost\"].real"), ["real"]);
        assert!(classes("li::marker").is_empty());
    }

    fn sheet(css: &str) -> Vec<String> {
        stylesheet_classes(css).into_iter().collect()
    }

    #[test]
    fn stylesheet_classes_reads_selectors_and_skips_declarations() {
        // A `.` in a declaration value (`1.5rem`, a URL) is not a selector.
        assert_eq!(
            sheet(".bar { margin: 1.5rem; background: url(a.png); }\nh1, .hero .title { x: y }"),
            ["bar", "hero", "title"]
        );
    }

    #[test]
    fn stylesheet_classes_skips_at_rule_preludes_and_comments() {
        // The `@media` prelude names no class `5em`; the rules inside it do.
        assert_eq!(
            sheet("@media (min-width: 1.5em) { .wide { a: b } }"),
            ["wide"]
        );
        assert_eq!(sheet("/* .ghost { } */ .real { }"), ["real"]);
        // Keyframe steps and font-face bodies hold no selectors.
        assert!(
            sheet("@keyframes k { 12.5% { a: b } } @font-face { src: url(x.woff2); }").is_empty()
        );
        assert!(sheet("@import url(\"a.css\"); @charset \"utf-8\";").is_empty());
    }

    #[test]
    fn stylesheet_classes_reads_nested_rules_and_ignores_quoted_braces() {
        assert_eq!(
            sheet(".card { content: \"{ .no }\"; &.open { a: b } .inner { c: d } }"),
            ["card", "inner", "open"]
        );
        assert_eq!(
            sheet("@supports (display: grid) { @media print { .grid { a: b } } }"),
            ["grid"]
        );
    }

    #[test]
    fn a_line_comment_is_found_only_outside_strings_and_urls() {
        assert!(has_line_comment("color: red; // muted"));
        assert!(has_line_comment("// the whole body"));
        // Both URL forms carry a scheme separator, not a comment.
        assert!(!has_line_comment(
            "background: url(https://a.example/b.png);"
        ));
        assert!(!has_line_comment(
            "background: url('https://a.example/b.png');"
        ));
        assert!(!has_line_comment("content: \"https://a.example\";"));
        // An escaped quote keeps the string open past the `//` inside it.
        assert!(!has_line_comment(r#"content: "a\"//b";"#));
        // An unterminated string ends the scan rather than looping.
        assert!(!has_line_comment("content: \"unclosed // "));
        assert!(!has_line_comment("border-radius: 4px;"));
    }
}
