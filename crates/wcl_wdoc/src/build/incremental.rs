//! What a targeted rebuild needs to know: which pages an edit reaches, and
//! whether the last full build's shared files still hold.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use wcl_lang::{Document, Value};

use super::css::is_library_source;
use super::sites::page_name;
use crate::pages::is_page;

/// Decide whether a set of `changed` source files can be served by
/// re-rendering only the page(s) they touch, returning those page names —
/// or `None` to fall back to a full rebuild.
///
/// The decision is purely structural and conservative: a change is targetable
/// only when every changed file maps, through block origins
/// ([`Document::blocks_with_source`]), to `page` blocks *and nothing else*.
/// A changed file that declares a `site` / structured CSS rule / `iconset`
/// / `component` (or any non-page block), a top-level `wdoc_repeater` (whose
/// generated page set may shift), or that declares no top-level block at all
/// (a pure `fn` / `type` helper library imported for its definitions) all
/// force `None`. Because the change is then localized to one or more pages'
/// own content, the page set, the per-page-embedded CSS, and the asset
/// registries are unchanged by construction — no cross-build state is needed.
pub(super) fn affected_pages(
    doc: &Document,
    file: &Path,
    changed: &[PathBuf],
) -> Option<HashSet<String>> {
    if changed.is_empty() {
        return None;
    }
    // Canonicalize every changed path; one we can't resolve (e.g. a deleted
    // file) forces a full rebuild. The root document's blocks report no
    // origin, so they map to `file`.
    let mut changed_canon: HashSet<PathBuf> = HashSet::new();
    for p in changed {
        changed_canon.insert(fs::canonicalize(p).ok()?);
    }
    let root_canon = fs::canonicalize(file).ok()?;

    let mut targets: HashSet<String> = HashSet::new();
    let mut matched: HashSet<PathBuf> = HashSet::new();
    for (origin, block) in doc.blocks_with_source() {
        // Disk imports already store canonical paths; a synthetic system
        // import (the wdoc stdlib) won't canonicalize and is simply skipped
        // (it's never on disk in the watched tree, so never `changed`).
        let origin_canon = match origin {
            Some(p) => match fs::canonicalize(p) {
                Ok(c) => c,
                Err(_) => continue,
            },
            None => root_canon.clone(),
        };
        if !changed_canon.contains(&origin_canon) {
            continue;
        }
        matched.insert(origin_canon);
        match block.kind() {
            _ if is_page(&block) => {
                targets.insert(page_name(&block)?);
            }
            // Any non-page top-level block sharing a changed file could shift
            // site-wide state — fall back to a full rebuild.
            _ => return None,
        }
    }
    // Every changed file must have contributed at least one page block. A
    // changed file with no matched top-level block isn't safe to isolate.
    if matched.len() != changed_canon.len() || targets.is_empty() {
        return None;
    }
    Some(targets)
}

/// Where a full build records the navigation facts every page of a site
/// renders, under the site's `_wdoc/` directory. See [`nav_manifest`].
pub(super) const NAV_MANIFEST: &str = "pages.json";

/// The navigation facts a site's pages share: each page's name and
/// first-heading title, in page order. Every page's template reads them —
/// the auto contents, the page list, prev/next — so a change to any of
/// them reaches pages whose own source did not change.
///
/// The `data` entry covers the other facts in a `PageRef`: a listing shows a
/// date or a tag of a page that is not its own. The `shared` entry covers everything else a page can read from outside
/// its own source; see [`shared_fingerprint`].
pub(super) fn nav_manifest(
    doc: &Document,
    pages: &[(String, String, String)],
    refs: &Value,
) -> String {
    let entries: Vec<serde_json::Value> = pages
        .iter()
        .map(|(name, _, title)| serde_json::json!([name, title]))
        .collect();
    serde_json::json!({ "pages": entries, "data": digest(&refs.to_string()), "shared": shared_fingerprint(doc) }).to_string()
}

/// A short stand-in for `text`, equal between two builds by one binary only
/// when the text is.
pub(super) fn digest(text: &str) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// A digest of every top-level declaration the author wrote that is not a
/// `page`: each `let`, `fn`, type, field, import and data block. Any page
/// may read one, so a rebuild that finds the digest changed cannot stop at
/// the pages declared in the edited file. The embedded stdlib is left out,
/// since it cannot change between two builds by one binary.
pub(super) fn shared_fingerprint(doc: &Document) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let page_kinds: HashSet<&str> = doc
        .blocks()
        .filter(is_page)
        .map(|block| block.kind())
        .collect();
    let mut hasher = DefaultHasher::new();
    for (origin, item) in doc.items_with_source() {
        if is_library_source(origin)
            || matches!(item, wcl_lang::ast::Item::Block(b) if page_kinds.contains(b.kind.as_str()))
        {
            continue;
        }
        wcl_lang::format::to_source_item(item).hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// Path of the site's navigation manifest under `site_out`.
pub(super) fn nav_manifest_path(site_out: &Path) -> PathBuf {
    site_out
        .join(crate::blocks::terminal::ASSET_DIR)
        .join(NAV_MANIFEST)
}

/// Whether the manifest the prior full build left in `site_out` records
/// exactly `manifest`. The incremental path re-renders only the edited
/// pages, so it falls back to a full rebuild when a page was added,
/// removed, reordered or retitled, or a shared declaration changed — any of
/// which would leave other pages stale. A missing manifest (no prior full build, or
/// one that failed part-way) never matches.
pub(super) fn nav_manifest_matches(site_out: &Path, manifest: &str) -> bool {
    fs::read_to_string(nav_manifest_path(site_out)).is_ok_and(|on_disk| on_disk == manifest)
}

/// Whether the on-disk shared icon sprite at `out_dir/_wdoc/icons.svg`
/// already defines a `<symbol>` for every `used` id (`{pack}-{name}`). Used
/// by the incremental path to detect a page edit that introduced an icon
/// the prior full build's sprite lacks. An absent sprite with no used icons
/// is trivially satisfied; an absent sprite with used icons is not.
pub(super) fn sprite_has_icons(out_dir: &Path, used: &[String]) -> bool {
    if used.is_empty() {
        return true;
    }
    let Ok(text) = fs::read_to_string(out_dir.join(crate::blocks::icons::SPRITE_HREF)) else {
        return false;
    };
    used.iter().all(|id| text.contains(&format!("id=\"{id}\"")))
}
