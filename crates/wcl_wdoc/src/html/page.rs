//! HTML page rendering: the document shell, templates, the page-level
//! blocks (text / span / column / code / table), and the HTML fundamentals.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use wcl_lang::{Block, DeclName, Document, Value};

use crate::blocks::highlight;
use crate::blocks::icons::IconRegistry;
use crate::inline::InlinePatterns;
use crate::render::*;
use crate::routes::page_href;
use crate::svg::*;

use super::*;

/// Where a whole-page template puts the page's stylesheets; the WCL part
/// `wdoc_part_styles` writes it.
const STYLES_MARKER: &str = "<!--wdoc:styles-->";

/// What a page's `<head>` holds beside what its template puts there.
#[derive(Default)]
pub(crate) struct PageHead<'a> {
    /// The text of `<title>`.
    pub title: &'a str,
    /// The `lang` attribute of `<html>`.
    pub lang: Option<&'a str>,
    /// The resolved favicon URL (a `_wdoc/…` one or an external one).
    pub favicon: Option<&'a str>,
    /// Links to the stylesheets every page of the site has, and to those of
    /// the `style` blocks this page uses, in cascade order.
    pub styles: String,
    /// Links to the stylesheets of the `style` blocks this page uses.
    pub used_styles: String,
    /// The site's `stylesheets` / `fonts` / `scripts`, as markup.
    pub site_extra: &'a str,
}

/// A link to the stylesheet at `href`.
pub(crate) fn stylesheet_link(href: &str) -> String {
    format!("<link rel=\"stylesheet\" href=\"{}\">", escape_html(href))
}

/// Make a rendered page into a document. The `<head>` is written here, and
/// the template controls the contents of `<body>`; a template that returned
/// an `html` element controls the whole page instead. `scripts` is the
/// `<script>` markup that closes the body.
pub(crate) fn render_page(head: &PageHead<'_>, page: &Rendered, scripts: &str) -> String {
    if page.whole {
        return render_whole_page(head, page, scripts);
    }
    let favicon_link = head
        .favicon
        .map(|href| {
            format!(
                "<link rel=\"icon\"{} href=\"{}\">",
                match favicon_type(href) {
                    "" => String::new(),
                    ty => format!(" type=\"{ty}\""),
                },
                escape_html(href)
            )
        })
        .unwrap_or_default();
    let lang = head
        .lang
        .map(|lang| format!(" lang=\"{}\"", escape_html(lang)))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html>\n\
         <html{lang}>\n\
         <head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title>{favicon_link}\n\
         {styles}{site_extra}{template_head}</head>\n\
         <body class=\"wdoc-body\">\n\
         {body}{scripts}</body>\n\
         </html>\n",
        title = escape_html(head.title),
        styles = head.styles,
        site_extra = head.site_extra,
        template_head = page.head,
        body = page.body,
    )
}

/// The media type a favicon link states. An SVG one needs it; the browser
/// works out the others from the file.
pub(crate) fn favicon_type(href: &str) -> &'static str {
    if href.ends_with(".svg") {
        "image/svg+xml"
    } else {
        ""
    }
}

/// The document of a template that returned an `html` element. Its `head` is
/// its own: the site's stylesheets go where it asked for them, and the page
/// gets only the stylesheets it uses when it did not ask.
fn render_whole_page(head: &PageHead<'_>, page: &Rendered, scripts: &str) -> String {
    let mut html = page.body.clone();
    let mut extra = page.head.clone();
    if html.contains(STYLES_MARKER) {
        html = html.replacen(
            STYLES_MARKER,
            &format!("{}{}", head.styles, head.site_extra),
            1,
        );
    } else {
        extra.insert_str(0, &head.used_styles);
    }
    if !extra.is_empty() {
        match html.find("</head>") {
            Some(at) => html.insert_str(at, &extra),
            None => {
                let at = html.find('>').map_or(html.len(), |i| i + 1);
                html.insert_str(at, &format!("<head>{extra}</head>"));
            }
        }
    }
    let end = html
        .rfind("</body>")
        .or_else(|| html.rfind("</html>"))
        .unwrap_or(html.len());
    html.insert_str(end, scripts);
    format!("<!DOCTYPE html>\n{html}\n")
}

/// Find a `@block("template")` instance by its inline name. One the author
/// wrote replaces the library's of the same name, wherever its import sits.
pub(crate) fn find_template<'a>(doc: &'a Document, name: &str) -> Option<Block<'a>> {
    let mut library = None;
    for (origin, block) in doc.blocks_with_source() {
        if block.kind() != "template" || label_string(&block).as_deref() != Some(name) {
            continue;
        }
        if !wcl_lang::is_system_source(origin) {
            return Some(block);
        }
        library.get_or_insert(block);
    }
    library
}

/// A rendered template, split into the page `<body>` and any `<head>`
/// content the template emitted via top-level `Html::Head`
/// fundamentals (hoisted out of the body — see [`head_fundamental_html`]).
#[derive(Default)]
pub(crate) struct Rendered {
    /// The rendered page `<body>`.
    pub body: String,
    /// Markup hoisted out of the body into `<head>`.
    pub head: String,
    /// Whether `body` is the whole `<html>` element, not the page body.
    pub whole: bool,
    /// The page's first heading, used as its title when it declares none.
    pub page_heading: Option<String>,
    /// The first `(page, id)` collision found while emitting, if any —
    /// reported as a build error rather than silently shipped.
    pub duplicate_id: Option<(String, String)>,
}

/// Which owner fills each slot of the collection template whose `render`
/// is running: every member page fills the repeated slots, the site fills
/// the rest. Read only to explain a `slot` lookup that missed; see
/// [`collection_slot_miss`].
struct CollectionSlots {
    /// Slots each member page fills, reached through a `PageHandle`.
    repeated: Vec<String>,
    /// Slots the site fills, reached through the `TemplateCtx`.
    site: Vec<String>,
}

thread_local! {
    /// The slot owners of the collection template being evaluated, if any.
    /// Set around the `render` call only: a template places slots during
    /// evaluation, and member bodies render afterwards, in Rust.
    static COLLECTION_SLOTS: RefCell<Option<CollectionSlots>> = const { RefCell::new(None) };
}

/// Run `f` with `slots` as the current collection template's slot owners,
/// restoring whatever was current before.
fn with_collection_slots<T>(slots: Option<CollectionSlots>, f: impl FnOnce() -> T) -> T {
    let outer = COLLECTION_SLOTS.with(|slot| slot.replace(slots));
    let result = f();
    COLLECTION_SLOTS.with(|slot| slot.replace(outer));
    result
}

/// Explain a `slot` lookup for `requested` that found nothing, when a
/// collection template declares the slot on the other owner: a repeated
/// slot read from the `TemplateCtx`, or a site slot read from a member's
/// `PageHandle`. `None` when no collection template is being evaluated or
/// it does not declare `requested` at all.
pub(crate) fn collection_slot_miss(requested: &str) -> Option<String> {
    COLLECTION_SLOTS.with(|slot| {
        let slots = slot.borrow();
        let slots = slots.as_ref()?;
        if slots.repeated.iter().any(|name| name == requested) {
            return Some(format!(
                "slot `{requested}` is repeated, so each member page fills its own and the \
                 template context has none; read it from a member: `slot(m, :{requested})` \
                 for each `m` in `c.members`"
            ));
        }
        if slots.site.iter().any(|name| name == requested) {
            return Some(format!(
                "slot `{requested}` is filled by the site, not by each member page; read it \
                 from the template context: `slot(c, :{requested})`"
            ));
        }
        None
    })
}

/// Site members supplied to a collection template. The pages are reified as
/// typed handles during template evaluation; their authored bodies stay lazy
/// until the returned HTML tree places one of their repeated slots.
pub(crate) struct CollectionTemplateInput<'a> {
    /// The member pages, in site order.
    pub pages: &'a [Block<'a>],
}

/// Render a page through `template`'s `render` function. Builds a
/// `TemplateCtx` record (authored block handles + site context) and invokes
/// the WCL function, then renders the returned
/// fundamentals — partitioning top-level `Head` fundamentals into
/// [`Rendered::head`] and the rest into [`Rendered::body`].
/// Best-effort: a missing/failed `render` yields an empty body, like
/// the rest of the lowering pipeline.
#[allow(clippy::too_many_arguments)] // cohesive per-page render inputs
pub(crate) fn render_template<'a>(
    doc: &'a Document,
    template: &Block<'a>,
    content_blocks: &[Block<'a>],
    slot_blocks: &[(String, Vec<Block<'a>>)],
    base_dir: Option<&Path>,
    title: &str,
    head_title: &str,
    page_name: &str,
    site: &BTreeMap<String, Value>,
    collection: Option<CollectionTemplateInput<'a>>,
    patterns: &InlinePatterns,
) -> Rendered {
    let is_collection = collection.is_some();
    let Some(field) = template.field("render") else {
        return Rendered::default();
    };
    let Ok(Value::Function(fv)) = field.value() else {
        return Rendered::default();
    };
    let fv = fv.clone();
    let mut blocks = Vec::new();
    let mut active_projects = Vec::new();
    let mut page_heading = None;
    let content_handles: Vec<Value> = content_blocks
        .iter()
        .map(|block| {
            block_handle_value(
                block,
                &mut blocks,
                patterns,
                &mut active_projects,
                &mut page_heading,
            )
        })
        .collect();
    let content = Value::list(content_handles.clone());
    let declarations: Vec<Block<'a>> = template
        .blocks()
        .filter(|block| block.kind() == "slot")
        .collect();
    let site_declarations: Vec<Block<'a>> = declarations
        .iter()
        .filter(|declaration| collection.is_none() || !declaration.slot_repeated())
        .cloned()
        .collect();
    let slots = Value::list(
        site_declarations
            .iter()
            .filter_map(|declaration| {
                let name = label_string(declaration)?;
                let handles = if name == "content" {
                    content_handles.clone()
                } else {
                    slot_blocks
                        .iter()
                        .find(|(candidate, _)| candidate == &name)
                        .map(|(_, children)| {
                            children
                                .iter()
                                .map(|block| {
                                    block_handle_value(
                                        block,
                                        &mut blocks,
                                        patterns,
                                        &mut active_projects,
                                        &mut page_heading,
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mut fields = BTreeMap::new();
                fields.insert("name".to_string(), Value::Symbol(name));
                fields.insert("blocks".to_string(), Value::list(handles));
                fields.insert(
                    "default".to_string(),
                    declaration
                        .field("default")
                        .and_then(|field| field.value().ok().cloned())
                        .unwrap_or(Value::None),
                );
                Some(Value::record(vec!["TemplateSlot".to_string()], fields))
            })
            .collect(),
    );
    let members = if let Some(input) = &collection {
        let repeated: Vec<Block<'a>> = declarations
            .iter()
            .filter(|declaration| declaration.slot_repeated())
            .cloned()
            .collect();
        let values = input
            .pages
            .iter()
            .filter_map(|member| {
                let name = label_string(member)?;
                let _ = &name;
                let value = page_handle_value(
                    member,
                    &name,
                    &repeated,
                    &mut blocks,
                    patterns,
                    &mut active_projects,
                    &mut page_heading,
                );
                Some(value)
            })
            .collect::<Vec<_>>();
        Value::list(values)
    } else {
        Value::list(Vec::new())
    };
    let mut ctx = site.clone();
    ctx.insert("content".to_string(), content);
    ctx.insert("slots".to_string(), slots);
    ctx.insert(
        "owner".to_string(),
        if page_name.is_empty() {
            Value::None
        } else {
            Value::Utf8(page_name.to_string())
        },
    );
    ctx.insert("title".to_string(), Value::Utf8(title.to_string()));
    ctx.insert(
        "head_title".to_string(),
        Value::Utf8(head_title.to_string()),
    );
    ctx.insert("page_name".to_string(), Value::Utf8(page_name.to_string()));
    ctx.insert(
        "page".to_string(),
        site.get("pages").map_or(Value::None, |pages| {
            crate::pages::find_page(pages, page_name)
        }),
    );
    ctx.insert(
        "href".to_string(),
        Value::Utf8(if page_name.is_empty() {
            String::new()
        } else {
            page_href(page_name)
        }),
    );
    ctx.insert("members".to_string(), members);
    let arg = Value::Record {
        ty: vec!["TemplateCtx".to_string()],
        fields: std::sync::Arc::new(ctx),
    };
    let collection_slots = is_collection.then(|| CollectionSlots {
        repeated: declarations
            .iter()
            .filter(|declaration| declaration.slot_repeated())
            .filter_map(label_string)
            .collect(),
        site: site_declarations.iter().filter_map(label_string).collect(),
    });
    let items = match with_collection_slots(collection_slots, || doc.call_value(&fv, &[arg])) {
        Ok(Value::List(items)) => items,
        Ok(_) => return Rendered::default(),
        Err(err) => {
            record_lower_error(template, err);
            return Rendered::default();
        }
    };
    // Template evaluation is now complete. Only from this point onward may
    // a returned handle call into the ordinary renderer.
    let heading_state = std::cell::RefCell::new(HeadingSequence::default());
    let emitted_ids = RefCell::new(HashSet::new());
    let duplicate_id = RefCell::new(None);
    let render_blocks =
        |handles: &[Value], _slot: Option<&str>, owner: Option<&str>, fallback: &str| {
            let mut body = String::new();
            for handle in handles {
                let Some(index) = block_handle_index(handle) else {
                    continue;
                };
                let Some(block) = blocks.get(index) else {
                    continue;
                };
                if is_collection {
                    let duplicate =
                        collect_emitted_duplicate_id(block, &mut emitted_ids.borrow_mut());
                    if let Some(id) = duplicate {
                        let mut stored = duplicate_id.borrow_mut();
                        if stored.is_none() {
                            *stored = Some((owner.unwrap_or("site").to_string(), id));
                        }
                    }
                }
                if let Some(html) = render_block(doc, block, patterns, base_dir) {
                    if html.is_empty() {
                        continue;
                    }
                    body.push_str(&html);
                    body.push('\n');
                }
            }
            if handles.is_empty() {
                body.push_str(fallback);
            }
            if is_collection && owner.is_some() {
                body
            } else {
                process_page_headings(&body, &mut heading_state.borrow_mut())
            }
        };
    // Partition the template's top-level fundamentals: a `Head` hoists its
    // children into `<head>`; everything else renders into the `<body>`.
    let mut rendered = Rendered {
        page_heading,
        ..Rendered::default()
    };
    // An `html` element that is alone, but for heads and styles, is the page.
    let mut placed = items.iter().filter(|v| !is_style(v) && !is_head(v)).take(2);
    rendered.whole =
        placed.next().and_then(element_tag).as_deref() == Some("html") && placed.next().is_none();
    for v in items.iter() {
        match head_fundamental_html_with_blocks(doc, v, patterns, Some(&render_blocks)) {
            Some(h) => rendered.head.push_str(&h),
            None => rendered.body.push_str(&render_html_variant_with_blocks(
                doc,
                v,
                0,
                patterns,
                Some(&render_blocks),
            )),
        }
    }
    rendered.body = process_footnotes(&rendered.body);
    rendered.duplicate_id = duplicate_id.borrow().clone();
    rendered
}

/// Walk emitted markup for an `id` already claimed on this page,
/// returning the first duplicate found.
fn collect_emitted_duplicate_id(block: &Block<'_>, seen: &mut HashSet<String>) -> Option<String> {
    if let Some(id) = field_id(block, "id")
        && !seen.insert(id.clone())
    {
        return Some(id);
    }
    for child in block.blocks() {
        if let Some(duplicate) = collect_emitted_duplicate_id(&child, seen) {
            return Some(duplicate);
        }
    }
    None
}

/// Reify one page as a typed handle a template can place, leaving its
/// authored body lazy until a slot actually uses it.
fn page_handle_value<'a>(
    page: &Block<'a>,
    name: &str,
    declarations: &[Block<'a>],
    blocks: &mut Vec<Block<'a>>,
    patterns: &InlinePatterns,
    active_projects: &mut Vec<String>,
    page_heading: &mut Option<String>,
) -> Value {
    let slot_names: std::collections::HashSet<String> =
        declarations.iter().filter_map(label_string).collect();
    let mut expanded = Vec::new();
    for child in page.blocks() {
        expand_template_page_blocks(child, &mut expanded);
    }
    let mut content = Vec::new();
    let mut named: BTreeMap<String, Vec<Block<'a>>> = BTreeMap::new();
    for child in expanded {
        if slot_names.contains(child.kind()) {
            named
                .entry(child.kind().to_string())
                .or_default()
                .extend(child.blocks());
        } else if !child.is_conditional() {
            content.push(child);
        }
    }

    let slots = declarations
        .iter()
        .filter_map(|declaration| {
            let slot_name = label_string(declaration)?;
            let children: &[Block<'a>] = if slot_name == "content" {
                content.as_slice()
            } else {
                named.get(&slot_name).map(Vec::as_slice).unwrap_or(&[])
            };
            let handles = children
                .iter()
                .map(|block| {
                    block_handle_value(block, blocks, patterns, active_projects, page_heading)
                })
                .collect();
            let mut fields = BTreeMap::new();
            fields.insert("name".to_string(), Value::Symbol(slot_name));
            fields.insert("blocks".to_string(), Value::list(handles));
            fields.insert(
                "default".to_string(),
                declaration
                    .field("default")
                    .and_then(|field| field.value().ok().cloned())
                    .unwrap_or(Value::None),
            );
            Some(Value::record(vec!["TemplateSlot".to_string()], fields))
        })
        .collect();

    let mut fields = BTreeMap::new();
    fields.insert("name".to_string(), Value::Utf8(name.to_string()));
    fields.insert("href".to_string(), Value::Utf8(page_href(name)));
    fields.insert(
        "title".to_string(),
        Value::Utf8(crate::pages::page_title(page)),
    );
    fields.insert("slots".to_string(), Value::list(slots));
    fields.insert("owner".to_string(), Value::Utf8(name.to_string()));
    Value::record(vec!["PageHandle".to_string()], fields)
}

/// Expand a template into the page blocks it contributes.
fn expand_template_page_blocks<'a>(block: Block<'a>, out: &mut Vec<Block<'a>>) {
    if block.kind() == "wdoc_repeater" {
        for generated in expand_repeater_children(&block) {
            expand_template_page_blocks(generated, out);
        }
    } else {
        out.push(block);
    }
}

/// Reify one authored block into the public, immutable query shape while
/// retaining its renderer-only identity in `blocks`. Descendants become
/// handles recursively, independent of their schema's child-slot shape.
fn block_handle_value<'a>(
    block: &Block<'a>,
    blocks: &mut Vec<Block<'a>>,
    patterns: &InlinePatterns,
    active_projects: &mut Vec<String>,
    page_heading: &mut Option<String>,
) -> Value {
    let handle = blocks.len();
    blocks.push(block.clone());
    let contextual = block.schema().is_some_and(|schema| {
        schema
            .decorators()
            .any(|decorator| decorator.name() == "contextual")
    });
    let children = if contextual {
        block
            .expand_children()
            .unwrap_or_default()
            .iter()
            .map(|child| block_handle_value(child, blocks, patterns, active_projects, page_heading))
            .collect()
    } else if block.kind() == "project" {
        let mut children = Vec::new();
        for path in project_target_paths(block) {
            if active_projects.contains(&path) {
                continue;
            }
            let Some(body) = block.doc().get(&path).and_then(|record| record.as_block()) else {
                continue;
            };
            if body.kind() != "body" {
                continue;
            }
            active_projects.push(path);
            children.extend(body.blocks().map(|child| {
                block_handle_value(&child, blocks, patterns, active_projects, page_heading)
            }));
            active_projects.pop();
        }
        children
    } else {
        block
            .blocks()
            .map(|child| {
                block_handle_value(&child, blocks, patterns, active_projects, page_heading)
            })
            .collect()
    };
    let mut fields = BTreeMap::new();
    fields.insert("kind".to_string(), Value::Utf8(block.kind().to_string()));
    fields.insert("block".to_string(), authored_block_value(block));
    fields.insert("children".to_string(), Value::list(children));
    fields.insert("handle".to_string(), Value::U64(handle as u64));
    if matches!(
        block.kind(),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "chapter_header"
    ) && let Some(text) = label_string(block)
    {
        let heading_text = plain_text(&patterns.render(block.doc(), &text));
        if page_heading.is_none() && matches!(block.kind(), "h1" | "chapter_header") {
            *page_heading = Some(heading_text.clone());
        }
        fields.insert("heading_text".to_string(), Value::Utf8(heading_text));
    }
    Value::record(vec!["BlockHandle".to_string()], fields)
}

/// Reify the authored scalar fields without evaluating child projections.
/// Children have their own `BlockHandle` tree; asking the ordinary record
/// reifier for them here would eagerly evaluate a contextual body's raw AST
/// before its repeater/component bindings exist.
pub(crate) fn authored_block_value(block: &Block<'_>) -> Value {
    let Some(schema) = block.schema() else {
        let fields = block
            .fields()
            .filter_map(|field| {
                field
                    .value()
                    .ok()
                    .cloned()
                    .map(|v| (field.name().to_string(), v))
            })
            .collect();
        return Value::record(vec![block.kind().to_string()], fields);
    };

    let labels = block.labels().unwrap_or_default();
    let mut fields = BTreeMap::new();
    for field_schema in schema.effective_fields() {
        if field_schema.children_kind_or_union().is_some()
            || field_schema.child_kind_or_union().is_some()
        {
            continue;
        }
        let name = field_schema.name();
        let value = if let Some(slot) = field_schema.inline_slot() {
            labels
                .get(slot as usize)
                .cloned()
                .or_else(|| block.field(name)?.value().ok().cloned())
                .or_else(|| field_schema.default_value())
        } else {
            block
                .field(name)
                .and_then(|field| field.value().ok().cloned())
                .or_else(|| block.typed_field(name).and_then(|field| field.value().ok()))
                .or_else(|| field_schema.default_value())
        };
        fields.insert(name.to_string(), value.unwrap_or(Value::None));
    }
    Value::record(vec![schema.name().to_string()], fields)
}

/// Recover the member index a page handle stands for.
fn block_handle_index(value: &Value) -> Option<usize> {
    let Value::Record { ty, fields } = value else {
        return None;
    };
    if ty.last().map(String::as_str) != Some("BlockHandle") {
        return None;
    }
    fields.get("handle")?.as_u64().map(|n| n as usize)
}

/// Render one block to HTML, dispatching on its kind and recursing
/// into its children.
pub(crate) fn render_block(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> Option<String> {
    // The structural kinds every backend shares — visibility filtering,
    // `notes` / `frontmatter`, `partial` deposits, and cycle-guarded
    // `collect` gathering — dispatch through the common walker; their
    // children (if any) feed back through this function.
    let mut buf = String::new();
    let structural = crate::render::walk_structural(doc, block, patterns, &mut |b| {
        if let Some(s) = render_block(doc, b, patterns, base_dir) {
            buf.push_str(&s);
        }
        Ok::<(), std::convert::Infallible>(())
    });
    if structural.is_some() {
        return Some(buf);
    }
    // `render_block` always renders HTML — including the bodies of `card` /
    // `node_table` / `map` shapes, which are HTML inside a `<foreignObject>`
    // whichever target embeds the SVG. So the coverage question here is
    // always about `:html`, never about the build that started this pass.
    if crate::native::refuse_uncovered(block, patterns, crate::inline::Backend::Html) {
        return Some(String::new());
    }
    match block.kind() {
        "column" => Some(render_column(doc, block, patterns, base_dir)),
        // A presentation `fragment` wraps its children in a step-reveal
        // box (`<div class="wdoc-fragment">`); the deck player reveals
        // them one keypress at a time. Like `column`, the `@children`
        // wrapping can't live in a WCL `lower`, so it's rendered here.
        "fragment" => Some(render_fragment(doc, block, patterns, base_dir)),
        "table" => Some(render_table(doc, block, patterns)),
        // Lists are fundamental HTML blocks rendered directly (like
        // `table`): a pure-WCL lower can't see `@children`, so it can't
        // wrap nested items in the `<ul>/<ol>` that valid HTML and the
        // CSS-counter "1.1" numbering need. An `li` is normally reached
        // via `render_list`; the arm here is defensive.
        "list" => Some(render_list(doc, block, patterns, base_dir)),
        "li" => Some(render_li(doc, block, false, patterns, base_dir)),
        // A page image — the asset copy + src rewrite is special-cased in
        // Rust (the same `image` block is also a diagram shape; see
        // render_shape). Records usage in the image registry.
        "image" => Some(crate::blocks::image::render_html(block, patterns.images())),
        // A `file` block ships an arbitrary file into the output (copied
        // into its `dir`, default `_wdoc/`) and renders a download link when
        // `as` is set. Special-cased in Rust like `image` — the copy + path
        // rewrite aren't expressible in WCL.
        "file" => Some(crate::blocks::file::render_html(block, patterns.files())),
        "diagram" => Some(render_diagram(doc, block, patterns, base_dir)),
        // The terminal is special-cased in Rust: its grid model, ANSI
        // handling, and asciinema replay aren't expressible in WCL.
        // `base_dir` lets a `source` recording path resolve relative to
        // the source file.
        "terminal" => Some(crate::blocks::terminal::render_terminal(
            doc,
            block,
            base_dir,
            patterns.warnings(),
        )),
        // Renders its body to a Markdown string (the same output the Markdown
        // backend produces) and shows it in a highlighted `code` block.
        // Special-cased here because reaching into the Markdown emitter from a
        // WCL `lower` isn't possible. Book-only — it is `@native(backends =
        // [:html])`, so another target refuses it above rather than quietly
        // rendering nothing.
        "markdown_source" => Some(render_markdown_source(doc, block, patterns, base_dir)),
        // An example source listing + a live preview of the same children
        // under both palettes (side by side). Special-cased in Rust: it reads
        // the children's source text and re-renders them into themed wrappers.
        "demo" => Some(crate::blocks::demo::render_html(
            doc, block, patterns, base_dir,
        )),
        // Wireframe widgets (`wf_*`) are diagram shapes now — they render only
        // inside a `diagram` (via `render_shape`), never as a page block.
        // A `wdoc_repeater` renders its body once per element of `each`.
        "wdoc_repeater" => Some(render_repeat(doc, block, patterns, base_dir)),
        // A `wdoc_instance` renders the component named by its `component`
        // value (render-by-reference) — a different component per data element.
        "wdoc_instance" => Some(render_instance(doc, block, patterns, base_dir)),
        "wdoc_content" => {
            let mut out = String::new();
            fill_content_slot(block, &mut |child| {
                if let Some(html) = render_block(doc, child, patterns, base_dir) {
                    out.push_str(&html);
                }
                Ok::<(), std::convert::Infallible>(())
            })
            .expect("infallible content-slot walk");
            Some(out)
        }
        // Everything else lowers via WCL — `text` / `code` (which emit the
        // new `Inline` / `Highlighted` leaf fundamentals), the headings,
        // `callout`, and any custom block — UNLESS the kind names a
        // user-defined `wdoc_component`, in which case we expand its
        // declarative body with the instance's slots bound. Lowering
        // declarations are top-level fields, not blocks, so they never
        // reach here.
        kind => {
            if let Some(def) = doc.kind_declarer(kind) {
                Some(render_component(doc, block, &def, patterns, base_dir))
            } else {
                Some(lower_html_block(doc, block, kind, patterns))
            }
        }
    }
}

/// Expand a `wdoc_component` instance: bind each declared slot to the
/// instance's matching field (or the slot's `default`), then render the
/// definition's `wdoc_body` children under those bindings. A `wdoc_content`
/// block inside the body is replaced with the instance's own nested
/// children (a layout content slot).
pub(crate) fn render_component(
    doc: &Document,
    instance: &Block<'_>,
    def: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    // Stop runaway self-referential components.
    if instance.binding_scope_depth() > MAX_LOWER_DEPTH {
        return depth_marker();
    }
    let mut out = String::new();
    walk_component(instance, def, &mut |child| {
        if let Some(html) = render_block(doc, child, patterns, base_dir) {
            out.push_str(&html);
        }
        Ok::<(), std::convert::Infallible>(())
    })
    .expect("infallible component walk");
    out
}

/// Render a `wdoc_instance`: resolve the `wdoc_component` named by the
/// instance's `component` value and render it with the instance's fields
/// bound to the component's slots (render-by-reference). A `component` that
/// names no declared component renders nothing.
pub(crate) fn render_instance(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    if block.binding_scope_depth() > MAX_LOWER_DEPTH {
        return depth_marker();
    }
    match instance_target_def(block) {
        Some(def) => render_component(doc, block, &def, patterns, base_dir),
        None => String::new(),
    }
}

/// Render a `wdoc_repeater`: evaluate `each` to a list and render the
/// repeater's body blocks once per element, binding the element to the
/// symbol named by `as`. A non-list `each` renders nothing.
pub(crate) fn render_repeat(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    if block.binding_scope_depth() > MAX_LOWER_DEPTH {
        return depth_marker();
    }
    expand_repeater_children(block)
        .iter()
        .filter_map(|b| render_block(doc, b, patterns, base_dir))
        .collect()
}

/// Render a presentation `fragment` → `<div class="wdoc-fragment">`
/// wrapping its rendered children. The deck player (`presentation.js`)
/// reveals each `.wdoc-fragment` in turn before advancing the slide.
/// Any author `class`es are appended after the `wdoc-fragment` marker.
pub(crate) fn render_fragment(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    let mut classes = vec!["wdoc-fragment".to_string()];
    classes.extend(field_utf8_list(block, "class"));
    let children: String = block
        .blocks()
        .filter_map(|b| render_block(doc, &b, patterns, base_dir))
        .collect();
    let cls = classes_attr_from_names(&classes);
    let mut out = format!("<div{cls}");
    append_attr(&mut out, "id", field_id(block, "id").as_deref());
    write!(out, ">{children}</div>").expect("write to String");
    out
}

/// Render a column of blocks, concatenating their markup.
pub(crate) fn render_column(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    let cls = class_attr(block);
    let widths = field_f64_list(block, "widths");
    let grid_cols: String = widths
        .iter()
        .map(|w| format!("{w}%"))
        .collect::<Vec<_>>()
        .join(" ");
    let children: String = block
        .blocks()
        .filter_map(|b| render_block(doc, &b, patterns, base_dir))
        .collect();
    let mut out = format!("<div{cls}");
    append_attr(&mut out, "id", field_id(block, "id").as_deref());
    write!(
        out,
        " style=\"display:grid;grid-template-columns:{grid_cols};\">{children}</div>"
    )
    .expect("write to String");
    out
}

/// Render a `@block("list")` instance → `<ul>` (bullet, the default) or
/// `<ol class="wdoc-list-numbered">` (when `style = :numbered`). Its `li`
/// children render via [`render_li`]; the numbered class drives the
/// CSS-counter "1.1" sublist numbering in the bundled `wdoc-list` stylesheet.
pub(crate) fn render_list(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    let numbered = field_symbol(block, "style").as_deref() == Some("numbered");
    let mut classes: Vec<String> = Vec::new();
    if numbered {
        classes.push("wdoc-list-numbered".to_string());
    }
    classes.extend(field_utf8_list(block, "class"));
    let items: String = block
        .blocks()
        .filter(|b| b.kind() == "li")
        .map(|b| render_li(doc, &b, numbered, patterns, base_dir))
        .collect();
    list_html(numbered, &classes, field_id(block, "id").as_deref(), &items)
}

/// Emit `<ul|ol …>{inner}</ul|ol>` — `ol` when `numbered`.
fn list_html(numbered: bool, classes: &[String], id: Option<&str>, inner: &str) -> String {
    let tag = if numbered { "ol" } else { "ul" };
    let cls = classes_attr_from_names(classes);
    let mut out = format!("<{tag}{cls}");
    append_attr(&mut out, "id", id);
    write!(out, ">{inner}</{tag}>").expect("write to String");
    out
}

/// Render a single `li` → `<li>inline-text + optional sublist</li>`. The
/// item text runs through the inline-pattern engine (bold / italic / code /
/// links / icons / math). `numbered` is the enclosing list's style, so an
/// `li`-under-`li` sublist keeps the parent's numbering (a numbered list
/// nests as "1.1"); a nested `list` block instead sets its own style.
pub(crate) fn render_li(
    doc: &Document,
    block: &Block<'_>,
    numbered: bool,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    let cls = class_attr(block);
    let mut out = format!("<li{cls}");
    append_attr(&mut out, "id", field_id(block, "id").as_deref());
    out.push('>');
    // `@inline(0) text` arrives as the block's label, not a named field.
    out.push_str(&patterns.render(doc, &label_string(block).unwrap_or_default()));
    // A sublist built from nested `li`s, wrapped in a list of the same
    // style (so numbered sublists count as "1.1").
    let sub_items: String = block
        .blocks()
        .filter(|b| b.kind() == "li")
        .map(|b| render_li(doc, &b, numbered, patterns, base_dir))
        .collect();
    if !sub_items.is_empty() {
        let mut classes: Vec<String> = Vec::new();
        if numbered {
            classes.push("wdoc-list-numbered".to_string());
        }
        out.push_str(&list_html(numbered, &classes, None, &sub_items));
    }
    // A nested `list` block carries its own bullet/numbered style.
    for b in block.blocks().filter(|b| b.kind() == "list") {
        out.push_str(&render_list(doc, &b, patterns, base_dir));
    }
    out.push_str("</li>");
    out
}

/// Render a `@block("table")` instance. Two authoring forms:
///
/// - **Computed** — a `rows` value field (a list of cell-lists, e.g.
///   `map`ped from data) plus an optional `header` row. Taken when a
///   `rows` field is present, so a component/repeater can feed a table.
/// - **Pipe rows** — WCL's pipe-table syntax (`rows: | a | b |`), read
///   via `Block::tables()`; the first row is the header.
///
/// Either way each cell is rendered by `cell_to_html`, so utf8 cells pick
/// up inline patterns and other scalars stringify.
pub(crate) fn render_table(doc: &Document, block: &Block<'_>, patterns: &InlinePatterns) -> String {
    let classes_for = |block: &Block<'_>| -> Vec<String> {
        let mut classes: Vec<String> = vec!["wdoc-table".to_string()];
        classes.extend(field_utf8_list(block, "class"));
        classes
    };

    // Computed-rows form: `rows = <list of cell-lists>` (+ optional
    // `header`). Reads the field on the passed-in Block view, so a value
    // fed from a component slot / repeater binding resolves here.
    if let Some(Value::List(body_rows)) = computed_field(block, "rows") {
        let to_cells = |row: &Value| -> Vec<String> {
            match row {
                Value::List(cells) => cells
                    .iter()
                    .map(|c| cell_to_html(doc, patterns, c))
                    .collect(),
                // A non-list row degrades to a single cell rather than vanishing.
                other => vec![cell_to_html(doc, patterns, other)],
            }
        };
        let header: Vec<String> = match computed_field(block, "header") {
            Some(Value::List(cells)) => cells
                .iter()
                .map(|c| cell_to_html(doc, patterns, c))
                .collect(),
            _ => Vec::new(),
        };
        let body: Vec<Vec<String>> = body_rows.iter().map(to_cells).collect();
        if header.is_empty() && body.is_empty() {
            return String::new();
        }
        return table_html(
            field_id(block, "id").as_deref(),
            &classes_for(block),
            &header,
            &body,
        );
    }

    // Collect every pipe-row in source order. A `table` normally holds
    // a single `rows:` table; if several are present we concatenate.
    let mut rows: Vec<Vec<String>> = Vec::new();
    for table in block.tables() {
        for row in table.rows() {
            let Ok(values) = row.values() else {
                // A row whose cells fail to evaluate is skipped rather
                // than aborting the whole table.
                continue;
            };
            rows.push(
                values
                    .iter()
                    .map(|v| cell_to_html(doc, patterns, v))
                    .collect(),
            );
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let header = &rows[0];
    let body = &rows[1..];
    table_html(
        field_id(block, "id").as_deref(),
        &classes_for(block),
        header,
        body,
    )
}

/// Render a single table cell to inner HTML. utf8 cells flow through
/// the inline-pattern engine (bold / italic / code / links); every
/// other value kind is stringified via `Value`'s `Display` and
/// HTML-escaped.
pub(crate) fn cell_to_html(doc: &Document, patterns: &InlinePatterns, value: &Value) -> String {
    match value {
        Value::Utf8(s) | Value::Ascii(s) => patterns.render(doc, s),
        other => escape_html(&other.to_string()),
    }
}

/// Shared `<table>` builder. `header` and `body` cells are already
/// rendered inner HTML (not escaped again here). An empty `header`
/// omits the `<thead>` entirely so the lowering path can emit a
/// header-less table.
pub(crate) fn table_html(
    id: Option<&str>,
    classes: &[String],
    header: &[String],
    body: &[Vec<String>],
) -> String {
    let cls = classes_attr_from_names(classes);
    let mut out = format!("<table{cls}");
    append_attr(&mut out, "id", id);
    out.push('>');
    if !header.is_empty() {
        out.push_str("<thead><tr>");
        for cell in header {
            write!(out, "<th>{cell}</th>").expect("write to String");
        }
        out.push_str("</tr></thead>");
    }
    if !body.is_empty() {
        out.push_str("<tbody>");
        for row in body {
            out.push_str("<tr>");
            for cell in row {
                write!(out, "<td>{cell}</td>").expect("write to String");
            }
            out.push_str("</tr>");
        }
        out.push_str("</tbody>");
    }
    out.push_str("</table>");
    out
}

/// Render an `Html::Icon { name, class? }` by resolving the
/// name against the icon registry (which records it for the shared
/// sprite). A miss renders nothing.
pub(crate) fn render_icon_fundamental(
    map: &BTreeMap<String, Value>,
    icons: &IconRegistry,
) -> String {
    let Some(name) = map_utf8(map, "name") else {
        return String::new();
    };
    let classes = map_utf8_list(map, "class");
    icons.resolve_html_icon(&name, &classes).unwrap_or_default()
}

/// Render an `Html::Inline { text }` by running the inline-
/// pattern engine (bold / italic / link / icon) over `text`. The Rust
/// regex engine stays the leaf; the `<p>` / `<span>` wrappers around it
/// are emitted by the WCL `text` lower (`lib/text.wcl`).
pub(crate) fn render_inline_fundamental(
    doc: &Document,
    map: &BTreeMap<String, Value>,
    patterns: &InlinePatterns,
) -> String {
    let text = map_utf8(map, "text").unwrap_or_default();
    patterns.render(doc, &text)
}

/// Render a `markdown_source` block: lower its body to a Markdown string (via
/// the Markdown backend's emitter, so the output matches `wcl wdoc build --type markdown`)
/// and present it in a highlighted `code` block, mirroring the WCL `code`
/// lower's `<pre class="code-block"><code class="language-markdown">…`.
fn render_markdown_source(
    doc: &Document,
    block: &Block<'_>,
    patterns: &InlinePatterns,
    base_dir: Option<&Path>,
) -> String {
    let children: Vec<Block<'_>> = block.blocks().collect();
    let out_dir = patterns.output_dir();
    // Stem for any SVGs the body's Markdown writes — set it to the previewed
    // page's name so `![](_wdoc/…)` refs match the real Markdown output.
    let stem = field_id(block, "id").unwrap_or_else(|| "markdown_source".to_string());

    let md = crate::markdown::emit::body_to_markdown(
        doc, &children, &stem, patterns, base_dir, &out_dir,
    );
    let body = match md {
        Ok(s) => highlight::highlight_html(s.trim_end(), "markdown", false),
        // Surface a lowering failure in the preview rather than failing the
        // whole build — the block is a documentation aid, not load-bearing.
        Err(_) => escape_html("markdown_source: failed to render body to Markdown"),
    };
    format!(
        "<pre class=\"code-block\"><code class=\"{}\">{body}</code></pre>",
        crate::blocks::highlight::language_class("markdown"),
    )
}

/// Render an `Html::Highlighted { source, language }` to the
/// syntect-produced `<span class="tok-…">` token runs (the code body, no
/// wrapper). The WCL `code` lower wraps it in `<pre><code class="language-…">`.
pub(crate) fn render_highlighted_fundamental(map: &BTreeMap<String, Value>) -> String {
    let source = map_utf8(map, "source").unwrap_or_default();
    let language = map_utf8(map, "language").unwrap_or_default();
    // Code blocks render as the book code-card with a line-number gutter;
    // each line is wrapped in `<span class="code-line">` for the counter.
    highlight::highlight_html(&source, &language, true)
}

/// Render a paragraph's inline content, applying the site's
/// inline-markup patterns.
pub(crate) fn render_paragraph_payload(
    doc: &Document,
    map: &BTreeMap<String, Value>,
    patterns: &InlinePatterns,
) -> String {
    let cls = class_attr_from_map(map);
    let spans = map_utf8_list(map, "spans");
    // Spans run through the inline-pattern engine (which html-escapes
    // literal text), so links / bold / code work in headings and callout
    // titles — the `Paragraph` fundamental's documented contract.
    let inner: String = spans
        .iter()
        .map(|s| format!("<span>{}</span>", patterns.render(doc, s)))
        .collect();
    let mut out = format!("<p{cls}");
    append_attr(&mut out, "id", map_id(map, "id").as_deref());
    write!(out, ">{inner}</p>").expect("write to String");
    out
}

/// Render an `Html::Table` variant produced by a custom
/// block's `lower`. `header` is the (optional) heading row and `rows`
/// is `list<list<utf8>>` of body rows. Cells are plain escaped text
/// on this path (no inline patterns), mirroring `Paragraph`'s spans.
pub(crate) fn render_table_payload(map: &BTreeMap<String, Value>) -> String {
    let mut classes: Vec<String> = vec!["wdoc-table".to_string()];
    classes.extend(map_utf8_list(map, "class"));
    let header: Vec<String> = map_utf8_list(map, "header")
        .iter()
        .map(|s| escape_html(s))
        .collect();
    let body: Vec<Vec<String>> = match map.get("rows") {
        Some(Value::List(rows)) => rows
            .iter()
            .map(|row| match row {
                Value::List(cells) => cells
                    .iter()
                    .filter_map(value_as_str)
                    .map(|s| escape_html(&s))
                    .collect(),
                _ => Vec::new(),
            })
            .collect(),
        _ => Vec::new(),
    };
    table_html(map_id(map, "id").as_deref(), &classes, &header, &body)
}

/// The HTML elements that take no content and have no end tag.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Render an `Html::Element` — `<tag id class attrs>…</tag>`
/// with its `children` rendered recursively as fundamentals. Powers
/// template layout (header / nav / main / a / …).
pub(crate) fn render_element_payload(
    doc: &Document,
    map: &BTreeMap<String, Value>,
    depth: usize,
    patterns: &InlinePatterns,
    block_renderer: Option<&BlockRenderer<'_>>,
) -> String {
    let tag = map_utf8(map, "tag").unwrap_or_else(|| "div".to_string());
    // Only allow letters, digits and the `-` of a custom element, so a stray
    // value can't inject markup; fall back to `div` otherwise.
    let tag = if tag.starts_with(|c: char| c.is_ascii_alphabetic())
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        tag
    } else {
        "div".to_string()
    };
    let cls = class_attr_from_map(map);
    let mut out = format!("<{tag}{cls}");
    append_attr(&mut out, "id", map_id(map, "id").as_deref());
    // `attrs` is a list of `[name, value]` pairs.
    if let Some(Value::List(attrs)) = map.get("attrs") {
        for a in attrs.iter() {
            if let Value::List(pair) = a
                && let (Some(name), Some(value)) = (
                    pair.first().and_then(value_as_str),
                    pair.get(1).and_then(value_as_str),
                )
            {
                // Escaping protects the value but not the name: a space or
                // `>` in it would open new markup, so a bad name is dropped.
                if !is_valid_attr_name(&name) {
                    patterns.warnings().record(format!(
                        "element <{tag}> attribute name '{name}' is invalid and was dropped \
                         (names use only A-Z, a-z, 0-9, _, : and -)"
                    ));
                    continue;
                }
                // URL-valued attributes get the same scheme allowlist as links.
                let url_use = match name.to_ascii_lowercase().as_str() {
                    "href" | "xlink:href" | "action" | "formaction" => Some(UrlUse::Link),
                    "src" | "poster" => Some(UrlUse::Image),
                    _ => None,
                };
                if let Some(url_use) = url_use
                    && !url_allowed(&value, url_use)
                {
                    patterns.warnings().record(disallowed_url_warning(
                        &format!("element <{tag}> {name}"),
                        &value,
                    ));
                    continue;
                }
                append_attr(&mut out, &name, Some(&value));
            }
        }
    }
    out.push('>');
    // A browser reads `</br>` as a second `<br>`, so these have no end tag.
    if VOID_TAGS.contains(&tag.as_str()) {
        return out;
    }
    if let Some(Value::List(children)) = map.get("children") {
        for child in children.iter() {
            out.push_str(&render_html_variant_with_blocks(
                doc,
                child,
                depth + 1,
                patterns,
                block_renderer,
            ));
        }
    }
    write!(out, "</{tag}>").expect("write to String");
    out
}

/// Render an `Html::Raw` — pre-rendered HTML embedded
/// verbatim (NOT escaped). Used to splice already-rendered content
/// (e.g. a page's body) into a template.
pub(crate) fn render_raw_payload(map: &BTreeMap<String, Value>) -> String {
    map_utf8(map, "html").unwrap_or_default()
}

// ── Resolution helpers (block-side) ───────────────────────────────
