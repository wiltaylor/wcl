//! The limit on how deeply a value nests. A loop can build a value of
//! any depth, and everything that walks one — dropping it included —
//! recurses once per level, so past the limit the expression that builds
//! it must fail, and up to the limit every walk must fit the thread's
//! stack. Every case runs on a 2 MiB thread, Rust's default for a
//! spawned one, in a debug build too: an overflow aborts the test binary.

use std::fmt::Write as _;

use miette::Diagnostic;
use wcl_lang::{Document, EvalError, Value, VariantPayload, diff};

/// The limit, as the error reports it.
const LIMIT: usize = 640;

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("no panic")
}

/// Ways to wrap a value in one more level, as `(name, declarations,
/// start, step)`: `step` is the body of a `fn` whose parameter `v` is the
/// value so far.
const SHAPES: &[(&str, &str, &str, &str)] = &[
    ("list", "", "0", "[v]"),
    ("record", "", "0", "({ a: v })"),
    (
        "positional variant",
        "union T { Leaf none  Node T }\n",
        "T::Leaf",
        "T::Node(v)",
    ),
    (
        "record variant",
        "union T { Leaf none  Node { child: T } }\n",
        "T::Leaf",
        "T::Node { child: v }",
    ),
    (
        "closure",
        "",
        "fn(x: i64) -> i64 x",
        "fn(x: i64) -> i64 v(x)",
    ),
    ("builtin", "", "[0]", "zip(v, v)"),
];

/// A document whose `x` wraps `start` in `step` `levels` times.
fn looped(declarations: &str, start: &str, step: &str, levels: usize) -> String {
    // The closure must capture `v` alone, not the loop's `i` as well.
    format!(
        "{declarations}fn wrap(v: any) -> any {step}\n\
         @schemaless x = fold(range(0, {levels}), {start}, fn(v: any, i: i64) -> any wrap(v))\n"
    )
}

fn read(doc: &Document, field: &str) -> Result<Value, EvalError> {
    doc.get(field).expect("field resolves").value()
}

fn is_too_deep(result: &Result<Value, EvalError>) -> bool {
    matches!(
        result,
        Err(EvalError::ValueDepthExceeded { max: LIMIT, .. })
    )
}

/// Levels of single-element nesting around a value.
fn levels(mut value: &Value) -> usize {
    let mut n = 0;
    loop {
        value = match value {
            Value::List(items) => &items[0],
            Value::Record { fields, .. } => &fields["a"],
            Value::Variant {
                payload: VariantPayload::Positional(inner),
                ..
            } => inner,
            Value::Variant {
                payload: VariantPayload::Record(fields),
                ..
            } => &fields["child"],
            _ => return n,
        };
        n += 1;
    }
}

#[test]
fn a_runaway_loop_is_an_error_in_every_shape() {
    for (name, declarations, start, step) in SHAPES {
        let src = looped(declarations, start, step, 30_000);
        let too_deep = on_small_stack(move || {
            let doc = Document::open(&src, "deep").expect("opens");
            let result = read(&doc, "x");
            let short = format!(
                "{:.200}",
                result
                    .as_ref()
                    .map_or_else(|e| e.to_string(), |_| "a value".into())
            );
            (is_too_deep(&result), short)
        });
        assert!(too_deep.0, "{name}: {}", too_deep.1);
    }
}

#[test]
fn the_error_points_at_the_expression_that_builds_the_value() {
    let src = "@schemaless x = fold(range(0, 30000), 0, fn(v: any, i: i64) -> any [v])\n";
    let error = on_small_stack(move || {
        let doc = Document::open(src, "deep.wcl").expect("opens");
        read(&doc, "x").expect_err("too deep")
    });
    assert_eq!(
        error.to_string(),
        "value nesting limit exceeded (max 640 levels)"
    );
    assert_eq!(
        error.code().expect("code").to_string(),
        "wcl::eval::value_depth_exceeded"
    );
    let label = error.labels().expect("labels").next().expect("one label");
    let text = &src[label.offset()..label.offset() + label.len()];
    assert_eq!(text, "[v]");
    assert_eq!(error.origin().expect("origin").name(), "deep.wcl");
}

#[test]
fn the_limit_is_exact() {
    for (name, declarations, start, step) in SHAPES {
        if matches!(*name, "closure" | "builtin") {
            continue;
        }
        let at = looped(declarations, start, step, LIMIT);
        let past = looped(declarations, start, step, LIMIT + 1);
        let (reached, refused) = on_small_stack(move || {
            let doc = Document::open(&at, "at").expect("opens");
            let reached = read(&doc, "x").map(|value| levels(&value));
            let doc = Document::open(&past, "past").expect("opens");
            (reached, is_too_deep(&read(&doc, "x")))
        });
        assert_eq!(reached, Ok(LIMIT), "{name}");
        assert!(refused, "{name}");
    }
}

#[test]
fn every_walk_over_a_value_at_the_limit_fits_a_small_stack() {
    for (name, declarations, start, step) in SHAPES {
        if *name == "builtin" {
            continue;
        }
        // A closure starts one level in: `wrap` captures its parameter.
        let depth = if *name == "closure" { LIMIT - 1 } else { LIMIT };
        let src = looped(declarations, start, step, depth);
        on_small_stack(move || {
            let build = || {
                let doc = Document::open(&src, "limit").expect("opens");
                read(&doc, "x").expect("within the limit")
            };
            let value = build();
            let same = build();
            assert!(value == same);
            assert!(value.clone() == value);
            assert!(diff::diff_values(&value, &same).is_empty());
            assert_eq!(
                diff::diff_values(&value, &Value::list(vec![value.clone()])).len(),
                1
            );
            assert!(!value.to_string().is_empty());
            assert!(!format!("{value:?}").is_empty());
            assert!(!serde_json::to_string(&value).expect("json").is_empty());
            assert!(
                !serde_json::to_string_pretty(&value)
                    .expect("json")
                    .is_empty()
            );
            drop(serde_json::to_value(&value).expect("json"));
            // The last owner lets go here.
            drop((value, same));
        });
    }
}

#[test]
fn walks_inside_a_document_fit_a_small_stack() {
    let mut src = looped("", "0", "[v]", LIMIT);
    // The declared type infers a variant at every level of the record.
    src.push_str(
        "union Tree { Leaf { n: i64 }  Node { child: Tree } }\n\
         fn grow(v: any, i: i64) -> any ({ child: v })\n\
         fn tree(t: Tree) -> Tree t\n\
         @schemaless same = x == x\n\
         @schemaless text = len($\"${x}\")\n\
         @schemaless once = len(unique([at(x, 0), at(x, 0)]))\n\
         @schemaless converted = tree(fold(range(0, 639), { n: 1 }, grow)) == tree({ n: 1 })\n",
    );
    let results = on_small_stack(move || {
        let doc = Document::open(&src, "walks").expect("opens");
        ["same", "text", "once", "converted"].map(|field| read(&doc, field))
    });
    assert_eq!(
        results,
        [
            Ok(Value::Bool(true)),
            Ok(Value::I64(2 * LIMIT as i64 + 1)),
            Ok(Value::I64(1)),
            Ok(Value::Bool(false)),
        ]
    );
}

#[test]
fn a_deep_value_built_and_walked_deep_in_a_recursion_ends_cleanly() {
    // The calls take most of the stack, then the value needs some too.
    // Either both fit or one of the depth errors says which did not.
    for (name, declarations, start, step) in SHAPES {
        if *name == "builtin" {
            continue;
        }
        let mut src = looped(declarations, start, step, LIMIT - 1);
        write!(
            src,
            "fn build(n: i64) -> any if n > 0 {{ build(n - 1) }} else {{\n\
               fold(range(0, 600), {start}, fn(v: any, i: i64) -> any wrap(v))\n\
             }}\n\
             fn walk(n: i64, v: any) -> bool if n > 0 {{ walk(n - 1, v) }} else {{ v == x }}\n"
        )
        .expect("writes");
        for calls in [10, 40, 80, 120, 150, 180, 190] {
            write!(
                src,
                "@schemaless b{calls} = build({calls})\n@schemaless w{calls} = walk({calls}, x)\n"
            )
            .expect("writes");
        }
        on_small_stack(move || {
            let doc = Document::open(&src, "deep").expect("opens");
            for field in doc.fields() {
                if let Err(error) = field.value() {
                    let text = error.to_string();
                    assert!(text.contains("limit exceeded"), "{}: {text}", field.name());
                }
            }
        });
    }
}

#[test]
fn a_chain_of_fields_cannot_nest_a_value_past_the_limit() {
    // Read in this order, no field is more than one level of evaluation
    // from a cached one, so only the value gets deep.
    let mut lists = String::from("@schemaless v0 = 0\n");
    let mut blocks = String::from("@schemaless b0 { inner = 0 }\n");
    for i in 1..2000 {
        writeln!(lists, "@schemaless v{i} = [v{}]", i - 1).expect("writes");
        writeln!(blocks, "@schemaless b{i} {{ inner = b{}.inner }}", i - 1).expect("writes");
    }
    let (first, held) = on_small_stack(move || {
        let doc = Document::open(&lists, "chain").expect("opens");
        let first = (0..2000).find(|i| is_too_deep(&read(&doc, &format!("v{i}"))));
        let doc = Document::open(&blocks, "blocks").expect("opens");
        let held = (0..2000).all(|i| read(&doc, &format!("b{i}.inner")) == Ok(Value::I64(0)));
        (first, held)
    });
    assert_eq!(first, Some(LIMIT + 1));
    assert!(held, "copying a value adds no level");
}

#[test]
fn a_try_block_can_recover_from_the_limit() {
    let src = "@schemaless x = try fold(range(0, 30000), 0, fn(v: any, i: i64) -> any [v]) \
               catch m => m\n";
    let caught = on_small_stack(move || {
        let doc = Document::open(src, "try").expect("opens");
        read(&doc, "x")
    });
    assert_eq!(
        caught,
        Ok(Value::Utf8(
            "value nesting limit exceeded (max 640 levels)".into()
        ))
    );
}

#[test]
fn a_long_list_is_not_a_deep_one() {
    let src = "@schemaless x = len(fold(range(0, 5000), [], fn(v: any, i: i64) -> any flatten([v, [{ i: i, at: [i] }]])))\n";
    let length = on_small_stack(move || {
        let doc = Document::open(src, "long").expect("opens");
        read(&doc, "x")
    });
    assert_eq!(length, Ok(Value::I64(5000)));
}
