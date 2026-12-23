//! The HTML build: parse and check a document, work out its sites, and write
//! each one. The entry points and the per-site pass live here; each submodule
//! holds one part of the work.

mod assets;
pub(crate) mod check;
mod css;
mod incremental;
mod page;
mod sites;
mod slots;

pub(crate) use assets::asset_destination;
pub use check::{BuildError, SchemaViolations};
pub(crate) use check::{render_plain_diagnostic, schema_failure};
pub(crate) use sites::{
    SiteSpec, collect_pages, collect_site_specs, page_name, root_site_name, site_start_page,
};

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use miette::Report;
use wcl_lang::{Block, Document, Environment, Registry, Value, disk_loader, from_fn};

use crate::css_lint::ClassScan;
use crate::html::{
    DeckSectionNode, FooterButtonNode, MenuNode, TocNode, find_template, flat_toc_to_value,
    footer_to_value, menu_to_value, pages_to_value, read_deck, read_menu, read_sidebar_footer,
    read_toc, render_page, toc_to_value,
};
use crate::inline::InlinePatterns;
use crate::render::{Warnings, escape_html, field_bool, field_symbol, field_utf8, field_utf8_list};
use assets::{
    WDOC_SEARCH_JS, copy_dir_all, write_asset, write_book_font_assets, write_default_favicon,
    write_icon_sprite, write_terminal_assets,
};
use css::{BundledFonts, site_css};
use incremental::{
    NAV_MANIFEST, affected_pages, nav_manifest, nav_manifest_matches, nav_manifest_path,
    sprite_has_icons,
};
use page::{
    PageRenderCtx, PlayerScripts, SearchEntry, build_collection_page, build_normal_page,
    page_heading_title, write_html_page,
};
use sites::{deck_missing_slide, footer_missing_page, menu_missing_page, toc_missing_page};
use slots::{declared_slots, declares_collection, validate_slot_contracts};

/// The wdoc standard library, embedded in the binary and registered
/// under `wdoc/*.wcl` keys plus the public `wdoc.wcl` entry point. A
/// user document opts in with an explicit `import <wdoc.wcl>` line,
/// which pulls in the prelude; the prelude pulls in every other part
/// via importer-relative system imports (`import <core.wcl>` →
/// `wdoc/core.wcl`). The LSP reuses this registry so editing a wdoc
/// document resolves the same embedded library.
pub fn schema_registry() -> Registry {
    let mut r = Registry::new();
    r.register("wdoc.wcl", include_str!("../../lib/wdoc.wcl"));
    r.register("wdoc/prelude.wcl", include_str!("../../lib/prelude.wcl"));
    r.register("wdoc/core.wcl", include_str!("../../lib/core.wcl"));
    r.register(
        "wdoc/highlight.wcl",
        include_str!("../../lib/highlight.wcl"),
    );
    r.register("wdoc/theme.wcl", include_str!("../../lib/theme.wcl"));
    r.register(
        "wdoc/theme-rules.wcl",
        include_str!("../../lib/theme-rules.wcl"),
    );
    r.register("wdoc/fonts.wcl", include_str!("../../lib/fonts.wcl"));
    r.register(
        "wdoc/css-classes.wcl",
        include_str!("../../lib/css-classes.wcl"),
    );
    r.register("wdoc/text.wcl", include_str!("../../lib/text.wcl"));
    r.register("wdoc/callout.wcl", include_str!("../../lib/callout.wcl"));
    r.register(
        "wdoc/wireframe.wcl",
        include_str!("../../lib/wireframe.wcl"),
    );
    r.register("wdoc/table.wcl", include_str!("../../lib/table.wcl"));
    r.register("wdoc/list.wcl", include_str!("../../lib/list.wcl"));
    r.register(
        "wdoc/components.wcl",
        include_str!("../../lib/components.wcl"),
    );
    r.register("wdoc/project.wcl", include_str!("../../lib/project.wcl"));
    r.register("wdoc/html.wcl", include_str!("../../lib/html.wcl"));
    r.register("wdoc/css.wcl", include_str!("../../lib/css.wcl"));
    r.register(
        "wdoc/diagram-core.wcl",
        include_str!("../../lib/diagram-core.wcl"),
    );
    r.register("wdoc/el.wcl", include_str!("../../lib/el.wcl"));
    r.register(
        "wdoc/templates.wcl",
        include_str!("../../lib/templates.wcl"),
    );
    r.register(
        "wdoc/presentation.wcl",
        include_str!("../../lib/presentation.wcl"),
    );
    r.register("wdoc/website.wcl", include_str!("../../lib/website.wcl"));
    r.register("wdoc/inline.wcl", include_str!("../../lib/inline.wcl"));
    r.register(
        "wdoc/inline-patterns.wcl",
        include_str!("../../lib/inline-patterns.wcl"),
    );
    r.register("wdoc/icons.wcl", include_str!("../../lib/icons.wcl"));
    r.register("wdoc/image.wcl", include_str!("../../lib/image.wcl"));
    r.register("wdoc/file.wcl", include_str!("../../lib/file.wcl"));
    r.register("wdoc/video.wcl", include_str!("../../lib/video.wcl"));
    r.register("wdoc/tilemap.wcl", include_str!("../../lib/tilemap.wcl"));
    r.register(
        "wdoc/dopesheet.wcl",
        include_str!("../../lib/dopesheet.wcl"),
    );
    r.register("wdoc/map.wcl", include_str!("../../lib/map.wcl"));
    r.register(
        "wdoc/flowchart.wcl",
        include_str!("../../lib/flowchart.wcl"),
    );
    r.register("wdoc/charts.wcl", include_str!("../../lib/charts.wcl"));
    r.register("wdoc/timeline.wcl", include_str!("../../lib/timeline.wcl"));
    r.register("wdoc/card.wcl", include_str!("../../lib/card.wcl"));
    r.register(
        "wdoc/node_table.wcl",
        include_str!("../../lib/node_table.wcl"),
    );
    r.register("wdoc/tree.wcl", include_str!("../../lib/tree.wcl"));
    r.register("wdoc/headings.wcl", include_str!("../../lib/headings.wcl"));
    r.register(
        "wdoc/chapter_header.wcl",
        include_str!("../../lib/chapter_header.wcl"),
    );
    r.register(
        "wdoc/footnotes.wcl",
        include_str!("../../lib/footnotes.wcl"),
    );
    r.register("wdoc/p.wcl", include_str!("../../lib/p.wcl"));
    r.register("wdoc/code.wcl", include_str!("../../lib/code.wcl"));
    r.register(
        "wdoc/markdown_source.wcl",
        include_str!("../../lib/markdown_source.wcl"),
    );
    r.register("wdoc/terminal.wcl", include_str!("../../lib/terminal.wcl"));
    r.register("wdoc/tui.wcl", include_str!("../../lib/tui.wcl"));
    r.register("wdoc/math.wcl", include_str!("../../lib/math.wcl"));
    r.register("wdoc/typedoc.wcl", include_str!("../../lib/typedoc.wcl"));
    r.register("wdoc/demo.wcl", include_str!("../../lib/demo.wcl"));
    r.register("wdoc/sequence.wcl", include_str!("../../lib/sequence.wcl"));
    r.register(
        "wdoc/statechart.wcl",
        include_str!("../../lib/statechart.wcl"),
    );
    r.register(
        "wdoc/visibility.wcl",
        include_str!("../../lib/visibility.wcl"),
    );
    r.register("wdoc/content.wcl", include_str!("../../lib/content.wcl"));
    r
}

/// The [`Environment`] every wdoc backend uses to open a document: the base
/// environment, the wdoc [`Expander`](wcl_lang::Expander) for `@contextual`
/// block kinds, and the template builtins (`page_metadata`, `__wdoc_slot`).
pub fn wdoc_environment() -> Environment {
    let mut env = Environment::new();
    // Without this every `@children` projection over a repeater /
    // component instance is a hard error — which is exactly the point:
    // a wdoc document must be opened with the wdoc environment.
    env.set_expander(std::sync::Arc::new(crate::render::WdocExpander));
    // `wdoc_slot` is the untyped spelling components used before
    // `slot name: Type`. A component's derived schema reads both.
    env.add_param_kind_alias("slot", "wdoc_slot");
    crate::page_metadata::register(&mut env);
    env.add_builtin(
        "__wdoc_slot",
        from_fn(|slots: Value, requested: Value, field: Value| -> Result<Value, String> {
            let requested = match requested {
                Value::Symbol(name)
                | Value::Identifier(name)
                | Value::Utf8(name)
                | Value::Ascii(name) => name,
                other => {
                    return Err(format!(
                        "slot name must be a symbol, found {}",
                        other.type_name()
                    ));
                }
            };
            let Value::List(slots) = slots else {
                return Err("template slot table is not a list".to_string());
            };
            let field = match field {
                Value::Symbol(name)
                | Value::Identifier(name)
                | Value::Utf8(name)
                | Value::Ascii(name) => name,
                other => {
                    return Err(format!(
                        "slot field must be a symbol, found {}",
                        other.type_name()
                    ));
                }
            };
            for slot in slots.iter() {
                let Value::Record { fields, .. } = slot else {
                    continue;
                };
                let matches = matches!(
                    fields.get("name"),
                    Some(Value::Symbol(name) | Value::Identifier(name) | Value::Utf8(name) | Value::Ascii(name))
                        if name == &requested
                );
                if matches {
                    return fields
                        .get(&field)
                        .cloned()
                        .ok_or_else(|| format!("template slot has no `{field}` field"));
                }
            }
            Err(crate::html::collection_slot_miss(&requested).unwrap_or_else(|| {
                format!("template references slot `{requested}` but does not declare it")
            }))
        }),
    );
    env
}

/// Hand a build-progress line to the caller's [`BuildOptions::progress`]
/// hook, if it set one.
fn progress(hook: Option<ProgressFn>, line: std::fmt::Arguments<'_>) {
    if let Some(hook) = hook {
        hook(line);
    }
}

/// A build-progress hook: called with one line (`site docs (3 pages)`,
/// `  page 1/3 index`) as the build reaches each site and page.
pub type ProgressFn = fn(std::fmt::Arguments<'_>);

/// Render every site in `file` into `out_dir`, returning the page count.
///
/// `site_filter` restricts the build to one named site, written flat at
/// `out_dir`; without it every site renders into its own subdirectory.
/// The output directory is created if missing and is never wiped — an
/// existing file wdoc does not write is left alone.
///
/// The build's non-fatal warnings are discarded; call
/// [`build_with_options`] to receive them.
pub fn build(file: &Path, out_dir: &Path, site_filter: Option<&str>) -> Result<usize, BuildError> {
    build_with_options(file, out_dir, site_filter, &BuildOptions::default()).map(|r| r.count)
}

/// What a successful render pass produced. Returned by
/// [`build_with_options`], [`markdown`](crate::markdown()) and
/// [`pdf`](crate::pdf()).
#[derive(Debug)]
#[non_exhaustive]
pub struct BuildReport {
    /// Pages written (HTML, Markdown) or PDF files written (PDF).
    pub count: usize,
    /// The non-fatal warnings the pass found — a diagram edge whose
    /// endpoint names no shape, a theme with no palette, an image with no
    /// usable size, a class the stylesheet and the pages disagree on — in
    /// the order found, without duplicates. The build still succeeded; the
    /// CLI prints each as `warning: …`.
    pub warnings: Vec<String>,
    /// The evaluation profile, when [`BuildOptions::profile`] asked for one
    /// (HTML builds only).
    pub profile: Option<wcl_lang::Profile>,
}

/// Options for [`build_with_options`]. `Default` matches plain [`build`].
#[derive(Default)]
pub struct BuildOptions {
    /// Record a call-tree profile of the document evaluation driving the
    /// build; the snapshot is returned alongside the page count.
    pub profile: bool,
    /// Called with each progress line as the build reaches a site or a
    /// page, so an interactive caller can tell a slow build from a stuck
    /// one. `None` (the default) builds silently: the library never
    /// writes to stdout or stderr itself.
    pub progress: Option<ProgressFn>,
}

/// [`build`] with [`BuildOptions`]. Returns the page count, the build's
/// warnings and, when profiling was requested, the evaluation profile.
pub fn build_with_options(
    file: &Path,
    out_dir: &Path,
    site_filter: Option<&str>,
    opts: &BuildOptions,
) -> Result<BuildReport, BuildError> {
    let pass = build_inner(file, out_dir, site_filter, opts, None)?;
    Ok(BuildReport {
        count: pass.outcome.pages(),
        warnings: pass.warnings,
        profile: pass.profile,
    })
}

/// Outcome of an incremental rebuild attempt ([`build_incremental`]).
#[derive(Debug)]
pub enum RebuildOutcome {
    /// A full site rebuild ran — the safe fallback, identical to
    /// [`build_with_options`]. Carries the page count.
    Full {
        /// How many pages were rendered.
        pages: usize,
    },
    /// Only the listed pages were re-rendered in place; the prior full
    /// build's shared site-wide artifacts (icon sprite, search index, the
    /// CSS embedded per page) were left untouched.
    Targeted {
        /// Names of the pages rewritten in place.
        pages: Vec<String>,
    },
}

/// What [`build_incremental`] did, and the warnings the pages it rendered
/// raised.
#[derive(Debug)]
#[non_exhaustive]
pub struct RebuildReport {
    /// Whether the rebuild stayed targeted or fell back to a full build.
    pub outcome: RebuildOutcome,
    /// The non-fatal warnings found, as [`BuildReport::warnings`]. A
    /// targeted rebuild reports only what its re-rendered pages raised.
    pub warnings: Vec<String>,
}

/// Incremental rebuild for the dev server. Re-parses the document (imports
/// force this regardless), then — from `changed_paths` mapped onto block
/// origins — decides whether a targeted per-page re-render is safe. When it
/// is, only the affected `<name>.html` files are rewritten and the shared
/// site-wide artifacts are reused; otherwise it falls back to a full
/// [`build_with_options`] and returns [`RebuildOutcome::Full`].
///
/// The savings come from skipping the per-page render of unaffected pages
/// (and the aggregate sprite / search-index writes), not from skipping the
/// parse — a change in an imported library, the page set, the CSS, an asset
/// declaration, a repeater, or a newly-referenced icon all force a full
/// rebuild.
pub fn build_incremental(
    file: &Path,
    out_dir: &Path,
    site_filter: Option<&str>,
    opts: &BuildOptions,
    changed_paths: &[PathBuf],
) -> Result<RebuildReport, BuildError> {
    let pass = build_inner(file, out_dir, site_filter, opts, Some(changed_paths))?;
    let outcome = match pass.outcome {
        BuildOutcome::Full(pages) => RebuildOutcome::Full { pages },
        BuildOutcome::Targeted(pages) => RebuildOutcome::Targeted { pages },
    };
    Ok(RebuildReport {
        outcome,
        warnings: pass.warnings,
    })
}

/// What a build pass actually did: a full render (page count) or a targeted
/// incremental re-render (the page names rewritten in place).
enum BuildOutcome {
    /// A full render; carries the page count.
    Full(usize),
    /// An incremental render; carries the page names rewritten in place.
    Targeted(Vec<String>),
}

impl BuildOutcome {
    /// The number of pages rendered, either way.
    fn pages(&self) -> usize {
        match self {
            BuildOutcome::Full(n) => *n,
            BuildOutcome::Targeted(names) => names.len(),
        }
    }
}

/// Everything one [`build_inner`] pass hands back to its entry point.
struct BuildPass {
    /// What the pass rendered.
    outcome: BuildOutcome,
    /// The evaluation profile, when one was requested.
    profile: Option<wcl_lang::Profile>,
    /// The pass's non-fatal warnings.
    warnings: Vec<String>,
}

/// The shared body of every build entry point: parse, validate, resolve
/// the sites to render, and render them. `targets` selects an incremental
/// re-render when present.
fn build_inner(
    file: &Path,
    out_dir: &Path,
    site_filter: Option<&str>,
    opts: &BuildOptions,
    changed: Option<&[PathBuf]>,
) -> Result<BuildPass, BuildError> {
    let user_src = fs::read_to_string(file)
        .map_err(|e| BuildError::Io(e, format!("read {}", file.display())))?;

    let name = file.display().to_string();

    // The wdoc schema is pulled in by the author's own `import <wdoc.wcl>`
    // line, resolved through the embedded registry below. Relative
    // `import "./pages/foo.wcl"` statements resolve against the source
    // file's own directory, not the wdoc working directory — so disk
    // imports fall through to the disk loader with that base.
    let base_dir = file.parent().map(std::path::Path::to_path_buf);
    let loader = schema_registry().loader(disk_loader());
    let mut doc = Document::open_at_with_loader(
        &user_src,
        &name,
        base_dir.clone(),
        &wdoc_environment(),
        loader,
    )
    .map_err(|e| BuildError::Parse(Report::new(e)))?;
    if opts.profile {
        doc.enable_profiling();
    }
    let doc = doc;

    // Schema violations, then the schema-level rendering contract (see
    // `contract_errors`), fail the build before anything renders.
    if let Some(violations) = schema_failure(&doc, &name, &user_src) {
        return Err(BuildError::Schema(violations));
    }

    fs::create_dir_all(out_dir)
        .map_err(|e| BuildError::Io(e, format!("create_dir_all {}", out_dir.display())))?;

    // Resolve the sites to build. A document may declare several named
    // `site` blocks; each renders into its own subdirectory. With one
    // site (or `--site`) the chosen site renders flat at `out_dir`, and
    // with none a synthetic default site reproduces the bare flat output.
    let site_blocks: Vec<Block> = doc.blocks().filter(|b| b.kind() == "site").collect();
    let all_pages = collect_pages(&doc)?;
    let specs = collect_site_specs(&site_blocks, &all_pages)?;

    // At most one site may be the `root` site (rendered flat at the
    // output root instead of a subdirectory).
    let root_site = root_site_name(&specs)?;

    let build_set: Vec<&SiteSpec> = match site_filter {
        Some(want) => {
            let chosen: Vec<&SiteSpec> = specs
                .iter()
                .filter(|s| s.name.as_deref() == Some(want))
                .collect();
            if chosen.is_empty() {
                return Err(BuildError::BadPage(format!("unknown site \"{want}\"")));
            }
            chosen
        }
        None => specs.iter().collect(),
    };

    // Cross-site link context, built from every declared site (so a
    // `[text](site:page)` link resolves to any site, even under `--site`):
    // each site's page-name set, and its URL prefix in the full layout
    // (`""` for the root site, else `"<name>/"`).
    let mut site_pages: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    let mut site_prefix: BTreeMap<String, String> = BTreeMap::new();
    for s in &specs {
        if let Some(name) = &s.name {
            site_pages.insert(name.clone(), s.pages.iter().filter_map(page_name).collect());
            let prefix = if Some(name) == root_site.as_ref() {
                String::new()
            } else {
                format!("{name}/")
            };
            site_prefix.insert(name.clone(), prefix);
        }
    }

    // The root site's title (or name), used as the "back to the main
    // site" link text the sub-site templates show.
    let root_title = match &root_site {
        Some(name) => specs
            .iter()
            .find(|s| s.name.as_ref() == Some(name))
            .and_then(|s| s.block.as_ref())
            .and_then(|b| field_utf8(b, "title"))
            .unwrap_or_else(|| name.clone()),
        None => "Home".to_string(),
    };

    // A site renders flat at the root when it's the only one built (a
    // single declared site or `--site`) or it's the `root` site; the rest
    // go to `<out>/<name>/`. A chooser index is generated only when there
    // are several sites and none claims the root.
    let multi = build_set.len() > 1;

    // Incremental dev-server path: when the caller passed the set of changed
    // files, try to re-render only the page(s) they touch instead of the
    // whole site. `affected_pages` returns `None` — fall through to the full
    // rebuild below — for any change that could invalidate shared state (an
    // imported library, the page set, CSS, an asset declaration, a repeater).
    let targets = changed.and_then(|changed| affected_pages(&doc, file, changed));
    if let Some(targets) = targets {
        let _ = crate::render::take_route_error();
        let _ = crate::render::take_include_error();
        // A targeted re-render rewrites some pages of one site; the class
        // lint needs every page of every site, so this scan is discarded.
        let scan = ClassScan::default();
        let warnings = Warnings::default();
        let (result, eval_err) =
            crate::render::scoped_eval_errors(|| -> Result<Option<Vec<String>>, BuildError> {
                let mut rendered = Vec::new();
                for spec in &build_set {
                    // Only this site's pages that the change actually touched.
                    let site_targets: HashSet<String> = spec
                        .pages
                        .iter()
                        .filter_map(page_name)
                        .filter(|n| targets.contains(n))
                        .collect();
                    if site_targets.is_empty() {
                        continue;
                    }
                    let (site_out, current_prefix, home_href, home_title) =
                        site_layout(spec, out_dir, multi, root_site.as_deref(), &root_title);
                    fs::create_dir_all(&site_out).map_err(|e| {
                        BuildError::Io(e, format!("create_dir_all {}", site_out.display()))
                    })?;
                    let built = build_site(
                        &doc,
                        base_dir.as_deref(),
                        spec,
                        &site_out,
                        current_prefix,
                        &site_pages,
                        &site_prefix,
                        &home_href,
                        &home_title,
                        Some(&site_targets),
                        &scan,
                        opts.progress,
                    )?;
                    warnings.extend(built.warnings);
                    if built.need_full {
                        // A targeted render reached shared state (a new icon, or
                        // a presentation deck) — give up and full-rebuild.
                        return Ok(None);
                    }
                    // Re-copy the landing `index.html` when the start page was
                    // among those re-rendered.
                    if let Some(start) = site_start_page(spec)?
                        && start != "index"
                        && site_targets.contains(&start)
                    {
                        let src = site_out.join(format!("{start}.html"));
                        let dst = site_out.join("index.html");
                        fs::copy(&src, &dst).map_err(|e| {
                            BuildError::Io(e, format!("copy {} to index.html", src.display()))
                        })?;
                    }
                    rendered.extend(built.rendered);
                }
                Ok(Some(rendered))
            });
        if let Some(caught) = eval_err {
            return Err(BuildError::Eval(caught.into_report()));
        }
        if let Some(msg) = crate::render::take_route_error() {
            return Err(BuildError::EdgeRouting(msg));
        }
        if let Some(msg) = crate::render::take_include_error() {
            return Err(BuildError::CodeInclude(msg));
        }
        if let Some(rendered) = result? {
            return Ok(BuildPass {
                outcome: BuildOutcome::Targeted(rendered),
                profile: doc.profile(),
                warnings: warnings.take(),
            });
        }
        // `need_full` ⇒ fall through to the full build below.
    }

    // Clear any routing error stranded by an earlier build (e.g. a previous
    // `wcl wdoc serve` pass) so a stale message can't leak into this one.
    let _ = crate::render::take_route_error();
    let _ = crate::render::take_include_error();
    let _ = crate::css_lint::take_structural_uses();
    let scan = ClassScan::rooted(out_dir);
    let warnings = Warnings::default();
    let (result, eval_err) = crate::render::scoped_eval_errors(|| -> Result<usize, BuildError> {
        let mut count = 0;
        for spec in &build_set {
            progress(
                opts.progress,
                format_args!(
                    "site {} ({} pages)",
                    spec.name.as_deref().unwrap_or("site"),
                    spec.pages.len()
                ),
            );
            let (site_out, current_prefix, home_href, home_title) =
                site_layout(spec, out_dir, multi, root_site.as_deref(), &root_title);
            fs::create_dir_all(&site_out)
                .map_err(|e| BuildError::Io(e, format!("create_dir_all {}", site_out.display())))?;
            let built = build_site(
                &doc,
                base_dir.as_deref(),
                spec,
                &site_out,
                current_prefix,
                &site_pages,
                &site_prefix,
                &home_href,
                &home_title,
                None,
                &scan,
                opts.progress,
            )?;
            count += built.count;
            warnings.extend(built.warnings);
            // Landing page: a page marked `start` is copied to this site's
            // `index.html`, so `/` (or `/<site>/`) serves it without needing
            // a page literally named `index`. The page also stays reachable
            // at its own `<name>.html`.
            if let Some(start) = site_start_page(spec)?
                && start != "index"
            {
                let src = site_out.join(format!("{start}.html"));
                let dst = site_out.join("index.html");
                fs::copy(&src, &dst).map_err(|e| {
                    BuildError::Io(e, format!("copy {} to index.html", src.display()))
                })?;
            }
            // Fall back to a redirect index for a multi-site sub-site that has
            // neither a `start` nor an `index` page (no-op if one now exists).
            if multi {
                ensure_site_index(&site_out, spec)?;
            }
        }
        if multi && root_site.is_none() {
            // No root site ⇒ the root is a generated chooser (site-agnostic,
            // so only the global/unscoped CSS). Each site's bundled assets
            // live under its own subdirectory, so the chooser's own `_wdoc/`
            // carries no fonts and its CSS must name none.
            let chooser_css = site_css(&doc, None, None, BundledFonts::default(), &warnings);
            write_chooser_index(out_dir, &chooser_css.text, &build_set, &scan)?;
        }

        Ok(count)
    });
    if let Some(caught) = eval_err {
        return Err(BuildError::Eval(caught.into_report()));
    }
    // An unroutable diagram edge surfaces after the eval check (an eval
    // failure is the more fundamental problem); the router only runs once a
    // block has otherwise evaluated and laid out.
    if let Some(msg) = crate::render::take_route_error() {
        return Err(BuildError::EdgeRouting(msg));
    }
    // A listing that names a file the build cannot read fails it here, for
    // the same reason: the node rendered, but against nothing.
    if let Some(msg) = crate::render::take_include_error() {
        return Err(BuildError::CodeInclude(msg));
    }
    let count = result?;
    // The class lint reads the pages this build just wrote against the
    // stylesheet it just generated. Only a build of *every* site can judge
    // either direction (see `css_lint`), so `--site` renders without it.
    if site_filter.is_none() {
        // Every file is on disk now, including `file` blocks shipped
        // mid-render, so a linked stylesheet can be read back.
        scan.read_linked_stylesheets();
        scan.record_uses(crate::css_lint::take_structural_uses());
        warnings.extend(scan.findings());
    }
    // `profile()` is `None` unless `opts.profile` enabled collection.
    Ok(BuildPass {
        outcome: BuildOutcome::Full(count),
        profile: doc.profile(),
        warnings: warnings.take(),
    })
}

/// The output dir, URL prefix, and home back-link for one site within the
/// overall layout — shared by the full per-site loop and the incremental
/// targeted path so both place a site's files identically. `at_root` (a
/// single/`--site` build, or the `root` site) renders flat at `out_dir`;
/// every other site renders under `<out_dir>/<name>/` and gets a back-link
/// to the root index.
fn site_layout(
    spec: &SiteSpec<'_>,
    out_dir: &Path,
    multi: bool,
    root_site: Option<&str>,
    root_title: &str,
) -> (PathBuf, String, String, String) {
    let at_root = !multi || (root_site.is_some() && spec.name.as_deref() == root_site);
    let (site_out, current_prefix) = if at_root {
        (out_dir.to_path_buf(), String::new())
    } else {
        let name = spec.name.as_deref().unwrap_or("site");
        (out_dir.join(name), format!("{name}/"))
    };
    let (home_href, home_title) = if at_root || !multi {
        (String::new(), String::new())
    } else {
        ("../index.html".to_string(), root_title.to_string())
    };
    (site_out, current_prefix, home_href, home_title)
}

/// What [`build_site`] produced — the page count, the page names actually
/// rendered (for the incremental path's report), and whether a targeted
/// render had to bail to a full rebuild (`need_full`, e.g. a newly-used
/// icon the shared sprite lacks, or a presentation deck).
struct SiteBuild {
    /// How many pages this site rendered.
    count: usize,
    /// Names of the pages actually written.
    rendered: Vec<String>,
    /// Set when the incremental path hit something it cannot do in
    /// place, so the caller must fall back to a full rebuild.
    need_full: bool,
    /// The non-fatal warnings rendering this site raised.
    warnings: Vec<String>,
}

/// Render one site's pages into `out_dir`. Everything that scopes to a
/// site — its template/title/toc, nav page list, link-resolution name
/// set, and `_wdoc/` assets — comes from `spec`, so each site is a
/// self-contained directory whose pages use plain relative `_wdoc/…`
/// references.
///
/// `target` drives the dev server's incremental path: `None` is a normal
/// full render (every page, all shared site-wide assets written); `Some`
/// re-renders only the named pages, reusing the prior full build's
/// aggregate artifacts (icon sprite, search index) rather than rewriting
/// them — page-local media is still copied, and a newly-used icon the
/// on-disk sprite lacks sets `need_full` so the caller falls back to a full
/// rebuild.
#[allow(clippy::too_many_arguments)]
fn build_site(
    doc: &Document,
    base_dir: Option<&Path>,
    spec: &SiteSpec<'_>,
    out_dir: &Path,
    current_prefix: String,
    site_pages: &BTreeMap<String, HashSet<String>>,
    site_prefix: &BTreeMap<String, String>,
    home_href: &str,
    home_title: &str,
    target: Option<&HashSet<String>>,
    scan: &ClassScan,
    progress_hook: Option<ProgressFn>,
) -> Result<SiteBuild, BuildError> {
    // File-backed code listings resolve against the directory of the
    // document being built, for as long as this site is rendering.
    let _doc_dir = crate::render::DocDirGuard::set(base_dir);

    // A targeted incremental render reuses the prior full build's aggregate
    // site-wide assets (player scripts, default favicon, copied `assets/`
    // folders, the search index and icon sprite) rather than rewriting them.
    let write_shared = target.is_none();

    // Player assets, scoped to this site's pages, so a site that uses none
    // pays nothing. The flags drive each page's `<script>` tags, so they're
    // computed regardless; only the asset writes are skipped on the
    // incremental path.
    let mut players = PlayerScripts::scan(&spec.pages);
    if players.terminals && write_shared {
        write_terminal_assets(out_dir)?;
    }

    // Which bundled faces this output tree carries — the same two conditions
    // the font writes below use, so the CSS can't name a file the build
    // skips. A themed site gets the book typography; a terminal on any of
    // its pages gets the Nerd Font grid faces.
    let fonts = BundledFonts {
        book: spec.block.is_some(),
        terminal: players.terminals,
    };

    // The page <style>: bundled theme + structured rules, scoped
    // to this site (global blocks plus those whose `sites` list names it).
    let site_warnings = Warnings::default();
    let css = site_css(
        doc,
        spec.name.as_deref(),
        spec.block.as_ref(),
        fonts,
        &site_warnings,
    );
    // This site's contribution to the class lint. Every site contributes,
    // because a rule scoped to one site would read as dead in the others.
    scan.record_rules(&css.declared, &css.authored);

    // A map drives the same viewBox camera as a pan/zoom diagram, so it
    // needs the pan/zoom player too — plus its own layer/card player.
    if (players.pan_zoom || players.map) && write_shared {
        write_asset(
            out_dir,
            "diagram-pan-zoom.js",
            crate::svg::DIAGRAM_PAN_ZOOM_JS,
        )?;
    }
    if players.map && write_shared {
        write_asset(out_dir, "wdoc-map.js", crate::svg::WDOC_MAP_JS)?;
    }
    if players.dopesheet && write_shared {
        write_asset(
            out_dir,
            "dopesheet-player.js",
            crate::svg::DOPESHEET_PLAYER_JS,
        )?;
    }
    // Site descriptor: the default template + title a template can show.
    // `None` block ⇒ the synthetic default site, so pages render bare
    // unless they set their own `template`.
    let default_template = spec
        .block
        .as_ref()
        .and_then(|b| field_symbol(b, "default_template"));
    validate_slot_contracts(doc, spec)?;
    let site_title = spec.block.as_ref().and_then(|b| field_utf8(b, "title"));
    let theme_toggle = spec
        .block
        .as_ref()
        .and_then(|b| field_bool(b, "theme_toggle"))
        .unwrap_or(false);
    let search = spec
        .block
        .as_ref()
        .and_then(|b| field_bool(b, "search"))
        .unwrap_or(false);
    players.search = search;
    let toc_nodes: Vec<TocNode> = spec.block.as_ref().map(read_toc).unwrap_or_default();
    let menu_nodes: Vec<MenuNode> = spec.block.as_ref().map(read_menu).unwrap_or_default();
    let deck_nodes: Vec<DeckSectionNode> = spec.block.as_ref().map(read_deck).unwrap_or_default();
    let footer_nodes: Vec<FooterButtonNode> = spec
        .block
        .as_ref()
        .map(read_sidebar_footer)
        .unwrap_or_default();
    // A repeated slot declares a collection template. Collection-ness comes
    // entirely from the selected layout contract, never from its name.
    let collection_template = default_template
        .as_deref()
        .and_then(|name| find_template(doc, name))
        .filter(|template| declares_collection(&declared_slots(template)));
    let is_collection = collection_template.is_some();

    // Ordered (name, href) list of this site's pages for template nav,
    // and the name set the inline link pattern resolves `[text](page)`
    // against — both scoped to the site, so nav lists only this site's
    // pages and links resolve within it.
    let pages: Vec<(String, String, String)> = spec
        .pages
        .iter()
        .filter_map(|p| {
            page_name(p).map(|n| {
                let title = page_heading_title(p).unwrap_or_else(|| n.clone());
                (n.clone(), format!("{n}.html"), title)
            })
        })
        .collect();
    let mut page_names: HashSet<String> = HashSet::new();
    for (n, _, _) in &pages {
        // Routes must be unique within a site — two `wdoc_repeater`
        // elements whose interpolated labels collide would otherwise
        // silently overwrite one `<name>.html` with another.
        if !page_names.insert(n.clone()) {
            return Err(BuildError::DuplicatePage {
                site: spec.name.clone().unwrap_or_else(|| "default".into()),
                name: n.clone(),
            });
        }
    }

    // Incremental: a page added, removed, reordered or retitled shifts
    // every other page's navigation (auto contents, page list, prev/next),
    // so a targeted render can't stay isolated — detect it against the
    // prior full build's manifest and bail to a full rebuild. A full build
    // drops the manifest first and writes it only once every page is out,
    // so one that fails part-way leaves nothing for a later match.
    let manifest = nav_manifest(doc, &pages);
    if target.is_some() {
        if !nav_manifest_matches(out_dir, &manifest) {
            return Ok(SiteBuild {
                count: 0,
                rendered: Vec::new(),
                need_full: true,
                warnings: Vec::new(),
            });
        }
    } else {
        let path = nav_manifest_path(out_dir);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(BuildError::Io(e, format!("remove {}", path.display()))),
        }
    }

    if let Some(missing) = toc_missing_page(&toc_nodes, &page_names) {
        return Err(BuildError::BadTemplate(format!(
            "toc chapter links to unknown page \"{missing}\""
        )));
    }
    if let Some(missing) = menu_missing_page(&menu_nodes, &page_names) {
        return Err(BuildError::BadTemplate(format!(
            "menu item links to unknown page \"{missing}\""
        )));
    }
    if let Some(missing) = footer_missing_page(&footer_nodes, &page_names) {
        return Err(BuildError::BadTemplate(format!(
            "sidebar_footer button links to unknown page \"{missing}\""
        )));
    }
    if let Some(missing) = deck_missing_slide(&deck_nodes, &page_names) {
        return Err(BuildError::BadTemplate(format!(
            "deck slide links to unknown page \"{missing}\""
        )));
    }

    // Asset registries — fresh per site so the icon sprite + copied
    // images cover exactly this site's usage. They read the document's
    // global iconset/tileset declarations but record usage during render.
    let icons = crate::blocks::icons::IconRegistry::load(doc);
    let tilesets = crate::blocks::diagram::tileset::TilesetRegistry::load(doc, base_dir)?;
    let images = crate::blocks::image::ImageRegistry::new(base_dir.map(Path::to_path_buf));
    let videos = crate::blocks::video::VideoRegistry::new(base_dir.map(Path::to_path_buf));
    let files = crate::blocks::file::FileRegistry::new(base_dir.map(Path::to_path_buf));
    let inline_patterns = InlinePatterns::load(
        doc,
        page_names,
        spec.name.clone(),
        current_prefix,
        site_pages.clone(),
        site_prefix.clone(),
        icons,
        tilesets,
        images,
        videos,
        files,
        crate::inline::Backend::Html,
    );
    inline_patterns.set_site_context(spec.name.clone(), default_template.clone());
    // Wireframe (`wf_*`) elements bake from this site's UI theme.
    inline_patterns.set_ui_theme(crate::render::resolve_ui_theme(spec.block.as_ref()));
    // The `markdown_source` block writes its Markdown's diagram SVGs here.
    inline_patterns.set_output_dir(out_dir.to_path_buf());
    // What the stylesheet pass found joins what the pages will.
    inline_patterns.warnings().extend(site_warnings.take());

    // Resolve the site favicon once. A user `icon` path is resolved + copied
    // via the image registry (already copied after the page loop); an
    // external URL passes through. Absent ⇒ ship the embedded default.
    // Book typography (Source Serif 4 / IBM Plex Sans / JetBrains Mono) is
    // referenced by the `wdoc-fonts` `@font-face` rules, so a themed site
    // needs the faces on disk. Written once with the other shared assets; a
    // bare (site-less) document renders unthemed and skips them — and skips
    // their rules too, via the same `fonts.book` flag.
    if fonts.book && write_shared {
        write_book_font_assets(out_dir)?;
    }

    let site_icon = spec.block.as_ref().and_then(|b| field_utf8(b, "icon"));
    let favicon = match &site_icon {
        Some(src) => inline_patterns.images().register(src).url,
        None => {
            if write_shared {
                write_default_favicon(out_dir)?;
            }
            format!("{}/favicon.svg", crate::blocks::terminal::ASSET_DIR)
        }
    };

    // Extra `<head>` assets a custom (e.g. `website`) layout pulls in:
    // `stylesheets` + `fonts` become `<link rel="stylesheet">`, `scripts`
    // become deferred `<script>`. Hrefs are emitted verbatim (escaped),
    // so they may be URLs, copied `assets`, or shipped `file`s.
    let head_extra = site_head_extra(spec.block.as_ref());

    // Folders copied verbatim into this site's output (e.g. a Vite `dist/`),
    // so a layout can reference externally-built CSS/JS by its output path.
    if write_shared {
        for entry in spec
            .block
            .as_ref()
            .map(|b| field_utf8_list(b, "assets"))
            .unwrap_or_default()
        {
            let src = match base_dir {
                Some(dir) => dir.join(&entry),
                None => PathBuf::from(&entry),
            };
            copy_dir_all(&src, out_dir, Path::new(&entry))
                .map_err(|e| BuildError::Io(e, format!("copy assets folder {entry}")))?;
        }
    }

    // Immutable site facts are one Arc-backed value shared by every page.
    // The TOC's shared identity is the memoisation key for page_metadata.
    let pages_value = pages_to_value(&pages);
    let toc_value = if toc_nodes.is_empty() {
        flat_toc_to_value(&pages)
    } else {
        toc_to_value(&toc_nodes)
    };
    let menu_value = menu_to_value(&menu_nodes);
    let footer_value = footer_to_value(&footer_nodes, &inline_patterns);

    // Everything the page-rendering paths read but never mutate, resolved
    // once and shared by the presentation and per-page paths below.
    let ctx = PageRenderCtx {
        doc,
        base_dir,
        spec,
        out_dir,
        css: &css.text,
        scan,
        favicon: &favicon,
        head_extra: &head_extra,
        inline_patterns: &inline_patterns,
        default_template: default_template.as_deref(),
        site_title: site_title.as_deref(),
        theme_toggle,
        toc: &toc_value,
        menu: &menu_value,
        footer: &footer_value,
        deck_nodes: &deck_nodes,
        pages_value: &pages_value,
        home_href,
        home_title,
        players,
        search,
    };

    // A collection renders all members into one `index.html`, so a
    // single-member edit cannot be isolated.
    if is_collection && target.is_some() {
        return Ok(SiteBuild {
            count: 0,
            rendered: Vec::new(),
            need_full: true,
            warnings: Vec::new(),
        });
    }

    // A collection site renders all members into a single `index.html`;
    // every ordinary site renders one file per page. On the
    // incremental path only the pages named in `target` are re-rendered.
    let mut search_entries: Vec<SearchEntry> = Vec::new();
    let mut rendered: Vec<String> = Vec::new();
    let count = if let Some(template) = collection_template {
        build_collection_page(&ctx, &template)?
    } else {
        let mut count = 0;
        let total = spec.pages.len();
        for (i, page) in spec.pages.iter().enumerate() {
            if let Some(want) = target
                && !page_name(page).is_some_and(|n| want.contains(&n))
            {
                continue;
            }
            progress(
                progress_hook,
                format_args!(
                    "  page {}/{} {}",
                    i + 1,
                    total,
                    page_name(page).unwrap_or_default()
                ),
            );
            if let Some(entry) = build_normal_page(&ctx, page)? {
                search_entries.push(entry);
            }
            if let Some(n) = page_name(page) {
                rendered.push(n);
            }
            count += 1;
        }
        count
    };

    // The opt-in (`search = true`) site search: the client-side widget plus
    // the per-page text index it queries, both under `_wdoc/`. The index is
    // an aggregate over every page, so the incremental path can't rewrite it
    // from one page's entry — it's left from the prior full build (refreshed
    // on the next one).
    if search && write_shared {
        write_asset(out_dir, "wdoc-search.js", WDOC_SEARCH_JS)?;
        let entries: Vec<serde_json::Value> =
            search_entries.iter().map(SearchEntry::to_json).collect();
        let json = serde_json::Value::Array(entries).to_string();
        write_asset(out_dir, "search-index.json", json)?;
    }

    // Every icon resolved while rendering goes into one shared sprite
    // (`_wdoc/icons.svg`) that the pages reference via `<use>`. Written
    // after the page loop so it holds exactly the icons that were used.
    // The sprite is an aggregate over every page, so the incremental path
    // must not overwrite it with one page's subset: instead it verifies the
    // re-rendered page's icons are already in the on-disk sprite, falling
    // back to a full rebuild (`need_full`) when one is new.
    let mut need_full = false;
    if write_shared {
        if let Some(sprite) = inline_patterns.icons().build_sprite() {
            write_icon_sprite(out_dir, &sprite)?;
        }
    } else if !sprite_has_icons(out_dir, &inline_patterns.icons().used_ids()) {
        need_full = true;
    }

    // Page-local media: each referenced asset copies to its own file under
    // `_wdoc/`, never touching another page's, so the incremental path
    // copies them too (idempotent — only the re-rendered page's references).
    // Copy each spritesheet referenced by a rendered tilemap into
    // `_wdoc/`. No-op when the site used no tilemap.
    inline_patterns.tilesets().copy_used_images(out_dir)?;

    // Copy each local image referenced by a rendered `image` block (page
    // or diagram) into `_wdoc/`. No-op when none were used.
    inline_patterns.images().copy_used_images(out_dir)?;

    // Video usage is recorded while consuming the content IR, rather than
    // inferred from authored block kinds: custom lowerings that emit a Video
    // therefore receive the same facade player as the stdlib `video` block.
    if inline_patterns.videos().is_used() {
        write_asset(out_dir, "wdoc-video.js", crate::svg::WDOC_VIDEO_JS)?;
    }

    // Copy each local video file / poster referenced by a rendered video
    // node into `_wdoc/`. No-op when none were used.
    inline_patterns.videos().copy_used_assets(out_dir)?;

    // Copy each local file referenced by a rendered `file` block into its
    // `dir` (default `_wdoc/`). No-op when none were used.
    inline_patterns.files().copy_used(out_dir)?;

    // Inline `[text](page)` references that didn't resolve to a known
    // page in this site surface as a build error here. On the incremental
    // path this is scoped to the re-rendered pages — a broken link on an
    // unrendered page can't be newly introduced (its source didn't change).
    let link_errors = inline_patterns.take_link_errors();
    if !link_errors.is_empty() {
        return Err(BuildError::BadLink(link_errors));
    }

    // Every page is out: record the navigation they were rendered against,
    // for the next incremental rebuild to check.
    if write_shared {
        write_asset(out_dir, NAV_MANIFEST, &manifest)?;
    }

    Ok(SiteBuild {
        count,
        rendered,
        need_full,
        warnings: inline_patterns.warnings().take(),
    })
}

/// Ensure a site subdirectory has an `index.html` so `/<site>/` lands
/// somewhere. A site that already has an `index` page wrote one; else
/// write a minimal redirect to its first page (none for an empty site).
fn ensure_site_index(out_dir: &Path, spec: &SiteSpec<'_>) -> Result<(), BuildError> {
    let index = out_dir.join("index.html");
    if index.exists() {
        return Ok(());
    }
    let Some(first) = spec.pages.iter().find_map(page_name) else {
        return Ok(());
    };
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"refresh\" content=\"0; url={first}.html\">\
         <title>Redirecting…</title></head>\
         <body><a href=\"{first}.html\">Continue</a></body></html>"
    );
    fs::write(&index, html).map_err(|e| BuildError::Io(e, format!("write {}", index.display())))?;
    Ok(())
}

/// Write the top-level chooser `index.html` for a multi-site build: a
/// list linking to each site's subdirectory, labelled by its title (or
/// name). Reuses the page shell so it inherits the global stylesheet.
fn write_chooser_index(
    out_dir: &Path,
    css: &str,
    sites: &[&SiteSpec<'_>],
    scan: &ClassScan,
) -> Result<(), BuildError> {
    let mut items = String::new();
    for s in sites {
        let name = s.name.as_deref().unwrap_or("site");
        let title = s
            .block
            .as_ref()
            .and_then(|b| field_utf8(b, "title"))
            .unwrap_or_else(|| name.to_string());
        items.push_str(&format!(
            "<li><a href=\"{name}/\">{}</a></li>",
            escape_html(&title)
        ));
    }
    let body = format!("<h1>Sites</h1>\n<ul class=\"wdoc-site-index\">{items}</ul>");
    // The multi-site landing page gets the default favicon (no single site
    // owns it), written into the root `_wdoc/`.
    write_default_favicon(out_dir)?;
    let favicon = format!("{}/favicon.svg", crate::blocks::terminal::ASSET_DIR);
    let html = render_page("index", css, &body, Some(&favicon), "");
    write_html_page(&out_dir.join("index.html"), &html, scan)
}

/// Build the verbatim `<head>` HTML for a site's `stylesheets` / `fonts`
/// (`<link rel="stylesheet">`) and `scripts` (deferred `<script>`) fields.
/// Hrefs are HTML-escaped but otherwise emitted as authored, so they may be
/// URLs, paths under a copied `assets` folder, or shipped `file`s. Empty
/// when the site (or its block) declares none.
fn site_head_extra(site: Option<&Block<'_>>) -> String {
    let Some(site) = site else {
        return String::new();
    };
    let mut out = String::new();
    for href in field_utf8_list(site, "stylesheets")
        .iter()
        .chain(field_utf8_list(site, "fonts").iter())
    {
        out.push_str(&format!(
            "<link rel=\"stylesheet\" href=\"{}\">",
            escape_html(href)
        ));
    }
    for src in field_utf8_list(site, "scripts") {
        out.push_str(&format!(
            "<script src=\"{}\" defer></script>",
            escape_html(&src)
        ));
    }
    out
}
