//! Components, loops and conditions, on a page and in a wireframe.

use std::path::Path;

use tempfile::TempDir;
use wcl_wdoc::{BuildOptions, BuildReport, PageSize, build_with_options, markdown, pdf};

/// A component of a caption over a field, with an optional message.
const FIELD: &str = r##"
component field {
  @inline(0) slot title: utf8
  slot hint:  utf8 = ""
  slot error: utf8?
  view {
    wf_label title
    wf_input hint { width = :fill }
    if error != none { wf_label $"${error}" { class = ["error"] } }
  }
}
class error { color = "#e06c75" }
"##;

/// Write a document of `body` after `import <wdoc.wcl>` into `dir`.
fn write(dir: &Path, body: &str) -> std::path::PathBuf {
    let src = dir.join("doc.wcl");
    std::fs::write(&src, format!("import <wdoc.wcl>\n{body}")).expect("write fixture");
    src
}

/// Build `body`, whose one page is `index`, and return the page and the
/// report.
fn site(body: &str) -> Result<(String, BuildReport), String> {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let out = tmp.path().join("out");
    let report = build_with_options(
        &write(tmp.path(), body),
        &out,
        None,
        &BuildOptions::default(),
    )
    .map_err(|e| format!("{e:?}"))?;
    let html = std::fs::read_to_string(out.join("index.html")).expect("read page");
    Ok((html, report))
}

/// The page of `declarations` and a diagram that holds `shapes`.
fn diagram(declarations: &str, shapes: &str) -> Result<String, String> {
    let page = format!(
        "{declarations}\npage index {{\n  diagram {{ width = 800  height = 600\n{shapes}\n  }}\n}}\n"
    );
    site(&page).map(|(html, _)| html)
}

/// [`diagram`], for one that must build.
fn drawn(declarations: &str, shapes: &str) -> String {
    diagram(declarations, shapes).unwrap_or_else(|e| panic!("build failed: {e}"))
}

/// The error `diagram` ends with.
fn refused(declarations: &str, shapes: &str) -> String {
    diagram(declarations, shapes).expect_err("the build must fail")
}

/// The value of an attribute of the first element from `at` on.
fn attr(html: &str, at: usize, name: &str) -> f64 {
    let rest = &html[at..];
    let start = rest.find(&format!(" {name}=\"")).expect("attribute") + name.len() + 3;
    let value = &rest[start..];
    value[..value.find('"').expect("quote")]
        .parse()
        .expect("number")
}

/// Where the text `content` is drawn: its `x` and `y`.
fn text_at(html: &str, content: &str) -> (f64, f64) {
    let end = html
        .find(&format!(">{content}</text>"))
        .unwrap_or_else(|| panic!("no text {content:?} in:\n{html}"));
    let start = html[..end].rfind("<text").expect("text element");
    (attr(html, start, "x"), attr(html, start, "y"))
}

/// The width of the box drawn just before the text `content`.
fn box_width(html: &str, content: &str) -> f64 {
    let end = html
        .find(&format!(">{content}</text>"))
        .unwrap_or_else(|| panic!("no text {content:?} in:\n{html}"));
    let start = html[..end].rfind("<rect").expect("rect element");
    attr(html, start, "width")
}

#[test]
fn an_instance_is_one_cell_of_a_grid() {
    let html = drawn(
        FIELD,
        r#"wf_window "W" {
          wf_grid {
            field "Email" { hint = "you@example.com" }
            field "Name" { error = "Required" }
          }
        }"#,
    );
    let (email, name, error) = (
        text_at(&html, "Email"),
        text_at(&html, "Name"),
        text_at(&html, "Required"),
    );
    assert_eq!(email.1, name.1, "the two are side by side");
    assert!(name.0 > email.0);
    assert_eq!(name.0, error.0, "the message is in the cell of its field");
    assert!(error.1 > name.1);
    assert!(html.contains("#e06c75"), "the class colours the message");
}

#[test]
fn an_instance_takes_a_position_an_id_and_an_edge() {
    let html = drawn(
        FIELD,
        "field \"A\" { id = one }\nfield \"B\" { id = two  x = 400.0  y = 50.0 }\none -> two",
    );
    assert!(html.contains("translate(400.00 50.00)"), "{html}");
    assert!(html.contains("marker-end"), "the edge is drawn");
}

#[test]
fn an_edge_can_start_at_a_widget_inside_a_frame() {
    let html = drawn(
        "",
        "wf_window \"W\" { id = w\n wf_button \"Go\" { id = go } }\nwf_label \"T\" { id = t  x = 500.0 }\ngo -> t",
    );
    assert!(html.contains("marker-end"), "the edge is drawn");
}

#[test]
fn an_instance_of_shapes_is_placed_as_a_group() {
    let html = drawn(
        "component pair {\n view {\n rect { width = 40.0  height = 20.0 }\n rect { x = 60.0  width = 40.0  height = 20.0 }\n }\n}",
        "pair { id = p  x = 100.0  y = 30.0 }\nrect { id = r  x = 400.0  width = 40.0  height = 40.0 }\np -> r",
    );
    assert!(
        html.contains("<g id=\"p\" transform=\"translate(100 30)\">"),
        "{html}"
    );
}

#[test]
fn a_shape_instance_nobody_places_joins_the_diagram() {
    let html = drawn(
        "component dot {\n slot at: f64\n view { rect { x = at  width = 40.0  height = 20.0 } }\n}",
        "dot { at = 10.0 }\ndot { at = 90.0 }",
    );
    assert!(html.contains("x=\"10\"") && html.contains("x=\"90\""));
}

#[test]
fn content_slots_work_in_a_wireframe_and_pass_through() {
    let html = drawn(
        r#"component outer {
          slot foot: content?
          slot content: content?
          view {
            wf_dialog "Sure?" {
              content {}
              actions { foot {} }
            }
          }
        }"#,
        "outer {\n wf_label \"Body\"\n foot { wf_button \"Yes\" }\n}",
    );
    let (body, yes) = (text_at(&html, "Body"), text_at(&html, "Yes"));
    assert!(body.1 < yes.1, "the content is over the buttons");
    assert!(body.0 < yes.0, "the buttons are at the right");
}

#[test]
fn an_empty_layout_from_an_empty_slot_takes_no_room() {
    let html = drawn("", "wf_dialog \"T\" { id = d }");
    // The titlebar and the padding, and no row of buttons.
    assert_eq!(
        attr(&html, html.find("<rect").expect("box"), "height"),
        56.0
    );
}

#[test]
fn fill_shares_the_width_a_row_has_left() {
    let html = drawn(
        "",
        r#"wf_window "W" {
          width = 400.0
          wf_row {
            wf_button "Go"
            wf_input "Search" { width = :fill }
          }
        }"#,
    );
    let used = box_width(&html, "Go") + 13.0 + box_width(&html, "Search");
    assert!(
        (used - 374.0).abs() < 0.02,
        "the row is as wide as the window: {used}"
    );
}

#[test]
fn a_declared_size_is_a_minimum_and_the_caller_has_the_last_word() {
    let decl = "component box {\n view { wf_button \"B\" { width = 120.0 } }\n}";
    assert_eq!(box_width(&drawn(decl, "box"), "B"), 120.0);
    assert_eq!(box_width(&drawn(decl, "box { width = 60.0 }"), "B"), 60.0);
    let small = box_width(&drawn(decl, "box { width = 1.0 }"), "B");
    assert!(small > 20.0, "never smaller than its caption: {small}");
}

#[test]
fn alignment_and_gap_move_the_widgets_of_a_row() {
    let row = |fields: &str| {
        drawn(
            "",
            &format!(
                "wf_window \"W\" {{ width = 400.0\n wf_row {{ {fields}\n wf_label \"A\" {{}}\n wf_label \"B\" }} }}"
            ),
        )
    };
    let plain = row("");
    let right = row("align = :right");
    let between = row("align = :between");
    let gap = row("gap = 50.0");
    assert!(text_at(&right, "A").0 > text_at(&plain, "A").0 + 100.0);
    assert_eq!(text_at(&between, "A").0, text_at(&plain, "A").0);
    assert_eq!(text_at(&between, "B").0, text_at(&right, "B").0);
    let moved = text_at(&gap, "B").0 - text_at(&plain, "B").0;
    assert!((moved - 37.0).abs() < 0.02, "{moved}");
}

#[test]
fn a_button_draws_its_icon_with_no_sprite() {
    let html = drawn("", "wf_button \"OK\" { icon = \"lucide.check\" }");
    assert!(html.contains("<svg x=\"11.00\""), "{html}");
    assert!(!html.contains("icons.svg#lucide-check"));
}

#[test]
fn an_unknown_icon_is_a_warning() {
    let (_, report) = site(
        "page index {\n diagram { width = 100  height = 50\n wf_button \"OK\" { icon = \"lucide.nope\" }\n }\n}\n",
    )
    .expect("builds");
    assert!(
        report.warnings.iter().any(|w| w.contains("lucide.nope")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn a_widget_of_the_authors_own_nests_in_a_frame() {
    let html = drawn(
        r##"@block("badge")
        type Badge extends Widget {
          @inline(0) text: utf8
          @schemaless width = 60.0
          height = 24.0
          lower = fn(b: Badge) -> list<Svg> [
            Svg::Rect { x: b.x, y: b.y, width: b.width, height: b.height, fill: "#98c379" },
          ]
        }"##,
        "wf_window \"W\" { width = 326.0\n badge \"New\" {}\n badge \"Wide\" { width = :fill } }",
    );
    assert!(html.contains("width=\"60\""), "{html}");
    assert!(html.contains("width=\"300\""), "{html}");
}

#[test]
fn loops_and_conditions_generate_widgets() {
    let html = drawn(
        "",
        r#"wf_window "W" {
          for name in ["Ann", "Bob"] {
            if name == "Ann" { wf_label $"${name} (you)" } else { wf_label name }
          }
        }"#,
    );
    text_at(&html, "Ann (you)");
    text_at(&html, "Bob");
}

#[test]
fn every_component_of_the_library_draws() {
    let html = drawn(
        "",
        r#"wf_browser "https://example.com" {
          wf_navbar "Shop" { links = ["Home", "Orders"]  active = "Orders"
            actions { wf_button "Out" } }
          wf_tabs { tabs = ["Open", "Closed"]  active = "Closed" }
          wf_table { columns = ["Item", "Price"]  rows = [["Tea", "3"]] }
          wf_list_row "Order 12" { detail = "2 items"  icon = "lucide.package" }
          wf_image "Photo" { width = 60.0 }
          wf_textarea "Note" { lines = 3 }
        }
        dialog "Delete?" { x = 700.0
          actions { wf_button "Cancel" } }"#,
    );
    for text in [
        "Shop", "Orders", "Out", "Closed", "Item", "Tea", "Order 12", "2 items", "Photo", "Note",
        "Delete?", "Cancel",
    ] {
        text_at(&html, text);
    }
    assert_eq!(
        text_at(&html, "Price").0,
        text_at(&html, "3").0,
        "the columns of a table line up"
    );
}

#[test]
fn a_component_of_the_document_replaces_the_librarys() {
    let html = drawn(
        "component wf_tabs {\n view { wf_label \"mine\" }\n}",
        "wf_window \"W\" { wf_tabs {} }",
    );
    text_at(&html, "mine");
}

#[test]
fn an_instance_on_a_page_takes_an_id_and_a_class() {
    let (html, _) = site(
        "component tip {\n slot text: utf8\n view { p text }\n}\npage index {\n tip { text = \"Hi\"  id = here  class = [\"wide\"] }\n tip { text = \"Plain\" }\n}\nclass wide { color = \"red\" }\n",
    )
    .expect("builds");
    assert!(
        html.contains("<div id=\"here\" class=\"wide\"><p"),
        "{html}"
    );
    assert_eq!(html.matches("id=\"here\"").count(), 1);
}

#[test]
fn the_older_spelling_still_works() {
    let html = drawn(
        "wdoc_component old {\n wdoc_slot label\n wdoc_body {\n wf_label $\"${label}\"\n wdoc_repeater { each = [1, 2]  as = :n\n wf_label $\"n${n}\" } }\n}",
        "wf_window \"W\" { old { label = \"L\" } }",
    );
    for text in ["L", "n1", "n2"] {
        text_at(&html, text);
    }
}

#[test]
fn a_block_that_is_no_widget_is_refused_in_a_frame() {
    let error = refused(
        "component c {\n view { rect { width = 10.0  height = 10.0 } }\n}",
        "wf_window \"W\" { c {} }",
    );
    assert!(error.contains("`rect` can't go inside"), "{error}");
}

#[test]
fn mistakes_that_were_silent_are_errors() {
    let page = |body: &str| {
        site(&format!("page index {{\n{body}\n}}\n")).expect_err("the build must fail")
    };
    for (body, message) in [
        (
            "wdoc_instance { component = \"nope\" }",
            "names no component",
        ),
        (
            "wdoc_repeater { each = 3  as = :x\n p \"a\" }",
            "repeats over a list",
        ),
        ("for x in 3 { p \"a\" }", "repeats over a list"),
        ("if 1 { p \"a\" }", "must be a bool"),
        ("collect nothing {}", "finds nothing"),
        ("wdoc_content {}", "outside a component"),
    ] {
        let error = page(body);
        assert!(error.contains(message), "{body}: {error}");
    }
}

#[test]
fn a_width_that_is_no_width_is_an_error() {
    let error = refused("", "wf_window \"W\" { wf_input \"a\" { width = :full } }");
    assert!(error.contains("must be a number or `:fill`"), "{error}");
}

#[test]
fn nested_blocks_need_a_place_in_the_component() {
    let error = refused(FIELD, "wf_window \"W\" { field \"A\" { wf_label \"x\" } }");
    assert!(error.contains("has no place for the `wf_label`"), "{error}");
}

#[test]
fn a_definition_that_cannot_work_is_refused() {
    for definition in [
        "component c {\n slot a: utf8\n}",
        "component c {\n slot foot: content?\n view { wf_label \"x\" }\n}",
        "component c {\n view { wf_label \"x\" }\n}\ncomponent c {\n view { wf_label \"y\" }\n}",
        "component wf_button {\n view { wf_label \"x\" }\n}",
        "component c {\n slot n: i64\n view { wf_label \"x\" }\n}\npage q {\n c { n = \"one\" }\n}",
    ] {
        let error = refused(definition, "wf_label \"y\"");
        assert!(error.contains("Schema("), "{definition}: {error}");
    }
}

#[test]
fn a_wireframe_of_components_reaches_the_other_outputs() {
    let tmp = TempDir::new().expect("mkdir tempdir");
    let src = write(
        tmp.path(),
        &format!(
            "{FIELD}\npage index {{\n diagram {{ width = 300  height = 200\n wf_window \"W\" {{\n field \"Email\" {{}}\n wf_button \"Go\" {{ icon = \"lucide.check\" }}\n }}\n }}\n}}\n"
        ),
    );
    let pages = pdf(&src, &tmp.path().join("pdf"), None, PageSize::A4).expect("pdf builds");
    assert_eq!(pages.count, 1);
    markdown(&src, &tmp.path().join("md"), None).expect("markdown builds");
}

#[test]
fn a_document_may_have_a_component_block_of_its_own() {
    let (html, _) = site(
        "@document type App { @children(\"component\") parts: list<Part> }\n\
         @block(\"component\") type Part { @inline(0) id: identifier  name: utf8 }\n\
         component web { name = \"Web\" }\n\
         component api { name = \"API\" }\n\
         wdoc_component tip {\n slot t: utf8\n wdoc_body { p t }\n}\n\
         page index {\n for x in parts { h2 $\"${x.name}\" }\n tip { t = \"hi\" }\n}\n",
    )
    .expect("builds");
    assert!(html.contains("Web</h2>") && html.contains("API</h2>"));
    assert!(html.contains("hi</p>"));
}
