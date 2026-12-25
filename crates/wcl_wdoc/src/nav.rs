//! Site navigation: the `nav` blocks of a `site`, read once and handed to
//! templates and to the PDF writer as one tree.

use std::collections::BTreeMap;

use wcl_lang::{Block, Value};

use crate::build::{SiteSpec, page_name};
use crate::inline::InlinePatterns;
use crate::pages::page_title;
use crate::render::{
    MAX_LOWER_DEPTH, expand_generator, field_id, field_symbol, field_utf8, is_generator,
    label_string, value_as_string,
};
use crate::routes::page_href;

/// The nav every template reads first. A site that declares none gets one
/// entry per page.
const MAIN: &str = "main";

/// One entry of a nav, with its label resolved.
pub(crate) struct NavNode {
    /// The authored label, else the linked page's title.
    pub label: String,
    /// The page this entry links to.
    pub page: Option<String>,
    /// A raw URL, for an entry that links to no page.
    pub href: Option<String>,
    /// The icon name (`set.name`) to draw beside the label.
    pub icon: Option<String>,
    /// The entries below this one.
    pub children: Vec<NavNode>,
}

/// Every nav of one site, by name.
pub(crate) struct SiteNavs {
    /// The declared navs in source order, or the generated main one.
    navs: Vec<(String, Vec<NavNode>)>,
    /// Whether the site declares its own main nav.
    pub declares_main: bool,
}

impl SiteNavs {
    /// Read the navs of `spec`. An entry that names no page of the site, or
    /// that shows nothing at all, is an error.
    pub(crate) fn read(spec: &SiteSpec<'_>) -> Result<Self, String> {
        let titles: BTreeMap<String, String> = spec
            .pages
            .iter()
            .filter_map(|p| Some((page_name(p)?, page_title(p))))
            .collect();
        let mut navs: Vec<(String, Vec<NavNode>)> = Vec::new();
        for block in spec.block.iter().flat_map(Block::blocks) {
            if block.kind() != "nav" {
                continue;
            }
            let name = label_string(&block).unwrap_or_else(|| MAIN.to_string());
            if navs.iter().any(|(n, _)| *n == name) {
                return Err(format!("the site declares nav \"{name}\" twice"));
            }
            let nodes = Reader {
                nav: &name,
                titles: &titles,
            }
            .entries(&block)?;
            navs.push((name, nodes));
        }
        let declares_main = navs.iter().any(|(n, _)| n == MAIN);
        if !declares_main {
            let pages = spec.pages.iter().filter_map(page_name);
            let nodes = pages.map(|p| page_node(&titles, p)).collect();
            navs.push((MAIN.to_string(), nodes));
        }
        Ok(Self {
            navs,
            declares_main,
        })
    }

    /// The entries of the main nav.
    pub(crate) fn main(&self) -> &[NavNode] {
        self.navs
            .iter()
            .find(|(n, _)| n == MAIN)
            .map(|(_, nodes)| nodes.as_slice())
            .unwrap_or_default()
    }

    /// The main nav as `list<NavEntry>`, and every nav as `list<Navigation>`.
    /// `pages` is the site's `list<PageRef>`. An icon that no icon set has is
    /// left out of the entry, with a warning.
    pub(crate) fn to_values(&self, pages: &Value, patterns: &InlinePatterns) -> (Value, Value) {
        let mut main = Value::list(Vec::new());
        let navs = self
            .navs
            .iter()
            .map(|(name, nodes)| {
                let entries = entries_value(nodes, pages, patterns);
                if name == MAIN {
                    main = entries.clone();
                }
                let fields = BTreeMap::from([
                    ("name".to_string(), Value::Symbol(name.clone())),
                    ("entries".to_string(), entries),
                ]);
                Value::record(vec!["Navigation".to_string()], fields)
            })
            .collect();
        (main, Value::list(navs))
    }
}

/// Reads the entries of one nav block.
struct Reader<'a> {
    /// The nav's name, for an error message.
    nav: &'a str,
    /// Page name → title, for every page of the site.
    titles: &'a BTreeMap<String, String>,
}

impl Reader<'_> {
    /// The entries inside `block`: its `pages`, then its nested `item`s. A
    /// `wdoc_repeater` gives the entries of every element.
    fn entries(&self, block: &Block<'_>) -> Result<Vec<NavNode>, String> {
        let mut out = Vec::new();
        if let Some(Value::List(pages)) = block
            .field("pages")
            .and_then(|field| field.value().ok().cloned())
        {
            for page in pages.iter().filter_map(|v| value_as_string(v.clone())) {
                self.check_page(&page)?;
                out.push(page_node(self.titles, page));
            }
        }
        for child in block.blocks() {
            self.push(&child, &mut out)?;
        }
        Ok(out)
    }

    /// Append what one child block of a nav gives.
    fn push(&self, block: &Block<'_>, out: &mut Vec<NavNode>) -> Result<(), String> {
        match block.kind() {
            "item" => {
                let page = field_id(block, "page").or_else(|| field_symbol(block, "page"));
                if let Some(page) = &page {
                    self.check_page(page)?;
                }
                let href = field_utf8(block, "href");
                let label = label_string(block)
                    .or_else(|| page.as_ref().and_then(|p| self.titles.get(p).cloned()))
                    .or_else(|| href.clone())
                    .ok_or_else(|| {
                        format!(
                            "an item of nav \"{}\" needs a label, a `page` or a `href`",
                            self.nav
                        )
                    })?;
                out.push(NavNode {
                    label,
                    page,
                    href,
                    icon: field_utf8(block, "icon"),
                    children: self.entries(block)?,
                });
            }
            kind if is_generator(kind) && block.binding_scope_depth() <= MAX_LOWER_DEPTH => {
                for child in expand_generator(block) {
                    self.push(&child, out)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Fail when the site has no page called `page`.
    fn check_page(&self, page: &str) -> Result<(), String> {
        if self.titles.contains_key(page) {
            return Ok(());
        }
        Err(format!(
            "nav \"{}\" links to unknown page \"{page}\"",
            self.nav
        ))
    }
}

/// An entry for `page` under its own title.
fn page_node(titles: &BTreeMap<String, String>, page: String) -> NavNode {
    NavNode {
        label: titles.get(&page).cloned().unwrap_or_default(),
        page: Some(page),
        href: None,
        icon: None,
        children: Vec::new(),
    }
}

/// `nodes` as `list<NavEntry>`.
fn entries_value(nodes: &[NavNode], pages: &Value, patterns: &InlinePatterns) -> Value {
    Value::list(
        nodes
            .iter()
            .map(|node| {
                let page = node
                    .page
                    .as_deref()
                    .map(|name| crate::pages::find_page(pages, name));
                let href = match (&node.page, &node.href) {
                    (Some(page), _) => page_href(page),
                    (None, Some(href)) => href.clone(),
                    (None, None) => String::new(),
                };
                let icon = node.icon.clone().filter(|name| {
                    let known = patterns.icons().resolve_html_icon(name, &[]).is_some();
                    if !known {
                        patterns.warnings().record(format!(
                            "nav item \"{}\": no icon set has an icon \"{name}\"",
                            node.label
                        ));
                    }
                    known
                });
                let fields = BTreeMap::from([
                    ("label".to_string(), Value::Utf8(node.label.clone())),
                    ("href".to_string(), Value::Utf8(href)),
                    ("page".to_string(), page.unwrap_or(Value::None)),
                    ("icon".to_string(), Value::Utf8(icon.unwrap_or_default())),
                    (
                        "children".to_string(),
                        entries_value(&node.children, pages, patterns),
                    ),
                ]);
                Value::record(vec!["NavEntry".to_string()], fields)
            })
            .collect(),
    )
}
