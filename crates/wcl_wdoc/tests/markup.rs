//! `html { … }` templates and `css { … }` stylesheets, through a build.

use std::fs;

use tempfile::TempDir;
use wcl_wdoc::{BuildOptions, build, build_with_options};

#[path = "support/page.rs"]
mod page;

use page::read_page;

/// Build `body` below the wdoc import: `index.html`, or the error.
fn index(body: &str) -> Result<String, String> {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    fs::write(&file, format!("import <wdoc.wcl>\n{body}")).unwrap();
    let out = dir.path().join("out");
    build(&file, &out, None).map_err(|e| format!("{e}\n{e:?}"))?;
    Ok(read_page(out.join("index.html")).unwrap())
}

/// A site whose one page is wrapped by `layout`, an `html { … }` body.
fn with_template(layout: &str) -> Result<String, String> {
    index(&format!(
        "template mine {{\n  slot content: content\n  render = fn(c: TemplateCtx) -> list<Html> html {{\n{layout}\n  }}\n}}\n\
         site {{ default_template = :mine  title = \"A & B\" }}\npage index {{ p \"Body\" }}\n"
    ))
}

/// `with_template`'s `<body>`, without line breaks.
fn template_body(layout: &str) -> String {
    let page = with_template(layout).unwrap_or_else(|e| panic!("{e}"));
    let start = page.find("<body").unwrap();
    let start = start + page[start..].find('>').unwrap() + 1;
    page[start..page.find("</body>").unwrap()].replace('\n', "")
}

#[test]
fn a_template_is_written_as_elements() {
    assert_eq!(
        template_body(
            r#"    header { class = "top"; h1 c.title }
    nav { for p in c.pages { a p.name { href = p.href; aria-current = if p.name == c.page_name { "page" } } } }
    main { ...slot(c, :content) }
    p inl("**b**")"#
        ),
        "<header class=\"top\"><h1>A &amp; B</h1></header>\
         <nav><a href=\"index.html\" aria-current=\"page\">index</a></nav>\
         <main><p>Body</p></main><p><span class=\"bold\">b</span></p>"
    );
}

#[test]
fn void_elements_have_no_end_tag_and_custom_ones_keep_theirs() {
    assert_eq!(
        template_body(
            "    br\n    input { type = :search; required = true }\n    \"x-card\" { data-n = 3 }"
        ),
        "<br><input type=\"search\" required=\"\"><x-card data-n=\"3\"></x-card>"
    );
}

#[test]
fn an_unknown_element_stops_the_build() {
    let error = with_template("    dvi \"x\"").unwrap_err();
    assert!(error.contains("'dvi' is not a known element"), "{error}");
    let error = with_template("    a \"x\" { hreff = \"y\" }").unwrap_err();
    assert!(error.contains("did you mean 'href'"), "{error}");
}

/// A page's own rules, given the `css { … }` body of a stylesheet.
fn stylesheet(rules: &str) -> String {
    let page = index(&format!(
        "stylesheet {{\n  rules = css {{\n{rules}\n  }}\n}}\npage index {{ p \"Body\" }}\n"
    ))
    .unwrap_or_else(|e| panic!("{e}"));
    let end = page.find("</style></head>").unwrap();
    let start = page[..end].rfind(".START {").unwrap();
    let start = start + page[start..].find('\n').unwrap() + 1;
    page[start..end].to_string()
}

#[test]
fn a_stylesheet_nests_and_expands_selector_lists() {
    assert_eq!(
        stylesheet(
            r#"    ".START" { color = :red }
    ".a, .b" {
      margin = [0, :auto]
      "&:hover" { color = theme_var(:bg_alt) }
      "i, b" { color = theme_var_or(:border, "red") }
      media "print" { padding = 0; "u" { width = 50pct } }
    }"#
        ),
        ".a, .b { margin: 0 auto; }\n\
         .a:hover, .b:hover { color: var(--wdoc-bg-alt); }\n\
         .a i, .b i, .a b, .b b { color: var(--wdoc-border, red); }\n\
         @media print { .a, .b { padding: 0; }\n.a u, .b u { width: 50%; } }"
    );
}

#[test]
fn a_stylesheet_has_keyframes_and_fonts() {
    assert_eq!(
        stylesheet(
            r#"    ".START" { color = :red }
    keyframes "spin" { "from" { opacity = 0 }; "to" { opacity = 1 } }
    font_face { font-family = "X"; src = "url(data:font/woff2;base64,AA//)" }"#
        ),
        "@keyframes spin { from { opacity: 0; } to { opacity: 1; } }\n\
         @font-face { font-family: X; src: url(data:font/woff2;base64,AA//); }"
    );
}

#[test]
fn a_wrong_property_or_value_stops_the_build() {
    for (rule, expected) in [
        ("colr = :red", "did you mean 'color'"),
        ("width = 5", "a unit on the number"),
        ("display = :blok", "display"),
        ("color = \"red; // muted\"", "a `//` line comment"),
        (
            "\"&:hover\" { color = \"red; margin: 0\" }",
            "more than one value",
        ),
    ] {
        let error = index(&format!(
            "stylesheet {{ rules = css {{ \".a\" {{ {rule} }} }} }}\npage index {{ p \"x\" }}\n"
        ))
        .unwrap_err();
        assert!(error.contains(expected), "{rule}: {error}");
    }
}

#[test]
fn a_class_a_stylesheet_defines_is_known_to_the_class_check() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wcl");
    fs::write(
        &file,
        "import <wdoc.wcl>\nstylesheet { rules = css { \".mine\" { color = :red } } }\n\
         page index { p \"x\" { class = [\"mine\"] } }\n",
    )
    .unwrap();
    let options = BuildOptions::default();
    let report = build_with_options(&file, &dir.path().join("out"), None, &options).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}
