//! What surrounds a page's body: the `<head>`, the shared stylesheets, and
//! templates that return the whole page.

use std::fs;

use tempfile::TempDir;
use wcl_wdoc::build;

/// Build `body` below the wdoc import into `out/`.
fn site(body: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    fs::write(&file, format!("import <wdoc.wcl>\n{body}")).unwrap();
    build(&file, &dir.path().join("out"), None).unwrap_or_else(|e| panic!("{}", e.render_plain()));
    dir
}

fn read(dir: &TempDir, file: &str) -> String {
    fs::read_to_string(dir.path().join("out").join(file)).unwrap()
}

#[test]
fn pages_link_the_shared_stylesheets_in_cascade_order() {
    let dir = site(
        r#"
site { default_template = :custom  lang = "en" }
style extra { rules = css { ".extra" { color = :red } } }
stylesheet {
  rules = css {
    ".own" { color = :blue }
  }
}
template custom {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> flatten([
    wdoc_part_webpage_css(), [css_style(:extra), css_style(:extra)], slot(c, :content),
  ])
}
page index { p "Hi" { class = ["own", "extra"] } }
page "deep/two" { p "Hi" }
"#,
    );
    let index = read(&dir, "index.html");
    let links: Vec<&str> = index
        .split("rel=\"stylesheet\" href=\"")
        .skip(1)
        .map(|rest| rest.split("?v=").next().unwrap())
        .collect();
    assert_eq!(
        links,
        [
            "_wdoc/wdoc.css",
            "_wdoc/style-webpage_css.css",
            "_wdoc/site.css",
            "_wdoc/style-extra.css"
        ]
    );
    assert!(!index.contains("<style"), "{index}");
    assert!(index.contains("<html lang=\"en\">"), "{index}");
    assert!(read(&dir, "deep/two.html").contains("href=\"../_wdoc/wdoc.css?v="));
    // A URL in a stylesheet counts from the stylesheet.
    let shared = read(&dir, "_wdoc/wdoc.css");
    assert!(
        shared.contains("url('../_wdoc/SourceSerif4-Regular.woff2')"),
        "{shared}"
    );
    assert!(read(&dir, "_wdoc/site.css").contains(".own { color: blue; }"));
    assert!(read(&dir, "_wdoc/style-extra.css").contains(".extra { color: red; }"));
}

#[test]
fn a_template_that_returns_html_is_the_whole_page() {
    let dir = site(
        r#"
site { title = "Site"  default_template = :whole  lang = "fr"  scripts = ["app.js"] }
style extra { rules = css { ".extra" { color = :red } } }
template whole {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    ...css_style(:extra)
    html {
      lang = c.lang
      head { ...wdoc_part_head(c) }
      body { class = "mine"; main { ...slot(c, :content) } }
    }
  }
}
page index {
  title = "Home"
  p "Hi"
  diagram { width = 10  height = 10  pan_zoom = true }
}
"#,
    );
    let index = read(&dir, "index.html");
    assert!(
        index.starts_with(
            "<!DOCTYPE html>\n<html lang=\"fr\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Home — Site</title>\
             <link rel=\"icon\" type=\"image/svg+xml\" href=\"_wdoc/favicon.svg\">\
             <link rel=\"stylesheet\" href=\"_wdoc/wdoc.css?v="
        ),
        "{index}"
    );
    assert!(index.contains("style-extra.css"), "{index}");
    assert!(
        index.contains("<script src=\"app.js\" defer></script></head><body class=\"mine\">"),
        "{index}"
    );
    assert!(
        index
            .trim_end()
            .ends_with("diagram-pan-zoom.js\" defer></script>\n</body></html>"),
        "{index}"
    );
    assert_eq!(index.matches("<html").count(), 1);
}

#[test]
fn a_whole_page_with_no_wdoc_head_links_only_what_it_uses() {
    let dir = site(
        r#"
site { default_template = :bare }
style extra { rules = css { ".extra" { color = :red } } }
template bare {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    html {
      head { title "Mine" }
      body { ...css_style(:extra); ...slot(c, :content) }
    }
  }
}
page index { p "Hi" }
"#,
    );
    let index = read(&dir, "index.html");
    assert!(
        index.contains(
            "<head><title>Mine</title><link rel=\"stylesheet\" href=\"_wdoc/style-extra.css?v="
        ),
        "{index}"
    );
    assert!(!index.contains("wdoc.css"), "{index}");
}
