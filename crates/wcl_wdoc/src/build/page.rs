//! Rendering one page of a site, or a site's single collection page.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use wcl_lang::{Block, Document, Value};

use super::assets::{create_parent, write_asset};
use super::check::BuildError;
use super::sites::{SiteSpec, collect_duplicate_id};
use super::slots::{declared_slots, expand_page_repeaters, site_declared_slot_names};
use crate::css_lint::ClassScan;
use crate::html::{
    CollectionTemplateInput, DeckSectionNode, find_template, render_block, render_page,
    render_template,
};
use crate::inline::InlinePatterns;
use crate::render::{field_bool, field_symbol, field_utf8, label_string};
use crate::routes::{depth, page_href, relativize_html};

/// Which interactive players a site uses, so each page loads only the
/// `<script>` tags it needs. Computed once per site in [`build_site`].
#[derive(Clone, Copy)]
pub(super) struct PlayerScripts {
    /// The terminal replay player.
    pub(super) terminals: bool,
    /// Diagram pan-and-zoom.
    pub(super) pan_zoom: bool,
    /// The tilemap viewer.
    pub(super) map: bool,
    /// The dopesheet timeline player.
    pub(super) dopesheet: bool,
    /// Client-side search.
    pub(super) search: bool,
}

impl PlayerScripts {
    /// The players `pages` use, from one walk per page (component bodies
    /// included, see [`crate::render::block_tree_walk`]) that stops as
    /// soon as every player is known to be needed. `search` is the site's
    /// own setting, not something a page's blocks decide, so it starts off.
    pub(super) fn scan(pages: &[Block<'_>]) -> Self {
        let mut players = PlayerScripts {
            terminals: false,
            pan_zoom: false,
            map: false,
            dopesheet: false,
            search: false,
        };
        for page in pages {
            let all_found = crate::render::block_tree_walk(page, &mut |b| {
                match b.kind() {
                    "terminal" => players.terminals = true,
                    "map" => players.map = true,
                    "dopesheet" => players.dopesheet = true,
                    "diagram" if field_bool(b, "pan_zoom") == Some(true) => {
                        players.pan_zoom = true;
                    }
                    _ => {}
                }
                players.terminals && players.pan_zoom && players.map && players.dopesheet
            });
            if all_found {
                break;
            }
        }
        players
    }

    /// Append the `<script>` tags for the players this site uses. Loaded
    /// once per page; each no-ops on a page that doesn't use it. Shared
    /// verbatim by the per-page loop and the presentation deck.
    pub(super) fn inject(self, body: &mut String, video: bool) {
        if self.terminals {
            body.push_str("\n<script src=\"_wdoc/terminal-player.js\" defer></script>\n");
        }
        // A map drives the same viewBox camera as a pan/zoom diagram, so it
        // needs the pan/zoom player too — plus its own layer/card player.
        if self.pan_zoom || self.map {
            body.push_str("\n<script src=\"_wdoc/diagram-pan-zoom.js\" defer></script>\n");
        }
        if self.map {
            body.push_str("\n<script src=\"_wdoc/wdoc-map.js\" defer></script>\n");
        }
        if self.dopesheet {
            body.push_str("\n<script src=\"_wdoc/dopesheet-player.js\" defer></script>\n");
        }
        if video {
            body.push_str("\n<script src=\"_wdoc/wdoc-video.js\" defer></script>\n");
        }
        if self.search {
            body.push_str("\n<script src=\"_wdoc/wdoc-search.js\" defer></script>\n");
        }
    }
}

/// Per-site rendering context shared by collection and ordinary page builds
/// — everything [`build_site`] resolves once that the
/// page-rendering paths read but never mutate.
pub(super) struct PageRenderCtx<'a> {
    /// The evaluated document being rendered.
    pub(super) doc: &'a Document,
    /// Directory the entry file sits in, for resolving assets.
    pub(super) base_dir: Option<&'a Path>,
    /// The site being rendered.
    pub(super) spec: &'a SiteSpec<'a>,
    /// Directory this site writes into.
    pub(super) out_dir: &'a Path,
    /// The site's finished stylesheet.
    pub(super) css: &'a str,
    /// Where every page this context writes records its class uses.
    pub(super) scan: &'a ClassScan,
    /// Favicon markup for the page head.
    pub(super) favicon: &'a str,
    // Extra `<head>` HTML from the site's `stylesheets` / `scripts` /
    // `fonts` fields, spliced into every page before `</head>`.
    /// Extra markup the site injects into every head.
    pub(super) head_extra: &'a str,
    /// Compiled patterns for inline markup.
    pub(super) inline_patterns: &'a InlinePatterns,
    /// Template applied to pages that name none.
    pub(super) default_template: Option<&'a str>,
    /// The page marked `start = true`, if any.
    pub(super) start: Option<&'a str>,
    /// The site title, shown in the chrome.
    pub(super) site_title: Option<&'a str>,
    /// Whether to render the light/dark toggle.
    pub(super) theme_toggle: bool,
    /// The table of contents, as rendered data.
    pub(super) toc: &'a Value,
    /// The navigation menu, as rendered data.
    pub(super) menu: &'a Value,
    /// The footer, as rendered data.
    pub(super) footer: &'a Value,
    /// Section tree for a presentation deck.
    pub(super) deck_nodes: &'a [DeckSectionNode],
    /// Every page of the site, as rendered data.
    pub(super) pages_value: &'a Value,
    /// Link target for the home affordance.
    pub(super) home_href: &'a str,
    /// Label for the home affordance.
    pub(super) home_title: &'a str,
    /// Which interactive players this site loads.
    pub(super) players: PlayerScripts,
    /// Whether this site ships a search index.
    pub(super) search: bool,
}

/// Render any collection template once to the site's `index.html`. Member
/// handles are resolved only when the evaluated template places their slots.
pub(super) fn build_collection_page(
    ctx: &PageRenderCtx<'_>,
    template: &Block<'_>,
) -> Result<usize, BuildError> {
    let (content_blocks, slot_blocks) = collection_site_fills(ctx.spec, template);
    let title = ctx
        .site_title
        .map(str::to_string)
        .or_else(|| ctx.spec.name.clone())
        .unwrap_or_else(|| "Collection".to_string());
    let mut rendered = render_template(
        ctx.doc,
        template,
        &content_blocks,
        &slot_blocks,
        ctx.base_dir,
        &title,
        "",
        ctx.pages_value,
        ctx.toc,
        ctx.menu,
        ctx.footer,
        Some(CollectionTemplateInput {
            pages: &ctx.spec.pages,
            deck: ctx.deck_nodes,
        }),
        ctx.theme_toggle,
        ctx.home_href,
        ctx.home_title,
        ctx.search,
        ctx.inline_patterns,
    );
    if let Some((page, id)) = rendered.duplicate_id.take() {
        return Err(BuildError::DuplicateId { page, id });
    }
    // Collection members may use the same interactive assets as an ordinary
    // page. A template part requests a bundled player with an inert marker;
    // deck metadata alone has no effect. Remove the marker before output and
    // append the requested player after the member players, preserving the
    // established presentation script order.
    const PRESENTATION_ASSET: &str = "<!--wdoc:bundled-script:presentation.js-->";
    let needs_presentation_player = rendered.body.contains(PRESENTATION_ASSET);
    if needs_presentation_player {
        rendered.body = rendered.body.replace(PRESENTATION_ASSET, "");
    }
    ctx.players
        .inject(&mut rendered.body, ctx.inline_patterns.videos().is_used());
    if needs_presentation_player {
        write_asset(
            ctx.out_dir,
            "presentation.js",
            crate::svg::PRESENTATION_PLAYER_JS,
        )?;
        rendered
            .body
            .push_str("\n<script src=\"_wdoc/presentation.js\" defer></script>\n");
    }
    let head = format!("{}{}", ctx.head_extra, rendered.head);
    let html = render_page(&title, ctx.css, &rendered.body, Some(ctx.favicon), &head);
    write_html_page(ctx.out_dir, "index", &html, ctx.scan)?;
    Ok(1)
}

/// Expand a collection template into one set of slot fills per
/// member of its repeated `content` slot.
pub(super) fn collection_site_fills<'a>(
    spec: &'a SiteSpec<'a>,
    template: &Block<'a>,
) -> (Vec<Block<'a>>, Vec<(String, Vec<Block<'a>>)>) {
    let names: HashSet<String> = declared_slots(template)
        .into_iter()
        .filter(|slot| !slot.declaration.slot_repeated())
        .map(|slot| slot.name)
        .collect();
    let mut content = Vec::new();
    let mut named: BTreeMap<String, Vec<Block<'a>>> = BTreeMap::new();
    let Some(site) = &spec.block else {
        return (content, Vec::new());
    };
    for child in site.blocks() {
        if names.contains(child.kind()) {
            named
                .entry(child.kind().to_string())
                .or_default()
                .extend(child.blocks());
        } else if names.contains("content")
            && child
                .schema()
                .is_some_and(|schema| schema.is_descendant_of("wdoc.ContentBlock"))
        {
            content.push(child);
        }
    }
    (content, named.into_iter().collect())
}

/// A page's first authored top-level heading, used anywhere a human-facing
/// title is needed without rendering and then searching HTML. Both `h1` and
/// `chapter_header` carry their title in the inline label.
pub(super) fn page_heading_title(page: &Block<'_>) -> Option<String> {
    page.blocks()
        .find(|b| matches!(b.kind(), "h1" | "chapter_header"))
        .and_then(|b| label_string(&b))
        .filter(|title| !title.is_empty())
}

/// Render one ordinary page to its own file. Returns the page's
/// search-index entry when the site has `search = true`.
pub(super) fn build_normal_page(
    ctx: &PageRenderCtx<'_>,
    page: &Block<'_>,
) -> Result<Option<SearchEntry>, BuildError> {
    let labels = page
        .labels()
        .map_err(|e| BuildError::BadPage(format!("page label eval: {e}")))?;
    let page_name = match labels.into_iter().next() {
        Some(Value::Identifier(s)) | Some(Value::Utf8(s)) | Some(Value::Symbol(s)) => s,
        Some(other) => {
            return Err(BuildError::BadPage(format!(
                "expected identifier page name, got {other}"
            )));
        }
        None => return Err(BuildError::BadPage("page has no name label".into())),
    };

    let mut seen = HashSet::new();
    if let Some(dup) = collect_duplicate_id(page, &mut seen) {
        return Err(BuildError::DuplicateId {
            page: page_name,
            id: dup,
        });
    }

    // Resolve the template before partitioning the authored page tree: bare
    // child names matching its declarations are fills, while everything else
    // belongs to the reserved implicit `content` slot.
    let template_name =
        field_symbol(page, "template").or_else(|| ctx.default_template.map(str::to_string));
    let resolved_template = template_name
        .as_deref()
        .and_then(|name| find_template(ctx.doc, name));
    let slot_names: HashSet<String> = resolved_template
        .as_ref()
        .map(declared_slots)
        .unwrap_or_default()
        .into_iter()
        .map(|slot| slot.name)
        .collect();
    let site_slot_names = site_declared_slot_names(ctx.doc, ctx.spec);

    let mut page_blocks = Vec::new();
    for block in page.blocks() {
        expand_page_repeaters(block, &mut page_blocks);
    }
    // Templates receive lazy authored handles; only bare pages and searchable
    // sites need to lower their implicit content eagerly.
    let needs_eager_content = template_name.is_none() || ctx.search;
    let mut content_blocks = Vec::new();
    let mut slot_blocks: BTreeMap<String, Vec<Block<'_>>> = BTreeMap::new();
    let mut content = String::new();
    for b in &page_blocks {
        if slot_names.contains(b.kind()) {
            slot_blocks.insert(b.kind().to_string(), b.blocks().collect());
            continue;
        }
        if b.is_conditional() && site_slot_names.contains(b.kind()) {
            continue;
        }
        content_blocks.push(b.clone());
        if needs_eager_content
            && let Some(s) = render_block(ctx.doc, b, ctx.inline_patterns, ctx.base_dir)
        {
            content.push_str(&s);
            content.push('\n');
        }
    }
    let mut rendered = match template_name {
        Some(name) => {
            let Some(tmpl) = find_template(ctx.doc, &name) else {
                return Err(BuildError::BadTemplate(format!(
                    "unknown template \"{name}\""
                )));
            };
            let title = ctx
                .site_title
                .map(str::to_string)
                .unwrap_or_else(|| page_name.clone());
            render_template(
                ctx.doc,
                &tmpl,
                &content_blocks,
                &slot_blocks.into_iter().collect::<Vec<_>>(),
                ctx.base_dir,
                &title,
                &page_name,
                ctx.pages_value,
                ctx.toc,
                ctx.menu,
                ctx.footer,
                None,
                ctx.theme_toggle,
                ctx.home_href,
                ctx.home_title,
                ctx.search,
                ctx.inline_patterns,
            )
        }
        None => crate::html::Rendered {
            body: content.clone(),
            head: String::new(),
            page_heading: page_heading_title(page),
            duplicate_id: None,
        },
    };
    ctx.players
        .inject(&mut rendered.body, ctx.inline_patterns.videos().is_used());
    // Browser tab title: the page's own `title` (else its name), suffixed
    // with the site title as `<page> — <site>` when the site sets one.
    let page_title = field_utf8(page, "title").unwrap_or_else(|| page_name.clone());
    let doc_title = match ctx.site_title {
        Some(st) if st != page_title.as_str() => format!("{page_title} — {st}"),
        _ => page_title,
    };
    // The site-level head assets come first, then any head the template
    // emitted (so a template can override the site's links).
    let head = format!("{}{}", ctx.head_extra, rendered.head);
    let html = render_page(
        &doc_title,
        ctx.css,
        &rendered.body,
        Some(ctx.favicon),
        &head,
    );

    // Landing page: the page marked `start` is also this site's `index.html`,
    // so `/` (or `/<site>/`) serves it without needing a page literally named
    // `index` — and in place of one. It stays reachable under its own name.
    let is_start = ctx.start == Some(page_name.as_str());
    if page_name != "index" || ctx.start.is_none() || is_start {
        write_html_page(ctx.out_dir, &page_name, &html, ctx.scan)?;
    }
    if is_start && page_name != "index" {
        write_html_page(ctx.out_dir, "index", &html, ctx.scan)?;
    }
    if !ctx.search {
        return Ok(None);
    }
    // Index the page's own content (not the template shell, so nav
    // chrome doesn't match every query). The title is the first `h1`
    // when the page has one, else the page name.
    let text = crate::html::plain_text(&content);
    let title = rendered.page_heading.unwrap_or_else(|| page_name.clone());
    Ok(Some(SearchEntry {
        href: page_href(&page_name),
        title,
        text,
    }))
}

/// One page in the `search-index.json` a `search = true` site ships.
pub(super) struct SearchEntry {
    /// The page's route.
    pub(super) href: String,
    /// The page's title.
    pub(super) title: String,
    /// Flattened page text, the search index body.
    pub(super) text: String,
}

impl SearchEntry {
    /// Serialize this entry into the shape `search-index.json` uses.
    pub(super) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "href": self.href,
            "title": self.title,
            "text": self.text,
        })
    }
}

/// Write one rendered page, recording the classes its markup carries.
///
/// Every HTML file a build produces goes through here, so the class lint
/// sees exactly what shipped — the one place the "scan the output" half of
/// [`crate::css_lint`] is fed.
///
/// `name` is the page's name: its URLs count from the site's folder, and are
/// made relative to the page's own folder here.
pub(super) fn write_html_page(
    out_dir: &Path,
    name: &str,
    html: &str,
    scan: &ClassScan,
) -> Result<(), BuildError> {
    let path = &out_dir.join(page_href(name));
    let html = &*relativize_html(html, depth(name));
    create_parent(path)?;
    scan.record_markup(path, html);
    fs::write(path, html).map_err(|e| BuildError::Io(e, format!("write {}", path.display())))
}
