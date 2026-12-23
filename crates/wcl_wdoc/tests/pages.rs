//! Pages as data: page kinds derived from `Page`, `site_pages`, and the
//! `PageRef`s a template lists.

use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use wcl_wdoc::{BuildOptions, PageSize, RebuildOutcome, build, build_incremental, markdown, pdf};

const MAIN: &str = r#"
import <wdoc.wcl>
import "./posts/*.wcl"
@block("post")
type Post extends Page {
  @default(:post) template: symbol
  date: utf8
  @default([]) tags: list<utf8>
}
let posts = sort_by(site_pages(:post), fn(p: PageRef) -> utf8 p.data.date)
template post {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    h1 c.page.title
    time c.page.data.date
    let older = page_before(posts, c.page)
    let newer = page_after(posts, c.page)
    if older != none { a older.title { rel = :prev; href = older.href } }
    if newer != none { a newer.title { rel = :next; href = newer.href } }
    ...slot(c, :content)
  }
}
template plain {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    for p in pages_of(c.pages, :post) { b p.title }
    i len(c.pages)
    ...slot(c, :content)
  }
}
site { default_template = :plain }
page index {
  wdoc_repeater { 
    each = reverse(posts)
    as = :p
    p $"${p.data.date} [${p.title}](${p.name})"
  }
}
wdoc_repeater {
  each = page_terms(posts, fn(p: PageRef) -> list<utf8> p.data.tags)
  as = :t
  page $"tags/${t.name}" {
    wdoc_repeater {
      each = t.pages
      as = :p
      p $"[${p.title}](${p.name})"
    }
  }
}
"#;

/// The blog above with three posts, in its own folder.
fn blog() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    fs::write(&file, MAIN).unwrap();
    fs::create_dir(dir.path().join("posts")).unwrap();
    for (name, date, tags, head) in [
        ("one", "2026-01-01", "[\"a\", \"b\"]", "h1 \"One\""),
        (
            "two",
            "2026-02-01",
            "[\"b\"]",
            "title = \"Two\"\n  p \"Second\"",
        ),
        ("three", "2026-03-01", "[]", "p \"Three\""),
    ] {
        let source = format!(
            "post \"blog/{name}\" {{\n  date = \"{date}\"\n  tags = {tags}\n  {head}\n}}\n"
        );
        fs::write(dir.path().join(format!("posts/{name}.wcl")), source).unwrap();
    }
    (dir, file)
}

/// The `<body>` of a built page, on one line.
fn body(dir: &TempDir, page: &str) -> String {
    let html = fs::read_to_string(dir.path().join("out").join(page)).unwrap();
    html[html.find("<body").unwrap()..].replace('\n', "")
}

#[test]
fn a_page_kind_brings_its_template_and_its_fields() {
    let (dir, file) = blog();
    let pages = build(&file, &dir.path().join("out"), None).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(pages, 6);
    let two = body(&dir, "blog/two.html");
    assert!(
        two.contains(
            "<h1>Two</h1><time>2026-02-01</time>\
             <a rel=\"prev\" href=\"../blog/one.html\">One</a>\
             <a rel=\"next\" href=\"../blog/three.html\">blog/three</a>"
        ),
        "{two}"
    );
    assert!(!body(&dir, "blog/three.html").contains("rel=\"next\""));
}

#[test]
fn pages_are_listed_by_their_data() {
    let (dir, file) = blog();
    build(&file, &dir.path().join("out"), None).unwrap_or_else(|e| panic!("{e:?}"));
    let index = body(&dir, "index.html");
    let at = |s: &str| index.find(s).unwrap_or_else(|| panic!("no {s} in {index}"));
    assert!(at("2026-03-01") < at("2026-02-01") && at("2026-02-01") < at("2026-01-01"));
    // `c.pages` has the generated tag pages too; `site_pages` does not.
    assert!(index.contains("<i>6</i>"), "{index}");
    assert!(index.contains("<b>One</b>"), "{index}");
    let tag = body(&dir, "tags/b.html");
    assert!(
        tag.contains(">One</a>") && tag.contains(">Two</a>"),
        "{tag}"
    );
    assert!(!body(&dir, "tags/a.html").contains(">Two</a>"));
}

#[test]
fn the_other_targets_render_page_kinds() {
    let (dir, file) = blog();
    let md = markdown(&file, &dir.path().join("md"), None).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(md.count, 6);
    pdf(&file, &dir.path().join("pdf"), None, PageSize::A4).unwrap_or_else(|e| panic!("{e:?}"));
}

#[test]
fn site_pages_needs_a_page_kind() {
    let (dir, file) = blog();
    fs::write(&file, MAIN.replace("site_pages(:post)", "site_pages(:p)")).unwrap();
    let err = format!(
        "{:?}",
        build(&file, &dir.path().join("out"), None).unwrap_err()
    );
    assert!(err.contains("`:p` is not a page kind"), "{err}");
}

#[test]
fn a_changed_page_field_rebuilds_the_pages_that_list_it() {
    let (dir, file) = blog();
    let out = dir.path().join("out");
    build(&file, &out, None).unwrap_or_else(|e| panic!("{e:?}"));
    let post = dir.path().join("posts/two.wcl");
    let source = fs::read_to_string(&post).unwrap();
    let rebuild = |text: &str| {
        fs::write(&post, text).unwrap();
        build_incremental(
            &file,
            &out,
            None,
            &BuildOptions::default(),
            std::slice::from_ref(&post),
        )
        .unwrap_or_else(|e| panic!("{e:?}"))
        .outcome
    };
    // Content alone stays on its own page.
    let edited = source.replace(
        "title = \"Two\"\n  p \"Second\"",
        "title = \"Two\"\n  p \"More\"",
    );
    assert!(matches!(rebuild(&edited), RebuildOutcome::Targeted { .. }));
    let moved = edited.replace("2026-02-01", "2026-09-01");
    assert!(matches!(rebuild(&moved), RebuildOutcome::Full { .. }));
    assert!(body(&dir, "index.html").contains("2026-09-01"));
}
