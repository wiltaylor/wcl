//! The `nav` blocks of a site, as the built-in and an authored template read
//! them.

use std::fs;

use tempfile::TempDir;
use wcl_wdoc::{BuildError, BuildOptions, BuildReport, build_with_options};

/// Build `source` and hand the output folder's `index.html` to the caller.
fn build(source: &str) -> (Result<BuildReport, BuildError>, String) {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    fs::write(&file, format!("import <wdoc.wcl>\n{source}")).unwrap();
    let out = dir.path().join("out");
    let result = build_with_options(&file, &out, None, &BuildOptions::default());
    let html = fs::read_to_string(out.join("index.html")).unwrap_or_default();
    (result, html)
}

/// A template that prints every nav of the site as nested parentheses.
const DUMP: &str = r#"
let show = fn(c: TemplateCtx, entries: list<NavEntry>) -> utf8
  join(map(entries, fn(e: NavEntry) -> utf8
    format("({}|{}|{}{}{})", e.label, e.href, e.icon,
      if nav_current(c, e) { "|here" } else { "" }, show(c, e.children))), "")
template dump {
  slot content: content?
  render = fn(c: TemplateCtx) -> list<Html> html {
    p show(c, c.nav)
    i show(c, nav_entries(c, :extra))
    b join(map(nav_pages(c.nav), fn(p: PageRef) -> utf8 p.name), ",")
  }
}
page index { h1 "Home" }
page one { title = "First"  h1 "x" }
page "sub/two" { h1 "Second" }
"#;

#[test]
fn an_entry_takes_its_label_from_the_page_and_pages_is_short_for_items() {
    let (result, html) = build(&format!(
        r##"{DUMP}
let items = ["a", "b"]
site {{ default_template = :dump
  nav {{
    pages = [index]
    item "Group" {{
      icon  = "lucide.book"
      pages = [one, "sub/two"]
      item {{ href = "https://example.com" }}
    }}
    item {{ page = "sub/two" }}
  }}
  nav extra {{
    wdoc_repeater {{ each = items  as = :i
      item $"Item ${{i}}" {{ href = $"#${{i}}" }}
    }}
  }}
}}"##
    ));
    result.unwrap();
    assert!(
        html.contains(
            "<p>(Home|index.html||here)\
             (Group||lucide.book(First|one.html|)(Second|sub/two.html|)\
             (https://example.com|https://example.com|))\
             (Second|sub/two.html|)</p>"
        ),
        "{html}"
    );
    assert!(html.contains("<i>(Item a|#a|)(Item b|#b|)</i>"), "{html}");
    assert!(html.contains("<b>index,one,sub/two,sub/two</b>"), "{html}");
}

#[test]
fn a_site_without_a_main_nav_lists_its_pages() {
    let (result, html) = build(&format!(
        "{DUMP}\nsite {{ default_template = :dump\n nav extra {{ item \"X\" {{ page = one }} }} }}"
    ));
    result.unwrap();
    assert!(
        html.contains("(Home|index.html||here)(First|one.html|)(Second|sub/two.html|)"),
        "{html}"
    );
    assert!(html.contains("<i>(X|one.html|)</i>"), "{html}");
}

#[test]
fn an_empty_nav_shows_nothing() {
    let (result, html) = build(&format!(
        "{DUMP}\nsite {{ default_template = :dump\n nav {{}} }}"
    ));
    result.unwrap();
    assert!(html.contains("<p></p>"), "{html}");
}

#[test]
fn a_nav_that_cannot_work_is_an_error() {
    for (nav, message) in [
        ("nav {} nav main {}", "the site declares nav \"main\" twice"),
        (
            "nav { item { pages = [index] } }",
            "an item of nav \"main\" needs a label, a `page` or a `href`",
        ),
        (
            "nav { item \"A\" { pages = [index, nope] } }",
            "nav \"main\" links to unknown page \"nope\"",
        ),
    ] {
        let (result, _) = build(&format!(
            "{DUMP}\nsite {{ default_template = :dump\n {nav} }}"
        ));
        assert_eq!(result.unwrap_err().to_string(), message);
    }
}

#[test]
fn an_unknown_icon_is_a_warning() {
    let (result, html) = build(&format!(
        "{DUMP}\nsite {{ default_template = :dump\n nav {{ item \"A\" {{ page = one  icon = \"nope.x\" }} }} }}"
    ));
    assert_eq!(
        result.unwrap().warnings,
        ["nav item \"A\": no icon set has an icon \"nope.x\""]
    );
    assert!(html.contains("(A|one.html|)"), "{html}");
}
