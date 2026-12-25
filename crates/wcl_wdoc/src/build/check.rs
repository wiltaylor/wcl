//! Checks that run before a build writes anything, and the errors a build
//! reports.

use std::collections::HashSet;

use miette::{NamedSource, Report};
use wcl_lang::ast::control::ELSE_KIND;
use wcl_lang::{Block, Document, EvalError, TypeRef};

use crate::kits::Kits;
use crate::render::{component_slots, component_view, is_content_slot, label_string, places_slot};

/// Why a site build failed. Each variant maps to a distinct CLI exit
/// code, so the failure stays classifiable all the way out.
///
/// `Display` is the one-line (or, for [`BadLink`](Self::BadLink),
/// one-line-per-link) message. The two variants that carry a miette
/// [`Report`] are [`Diagnostic`](miette::Diagnostic)-transparent, so
/// rendering the error through miette shows the source snippet.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[non_exhaustive]
pub enum BuildError {
    /// A filesystem operation failed. The `String` names what was being
    /// read or written, which the `io::Error` alone does not say.
    #[error("{1}: {0}")]
    Io(#[source] std::io::Error, String),
    /// The entry document, or something it imports, did not parse.
    #[error("{0}")]
    #[diagnostic(transparent)]
    Parse(Report),
    /// The document violated its schema, or the rendering contract wdoc
    /// holds its blocks to. Carries every violation, each with its source
    /// attached; displays as the count.
    #[error("{0}")]
    #[diagnostic(transparent)]
    Schema(SchemaViolations),
    /// A block expression failed to evaluate during rendering (e.g. an
    /// unresolved name in a page block). Carries a pre-built miette report
    /// with the source snippet attached.
    #[error("{0}")]
    #[diagnostic(transparent)]
    Eval(Report),
    /// A `page` block is malformed — a missing name, or a body wdoc
    /// cannot render.
    #[error("{0}")]
    BadPage(String),
    /// Two elements on one page claim the same `id`, so a link to it
    /// would be ambiguous.
    #[error("page \"{page}\": duplicate id \"{id}\"")]
    DuplicateId {
        /// Page the collision occurred on.
        page: String,
        /// The id claimed twice.
        id: String,
    },
    /// Two pages in the same site resolve to the same route/name (e.g. a
    /// `wdoc_repeater` whose interpolated page labels collide). Carries the
    /// site name (or "default" for an unnamed single site) and the route.
    #[error("site \"{site}\": duplicate page \"{name}\"")]
    DuplicatePage {
        /// Site the collision occurred in, or `default` for an unnamed
        /// single site.
        site: String,
        /// The route claimed twice.
        name: String,
    },
    /// One or more internal links point at a page or anchor that does
    /// not exist. Carries every broken target, so one build reports them
    /// all rather than one per run. Displays one broken link per line.
    #[error("{}", .0.join("\n"))]
    BadLink(Vec<String>),
    /// A template is malformed, names a template that does not exist, or
    /// fills a slot it does not declare. Carries the whole message.
    #[error("{0}")]
    BadTemplate(String),
    /// A tileset could not be loaded or does not match the map using it.
    #[error("{0}")]
    Tileset(String),
    /// A diagram edge could not be routed around the intervening shapes
    /// (the layout is too tightly packed). Carries a message naming the
    /// offending edge and a hint at how to fix it.
    #[error("{0}")]
    EdgeRouting(String),
    /// A file-backed code listing could not be read: a `source_file` that
    /// isn't there, an `anchor` the file doesn't mark, a `lines` range past
    /// its end. Carries a message naming the file, since a listing that has
    /// drifted away from the code it quotes is the failure this is for.
    #[error("{0}")]
    CodeInclude(String),
}

impl BuildError {
    /// This failure as terminal text, for the caller to print: a variant
    /// that carries source renders as its miette report (the snippet,
    /// coloured when miette's handler chooses to), a schema failure as
    /// each violation's report then the count, and anything else as its
    /// `Display`. Carries no trailing newline.
    pub fn render(&self) -> String {
        match self {
            Self::Parse(r) | Self::Eval(r) => format!("{r:?}"),
            Self::Schema(v) => v.render(),
            other => other.to_string(),
        }
    }

    /// Render this error to a plain string (no ANSI escapes), suitable
    /// for embedding outside a terminal — e.g. the dev server's
    /// build-failure page. Draws the error as its [`Diagnostic`](miette::Diagnostic),
    /// so a parse or evaluation failure keeps its source snippet.
    pub fn render_plain(&self) -> String {
        render_plain_diagnostic(self)
    }
}

/// The schema violations a build stopped on, before it rendered anything:
/// the document's schema errors or, when it has none, the breaches of the
/// rendering contract wdoc holds its blocks to. Each is a miette report
/// with the entry source attached.
///
/// Displays as the count (`2 schema violations`). Rendered as a
/// diagnostic, the reports are its related diagnostics.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("{} schema violation{}", .reports.len(), if .reports.len() == 1 { "" } else { "s" })]
pub struct SchemaViolations {
    /// One report per violation, in the order found.
    #[related]
    pub(super) reports: Vec<Report>,
}

impl SchemaViolations {
    /// How many violations the build found.
    pub fn len(&self) -> usize {
        self.reports.len()
    }

    /// True when there are none. A build never fails with an empty set.
    pub fn is_empty(&self) -> bool {
        self.reports.is_empty()
    }

    /// Every violation, as a report with its source attached.
    pub fn reports(&self) -> &[Report] {
        &self.reports
    }

    /// Each report's terminal rendering, then the count line — the text
    /// [`BuildError::render`] and [`crate::PdfError::render`] give a
    /// schema failure.
    pub(crate) fn render(&self) -> String {
        let mut out = String::new();
        for r in &self.reports {
            out.push_str(&format!("{r:?}\n"));
        }
        out.push_str(&self.to_string());
        out
    }
}

/// The schema violations that stop `doc` from building — its schema
/// errors, or failing those its rendering-contract breaches — attached to
/// the entry source `user_src` read as `name`. `None` when there are none.
pub(crate) fn schema_failure(
    doc: &Document,
    name: &str,
    user_src: &str,
) -> Option<SchemaViolations> {
    let src = NamedSource::new(name, user_src.to_string());
    let errs = schema_errors(doc);
    let reports: Vec<Report> = if errs.is_empty() {
        contract_errors(doc)
            .into_iter()
            .map(|r| r.with_source_code(src.clone()))
            .collect()
    } else {
        errs.into_iter()
            .map(|e| Report::new(e).with_source_code(src.clone()))
            .collect()
    };
    (!reports.is_empty()).then_some(SchemaViolations { reports })
}

/// Draw `diagnostic` with miette's graphical handler and a no-colour
/// theme: the multi-line, escape-free form [`BuildError::render_plain`]
/// and [`crate::PdfError::render_plain`] return. Falls back to the
/// `Display` form if the handler fails.
pub(crate) fn render_plain_diagnostic(diagnostic: &dyn miette::Diagnostic) -> String {
    let mut s = String::new();
    let handler =
        miette::GraphicalReportHandler::new_themed(miette::GraphicalTheme::unicode_nocolor());
    if handler.render_report(&mut s, diagnostic).is_err() {
        s = diagnostic.to_string();
    }
    s
}

/// Block kinds the renderers dispatch **in Rust**, ignoring any
/// schema-declared `lower`. A root-authored `@block`/`@table`
/// re-declaring one of these would win schema validation (root-authored
/// declarations shadow imported ones) while the renderer keeps using
/// the built-in path — the user's schema and `lower` would be silently
/// dead. The build flags the re-declaration instead. Pure-WCL stdlib
/// kinds (`process`, `h1`, `callout`, …) are *not* listed: shadowing
/// them swaps in the user's `lower`, which is the designed extension
/// mechanism. Wireframe widgets are covered by their `wf_` prefix.
pub(super) const RUST_DISPATCHED_KINDS: &[&str] = &[
    // Page-level blocks (render/html.rs + pdf/collect.rs + markdown/emit.rs).
    "column",
    "fragment",
    "li",
    "list",
    "table",
    "image",
    "file",
    "video",
    "diagram",
    "sequence_diagram",
    "state_diagram",
    "terminal",
    "demo",
    // Structural / infra kinds every backend treats specially.
    "page",
    "site",
    "partial",
    "collect",
    "notes",
    "frontmatter",
    "wdoc_component",
    "wdoc_repeater",
    "wdoc_instance",
    "wdoc_content",
    "wdoc_slot",
    "wdoc_body",
    // Diagram shapes special-cased in svg/shapes.rs.
    "rect",
    "circle",
    "line",
    "label",
    "polygon",
    "container",
    "boundary",
    "card",
    "node_table",
    "tree",
    "timeline",
    "map",
    "tilemap",
    "dopesheet",
];

/// Errors for every root-authored `@block`/`@table` declaration whose
/// kind the renderer dispatches in Rust. Shared by the HTML / PDF /
/// Markdown entry points, which run it right after `schema_errors`.
pub(crate) fn reserved_kind_errors(doc: &Document) -> Vec<Report> {
    use wcl_lang::DeclName;
    let mut out = Vec::new();
    for kind in RUST_DISPATCHED_KINDS {
        let Some(t) = doc.block_schema(kind).or_else(|| doc.table_schema(kind)) else {
            continue;
        };
        if t.is_imported() {
            continue;
        }
        let span = t.span();
        out.push(miette::miette!(
            labels = vec![miette::LabeledSpan::at(
                span.start..span.end,
                "declared here"
            )],
            code = "wdoc::reserved_kind",
            "type '{}' re-declares the built-in kind \"{kind}\" — the renderer \
             dispatches this kind in Rust, so the schema and its `lower` would be \
             silently ignored; pick a different kind name",
            t.name(),
        ));
    }
    out
}

/// Every schema-level contract a document must satisfy before any backend
/// renders it: the wdoc stdlib is in scope, no root-authored re-declaration of
/// a Rust-dispatched kind ([`reserved_kind_errors`]), a coherent rendering
/// declaration on every block type ([`crate::native::native_errors`]), and no
/// `//` line comment inside a CSS declaration body
/// ([`crate::html::rule_errors`]), and no template that renders nothing or
/// hides another ([`template_errors`]).
///
/// The three entry points (HTML / Markdown / PDF) call this one
/// function right after `schema_errors`, so a fourth cannot pick up half the
/// contract.
pub(crate) fn contract_errors(doc: &Document) -> Vec<Report> {
    if !crate::native::has_wdoc_native_declaration(doc) {
        return vec![miette::miette!(
            labels = vec![miette::LabeledSpan::at(0..0, "add the import here")],
            code = "wdoc::missing_stdlib",
            "this document does not import the wdoc stdlib — add `import <wdoc.wcl>`",
        )];
    }
    let mut out = reserved_kind_errors(doc);
    out.extend(crate::native::native_errors(doc));
    out.extend(crate::html::rule_errors(doc));
    out.extend(template_errors(doc));
    out.extend(component_errors(doc));
    out
}

/// Errors for a component definition that could not do what it says: one
/// with no body, one that declares a content slot and never places it, one
/// whose name the renderer already dispatches, and one that another of the
/// author's hides. Replacing a library component is not an error.
fn component_errors(doc: &Document) -> Vec<Report> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // A kit may have a component that the document replaces.
    let kits = Kits::read(doc, None, None).unwrap_or_default();
    for (origin, block) in doc.blocks_with_source() {
        // By schema and not by kind: a document may have a `component`
        // block of its own, which is data and no concern of ours.
        let declares = |b: &Block<'_>| b.schema().is_some_and(|t| t.declares_kind().is_some());
        if wcl_lang::is_system_source(origin) || !declares(&block) {
            continue;
        }
        let name = label_string(&block).unwrap_or_default();
        let mut report = |code: &str, at: &Block<'_>, label: &str, message: String| {
            // Only the root document's text is attached to these reports,
            // so a component in an imported file is named by its path.
            let span = at.span();
            let labels = if origin.is_none() {
                vec![miette::LabeledSpan::at(span.start..span.end, label)]
            } else {
                Vec::new()
            };
            let place = origin.map_or_else(String::new, |path| format!(" ({})", path.display()));
            out.push(miette::miette!(
                labels = labels,
                code = code,
                "component `{name}`{place} {message}"
            ));
        };
        if RUST_DISPATCHED_KINDS.contains(&name.as_str())
            || crate::blocks::diagram::wireframe::is_wireframe_kind(&name)
        {
            report(
                "wdoc::reserved_kind",
                &block,
                "declared here",
                "has the name of a built-in block, which wins; pick another name".into(),
            );
        }
        if !seen.insert((kits.owner(origin).map(str::to_string), name.clone())) {
            report(
                "wdoc::duplicate_component",
                &block,
                "declared again here",
                "is declared more than once, and only the first would be used; rename one".into(),
            );
        }
        let Some(view) = component_view(&block) else {
            report(
                "wdoc::component_without_view",
                &block,
                "no `view` here",
                "has no `view`, so it would render nothing".into(),
            );
            continue;
        };
        for (slot_name, slot) in component_slots(&block) {
            if is_content_slot(&slot) && !places_slot(&view, &slot_name) {
                report(
                    "wdoc::unplaced_slot",
                    &slot,
                    "never placed",
                    format!(
                        "never places its content slot `{slot_name}`, so what a caller puts in it \
                         would be lost; write `{slot_name} {{}}` where it goes, on a line of its \
                         own"
                    ),
                );
            }
        }
    }
    out
}

/// Errors for a `template` that could only render an empty page, or that
/// another one of the author's silently hides: one with no `render`, and
/// two with one name. Replacing a library template is not an error.
fn template_errors(doc: &Document) -> Vec<Report> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // A kit may have a template that the document replaces.
    let kits = Kits::read(doc, None, None).unwrap_or_default();
    for (origin, block) in doc.blocks_with_source() {
        if block.kind() != "template" || wcl_lang::is_system_source(origin) {
            continue;
        }
        let name = label_string(&block).unwrap_or_default();
        let mut report = |code: &str, label: &str, message: String| {
            // Only the root document's text is attached to these reports,
            // so a template in an imported file is named by its path.
            let span = block.span();
            let labels = if origin.is_none() {
                vec![miette::LabeledSpan::at(span.start..span.end, label)]
            } else {
                Vec::new()
            };
            let place = origin.map_or_else(String::new, |path| format!(" ({})", path.display()));
            out.push(miette::miette!(
                labels = labels,
                code = code,
                "template \"{name}\"{place} {message}"
            ));
        };
        if block.field("render").is_none() {
            report(
                "wdoc::template_without_render",
                "no `render` here",
                "has no `render` function, so every page it wraps would be empty".into(),
            );
        }
        if !seen.insert((kits.owner(origin).map(str::to_string), name.clone())) {
            report(
                "wdoc::duplicate_template",
                "declared again here",
                "is declared more than once, and only the first would be used; rename one".into(),
            );
        }
    }
    out
}

/// Generic schema validation with wdoc's locally-scoped bare fills removed
/// from the generic error stream. A bare fill deliberately has no global
/// `@block` schema: its meaning comes from the resolved layout or component,
/// and the corresponding build-time contract checks below own its
/// cardinality and accepted child type. Keeping this filtering in the host
/// prevents a slot named like an unrelated component from inheriting that
/// component's schema.
pub(crate) fn schema_errors(doc: &Document) -> Vec<EvalError> {
    fn span_key(block: &Block<'_>) -> (usize, usize) {
        let span = block.span();
        (span.start, span.end.saturating_sub(span.start))
    }

    fn content_slot_names(holder: &Block<'_>) -> HashSet<String> {
        holder
            .blocks()
            .filter(|block| block.kind() == "slot")
            .filter(|slot| {
                matches!(
                    slot.slot_type_ref(),
                    Some(TypeRef::Named { path, .. })
                        if path.last().is_some_and(|name| name == "content")
                )
            })
            .filter_map(|slot| label_string(&slot))
            .collect()
    }

    fn mark_layout_fills(
        block: &Block<'_>,
        names: &HashSet<String>,
        spans: &mut HashSet<(usize, usize)>,
    ) {
        for child in block.blocks() {
            if names.contains(child.kind()) {
                spans.insert(span_key(&child));
            }
            if crate::render::is_generator(child.kind()) || child.kind() == ELSE_KIND {
                mark_layout_fills(&child, names, spans);
            }
        }
    }

    fn mark_component_fills(
        doc: &Document,
        block: &Block<'_>,
        spans: &mut HashSet<(usize, usize)>,
    ) {
        if let Some(def) = doc.kind_declarer(block.kind()) {
            let names = content_slot_names(&def);
            for child in block.blocks() {
                if names.contains(child.kind()) {
                    spans.insert(span_key(&child));
                }
            }
        }
        for child in block.blocks() {
            mark_component_fills(doc, &child, spans);
        }
    }

    let layout_names: HashSet<String> = doc
        .blocks()
        .filter(|block| block.kind() == "template")
        .flat_map(|template| content_slot_names(&template))
        .collect();
    let mut fill_spans = HashSet::new();
    for block in doc.blocks() {
        if crate::pages::is_page(&block) {
            mark_layout_fills(&block, &layout_names, &mut fill_spans);
        }
        mark_component_fills(doc, &block, &mut fill_spans);
    }

    doc.schema_errors()
        .into_iter()
        .filter(|error| match error {
            EvalError::SchemaViolation { span, .. } => {
                !fill_spans.contains(&(span.offset(), span.len()))
            }
            _ => true,
        })
        .collect()
}
