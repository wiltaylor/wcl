//! Which pages a document declares, which site owns each one, and whether
//! the links between them name real pages.

use std::collections::HashSet;

use wcl_lang::{Block, Document, Value};

use super::check::BuildError;
use crate::html::{DeckSectionNode, FooterButtonNode, MenuNode, TocNode};
use crate::render::{
    MAX_LOWER_DEPTH, expand_repeater_children, field_bool, field_id, field_symbol_list_opt,
};

/// The name of the site marked `root = true`, if any. More than one root
/// site is a build error.
pub(crate) fn root_site_name(specs: &[SiteSpec<'_>]) -> Result<Option<String>, BuildError> {
    let mut root: Option<String> = None;
    for s in specs {
        let is_root = s
            .block
            .as_ref()
            .and_then(|b| field_bool(b, "root"))
            .unwrap_or(false);
        if is_root {
            if root.is_some() {
                return Err(BuildError::BadPage(
                    "more than one `site` is marked `root = true`".into(),
                ));
            }
            root = s.name.clone();
        }
    }
    Ok(root)
}

/// One site to render: its name (the `site` block's inline label, `None`
/// for an unnamed single site or the synthetic default), the config
/// block (`None` for the synthetic default), and its member pages in
/// source order.
pub(crate) struct SiteSpec<'a> {
    /// The site's name, or `None` for an unnamed single site.
    pub(crate) name: Option<String>,
    /// The `site` config block, or `None` for the synthetic default.
    pub(crate) block: Option<Block<'a>>,
    /// The site's pages, in source order.
    pub(crate) pages: Vec<Block<'a>>,
}

/// Group the document's pages under the declared `site` blocks. With no
/// `site` block, returns a single synthetic default site owning every
/// page (reproducing the pre-multi-site bare flat build).
pub(crate) fn collect_site_specs<'a>(
    site_blocks: &[Block<'a>],
    all_pages: &[Block<'a>],
) -> Result<Vec<SiteSpec<'a>>, BuildError> {
    if site_blocks.is_empty() {
        return Ok(vec![SiteSpec {
            name: None,
            block: None,
            pages: all_pages.to_vec(),
        }]);
    }

    let names: Vec<Option<String>> = site_blocks.iter().map(site_name).collect();
    // A site's name becomes an output directory (`<out>/<name>/`) or file
    // (`<name>.pdf`), so one holding a path would write outside `--out`.
    for name in names.iter().flatten() {
        if !is_slug_safe(name) {
            return Err(BuildError::BadPage(format!(
                "site name \"{name}\" is not slug-safe — it names an output \
                 directory, so it must be non-empty and contain only [A-Za-z0-9_-]"
            )));
        }
    }
    if site_blocks.len() > 1 {
        if names.iter().any(Option::is_none) {
            return Err(BuildError::BadPage(
                "a document with multiple `site` blocks must name each one \
                 (e.g. `site docs { … }`)"
                    .into(),
            ));
        }
        let mut seen = HashSet::new();
        for n in names.iter().flatten() {
            if !seen.insert(n.as_str()) {
                return Err(BuildError::BadPage(format!("duplicate site name \"{n}\"")));
            }
        }
        // Every page names its sites. An untagged page used to belong to
        // all of them, which was harmless while a site was only an output
        // folder — but the site also chooses the page's template, so adding
        // a site would re-render every untagged page under it without the
        // page changing. A genuinely shared page says so
        // (`sites = [:docs, :blog]`). Only `Page.sites` is required: a
        // CSS rule with no `sites` list stays global.
        for p in all_pages {
            if block_sites(p).is_none_or(|list| list.is_empty()) {
                let name = page_name(p).unwrap_or_else(|| "<unnamed>".to_string());
                return Err(BuildError::BadPage(format!(
                    "page \"{name}\" declares no `sites` — in a document with more \
                     than one site every page must name the sites it belongs to \
                     (declared: {})",
                    names
                        .iter()
                        .flatten()
                        .map(|n| format!(":{n}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
    }

    // A page's `sites` list must reference declared site names.
    let known: HashSet<&str> = names.iter().flatten().map(String::as_str).collect();
    for p in all_pages {
        for r in block_sites(p).into_iter().flatten() {
            if !known.contains(r.as_str()) {
                return Err(BuildError::BadPage(format!(
                    "page references unknown site \"{r}\""
                )));
            }
        }
    }

    Ok(site_blocks
        .iter()
        .zip(names)
        .map(|(block, name)| {
            let pages = all_pages
                .iter()
                .filter(|p| block_in_site(p, name.as_deref()))
                .cloned()
                .collect();
            SiteSpec {
                name,
                block: Some(block.clone()),
                pages,
            }
        })
        .collect())
}

/// The `site` block's inline name label, if any.
pub(crate) fn site_name(block: &Block<'_>) -> Option<String> {
    match block.labels().ok()?.into_iter().next()? {
        Value::Identifier(s) | Value::Utf8(s) | Value::Symbol(s) => Some(s),
        _ => None,
    }
}

/// A block's declared `sites` membership list (used by `page` and CSS
/// blocks). `None` ⇒ the field is absent, so the block belongs
/// to every site — same as an empty list.
pub(super) fn block_sites(block: &Block<'_>) -> Option<Vec<String>> {
    field_symbol_list_opt(block, "sites")
}

/// Whether a block belongs to the site named `site_name`. An absent or
/// empty `sites` list means every site — which for a `page` can only
/// happen in a single-site document, since [`collect_site_specs`] rejects
/// an untagged page as soon as a second site is declared.
pub(super) fn block_in_site(block: &Block<'_>, site_name: Option<&str>) -> bool {
    match block_sites(block) {
        None => true,
        Some(list) if list.is_empty() => true,
        Some(list) => site_name.is_some_and(|n| list.iter().any(|s| s == n)),
    }
}

/// Extract a page block's first label as a string identifier. The
/// page-name match for `[text](page)` cross-page links runs against
/// this set.
pub(crate) fn page_name(page: &Block<'_>) -> Option<String> {
    let labels = page.labels().ok()?;
    match labels.into_iter().next()? {
        Value::Identifier(s) | Value::Utf8(s) | Value::Symbol(s) => Some(s),
        _ => None,
    }
}

/// Discover the document's pages, expanding any document-level
/// `wdoc_repeater` (whose body is `page` blocks) into one concrete page
/// per element of its `each` list — the data-driven page generator.
/// Pages keep source order (each repeater expands in place); nested
/// repeaters recurse. The result is an ordinary page list every backend
/// (HTML / PDF / Markdown) consumes unchanged, so the rest of the
/// pipeline (site grouping, link validation, rendering) needs no further
/// awareness of generation.
pub(crate) fn collect_pages(doc: &Document) -> Result<Vec<Block<'_>>, BuildError> {
    let mut out = Vec::new();
    collect_pages_into(doc.blocks(), &mut out);
    // A generated page's route is its interpolated label, which can be any
    // string — reject anything that wouldn't form a clean `<name>.html` /
    // link target. Static `identifier` labels always pass.
    for p in &out {
        if let Some(name) = page_name(p)
            && !is_slug_safe(&name)
        {
            return Err(BuildError::BadPage(format!(
                "page route \"{name}\" is not slug-safe — a generated page name \
                 must be non-empty and contain only [A-Za-z0-9_-]; build one with \
                 e.g. `to_lower(replace(s, \" \", \"-\"))`"
            )));
        }
    }
    Ok(out)
}

/// Append every `page` block reachable from `blocks`, descending
/// through the containers that may hold pages.
pub(super) fn collect_pages_into<'a>(
    blocks: impl Iterator<Item = Block<'a>>,
    out: &mut Vec<Block<'a>>,
) {
    for b in blocks {
        match b.kind() {
            "page" => out.push(b),
            // Stop runaway expansion (mirrors the HTML / diagram guards);
            // then expand this repeater's `page` (and nested repeater)
            // children once per element of `each`.
            "wdoc_repeater" if b.binding_scope_depth() <= MAX_LOWER_DEPTH => {
                collect_pages_into(expand_repeater_children(&b).into_iter(), out);
            }
            _ => {}
        }
    }
}

/// Whether a page route or site name forms a clean filename / link target.
pub(super) fn is_slug_safe(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The name of the page marked `start = true` in this site, if any —
/// the page served when no page is specified (`/` or `/<site>/`).
/// Errors if more than one page in the site claims it.
pub(crate) fn site_start_page(spec: &SiteSpec<'_>) -> Result<Option<String>, BuildError> {
    let mut start: Option<String> = None;
    for p in &spec.pages {
        if field_bool(p, "start") == Some(true) {
            let name = page_name(p).unwrap_or_default();
            if let Some(prev) = &start {
                return Err(BuildError::BadPage(format!(
                    "site has multiple start pages (\"{prev}\" and \"{name}\"); \
                     only one page may set start = true"
                )));
            }
            start = Some(name);
        }
    }
    Ok(start)
}

/// Return the first `toc` chapter `page` reference that isn't a known
/// page name, walking the tree depth-first. `None` if every link
/// resolves (or no chapter links a page).
pub(super) fn toc_missing_page<'a>(
    nodes: &'a [TocNode],
    known: &HashSet<String>,
) -> Option<&'a str> {
    for n in nodes {
        if let Some(page) = &n.page
            && !known.contains(page)
        {
            return Some(page);
        }
        if let Some(missing) = toc_missing_page(&n.children, known) {
            return Some(missing);
        }
    }
    None
}

/// Return the first `menu` item `page` reference that isn't a known page
/// name, walking the tree depth-first. External `href`s are not checked.
/// `None` if every page link resolves (or no item links a page).
pub(super) fn menu_missing_page<'a>(
    nodes: &'a [MenuNode],
    known: &HashSet<String>,
) -> Option<&'a str> {
    for n in nodes {
        if let Some(page) = &n.page
            && !known.contains(page)
        {
            return Some(page);
        }
        if let Some(missing) = menu_missing_page(&n.children, known) {
            return Some(missing);
        }
    }
    None
}

/// Return the first `sidebar_footer` button `page` reference that isn't a
/// known page name, in source order. External `href`s are not checked.
/// `None` if every page link resolves (or no button links a page).
pub(super) fn footer_missing_page<'a>(
    nodes: &'a [FooterButtonNode],
    known: &HashSet<String>,
) -> Option<&'a str> {
    for n in nodes {
        if let Some(page) = &n.page
            && !known.contains(page)
        {
            return Some(page);
        }
    }
    None
}

/// Return the first deck `slide` page reference that isn't a known page
/// name, in source order. `None` if every slide resolves.
pub(super) fn deck_missing_slide<'a>(
    nodes: &'a [DeckSectionNode],
    known: &HashSet<String>,
) -> Option<&'a str> {
    for n in nodes {
        for s in &n.slides {
            if !known.contains(s) {
                return Some(s);
            }
        }
    }
    None
}

/// Walk a page's block tree collecting `id` values. Returns the first
/// duplicate encountered, or `None` if all ids are unique. Used to
/// enforce per-page id uniqueness so emitted HTML stays valid.
pub(super) fn collect_duplicate_id(
    block: &Block<'_>,
    seen: &mut HashSet<String>,
) -> Option<String> {
    if let Some(id) = field_id(block, "id")
        && !seen.insert(id.clone())
    {
        return Some(id);
    }
    for child in block.blocks() {
        if let Some(dup) = collect_duplicate_id(&child, seen) {
            return Some(dup);
        }
    }
    None
}
