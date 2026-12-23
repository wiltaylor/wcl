//! Markup literals: `vocabulary { … }`, and the `@markup` / `@element`
//! declarations that give one its meaning.

use wcl_lang::ast::Item;
use wcl_lang::format::to_source;
use wcl_lang::{Document, Value, VariantPayload, parse_for_edit};

/// An HTML-like vocabulary small enough to read in one go.
const HTML: &str = r#"
@markup("html", open = ["data_"])
union Html {
  Element { tag: utf8 id: identifier? class: list<utf8>? attrs: list<list<utf8>>? children: list<Html> }
  Text { value: utf8 }
}
symbol_set Method { get post dialog_box }
type Global { id: identifier? class: list<utf8>? hidden: bool? }
@element("html", ["div", "p", "li", "ul"])
type Plain extends Global {}
@element("html", ["br", "input"], void = true)
type Input extends Global { name: utf8? size: i64? }
@element("html", ["form"])
type Form extends Global { method: Method? }
@element("html", ["img"], void = true)
type Img extends Global { src: utf8 alt: utf8 }
"#;

/// A CSS-like vocabulary: labels, units, repeated attributes, raw strings.
const CSS: &str = r#"
@unit("px", 1.0) @unit("pct", 1.0)
type Length = f64
@markup("css", raw_strings = true, repeat = true)
union Css { Element { tag: utf8 label: utf8? attrs: list<list<utf8>>? children: list<Css> } }
symbol_set Display { none inline_block }
@element("css", ["*"])
type Rule { width: Length? margin: list<Length>? display: Display? line_height: f64? }
@element("css", ["media"])
type Media {}
"#;

/// Markup nodes printed as compact HTML, so a test reads as its output.
fn show(value: &Value) -> String {
    let nodes = match value {
        Value::List(nodes) => return nodes.iter().map(show).collect(),
        Value::Variant { payload, .. } => payload,
        other => panic!("not markup: {other:?}"),
    };
    let VariantPayload::Record(fields) = nodes else {
        panic!("not a record variant: {value:?}");
    };
    let text = |v: &Value| match v {
        Value::Utf8(s) | Value::Identifier(s) => s.clone(),
        Value::List(items) => items.iter().map(|v| format!("{v:?}")).collect(),
        other => format!("{other:?}"),
    };
    if let Some(text_value) = fields.get("value") {
        return text(text_value);
    }
    let tag = text(&fields["tag"]);
    let mut out = format!("<{tag}");
    for name in ["label", "id"] {
        if let Some(value) = fields.get(name).filter(|v| !matches!(v, Value::None)) {
            out.push_str(&format!(" {name}={}", text(value)));
        }
    }
    if let Some(Value::List(classes)) = fields.get("class") {
        let classes: Vec<_> = classes.iter().map(text).collect();
        out.push_str(&format!(" class={}", classes.join(".")));
    }
    if let Some(Value::List(attrs)) = fields.get("attrs") {
        for pair in attrs.iter() {
            let Value::List(pair) = pair else {
                panic!("attrs hold pairs")
            };
            out.push_str(&format!(" {}={}", text(&pair[0]), text(&pair[1])));
        }
    }
    out.push('>');
    out.push_str(&show(&fields["children"]));
    out.push_str(&format!("</{tag}>"));
    out
}

/// Evaluate `out` in `body`, below the declarations `vocabulary`.
fn eval(vocabulary: &str, body: &str) -> Result<String, String> {
    let doc = Document::open(&format!("{vocabulary}{body}"), "test.wcl").expect("parses");
    doc.get("out")
        .expect("an `out` field")
        .value()
        .map(|value| show(&value))
        .map_err(|e| e.to_string())
}

/// The markup errors `html { body }` has without being evaluated.
fn static_errors(vocabulary: &str, body: &str) -> Vec<String> {
    let doc = Document::open(&format!("{vocabulary}{body}"), "test.wcl").expect("parses");
    doc.schema_errors().iter().map(|e| e.to_string()).collect()
}

/// `source` as `wcl fmt` prints it.
fn format_source(source: &str) -> String {
    to_source(&parse_for_edit(source, "test.wcl").unwrap_or_else(|e| panic!("{source}: {e:?}")))
}

/// Assert that `html { body }` is refused both without evaluation and by
/// it, each time with a message holding `expected`.
#[track_caller]
fn refused(body: &str, expected: &str) {
    let source = format!("@schemaless out = html {{ {body} }}\n");
    let errors = static_errors(HTML, &source);
    assert!(
        errors.iter().any(|e| e.contains(expected)),
        "static, {body}: {errors:?}"
    );
    let error = eval(HTML, &source).expect_err(body);
    assert!(error.contains(expected), "evaluated, {body}: {error}");
}

#[test]
fn elements_take_labels_attributes_and_children() {
    assert_eq!(
        eval(
            HTML,
            r#"@schemaless out = html {
  div "hi" { class = ["a", "b"]; id = "main"; data-n = 5; "@click" = "go()" }
  ul { li "one"; li { "two" } }
  br
}
"#
        )
        .unwrap(),
        "<div id=main class=a.b data-n=5 @click=go()>hi</div>\
         <ul><li>one</li><li>two</li></ul><br></br>"
    );
}

#[test]
fn control_flow_places_what_it_reaches() {
    assert_eq!(
        eval(
            HTML,
            r#"let page = fn(xs: list<utf8>, title: utf8?) -> list<Html> html {
  if let t = title { p t }
  for x in xs {
    let twice = $"${x}${x}"
    if x == "a" { li twice { class = "first" } } else if x == "b" { li twice } else { "?" }
  }
  ...tail()
}
let tail = fn() -> list<Html> html { p "end" }
@schemaless out = page(["a", "b", "c"], "T")
"#
        )
        .unwrap(),
        "<p>T</p><li class=first>aa</li><li>bb</li>?<p>end</p>"
    );
}

#[test]
fn an_attribute_can_be_given_by_a_branch_or_left_out() {
    let body = |on: bool| {
        format!(
            "let on = {on}\n@schemaless out = html {{ div {{ hidden = on; class = [\"a\", if on {{ \"b\" }}]; if on {{ id = \"x\" }} }} }}\n"
        )
    };
    assert_eq!(
        eval(HTML, &body(true)).unwrap(),
        "<div id=x class=a.b hidden=></div>"
    );
    assert_eq!(eval(HTML, &body(false)).unwrap(), "<div class=a></div>");
}

#[test]
fn mistakes_are_refused_with_and_without_evaluation() {
    refused(
        "dvi \"x\"",
        "'dvi' is not a known element; did you mean 'div'?",
    );
    refused(
        "div { hiden = true }",
        "'div' has no attribute 'hiden'; did you mean 'hidden'?",
    );
    refused("br \"x\"", "'br'");
    refused("form { method = :pst }", "method");
    refused("img { src = \"a\" }", "alt");
    refused("input { size = \"big\" }", "size");
    refused("id = x", "an attribute needs an element around it");
}

#[test]
fn a_mistake_in_a_branch_never_taken_is_still_an_error() {
    let source = "@schemaless out = html { if false { dvi } }\n";
    assert_eq!(eval(HTML, source).unwrap(), "");
    assert_eq!(static_errors(HTML, source).len(), 1);
}

#[test]
fn an_unknown_vocabulary_is_an_error() {
    let errors = static_errors(HTML, "@schemaless out = htm { p }\n");
    assert!(
        errors[0].contains("no markup vocabulary 'htm' is declared; did you mean 'html'?"),
        "{errors:?}"
    );
    let errors = static_errors("", "@schemaless out = html { p }\n");
    assert!(errors[0].contains("import the library"), "{errors:?}");
}

#[test]
fn values_print_as_their_attribute_text() {
    assert_eq!(
        eval(
            CSS,
            r#"@schemaless out = css {
  ".a" {
    width = 50pct
    width = "calc(100% - 1px)"
    margin = [0, 4px, 1.5px]
    display = :inline_block
    line-height = 2.0
    "--gap" = 3px
  }
  media "print" { $".m-${1 + 1}" { display = :none } }
}
"#
        )
        .unwrap(),
        "<.a width=50% width=calc(100% - 1px) margin=0 4px 1.5px display=inline-block \
         line-height=2 --gap=3px></.a>\
         <media label=print><.m-2 display=none></.m-2></media>"
    );
}

#[test]
fn a_number_must_carry_a_unit_its_type_declares() {
    for (value, expected) in [
        ("5", "a unit on the number"),
        ("5MiB", "one of the units"),
        ("[1px, 5]", "a unit on the number"),
    ] {
        let name = if value.starts_with('[') {
            "margin"
        } else {
            "width"
        };
        let errors = static_errors(
            CSS,
            &format!("@schemaless out = css {{ \".a\" {{ {name} = {value} }} }}\n"),
        );
        assert!(
            errors.iter().any(|e| e.contains(expected)),
            "{value}: {errors:?}"
        );
    }
}

#[test]
fn an_attribute_repeats_only_where_the_vocabulary_says_so() {
    refused("div { id = \"a\"; id = \"b\" }", "id");
}

#[test]
fn a_brace_after_a_condition_or_a_list_is_not_markup() {
    let doc = Document::open(
        "let on = true\nlet xs = [1]\n@schemaless a = if on { 1 } else { 2 }\n\
         @schemaless b = match on { true => 3, _ => 4 }\n",
        "test.wcl",
    )
    .unwrap();
    assert_eq!(doc.get("a").unwrap().value().unwrap(), Value::I64(1));
    assert_eq!(doc.get("b").unwrap().value().unwrap(), Value::I64(3));
    // Inside brackets the `{` is not the branch's, so markup works again.
    assert_eq!(
        eval(
            HTML,
            "@schemaless out = if len(html { p }) == 1 { html { p \"y\" } } else { [] }\n"
        )
        .unwrap(),
        "<p>y</p>"
    );
}

#[test]
fn an_item_ends_at_a_new_line_or_a_semicolon() {
    let error = parse_for_edit("x = html { p \"a\" class = \"b\" }\n", "test.wcl").unwrap_err();
    assert!(
        error.to_string().contains("expected a new line or ';'"),
        "{error}"
    );
    for source in [
        "x = html { p",
        "x = html { ..y }",
        "x = html { for a of b { } }",
        "x = html { 5 }",
    ] {
        assert!(parse_for_edit(source, "test.wcl").is_err(), "{source}");
    }
}

#[test]
fn for_and_let_are_attribute_names_before_an_equals_sign() {
    let source = "x = html {\n  label { for = \"a\"; let = \"b\" }\n}\n";
    let ast = parse_for_edit(source, "test.wcl").unwrap();
    assert!(matches!(ast.items[0], Item::Field(_)));
    assert_eq!(format_source(source), source);
}

#[test]
fn formatting_keeps_the_layout_and_is_stable() {
    let tidy = r#"x = html {
  // The bar.
  nav {
    class = "top"  // why
    font-size = 1px

    for p in pages { a p.name { href = p.href; "@x" = 1 } }
    if a == b { br } else if let c = d { ...c } else { "text" }
    let y = 1
    $"x-${y}" { hidden = true }
    p html { b "in" }
  }
  // The end.
}
y = css { }
"#;
    let once = format_source(tidy);
    assert_eq!(format_source(&once), once);
    assert_eq!(
        once.replace("css {}", "css { }").replace("\"  //", "\" //"),
        tidy.replace("\"  //", "\" //")
    );
    let messy = "x = html {   nav {class=\"a\" ;b   \"c\"{ d = 1 }}\n\n\n\n  p   x   }\n";
    let once = format_source(messy);
    assert_eq!(
        once,
        "x = html {\n  nav { class = \"a\"; b \"c\" { d = 1 } }\n\n  p x\n}\n"
    );
    assert_eq!(format_source(&once), once);
}

#[test]
fn a_symbol_set_can_hold_words_the_language_uses() {
    let doc = Document::open(
        "symbol_set S { none true false if else match }\n\
         @document type D { s: list<S> }\ns = [:none, :true, :if]\n",
        "test.wcl",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn an_authors_element_replaces_the_librarys_and_adds_to_it() {
    let doc = Document::open(
        &format!("{HTML}@element(\"html\", [\"x_card\"]) type Card {{ tone: utf8 }}\n"),
        "test.wcl",
    )
    .unwrap();
    assert!(doc.markup_elements("html").contains(&"x-card"));
    let names: Vec<_> = doc
        .markup_attributes("html", "x-card")
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["tone"]);
    assert!(doc.markup_elements("nope").is_empty());
}

#[test]
fn deep_markup_is_an_error_and_not_a_crash() {
    let depth = 5_000;
    let source = format!(
        "x = html {{ {}{} }}\n",
        "p { ".repeat(depth),
        "}".repeat(depth)
    );
    assert!(parse_for_edit(&source, "test.wcl").is_err());
}
