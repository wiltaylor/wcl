//! Pages in folders: `page "blog/first"`, the links to and from it, and the
//! files it loads.

use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use wcl_wdoc::{build, markdown};

const DOC: &str = r#"
import <wdoc.wcl>
template shell {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    for p in c.pages { a p.name { href = p.href } }
    img { alt = "l"; src = "logo.png"; srcset = "a.png 1x, b.png 2x" }
    i { style = "background:url('bg.png')" }
    a { href = "./near.html" }
    ...slot(c, :content)
  }
}
site docs { root = true  default_template = :shell  stylesheets = ["dist/x.css"] }
site other { default_template = :shell }
page index {
  sites = [:docs]
  p "[first](blog/first#top)"
}
page "blog/first" {
  sites = [:docs]
  start = true
  p "[home](index) and [far](other:deep/er/one)"
}
page "deep/er/one" {
  sites = [:other]
  p "[back](docs:blog/first)"
}
"#;

/// Write `src` and return its folder and its path.
fn fixture(src: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    fs::write(&file, src).unwrap();
    (dir, file)
}

#[test]
fn urls_are_relative_to_the_page_that_carries_them() {
    let (dir, file) = fixture(DOC);
    let out = dir.path().join("out");
    build(&file, &out, None).unwrap_or_else(|e| panic!("{e:?}"));
    let first = fs::read_to_string(out.join("blog/first.html")).unwrap();
    for want in [
        "<a href=\"../blog/first.html\">blog/first</a>",
        "src=\"../logo.png\" srcset=\"../a.png 1x, ../b.png 2x\"",
        "../bg.png",
        "<a href=\"./near.html\">",
        "href=\"../index.html\">home</a>",
        "href=\"../other/deep/er/one.html\">far</a>",
        "href=\"../_wdoc/favicon.svg\"",
        "<link rel=\"stylesheet\" href=\"../dist/x.css\">",
    ] {
        assert!(first.contains(want), "missing {want} in\n{first}");
    }
    let one = fs::read_to_string(out.join("other/deep/er/one.html")).unwrap();
    assert!(
        one.contains("href=\"../../../blog/first.html\">back</a>"),
        "{one}"
    );
    // The start page is the landing page too, with that page's own URLs.
    let index = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(index.contains("href=\"index.html\">home</a>"), "{index}");
    assert!(index.contains("src=\"logo.png\""), "{index}");
}

#[test]
fn markdown_pages_go_in_folders_too() {
    let (dir, file) = fixture(DOC);
    let out = dir.path().join("md");
    markdown(&file, &out, None).unwrap_or_else(|e| panic!("{e:?}"));
    let read = |p: &str| fs::read_to_string(out.join(p)).unwrap();
    assert!(read("blog/first.md").contains("[home](../index.md)"));
    assert!(read("other/deep/er/one.md").contains("[back](../../../blog/first.md)"));
    assert!(read("index.md").contains("[far](other/deep/er/one.md)"));
}

#[test]
fn a_page_cannot_be_written_into_another_site() {
    let (dir, file) = fixture(
        "import <wdoc.wcl>\nsite docs { root = true }\nsite blog { }\n\
         page \"blog/x\" { sites = [:docs] }\npage y { sites = [:blog] }\n",
    );
    let err = build(&file, &dir.path().join("out"), None).unwrap_err();
    assert!(err.to_string().contains("rename one of them"), "{err}");
}
