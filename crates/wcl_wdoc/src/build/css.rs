//! A site's stylesheet: which rules it carries, and in which order.

use std::collections::BTreeSet;
use std::path::Path;

use wcl_lang::{Block, Document};

use super::assets::{BOOK_FONT_FILES, write_asset};
use super::check::BuildError;
use super::incremental::digest;
use super::sites::{SiteSpec, block_in_site};
use crate::html::{render_class, render_rules, site_theme_css, stylesheet_link};
use crate::kits::{Kits, Rank};
use crate::render::{
    MAX_LOWER_DEPTH, Warnings, expand_component_children, expand_generator,
    expand_instance_children, is_generator,
};
use crate::routes::relativize_css;

/// Build the document's `<style>` content for one site from structured CSS
/// rules, ordered library-before-user
/// (imported blocks first) so user declarations override by cascade, and
/// each filtered to the blocks belonging to `site_name` (blocks with no
/// `sites` field are global). This lets one site carry its own theme in a
/// multi-site document without affecting the others.
///
/// The site's selected colour theme (its `theme`/`accent` fields, or the
/// `forge` default) is spliced in between the library and user `class`
/// rules, so it overrides the built-in defaults (chart palette, syntax
/// tokens) while user `class` blocks still win. `site_block` is the
/// `@block("site")` carrying the selection (`None` ⇒ bare/unthemed).
/// Rules are split by library (embedded-stdlib) vs user origin so the colour
/// theme can be spliced between them.
#[derive(Default)]
pub(super) struct CssBuckets {
    /// Rules from the embedded stdlib, emitted before the theme.
    pub(super) lib_rules: Vec<String>,
    /// Rules of the site's kit, emitted after the theme.
    pub(super) kit_rules: Vec<String>,
    /// Rules the document authored, emitted last so they win.
    pub(super) user_rules: Vec<String>,
    /// Every class name any rule selects, whichever bucket it landed in.
    pub(super) declared: BTreeSet<String>,
    /// Class names a user rule that emits CSS selects — the only ones the
    /// class lint can call unused (see [`crate::css_lint`]).
    pub(super) authored: BTreeSet<String>,
}

/// One site's finished stylesheets plus the class vocabulary they select.
pub(super) struct SiteCss {
    /// The library's rules, then the colour theme.
    pub(super) base: String,
    /// The rules of the site's kit and then the document's own, which
    /// follow and so win.
    pub(super) own: String,
    /// Every class name any rule selects.
    pub(super) declared: BTreeSet<String>,
    /// Class names selected by user-authored rules — the only ones the
    /// class lint may call unused.
    pub(super) authored: BTreeSet<String>,
}

/// Whether a block came from the embedded stdlib rather than from the
/// author. A system import resolves under [`SYSTEM_IMPORT_ROOT`], which no
/// real path can start with — so this is true of library files only, and
/// stays false for the author's own `import "./pages/…"` files.
pub(super) fn is_library_source(origin: Option<&Path>) -> bool {
    wcl_lang::is_system_source(origin)
}

/// Which families of bundled font files a site's output tree carries. The
/// embedded faces are written conditionally — the book typography only for a
/// themed site, the terminal faces only when a page uses a terminal — but the
/// stdlib's `@font-face` rules naming them are declared unconditionally, so a
/// site that skips a family would otherwise ship URLs pointing at files that
/// are not there. [`Self::resolves`] is the one answer both halves read.
///
/// The flags describe the *output tree*, not this build: an incremental
/// targeted render reuses the assets the prior full build wrote, so it must
/// keep the same rules.
#[derive(Clone, Copy, Default)]
pub(super) struct BundledFonts {
    /// The book typography (Source Serif 4 / IBM Plex Sans / JetBrains Mono),
    /// written for a themed site.
    pub(super) book: bool,
    /// The terminal grid's JetBrains Mono Nerd Font faces.
    pub(super) terminal: bool,
}

impl BundledFonts {
    /// Whether a `_wdoc/<file>` reference resolves against this output tree.
    ///
    /// A file **neither** table lists is not a bundled font, so it is not
    /// ours to judge and always resolves: the drop is keyed on *being a
    /// bundled face of a family this site skips*, never on being
    /// unrecognised. A document may ship its own asset into `_wdoc/` (a
    /// `file` block's default folder) and name it from its own `font_face`,
    /// and that rule must survive.
    pub(super) fn resolves_file(&self, file: &str) -> bool {
        let named = |files: &[(&str, &[u8])]| files.iter().any(|(name, _)| *name == file);
        if named(BOOK_FONT_FILES) {
            self.book
        } else if named(crate::blocks::terminal::FONT_FILES) {
            self.terminal
        } else {
            true
        }
    }

    /// Whether a `@font-face` rule resolves against this output tree: every
    /// `_wdoc/…` file its `src` names must be one this tree carries. A rule
    /// naming no bundled asset (an external URL) always resolves.
    pub(super) fn resolves(&self, src: &str) -> bool {
        bundled_asset_refs(src)
            .iter()
            .all(|f| self.resolves_file(f))
    }
}

/// The `_wdoc/<file>` names a CSS value references, in source order.
pub(super) fn bundled_asset_refs(css: &str) -> Vec<&str> {
    let prefix = format!("{}/", crate::blocks::terminal::ASSET_DIR);
    css.split(&prefix)
        .skip(1)
        .map(|tail| {
            let end = tail.find(['\'', '"', ')', ' ']).unwrap_or(tail.len());
            &tail[..end]
        })
        .collect()
}

/// Collect a top-level block's CSS contribution into `css`. A structured CSS
/// block deposits directly; a generator (`wdoc_repeater`,
/// `wdoc_instance`, or a `wdoc_component` instance) is expanded and its
/// generated blocks collected recursively — so a repeater driven by data
/// can emit `class` blocks (the "repeater anywhere" hook for design-system
/// classes). `rank` is the origin, carried through expansion. Non-CSS,
/// non-generator blocks (pages, etc.) contribute nothing, exactly as before.
///
/// A `font_face` rule naming a bundled font this site does not ship is dropped
/// (see [`BundledFonts`]). The test is on the *file named*, not on where the
/// rule was written.
pub(super) fn collect_css_block(
    b: &Block<'_>,
    rank: Rank,
    fonts: BundledFonts,
    css: &mut CssBuckets,
) {
    match b.kind() {
        "class" | "stylesheet" => {
            let rule = if b.kind() == "class" {
                render_class(b)
            } else {
                Some(render_rules(b, |face| fonts.resolves(face)))
            };
            if let Some(rule) = rule {
                css.declared.extend(rule.classes.iter().cloned());
                // An empty `class "name" {}` declares its name and emits
                // nothing — the way an author says a hook is deliberate.
                if !rule.text.is_empty() {
                    match rank {
                        Rank::Library => css.lib_rules.push(rule.text),
                        Rank::Kit => css.kit_rules.push(rule.text),
                        Rank::Author => {
                            css.authored.extend(rule.classes);
                            css.user_rules.push(rule.text);
                        }
                    }
                }
            }
        }
        // A named `style` emits nothing here: it has a stylesheet of its own,
        // which a page links when it uses it (`Html::Style`). Its rules are
        // still rules, so its class vocabulary counts for the lint. A bundle
        // no template uses reads as dead code, which is what it is.
        "style" => {
            let rules = render_rules(b, |_| true);
            css.declared.extend(rules.classes.iter().cloned());
            if rank == Rank::Author && !rules.text.is_empty() {
                css.authored.extend(rules.classes);
            }
        }
        _ if b.binding_scope_depth() > MAX_LOWER_DEPTH => {}
        kind if is_generator(kind) => {
            for c in expand_generator(b) {
                collect_css_block(&c, rank, fonts, css);
            }
        }
        "wdoc_instance" => {
            for c in expand_instance_children(b) {
                collect_css_block(&c, rank, fonts, css);
            }
        }
        kind => {
            if let Some(def) = b.doc().kind_declarer(kind) {
                for c in expand_component_children(b, &def) {
                    collect_css_block(&c, rank, fonts, css);
                }
            }
        }
    }
}

impl SiteCss {
    /// Links to the two stylesheets, the second only when it has rules. Writes
    /// the files too, unless a build that did so is still on disk.
    pub(super) fn link(&self, out_dir: &Path, write: bool) -> Result<[String; 2], BuildError> {
        Ok([
            link_css(out_dir, "wdoc.css", &self.base, write)?,
            link_css(out_dir, "site.css", &self.own, write)?,
        ])
    }
}

/// Write `css` to `_wdoc/<file>` and return a link to it. Empty CSS makes no
/// file and no link. The address carries a digest of the text, so a browser
/// that kept an older copy asks for the new one.
pub(super) fn link_css(
    out_dir: &Path,
    file: &str,
    css: &str,
    write: bool,
) -> Result<String, BuildError> {
    if css.is_empty() {
        return Ok(String::new());
    }
    // A URL in a rule counts from the site's folder; the file is one below.
    let css = relativize_css(css, 1);
    if write {
        write_asset(out_dir, file, css.as_bytes())?;
    }
    Ok(stylesheet_link(&format!(
        "{}/{file}?v={}",
        crate::blocks::terminal::ASSET_DIR,
        digest(&css)
    )))
}

/// Assemble one site's stylesheets: stdlib rules and the colour theme in
/// one, the document's own rules in the other.
pub(super) fn site_css(
    doc: &Document,
    spec: Option<&SiteSpec<'_>>,
    fonts: BundledFonts,
    warnings: &Warnings,
) -> SiteCss {
    let no_kits = Kits::default();
    let kits = spec.map_or(&no_kits, |spec| &spec.kits);
    let site_name = spec.and_then(|spec| spec.name.as_deref());
    let mut css = CssBuckets::default();
    for (origin, b) in doc.blocks_with_source() {
        if !block_in_site(&b, site_name) {
            continue;
        }
        // The rules of a kit another site selects are not this site's.
        let Some(rank) = kits.rank(origin) else {
            continue;
        };
        // Library (embedded-stdlib) vs authored origin, carried through
        // generator expansion so a user `wdoc_repeater` that emits `class`
        // blocks still lands in the user bucket (and thus wins over library
        // defaults).
        collect_css_block(&b, rank, fonts, &mut css);
    }
    let CssBuckets {
        lib_rules,
        mut kit_rules,
        user_rules,
        mut declared,
        authored,
    } = css;
    // The colour theme sits between the library rules (whose defaults it
    // overrides) and the user rules (which still win).
    let theme_css = site_theme_css(
        doc,
        kits,
        spec.and_then(|spec| spec.block.as_ref()),
        warnings,
    );
    if let Some(theme) = &theme_css {
        declared.extend(theme.classes.iter().cloned());
    }
    let base = lib_rules
        .into_iter()
        .chain(
            theme_css
                .into_iter()
                .map(|theme| theme.text)
                .filter(|s| !s.is_empty()),
        )
        .collect::<Vec<_>>()
        .join("\n");
    SiteCss {
        base,
        own: {
            kit_rules.extend(user_rules);
            kit_rules.join("\n")
        },
        declared,
        authored,
    }
}

#[cfg(test)]
mod tests {
    use super::super::schema_registry;
    use super::*;

    /// Every `.woff2` a stdlib `@font-face` rule names must be in one of the
    /// two file tables, and every table entry must have a rule. A face
    /// bundled without a table entry would never be written for the family
    /// that gates it; one written without a rule is dead weight.
    #[test]
    fn stdlib_font_faces_name_bundled_files() {
        let tabled = |file: &str| {
            BOOK_FONT_FILES
                .iter()
                .chain(crate::blocks::terminal::FONT_FILES)
                .any(|(name, _)| *name == file)
        };
        let registry = schema_registry();
        let mut seen = 0usize;
        for (name, source) in registry.iter() {
            for file in bundled_asset_refs(source) {
                if !file.ends_with(".woff2") {
                    continue;
                }
                seen += 1;
                assert!(
                    tabled(file),
                    "{name} references _wdoc/{file}, which no bundled font table lists"
                );
            }
        }
        assert_eq!(
            seen,
            BOOK_FONT_FILES.len() + crate::blocks::terminal::FONT_FILES.len(),
            "a bundled font face is declared without a stdlib @font-face rule, or twice"
        );
    }

    /// A rule naming a bundled face resolves only where that family ships. A
    /// rule naming anything else — an external URL, or an asset the document
    /// put in `_wdoc/` itself — is not ours to judge and always resolves.
    #[test]
    fn bundled_font_rules_resolve_against_the_shipped_families() {
        let external = "url('https://example.test/x.woff2') format('woff2')";
        let terminal = "url('_wdoc/JetBrainsMonoNerdFontMono-Regular.woff2') format('woff2')";
        let book = "url('_wdoc/SourceSerif4-Regular.woff2') format('woff2')";
        let authored = "url('_wdoc/MyOwnFace.woff2') format('woff2')";

        let none = BundledFonts::default();
        assert!(none.resolves(external));
        assert!(none.resolves(authored));
        assert!(!none.resolves(terminal));
        assert!(!none.resolves(book));

        let themed = BundledFonts {
            book: true,
            terminal: false,
        };
        assert!(themed.resolves(book));
        assert!(themed.resolves(authored));
        assert!(!themed.resolves(terminal));
    }
}
