//! Pages as data: what counts as a page, and the `PageRef` record a template
//! or a document reads about one.

use std::collections::BTreeMap;

use wcl_lang::{
    Block, BuiltinFn, Caller, DeclName as _, Document, Environment, FromValue as _, Value,
};

use crate::html::authored_block_value;
use crate::render::{field_symbol, field_utf8, label_string};
use crate::routes::page_href;

/// The interface every page kind descends from: `Page`, and each type an
/// author derives from it.
const PAGE_INTERFACE: &str = "wdoc.SitePage";

/// Whether `block` is a page: a `page`, or a block of a type that extends
/// `Page`.
pub(crate) fn is_page(block: &Block<'_>) -> bool {
    block.kind() == "page"
        || block
            .schema()
            .is_some_and(|schema| schema.is_descendant_of(PAGE_INTERFACE))
}

/// The name a page is shown under: its `title`, else its first top-level
/// heading, else its first heading of any level, else its page name.
pub(crate) fn page_title(page: &Block<'_>) -> String {
    field_utf8(page, "title")
        .filter(|title| !title.is_empty())
        .or_else(|| heading_title(page))
        .or_else(|| {
            page.blocks()
                .find(|b| matches!(b.kind(), "h2" | "h3" | "h4" | "h5" | "h6"))
                .and_then(|b| label_string(&b))
                .filter(|title| !title.is_empty())
        })
        .or_else(|| label_string(page))
        .unwrap_or_default()
}

/// A page's first authored top-level heading, used anywhere a human-facing
/// title is needed without rendering and then searching HTML. Both `h1` and
/// `chapter_header` carry their title in the inline label.
pub(crate) fn heading_title(page: &Block<'_>) -> Option<String> {
    page.blocks()
        .find(|b| matches!(b.kind(), "h1" | "chapter_header"))
        .and_then(|b| label_string(&b))
        .filter(|title| !title.is_empty())
}

/// The template `page` names: its own `template`, else the `@default` its page
/// type gives the field. `None` leaves the choice to the site.
pub(crate) fn page_template(page: &Block<'_>) -> Option<String> {
    field_symbol(page, "template").or_else(|| type_template(page))
}

/// The template the type of `page` brings along.
pub(crate) fn type_template(page: &Block<'_>) -> Option<String> {
    match page
        .schema()?
        .effective_field("template")?
        .default_value()?
    {
        Value::Symbol(name) => Some(name),
        _ => None,
    }
}

/// The `PageRef` record for `page`.
pub(crate) fn page_ref(page: &Block<'_>) -> Value {
    let name = label_string(page).unwrap_or_default();
    let fields = BTreeMap::from([
        ("href".to_string(), Value::Utf8(page_href(&name))),
        ("name".to_string(), Value::Utf8(name)),
        ("title".to_string(), Value::Utf8(page_title(page))),
        ("kind".to_string(), Value::Symbol(page.kind().to_string())),
        ("data".to_string(), authored_block_value(page)),
    ]);
    Value::record(vec!["PageRef".to_string()], fields)
}

/// The `PageRef` of the page called `name` in the list `pages`; `none` when no
/// page has that name, as in a collection template, which has no one page.
pub(crate) fn find_page(pages: &Value, name: &str) -> Value {
    let Value::List(pages) = pages else {
        return Value::None;
    };
    pages
        .iter()
        .find(|page| {
            matches!(page, Value::Record { fields, .. }
                if matches!(fields.get("name"), Some(Value::Utf8(n)) if n == name))
        })
        .cloned()
        .unwrap_or(Value::None)
}

/// Install the `site_pages(kind)` builtin into a wdoc environment.
pub(crate) fn register(env: &mut Environment) {
    env.add_builtin(
        "site_pages",
        BuiltinFn::hof(1, site_pages)
            .doc(
                "Every page the document writes out as a block, in document order, whose kind is \
                 `kind` or is derived from it: `:page` is all of them. A page that a \
                 `wdoc_repeater` generates is not in the list, so a repeater can read the list to \
                 generate pages. Inside a template, `c.pages` has the generated ones too.",
            )
            .param(
                "kind",
                "symbol",
                "The page kind, such as `:page` or `:post`.",
            )
            .returns("list<PageRef>", "One `PageRef` per page."),
    );
}

/// The body of `site_pages`.
fn site_pages(caller: &mut dyn Caller, args: &[Value]) -> Result<Value, String> {
    let kind = String::from_value(&args[0]).or_else(|_| match &args[0] {
        Value::Symbol(s) | Value::Identifier(s) => Ok(s.clone()),
        other => Err(format!(
            "a page kind is a symbol, got {}",
            other.type_name()
        )),
    })?;
    let doc = caller
        .document()
        .ok_or("site_pages needs a document to read")?;
    let wanted = doc
        .block_schema(&kind)
        .filter(|decl| decl.is_descendant_of(PAGE_INTERFACE))
        .ok_or_else(|| {
            format!(
                "`:{kind}` is not a page kind; a page kind is a block whose type extends `Page`"
            )
        })?
        .full_name();
    Ok(Value::list(pages_of(doc, &wanted)))
}

/// The `PageRef`s of the authored pages whose type is `wanted` or a
/// descendant.
fn pages_of(doc: &Document, wanted: &str) -> Vec<Value> {
    doc.blocks()
        .filter(|block| {
            block
                .schema()
                .is_some_and(|s| s.full_name() == wanted || s.is_descendant_of(wanted))
        })
        .map(|block| page_ref(&block))
        .collect()
}
