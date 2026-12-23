//! Kits: a design in a folder of its own, which a site selects.

use std::path::Path;

use tempfile::TempDir;
use wcl_wdoc::build;

#[path = "support/page.rs"]
mod page;
use page::read_page;

const KIT: &str = r##"
import <wdoc.wcl>

kit acme {
  default_template = :acme
  theme            = :acme
  theme_toggle     = true
  stylesheets      = ["static/acme.css"]
  assets           = ["static"]
  output "robots.txt" { render = fn(c: SiteCtx) -> utf8 "kit robots" }
  output "kit.txt"    { render = fn(c: SiteCtx) -> utf8 c.title }
}

theme acme { extends = :nord  palette dark { bg = "#010203" } }

let acme_footer = fn(c: TemplateCtx) -> list<Html> html { footer "acme footer" }

template acme {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html {
    ...css_style(:acme_css)
    main { class = "acme-main"; ...slot(c, :content) }
    ...wdoc_part_theme_toggle(c.theme_toggle)
    ...acme_footer(c)
  }
}

template webpage {
  slot content: content
  render = fn(c: TemplateCtx) -> list<Html> html { p "this is of the kit"; ...slot(c, :content) }
}

style "acme_css" { rules = css { ".acme-main" { color = "#0a0b0c" } } }
stylesheet { rules = css { ".acme-extra" { color = "#0d0e0f" } } }
"##;

/// A folder with the kit in `kits/acme` and `main` as the document.
fn site(main: &str) -> TempDir {
    let tmp = TempDir::new().expect("tempdir");
    let kit = tmp.path().join("kits/acme");
    std::fs::create_dir_all(kit.join("static")).expect("mkdir");
    std::fs::write(kit.join("kit.wcl"), KIT).expect("write kit");
    std::fs::write(kit.join("static/acme.css"), "/* kit */").expect("write css");
    std::fs::write(kit.join("static/logo.txt"), "kit logo").expect("write logo");
    std::fs::write(
        tmp.path().join("main.wcl"),
        format!("import <wdoc.wcl>\nimport \"./kits/acme/kit.wcl\"\n{main}"),
    )
    .expect("write main");
    tmp
}

fn build_ok(dir: &TempDir) -> std::path::PathBuf {
    let out = dir.path().join("out");
    build(&dir.path().join("main.wcl"), &out, None).unwrap_or_else(|e| panic!("build: {e}"));
    out
}

fn build_err(main: &str) -> String {
    let dir = site(main);
    let out = dir.path().join("out");
    match build(&dir.path().join("main.wcl"), &out, None) {
        Ok(_) => panic!("the build passed"),
        Err(e) => e.render_plain(),
    }
}

fn read(out: &Path, file: &str) -> String {
    std::fs::read_to_string(out.join(file)).unwrap_or_else(|e| panic!("read {file}: {e}"))
}

#[test]
fn a_kit_answers_for_what_the_site_leaves_out() {
    let dir = site("site { kit = :acme  title = \"Docs\" }\npage index { p \"hi\" }\n");
    let out = build_ok(&dir);
    let html = read_page(out.join("index.html")).expect("read");
    assert!(
        html.contains("<main class=\"acme-main\"><p>hi</p>"),
        "{html}"
    );
    assert!(html.contains("acme footer"), "{html}");
    assert!(html.contains("class=\"theme-toggle\""), "{html}");
    assert!(
        html.contains("#010203"),
        "the kit's theme is not used:\n{html}"
    );
    assert!(
        html.contains("#0a0b0c") && html.contains("#0d0e0f"),
        "{html}"
    );
    assert!(html.contains("href=\"static/acme.css\""), "{html}");
    // The paths of a kit start at its own folder.
    assert_eq!(read(&out, "static/acme.css"), "/* kit */");
    assert_eq!(read(&out, "robots.txt"), "kit robots");
    assert_eq!(read(&out, "kit.txt"), "Docs");
}

#[test]
fn the_document_wins_over_the_kit_and_the_kit_over_the_library() {
    let dir = site(
        r##"
let acme_footer = fn(c: TemplateCtx) -> list<Html> html { footer "my footer" }
style "acme_css" { rules = css { ".acme-main" { color = "#111111" } } }
stylesheet { rules = css { ".acme-extra" { color = "#222222" } } }
site {
  kit          = :acme
  title        = "Docs"
  theme_toggle = false
  stylesheets  = ["mine.css"]
  assets       = ["static"]
  output "robots.txt" { render = fn(c: SiteCtx) -> utf8 "my robots" }
}
page index { p "hi" { class = ["acme-extra"] } }
page plain { template = :webpage  p "hi" }
"##,
    );
    std::fs::create_dir(dir.path().join("static")).expect("mkdir");
    std::fs::write(dir.path().join("static/logo.txt"), "my logo").expect("write");
    let out = build_ok(&dir);
    let html = read_page(out.join("index.html")).expect("read");
    assert!(
        html.contains("my footer") && !html.contains("acme footer"),
        "{html}"
    );
    assert!(!html.contains("theme-toggle\""), "{html}");
    assert!(
        html.contains("#111111") && !html.contains("#0a0b0c"),
        "{html}"
    );
    let (kit, mine) = (html.find("#0d0e0f"), html.find("#222222"));
    assert!(
        kit.is_some() && kit < mine,
        "the kit's rule must come first:\n{html}"
    );
    let (kit, mine) = (html.find("static/acme.css"), html.find("mine.css"));
    assert!(kit.is_some() && kit < mine, "{html}");
    assert_eq!(read(&out, "static/logo.txt"), "my logo");
    assert_eq!(read(&out, "static/acme.css"), "/* kit */");
    assert_eq!(read(&out, "robots.txt"), "my robots");
    let plain = read_page(out.join("plain.html")).expect("read");
    assert!(plain.contains("this is of the kit"), "{plain}");
}

#[test]
fn a_kit_no_site_selects_changes_nothing() {
    let dir =
        site("site { default_template = :webpage  title = \"Docs\" }\npage index { p \"hi\" }\n");
    let out = build_ok(&dir);
    let html = read_page(out.join("index.html")).expect("read");
    assert!(html.contains("<main class=\"site-main\">"), "{html}");
    assert!(!html.contains("this is of the kit"), "{html}");
    assert!(!html.contains("#0d0e0f"), "{html}");
    assert!(!out.join("static").exists());
    assert!(!out.join("robots.txt").exists());
}

#[test]
fn one_document_may_use_a_kit_for_one_of_its_sites() {
    let dir = site(
        "site a { kit = :acme }\nsite b { default_template = :webpage }\n\
         page index { sites = [:a, :b]  p \"hi\" }\n",
    );
    let out = build_ok(&dir);
    let a = read_page(out.join("a/index.html")).expect("read");
    let b = read_page(out.join("b/index.html")).expect("read");
    assert!(a.contains("acme-main") && a.contains("#0d0e0f"), "{a}");
    assert!(b.contains("site-main") && !b.contains("#0d0e0f"), "{b}");
}

#[test]
fn a_name_that_leads_nowhere_says_why() {
    let error = build_err("site { kit = :acne }\npage index { p \"hi\" }\n");
    assert!(
        error.contains("unknown kit \"acne\" (declared: acme)"),
        "{error}"
    );
    let error = build_err("site { default_template = :acme }\npage index { p \"hi\" }\n");
    assert!(
        error.contains(
            "template \"acme\" belongs to the kit \"acme\"; select it with `kit = :acme`"
        ),
        "{error}"
    );
}
