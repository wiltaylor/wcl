use super::*;
use crate::ast::TypeRef;
use crate::diagnostics::{ArithmeticFault, ParseError, SchemaViolationKind};

fn open(src: &str) -> Document {
    // The strict-validation default rejects any top-level field
    // or block without a `@document` schema. Most tests in this
    // module assert parser/eval behaviour, not validation, so
    // we wrap each top-level field/block with `@schemaless`
    // here. Tests that exercise validation use
    // `Document::open(_with)` directly with explicit schemas.
    let lax = laxify_for_tests(src);
    // Use an empty registry so existing tests aren't polluted with the
    // four built-in decorator schemas. Explicit `Document::open` /
    // `open_with` behaviour is tested separately.
    Document::open_with(&lax, "test", &Environment::empty()).expect("open")
}

#[test]
fn document_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Document>();
}

#[test]
fn default_scalars_resolve_to_default_types() {
    let doc = open(
        r#"
        s = "alpha"
        i = 3
        f = 2.5
        b = true
        "#,
    );
    assert_eq!(
        doc.field("s").unwrap().value().unwrap(),
        &Value::Utf8("alpha".into())
    );
    assert_eq!(doc.field("i").unwrap().value().unwrap(), &Value::I64(3));
    assert_eq!(doc.field("f").unwrap().value().unwrap(), &Value::F64(2.5));
    assert_eq!(doc.field("b").unwrap().value().unwrap(), &Value::Bool(true));
}

#[test]
fn every_typed_literal_evaluates() {
    let doc = open(
        r#"
        a = 1i8
        b = 2i16
        c = 3i32
        d = 4i64
        e = 5i128
        f = 6isize
        g = 7u8
        h = 8u16
        i = 9u32
        j = 10u64
        k = 11u128
        l = 12usize
        m = 1.5f32
        n = 2.5f64
        s_utf8  = utf8"alpha"
        s_ascii = ascii"beta"
        s_utf16 = utf16"gamma"
        s_utf32 = utf32"delta"
        "#,
    );
    assert_eq!(doc.field("a").unwrap().value().unwrap(), &Value::I8(1));
    assert_eq!(doc.field("b").unwrap().value().unwrap(), &Value::I16(2));
    assert_eq!(doc.field("c").unwrap().value().unwrap(), &Value::I32(3));
    assert_eq!(doc.field("d").unwrap().value().unwrap(), &Value::I64(4));
    assert_eq!(doc.field("e").unwrap().value().unwrap(), &Value::I128(5));
    assert_eq!(doc.field("f").unwrap().value().unwrap(), &Value::Isize(6));
    assert_eq!(doc.field("g").unwrap().value().unwrap(), &Value::U8(7));
    assert_eq!(doc.field("h").unwrap().value().unwrap(), &Value::U16(8));
    assert_eq!(doc.field("i").unwrap().value().unwrap(), &Value::U32(9));
    assert_eq!(doc.field("j").unwrap().value().unwrap(), &Value::U64(10));
    assert_eq!(doc.field("k").unwrap().value().unwrap(), &Value::U128(11));
    assert_eq!(doc.field("l").unwrap().value().unwrap(), &Value::Usize(12));
    assert_eq!(doc.field("m").unwrap().value().unwrap(), &Value::F32(1.5));
    assert_eq!(doc.field("n").unwrap().value().unwrap(), &Value::F64(2.5));
    assert_eq!(
        doc.field("s_utf8").unwrap().value().unwrap(),
        &Value::Utf8("alpha".into())
    );
    assert_eq!(
        doc.field("s_ascii").unwrap().value().unwrap(),
        &Value::Ascii("beta".into())
    );
    assert_eq!(
        doc.field("s_utf16").unwrap().value().unwrap(),
        &Value::Utf16("gamma".encode_utf16().collect())
    );
    assert_eq!(
        doc.field("s_utf32").unwrap().value().unwrap(),
        &Value::Utf32("delta".chars().collect())
    );
}

#[test]
fn strict_typing_distinguishes_widths() {
    let doc = open("a = 42i32\nb = 42i64\n");
    let a = doc.field("a").unwrap().value().unwrap();
    let b = doc.field("b").unwrap().value().unwrap();
    assert_ne!(a, b);
}

#[test]
fn field_value_caches_on_first_access() {
    let doc = open(r#"name = "alpha""#);
    let f = doc.field("name").unwrap();
    let first = f.value().unwrap() as *const Value;
    let second = f.value().unwrap() as *const Value;
    assert_eq!(first, second);
}

#[test]
fn span_is_available_without_forcing_eval() {
    let doc = open(r#"name = "alpha""#);
    let f = doc.field("name").unwrap();
    assert!(!f.span().is_empty());
    // value() not called; the OnceLock should still be empty.
    assert!(f.field_cell().value.get().is_none());
}

#[test]
fn block_field_resolves() {
    let doc = open(r#"service "web" { port = 8080 }"#);
    let b = doc.block("service").unwrap();
    assert_eq!(b.labels().unwrap(), vec![Value::Utf8("web".into())]);
    assert_eq!(b.field("port").unwrap().value().unwrap(), &Value::I64(8080));
}

#[test]
fn nested_block_field_resolves() {
    let doc = open(
        r#"
        service "web" {
          metadata {
            region = "us-east-1"
          }
        }
        "#,
    );
    let svc = doc.block("service").unwrap();
    let meta = svc.block("metadata").unwrap();
    assert_eq!(
        meta.field("region").unwrap().value().unwrap(),
        &Value::Utf8("us-east-1".into())
    );
}

#[test]
fn unknown_field_returns_none() {
    let doc = open(r#"name = "alpha""#);
    assert!(doc.field("missing").is_none());
}

#[test]
fn unknown_block_returns_none() {
    let doc = open(r#"name = "alpha""#);
    assert!(doc.block("missing").is_none());
}

#[test]
fn fields_iter_yields_only_root_fields() {
    let doc = open(
        r#"a = 1
                      b "label" { c = 2 }
                      d = 3"#,
    );
    let names: Vec<_> = doc.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(names, vec!["a".to_string(), "d".to_string()]);
}

#[test]
fn blocks_iter_yields_only_root_blocks() {
    let doc = open(
        r#"a = 1
                      b "label" { c = 2 }
                      d {}"#,
    );
    let kinds: Vec<_> = doc.blocks().map(|b| b.kind().to_string()).collect();
    assert_eq!(kinds, vec!["b".to_string(), "d".to_string()]);
}

#[test]
fn unresolved_bare_identifier_in_field_rhs_errors() {
    // Bare identifiers in expression position must resolve via
    // the scope chain or the document root, otherwise we surface
    // an UnresolvedReference. This replaces the old
    // Value::Identifier pass-through behaviour.
    let doc = open("owner = wil_taylor");
    let err = doc.field("owner").unwrap().value().unwrap_err();
    assert!(
        matches!(err, EvalError::UnresolvedReference { .. }),
        "{err:?}"
    );
}

#[test]
fn none_value_resolves() {
    let doc = open("maybe = none");
    assert_eq!(doc.field("maybe").unwrap().value().unwrap(), &Value::None);
}

#[test]
fn type_decls_are_queryable() {
    use crate::ast::BuiltinType;
    let doc = open(
        r#"
        type User {
          name: utf8
          bio:  utf8?
          link: &User?
        }
        type Empty {}
        "#,
    );
    assert_eq!(doc.type_decls().count(), 2);
    let user = doc.type_decl("User").expect("User type");
    let fields: Vec<_> = user.fields().collect();
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0].name(), "name");
    assert_eq!(fields[0].type_ref(), &TypeRef::Builtin(BuiltinType::Utf8));
    assert!(!fields[0].optional());
    assert_eq!(fields[1].name(), "bio");
    assert!(fields[1].optional());
    assert_eq!(fields[2].name(), "link");
    assert_eq!(
        fields[2].type_ref(),
        &TypeRef::Reference(Box::new(TypeRef::named(vec!["User".into()])))
    );
    assert!(fields[2].optional());
    assert!(doc.type_decl("Empty").unwrap().fields().count() == 0);
}

#[test]
fn type_decl_named_field_lookup() {
    let doc = open("type Point { x: i32 y: i32 }");
    let t = doc.type_decl("Point").unwrap();
    assert!(t.field("x").is_some());
    assert!(t.field("y").is_some());
    assert!(t.field("z").is_none());
}

#[test]
fn type_decls_dont_appear_in_field_or_block_iteration() {
    let doc = open(
        r#"
        type User { name: utf8 }
        count = 1
        svc {}
        "#,
    );
    let field_names: Vec<_> = doc.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(field_names, vec!["count".to_string()]);
    let block_kinds: Vec<_> = doc.blocks().map(|b| b.kind().to_string()).collect();
    assert_eq!(block_kinds, vec!["svc".to_string()]);
}

#[test]
fn forward_ref_resolves_at_open() {
    let doc = open("type A { b: B }\ntype B { x: i32 }");
    let a = doc.type_decl("A").unwrap();
    let b_field = a.field("b").unwrap();
    match doc.resolve(b_field.type_ref()) {
        ResolvedType::Named(decl) => assert_eq!(decl.name(), "B"),
        _ => panic!("expected named ResolvedType::Named"),
    }
}

#[test]
fn self_ref_resolves_at_open() {
    let doc = open("type Tree { parent: Tree? }");
    let t = doc.type_decl("Tree").unwrap();
    let parent = t.field("parent").unwrap();
    match doc.resolve(parent.type_ref()) {
        ResolvedType::Named(decl) => assert_eq!(decl.name(), "Tree"),
        _ => panic!("expected ResolvedType::Named"),
    }
}

#[test]
fn unknown_type_ref_errors_at_open() {
    let err = Document::open("type X { y: NotDecl }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(
                e.message.contains("unknown type 'NotDecl'"),
                "message: {}",
                e.message
            );
            // Span covers exactly the type ident `NotDecl`.
            assert_eq!(e.span.offset(), "type X { y: ".len());
            assert_eq!(e.span.len(), "NotDecl".len());
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn duplicate_type_decl_errors_at_open() {
    let err = Document::open("type Foo { x: i32 }\ntype Foo { y: i32 }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(
                e.message.contains("duplicate declaration 'Foo'"),
                "message: {}",
                e.message
            );
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn type_and_union_with_same_name_errors() {
    let err = Document::open("type Foo {}\nunion Foo {}", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(
                e.message.contains("duplicate declaration 'Foo'"),
                "message: {}",
                e.message
            );
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn duplicate_variant_name_errors() {
    let err = Document::open("union X { A none A none }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(
                e.message.contains("duplicate variant 'A' in union 'X'"),
                "message: {}",
                e.message
            );
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn union_decls_are_queryable() {
    let doc = open(
        r#"
        type Point { x: f64 y: f64 }
        union Shape {
          Circle { radius: f64 }
          Polygon Point
          Empty none
        }
        union Maybe { Some { v: i32 } Nothing none }
        "#,
    );
    assert_eq!(doc.union_decls().count(), 2);
    let shape = doc.union_decl("Shape").expect("Shape union");
    assert_eq!(shape.variants().count(), 3);
    assert!(shape.variant("Circle").is_some());
    assert!(shape.variant("missing").is_none());
}

#[test]
fn variant_record_fields_iterate() {
    let doc =
        open("type Point { x: f64 y: f64 }\nunion Shape { Circle { radius: f64 center: Point } }");
    let shape = doc.union_decl("Shape").unwrap();
    let circle = shape.variant("Circle").unwrap();
    assert!(matches!(circle.body(), VariantBodyView::Record));
    let names: Vec<_> = circle.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(names, vec!["radius".to_string(), "center".to_string()]);
}

#[test]
fn variant_type_ref_body_resolves() {
    let doc = open("type Point { x: f64 y: f64 }\nunion Shape { Polygon Point }");
    let shape = doc.union_decl("Shape").unwrap();
    let v = shape.variant("Polygon").unwrap();
    match v.body() {
        VariantBodyView::TypeRef(t) => assert_eq!(*t, TypeRef::named(vec!["Point".into()])),
        _ => panic!("expected TypeRef body"),
    }
}

#[test]
fn variant_unit_body() {
    let doc = open("union Maybe { Nothing none }");
    let m = doc.union_decl("Maybe").unwrap();
    let n = m.variant("Nothing").unwrap();
    assert!(matches!(n.body(), VariantBodyView::Unit));
    assert_eq!(n.fields().count(), 0);
}

#[test]
fn resolve_union_returns_union() {
    let doc = open("union Shape { Empty none }\ntype Box { contents: Shape }");
    let b = doc.type_decl("Box").unwrap();
    let contents = b.field("contents").unwrap();
    match doc.resolve(contents.type_ref()) {
        ResolvedType::Union(u) => assert_eq!(u.name(), "Shape"),
        _ => panic!("expected union"),
    }
}

#[test]
fn unknown_variant_body_type_errors() {
    let err = Document::open("union X { V NotDecl }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(
                e.message.contains("unknown type 'NotDecl'"),
                "message: {}",
                e.message
            );
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn namespace_sets_file_ns_and_qualifies_decls() {
    let doc = open("namespace foo.bar\ntype X {}");
    assert_eq!(doc.namespace(), &["foo".to_string(), "bar".to_string()]);
    let x = doc.type_decl("foo.bar.X").expect("found");
    assert_eq!(x.full_name(), "foo.bar.X");
    assert_eq!(x.name(), "X");
}

#[test]
fn dotted_decl_name_extends_file_ns() {
    let doc = open("namespace foo\ntype a.b.X {}");
    assert!(doc.type_decl("foo.a.b.X").is_some());
    let x = doc.type_decl("foo.a.b.X").unwrap();
    assert_eq!(x.name(), "X");
    assert_eq!(x.full_name(), "foo.a.b.X");
    assert_eq!(
        x.namespace(),
        vec!["foo".to_string(), "a".to_string(), "b".to_string()]
    );
}

#[test]
fn local_name_resolves_within_file_ns() {
    let doc = open(
        r#"
        namespace app
        type X { name: utf8 }
        type Y { f: X }
        "#,
    );
    let y = doc.type_decl("app.Y").unwrap();
    match doc.resolve(y.field("f").unwrap().type_ref()) {
        ResolvedType::Named(d) => assert_eq!(d.full_name(), "app.X"),
        _ => panic!("expected Named"),
    }
}

#[test]
fn item_alias_with_as_resolves() {
    let doc = open(
        r#"
        type a.b.Baz {}
        use a.b.Baz as MB
        type Q { f: MB }
        "#,
    );
    let q = doc.type_decl("Q").unwrap();
    match doc.resolve(q.field("f").unwrap().type_ref()) {
        ResolvedType::Named(d) => assert_eq!(d.full_name(), "a.b.Baz"),
        _ => panic!("expected Named"),
    }
}

#[test]
fn wildcard_import_resolves_bare_name() {
    let doc = open(
        r#"
        type a.b.Baz {}
        use a.b
        type Q { f: Baz }
        "#,
    );
    let q = doc.type_decl("Q").unwrap();
    match doc.resolve(q.field("f").unwrap().type_ref()) {
        ResolvedType::Named(d) => assert_eq!(d.full_name(), "a.b.Baz"),
        _ => panic!("expected Named"),
    }
}

#[test]
fn namespace_alias_with_as_resolves() {
    let doc = open(
        r#"
        type a.b.Baz {}
        use a.b as B
        type Q { f: B.Baz }
        "#,
    );
    let q = doc.type_decl("Q").unwrap();
    match doc.resolve(q.field("f").unwrap().type_ref()) {
        ResolvedType::Named(d) => assert_eq!(d.full_name(), "a.b.Baz"),
        _ => panic!("expected Named"),
    }
}

#[test]
fn brace_list_imports_each_item() {
    let doc = open(
        r#"
        type a.b.X {}
        type a.b.Y {}
        use a.b.{X, Y as Z}
        type Q { f1: X f2: Z }
        "#,
    );
    let q = doc.type_decl("Q").unwrap();
    match doc.resolve(q.field("f1").unwrap().type_ref()) {
        ResolvedType::Named(d) => assert_eq!(d.full_name(), "a.b.X"),
        _ => panic!("f1"),
    }
    match doc.resolve(q.field("f2").unwrap().type_ref()) {
        ResolvedType::Named(d) => assert_eq!(d.full_name(), "a.b.Y"),
        _ => panic!("f2"),
    }
}

#[test]
fn namespace_must_be_first_item() {
    let err = Document::open("type X {}\nnamespace foo", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => assert!(
            e.message.contains("must be the first item"),
            "{}",
            e.message
        ),
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn duplicate_namespace_errors() {
    let err = Document::open("namespace foo\nnamespace bar", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(e.message.contains("duplicate namespace"), "{}", e.message)
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn unknown_use_target_errors() {
    let err = Document::open("use foo.bar.Nope", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(e.message.contains("unknown use target"), "{}", e.message)
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn brace_list_unknown_item_errors() {
    let err = Document::open("type a.b.X {}\nuse a.b.{Nope}", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(e.message.contains("unknown use target"), "{}", e.message)
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn brace_list_on_leaf_errors() {
    // foo.bar.X is a leaf; can't do use foo.bar.X.{Y}
    let err = Document::open("type foo.bar.X {}\nuse foo.bar.X.{Y}", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(e.message.contains("expected namespace"), "{}", e.message)
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn duplicate_alias_errors() {
    let err = Document::open(
        r#"
        type a.X {}
        type b.X {}
        use a.X
        use b.X
        "#,
        "test",
    )
    .unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(e.message.contains("duplicate use alias"), "{}", e.message)
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn unions_dont_appear_in_field_or_block_iteration() {
    let doc = open(
        r#"
        union Shape { Empty none }
        count = 1
        svc {}
        "#,
    );
    let field_names: Vec<_> = doc.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(field_names, vec!["count".to_string()]);
    let block_kinds: Vec<_> = doc.blocks().map(|b| b.kind().to_string()).collect();
    assert_eq!(block_kinds, vec!["svc".to_string()]);
}

#[test]
fn resolve_reference_unwraps_to_named() {
    let doc = open("type User { name: utf8 }\ntype Post { author: &User }");
    let post = doc.type_decl("Post").unwrap();
    let author = post.field("author").unwrap();
    let resolved = doc.resolve(author.type_ref());
    let ResolvedType::Reference(inner) = resolved else {
        panic!("expected reference");
    };
    let ResolvedType::Named(decl) = *inner else {
        panic!("expected inner Named");
    };
    assert_eq!(decl.name(), "User");
}

#[test]
fn resolve_reference_to_builtin() {
    let doc = open("type Score { value: &i32 }");
    let s = doc.type_decl("Score").unwrap();
    let v = s.field("value").unwrap();
    let resolved = doc.resolve(v.type_ref());
    let ResolvedType::Reference(inner) = resolved else {
        panic!("expected reference");
    };
    let ResolvedType::Builtin(b) = *inner else {
        panic!("expected inner builtin");
    };
    assert_eq!(b, BuiltinType::I32);
}

#[test]
fn unknown_reference_target_errors() {
    let err = Document::open("type X { y: &NotDecl }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => {
            assert!(
                e.message.contains("unknown type 'NotDecl'"),
                "message: {}",
                e.message
            );
        }
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn resolve_builtin_returns_builtin() {
    let doc = open("");
    match doc.resolve(&TypeRef::Builtin(BuiltinType::I32)) {
        ResolvedType::Builtin(b) => assert_eq!(b, BuiltinType::I32),
        _ => panic!("expected builtin"),
    }
}

#[test]
fn resolve_lets_caller_walk_named_decl_fields() {
    let doc = open(
        r#"
        type Inner { a: i32 b: utf8 }
        type Outer { inner: Inner }
        "#,
    );
    let outer = doc.type_decl("Outer").unwrap();
    let inner_field = outer.field("inner").unwrap();
    let ResolvedType::Named(inner_decl) = doc.resolve(inner_field.type_ref()) else {
        panic!("expected named");
    };
    let sub_names: Vec<_> = inner_decl.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(sub_names, vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn resolve_list_of_named() {
    let doc = open("type User { name: utf8 }\ntype Q { items: list<User> }");
    let q = doc.type_decl("Q").unwrap();
    let items = q.field("items").unwrap();
    let resolved = doc.resolve(items.type_ref());
    let ResolvedType::List(inner) = resolved else {
        panic!("expected List");
    };
    let ResolvedType::Named(decl) = *inner else {
        panic!("expected Named inner");
    };
    assert_eq!(decl.name(), "User");
}

#[test]
fn resolve_tensor_keeps_dims() {
    let doc = open("type Q { w: tensor<f32, [3, N, 5]> }");
    let q = doc.type_decl("Q").unwrap();
    let w = q.field("w").unwrap();
    let resolved = doc.resolve(w.type_ref());
    let ResolvedType::Tensor { element, dims } = resolved else {
        panic!("expected Tensor");
    };
    let ResolvedType::Builtin(b) = *element else {
        panic!("expected Builtin element");
    };
    assert_eq!(b, BuiltinType::F32);
    assert_eq!(
        dims,
        &[
            TensorDim::Fixed(3),
            TensorDim::Symbolic("N".into()),
            TensorDim::Fixed(5),
        ]
    );
}

#[test]
fn unknown_list_element_type_errors() {
    let err = Document::open("type Q { items: list<NotDecl> }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => assert!(
            e.message.contains("unknown type 'NotDecl'"),
            "{}",
            e.message
        ),
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn unknown_tensor_element_type_errors() {
    let err = Document::open("type Q { w: tensor<NotDecl, [4]> }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => assert!(
            e.message.contains("unknown type 'NotDecl'"),
            "{}",
            e.message
        ),
        _ => panic!("expected syntax error"),
    }
}

/// The message of the syntax error `src` fails to open with.
fn open_syntax_message(src: &str) -> String {
    match Document::open(src, "test").unwrap_err() {
        ParseError::Syntax(e) => e.message.clone(),
        other => panic!("expected syntax error, got {other:?}"),
    }
}

#[test]
fn unknown_fn_item_parameter_type_errors() {
    let msg = open_syntax_message("fn f(x: NotDecl) -> i64 1");
    assert!(msg.contains("unknown type 'NotDecl'"), "{msg}");
}

#[test]
fn unknown_fn_return_type_errors() {
    let msg = open_syntax_message("let f = fn(x: i64) -> NotDecl x");
    assert!(msg.contains("unknown type 'NotDecl'"), "{msg}");
}

#[test]
fn unknown_type_in_nested_lambda_errors() {
    let msg = open_syntax_message(
        "@document type D { xs: list<i64>? }\nxs = map([1], fn(x: list<NotDecl>) -> i64 1)",
    );
    assert!(msg.contains("unknown type 'NotDecl'"), "{msg}");
}

#[test]
fn unknown_type_in_block_lambda_errors() {
    let msg = open_syntax_message(
        "@block(\"b\") type B { @inline(0) id: identifier  n: i64? }\n\
         @document type D { @children(\"b\") bs: list<B> }\n\
         b one { n = { let g = fn(y: NotDecl) -> i64 2; g(1) } }",
    );
    assert!(msg.contains("unknown type 'NotDecl'"), "{msg}");
}

#[test]
fn signature_accepts_notation_words_and_bare_interfaces() {
    let doc = open(
        "interface Shape { area: f64 }\n\
         type Point { x: i64 }\n\
         @document type D { n: i64? }\n\
         fn a(x: any) -> any x\n\
         fn b(x: number, y: integer) -> number x\n\
         fn c(r: record, s: Shape) -> list<any> [r]\n\
         fn d(f: fn(any) -> any, p: &Point) -> fn(record) -> integer f\n\
         n = 1",
    );
    assert!(doc.field("n").is_some());
}

#[test]
fn signature_rejects_type_variables_and_never() {
    for ty in ["T", "never"] {
        let msg = open_syntax_message(&format!("fn f(x: {ty}) -> i64 1"));
        assert!(msg.contains(&format!("unknown type '{ty}'")), "{msg}");
    }
}

#[test]
fn function_typed_field_accepts_signature_words() {
    let doc = open(
        "type T { f: fn(any, number) -> list<record> }\n\
         type L { lower = fn(x: integer) -> list<any> [x] }\n\
         @document type D { n: i64? }\n\
         n = 1",
    );
    assert!(doc.field("n").is_some());
}

#[test]
fn function_typed_field_still_rejects_unknown_names() {
    let msg = open_syntax_message("type T { f: fn(any) -> NotDecl }");
    assert!(msg.contains("unknown type 'NotDecl'"), "{msg}");
}

#[test]
fn notation_words_are_not_field_types() {
    let msg = open_syntax_message("type Q { r: record }");
    assert!(msg.contains("unknown type 'record'"), "{msg}");
}

#[test]
fn list_of_reference_resolves() {
    let doc = open("type T { x: i32 }\ntype Q { items: list<&T> }");
    let q = doc.type_decl("Q").unwrap();
    let resolved = doc.resolve(q.field("items").unwrap().type_ref());
    let ResolvedType::List(inner) = resolved else {
        panic!("expected List");
    };
    let ResolvedType::Reference(inner2) = *inner else {
        panic!("expected Reference inner");
    };
    let ResolvedType::Named(d) = *inner2 else {
        panic!("expected Named");
    };
    assert_eq!(d.name(), "T");
}

#[test]
fn symbol_sets_are_queryable() {
    let doc = open(
        r#"
        symbol_set Color { red green blue }
        symbol_set Mood { warm cool }
        "#,
    );
    assert_eq!(doc.symbol_sets().count(), 2);
    let color = doc.symbol_set("Color").expect("Color");
    assert_eq!(color.symbols().count(), 3);
    assert!(color.has("red"));
    assert!(!color.has("missing"));
}

#[test]
fn resolve_named_symbol_set() {
    let doc = open("symbol_set Color { red green }\ntype Q { f: Color }");
    let q = doc.type_decl("Q").unwrap();
    let f = q.field("f").unwrap();
    match doc.resolve(f.type_ref()) {
        ResolvedType::SymbolSet(s) => assert_eq!(s.name(), "Color"),
        _ => panic!("expected SymbolSet"),
    }
}

#[test]
fn duplicate_symbol_in_set_errors() {
    let err = Document::open("symbol_set X { a a }", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => assert!(
            e.message.contains("duplicate symbol 'a' in symbol_set 'X'"),
            "{}",
            e.message
        ),
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn symbol_set_collides_with_type_name() {
    let err = Document::open("type Foo {}\nsymbol_set Foo {}", "test").unwrap_err();
    match err {
        ParseError::Syntax(e) => assert!(
            e.message.contains("duplicate declaration 'Foo'"),
            "{}",
            e.message
        ),
        _ => panic!("expected syntax error"),
    }
}

#[test]
fn symbol_value_evaluates() {
    let doc = open("tag = :wide");
    assert_eq!(
        doc.field("tag").unwrap().value().unwrap(),
        &Value::Symbol("wide".into())
    );
}

#[test]
fn symbol_sets_dont_appear_in_field_or_block_iteration() {
    let doc = open(
        r#"
        symbol_set Color { red green }
        count = 1
        svc {}
        "#,
    );
    let field_names: Vec<_> = doc.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(field_names, vec!["count".to_string()]);
    let block_kinds: Vec<_> = doc.blocks().map(|b| b.kind().to_string()).collect();
    assert_eq!(block_kinds, vec!["svc".to_string()]);
}

#[test]
fn decorator_iterator_on_type() {
    let doc = open(r#"@deprecated("X") type Foo {}"#);
    let t = doc.type_decl("Foo").unwrap();
    let decs: Vec<_> = t.decorators().collect();
    assert_eq!(decs.len(), 1);
    assert_eq!(decs[0].name(), "deprecated");
    assert_eq!(decs[0].positional().unwrap(), vec![Value::Utf8("X".into())]);
}

#[test]
fn decorator_iterator_on_field() {
    let doc = open("type T { @max(64) name: utf8 }");
    let t = doc.type_decl("T").unwrap();
    let f = t.field("name").unwrap();
    let decs: Vec<_> = f.decorators().collect();
    assert_eq!(decs.len(), 1);
    assert_eq!(decs[0].name(), "max");
    assert_eq!(decs[0].positional().unwrap(), vec![Value::I64(64)]);
}

#[test]
fn decorator_iterator_on_variant() {
    let doc = open("union U { @hidden Circle { radius: f64 } }");
    let u = doc.union_decl("U").unwrap();
    let v = u.variant("Circle").unwrap();
    let decs: Vec<_> = v.decorators().collect();
    assert_eq!(decs.len(), 1);
    assert_eq!(decs[0].name(), "hidden");
}

#[test]
fn decorator_iterator_on_symbol_entry() {
    let doc = open("symbol_set C { @default red green }");
    let s = doc.symbol_set("C").unwrap();
    let entries: Vec<_> = s.symbols().collect();
    assert_eq!(entries[0].decorators().count(), 1);
    assert_eq!(entries[1].decorators().count(), 0);
}

#[test]
fn decorator_named_args_via_helper() {
    let doc = open("@v(min = 1, max = 10) type X {}");
    let x = doc.type_decl("X").unwrap();
    let d = x.decorators().next().unwrap();
    assert_eq!(d.named_arg("min").unwrap().unwrap(), Value::I64(1));
    assert_eq!(d.named_arg("max").unwrap().unwrap(), Value::I64(10));
    assert!(d.named_arg("missing").is_none());
}

#[test]
fn decorator_with_symbol_arg() {
    let doc = open("@tagged(:enabled) type X {}");
    let x = doc.type_decl("X").unwrap();
    let d = x.decorators().next().unwrap();
    assert_eq!(
        d.positional().unwrap(),
        vec![Value::Symbol("enabled".into())]
    );
}

#[test]
fn decorator_with_none_arg() {
    let doc = open("@default(none) type X {}");
    let x = doc.type_decl("X").unwrap();
    let d = x.decorators().next().unwrap();
    assert_eq!(d.positional().unwrap(), vec![Value::None]);
}

#[test]
fn decorator_dotted_name_full_name() {
    let doc = open("@a.b.c type X {}");
    let x = doc.type_decl("X").unwrap();
    let d = x.decorators().next().unwrap();
    assert_eq!(d.full_name(), "a.b.c");
    assert_eq!(d.name(), "c");
}

#[test]
fn block_schema_lookup() {
    let doc = open(r#"@block("service") type Service {}"#);
    let s = doc.block_schema("service").expect("Service schema");
    assert_eq!(s.name(), "Service");
    assert!(doc.block_schema("nope").is_none());
}

#[test]
fn decorator_schema_lookup() {
    let doc = open(r#"@decorator("max") type MaxDec { value: i64 }"#);
    let s = doc.decorator_schema("max").expect("max schema");
    assert_eq!(s.name(), "MaxDec");
}

#[test]
fn declared_decorators_include_builtins_local_and_imported_schemas() {
    let doc = open_with_libs(
        "import <decorators.wcl>\n@decorator(\"local\") @decorator(\"local_alias\") type Local {}\n",
        &[(
            "decorators.wcl",
            "@decorator(\"imported\") type Imported {}\n",
        )],
    );

    let declared: Vec<_> = doc
        .declared_decorators()
        .map(|(name, schema)| (name, schema.name().to_string()))
        .collect();

    assert!(
        declared.contains(&("connections".to_string(), "Connections".to_string())),
        "{declared:?}"
    );
    assert!(
        declared.contains(&("local".to_string(), "Local".to_string())),
        "{declared:?}"
    );
    assert!(
        declared.contains(&("local_alias".to_string(), "Local".to_string())),
        "{declared:?}"
    );
    assert!(
        declared.contains(&("imported".to_string(), "Imported".to_string())),
        "{declared:?}"
    );
}

#[test]
fn qualified_decorator_resolves_schema_in_named_namespace() {
    let doc = open_with_libs(
        r#"
        import <one.wcl>
        import <two.wcl>
        @two.note(message = "selected") type Target {}
        "#,
        &[
            (
                "one.wcl",
                r#"namespace one
                @decorator("note") type OneNote { code: i64 }
                "#,
            ),
            (
                "two.wcl",
                r#"namespace two
                @decorator("note") type TwoNote { message: utf8 }
                "#,
            ),
        ],
    );
    let decorator = doc
        .type_decl("Target")
        .expect("target type")
        .decorators()
        .next()
        .expect("decorator");

    assert_eq!(
        decorator.schema().expect("qualified schema").full_name(),
        "two.TwoNote"
    );
    assert_eq!(
        decorator
            .resolved_arg_value("message")
            .expect("declared slot")
            .expect("argument evaluates"),
        Value::Utf8("selected".to_string())
    );
    assert!(decorator.resolved_arg_value("code").is_none());
}

#[test]
fn qualified_decorator_dispatches_union_slot_in_schema_namespace() {
    let doc = open_with_libs(
        r#"
        import <one.wcl>
        import <two.wcl>
        @two.select(message = "selected") type Target {}
        "#,
        &[
            (
                "one.wcl",
                r#"namespace one
                union Choice { One { code: i64 } }
                @decorator("select") type Select { value: Choice }
                "#,
            ),
            (
                "two.wcl",
                r#"namespace two
                union Choice { Two { message: utf8 } }
                @decorator("select") type Select { value: Choice }
                "#,
            ),
        ],
    );
    let decorator = doc
        .type_decl("Target")
        .expect("target type")
        .decorators()
        .next()
        .expect("decorator");

    let value = decorator
        .resolved_arg_value("value")
        .expect("union slot")
        .expect("dispatch succeeds");
    assert!(
        matches!(
            value,
            Value::Variant { ref union, ref variant, .. }
                if union.iter().map(String::as_str).eq(["Choice"]) && variant == "Two"
        ),
        "{value:?}"
    );
}

#[test]
fn bare_decorator_prefers_schema_in_use_site_namespace() {
    let doc = open_with_libs(
        "import <other.wcl>\nimport <app_schema.wcl>\nimport <app_data.wcl>\n\
         @decorator(\"note\") type RootNote { root: utf8 }\n",
        &[
            (
                "other.wcl",
                r#"namespace other
                @decorator("note") type OtherNote { other: utf8 }
                "#,
            ),
            (
                "app_schema.wcl",
                r#"namespace app
                @decorator("note") type AppNote { local: utf8 }
                "#,
            ),
            (
                "app_data.wcl",
                r#"namespace app
                @note(local = "selected") type Target {}
                "#,
            ),
        ],
    );
    let decorator = doc
        .type_decl("app.Target")
        .expect("imported target type")
        .decorators()
        .next()
        .expect("decorator");

    assert_eq!(
        decorator
            .schema()
            .expect("same-namespace schema")
            .full_name(),
        "app.AppNote"
    );
    assert_eq!(
        decorator
            .resolved_arg_value("local")
            .expect("declared slot")
            .expect("argument evaluates"),
        Value::Utf8("selected".to_string())
    );
}

#[test]
fn bare_decorator_falls_back_to_first_schema_when_context_and_root_have_none() {
    let doc = open_with_libs(
        r#"
        import <one.wcl>
        import <two.wcl>
        @note(code = 1) type Target {}
        "#,
        &[
            (
                "one.wcl",
                r#"namespace one
                @decorator("note") type OneNote { code: i64 }
                "#,
            ),
            (
                "two.wcl",
                r#"namespace two
                @decorator("note") type TwoNote { message: utf8 }
                "#,
            ),
        ],
    );
    let decorator = doc
        .type_decl("Target")
        .expect("target type")
        .decorators()
        .next()
        .expect("decorator");

    assert_eq!(
        decorator
            .schema()
            .expect("first fallback schema")
            .full_name(),
        "one.OneNote"
    );
}

#[test]
fn bare_decorator_prefers_root_authored_schema_before_imported_fallback() {
    let doc = open_with_libs(
        r#"
        import <other.wcl>
        import <app_data.wcl>
        @decorator("note") type RootNote { root: utf8 }
        "#,
        &[
            (
                "other.wcl",
                r#"namespace other
                @decorator("note") type OtherNote { other: utf8 }
                "#,
            ),
            (
                "app_data.wcl",
                r#"namespace app
                @note(root = "selected") type Target {}
                "#,
            ),
        ],
    );
    let decorator = doc
        .type_decl("app.Target")
        .expect("imported target type")
        .decorators()
        .next()
        .expect("decorator");

    assert_eq!(
        decorator
            .schema()
            .expect("root fallback schema")
            .full_name(),
        "RootNote"
    );
}

#[test]
fn qualified_decorator_expands_namespace_alias() {
    let doc = open_with_libs(
        r#"
        import <one.wcl>
        import <two.wcl>
        use one as annotations
        @annotations.note(code = 7) type Target {}
        "#,
        &[
            (
                "one.wcl",
                r#"namespace one
                @decorator("note") type OneNote { code: i64 }
                "#,
            ),
            (
                "two.wcl",
                r#"namespace two
                @decorator("note") type TwoNote { message: utf8 }
                "#,
            ),
        ],
    );
    let decorator = doc
        .type_decl("Target")
        .expect("target type")
        .decorators()
        .next()
        .expect("decorator");

    assert_eq!(
        decorator.schema().expect("aliased schema").full_name(),
        "one.OneNote"
    );
}

#[test]
fn unknown_decorator_qualifier_is_spanned_on_full_name() {
    let src = r#"
        @document type Root { @children("item") items: list<Item> }
        @block("item") type Item { value: utf8 }
        @missing.note item { value = "ok" }
    "#;
    let doc = Document::open(src, "test.wcl").expect("opens");

    let error = doc
        .schema_errors()
        .into_iter()
        .find(|error| {
            matches!(
                error,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::UndeclaredDecorator,
                    ..
                }
            )
        })
        .expect("unknown decorator violation");
    let EvalError::SchemaViolation { span, .. } = error else {
        unreachable!()
    };

    assert_eq!(span.offset(), src.find("missing.note").unwrap());
    assert_eq!(span.len(), "missing.note".len());
}

#[test]
fn inline_slot_helper() {
    let doc = open("type Q { @inline(2) f: utf8 }");
    let q = doc.type_decl("Q").unwrap();
    assert_eq!(q.field("f").unwrap().inline_slot(), Some(2));
}

#[test]
fn inline_slot_returns_none_when_decorator_absent() {
    let doc = open("type Q { f: utf8 }");
    let q = doc.type_decl("Q").unwrap();
    assert_eq!(q.field("f").unwrap().inline_slot(), None);
}

#[test]
fn default_value_helper() {
    let doc = open("type Q { @default(8080) port: u32? }");
    let q = doc.type_decl("Q").unwrap();
    assert_eq!(
        q.field("port").unwrap().default_value(),
        Some(Value::I64(8080))
    );
}

#[test]
fn default_value_with_symbol_arg() {
    let doc = open("type Q { @default(:enabled) mode: symbol }");
    let q = doc.type_decl("Q").unwrap();
    assert_eq!(
        q.field("mode").unwrap().default_value(),
        Some(Value::Symbol("enabled".into()))
    );
}

#[test]
fn mixed_block_labels_round_trip() {
    let doc = open(r#"service web "prod" { port = 1 }"#);
    let b = doc.block("service").unwrap();
    let labels = b.labels().unwrap();
    assert_eq!(
        labels,
        vec![Value::Identifier("web".into()), Value::Utf8("prod".into())]
    );
}

#[test]
fn block_label_can_be_any_value() {
    let doc = open(r#"slot 0 :enabled 1.5 { x = 1 }"#);
    let b = doc.block("slot").unwrap();
    let labels = b.labels().unwrap();
    assert_eq!(labels.len(), 3);
    assert_eq!(labels[0], Value::I64(0));
    assert_eq!(labels[1], Value::Symbol("enabled".into()));
    assert_eq!(labels[2], Value::F64(1.5));
}

#[test]
fn cycle_error_renders() {
    let err = EvalError::Cycle {
        field: "x".into(),
        origin: None,
        span: SourceSpan::new(0.into(), 1),
    };
    let s = format!("{}", err);
    assert!(s.contains("cycle"));
}

// ─── Evaluator (builtins + operators + identifier resolution) ────

fn env_with_test_builtins() -> Environment {
    use crate::functions::from_fn;
    let mut env = Environment::empty();
    env.add_builtin("upper", from_fn(|s: String| s.to_uppercase()));
    env.add_builtin("len", from_fn(|s: String| s.len() as i64));
    env.add_builtin("add", from_fn(|a: i64, b: i64| a + b));
    env.add_builtin(
        "die",
        from_fn(|s: String| -> Result<i64, String> { Err(s) }),
    );
    env
}

fn open_with_builtins(src: &str) -> Document {
    // Same lax wrap as `open()` so the strict-validation default
    // doesn't fail every eval test on `NoDocumentSchema`.
    let lax = laxify_for_tests(src);
    Document::open_with(&lax, "test", &env_with_test_builtins()).expect("open")
}

#[test]
fn eval_call_literal_arg() {
    let doc = open_with_builtins(r#"out = upper("hi")"#);
    assert_eq!(
        doc.field("out").unwrap().value().unwrap(),
        &Value::Utf8("HI".into())
    );
}

#[test]
fn eval_call_identifier_arg_resolves_via_field_lookup() {
    let doc = open_with_builtins(
        r#"
        name = "alpha"
        out  = upper(name)
        "#,
    );
    assert_eq!(
        doc.field("out").unwrap().value().unwrap(),
        &Value::Utf8("ALPHA".into())
    );
}

#[test]
fn eval_call_nested() {
    let doc = open_with_builtins(r#"n = add(len("ab"), 1)"#);
    assert_eq!(doc.field("n").unwrap().value().unwrap(), &Value::I64(3));
}

#[test]
fn eval_unknown_builtin_errors() {
    let doc = open_with_builtins("x = nope()");
    let err = doc.field("x").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::UnknownBuiltin { .. }));
}

#[test]
fn eval_arity_mismatch_errors() {
    let doc = open_with_builtins(r#"x = upper("a", "b")"#);
    let err = doc.field("x").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::BuiltinArity { .. }));
}

#[test]
fn eval_type_mismatch_errors_at_builtin() {
    let doc = open_with_builtins("x = upper(42)");
    let err = doc.field("x").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::BuiltinTypeMismatch { .. }));
}

#[test]
fn eval_fallible_builtin_propagates_error() {
    let doc = open_with_builtins(r#"x = die("boom")"#);
    let err = doc.field("x").unwrap().value().unwrap_err();
    let EvalError::BuiltinTypeMismatch { message, .. } = err else {
        panic!("expected BuiltinTypeMismatch, got {err:?}");
    };
    assert!(message.contains("boom"), "{message}");
}

#[test]
fn eval_arithmetic_precedence() {
    let doc = open_with_builtins("x = 1 + 2 * 3");
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::I64(7));
}

#[test]
fn eval_unary_neg_and_paren() {
    let doc = open_with_builtins("x = -(1 + 2)");
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::I64(-3));
}

/// Integer `/` and `%` by zero are a diagnostic carrying the operator's
/// span, not a Rust panic — every host that evaluates a field (CLI, LSP,
/// the editor's commit pipeline, wdoc builds) inherits this path.
#[test]
fn eval_integer_division_by_zero_errors() {
    for src in ["x = 4 / 0", "x = 4 % 0", "x = 4u8 / 0u8", "x = 4u8 % 0u8"] {
        let doc = open_with_builtins(src);
        let err = doc.field("x").unwrap().value().unwrap_err();
        let EvalError::Arithmetic { fault, .. } = &err else {
            panic!("expected Arithmetic for `{src}`, got {err:?}");
        };
        assert_eq!(*fault, ArithmeticFault::DivideByZero, "{src}");
    }
}

/// The diagnostic points at the operation, not at the whole field: the
/// span is the failing binary expression's, so `miette` underlines the
/// inner `4 / 0` of `1 + 4 / 0` and a host can seek straight to it.
#[test]
fn eval_arithmetic_error_span_covers_the_failing_expression() {
    // Spans index the source the document was opened over, wrap included.
    let src = laxify_for_tests("x = 1 + 4 / 0");
    let doc = open_with_builtins("x = 1 + 4 / 0");
    let err = doc.field("x").unwrap().value().unwrap_err();
    let EvalError::Arithmetic { span, .. } = &err else {
        panic!("expected Arithmetic, got {err:?}");
    };
    let start = span.offset();
    assert_eq!(&src[start..start + span.len()], "4 / 0");
}

/// Float division keeps IEEE semantics — `inf` / `NaN`, never an error.
#[test]
fn eval_float_division_by_zero_is_infinite() {
    let doc = open_with_builtins("x = 4.0 / 0.0");
    let Value::F64(v) = doc.field("x").unwrap().value().unwrap() else {
        panic!("expected f64");
    };
    assert!(v.is_infinite(), "{v}");
}

/// Same-typed integer arithmetic wraps in release and panics in debug;
/// both are wrong for a config language, so overflow is a diagnostic too.
#[test]
fn eval_integer_overflow_errors() {
    for (src, ty) in [
        ("x = 127i8 + 1i8", "i8"),
        ("x = -128i8 - 1i8", "i8"),
        ("x = 127i8 * 2i8", "i8"),
        ("x = 255u8 + 1u8", "u8"),
    ] {
        let doc = open_with_builtins(src);
        let err = doc.field("x").unwrap().value().unwrap_err();
        let EvalError::Arithmetic { fault, .. } = &err else {
            panic!("expected Arithmetic for `{src}`, got {err:?}");
        };
        assert_eq!(*fault, ArithmeticFault::overflow(ty), "{src}");
    }
}

/// `-i8::MIN` has no answer in `i8`; the same guard covers unary negation.
#[test]
fn eval_unary_neg_overflow_errors() {
    let doc = open_with_builtins("low = -128i8\nx = -low");
    let err = doc.field("x").unwrap().value().unwrap_err();
    let EvalError::Arithmetic { fault, .. } = &err else {
        panic!("expected Arithmetic, got {err:?}");
    };
    assert_eq!(*fault, ArithmeticFault::overflow("i8"));
}

/// `MIN % -1` is `0`, even though the matching division overflows —
/// `checked_rem` reports it as an overflow, and `%` must not repeat that.
/// `MIN / -1` really has no answer, so it stays an error.
#[test]
fn eval_min_rem_negative_one_is_zero_but_div_overflows() {
    let doc = open_with_builtins("low = -128i8\nr = low % -1i8\nd = low / -1i8");
    assert_eq!(doc.field("r").unwrap().value().unwrap(), &Value::I8(0));
    let err = doc.field("d").unwrap().value().unwrap_err();
    let EvalError::Arithmetic { fault, .. } = &err else {
        panic!("expected Arithmetic, got {err:?}");
    };
    assert_eq!(*fault, ArithmeticFault::overflow("i8"));
}

/// An arithmetic fault is an ordinary evaluation error, so `try`/`catch`
/// recovers from it like any other.
#[test]
fn eval_division_by_zero_is_catchable() {
    let doc = open_with_builtins("x = try 4 / 0 catch e { 99 }");
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::I64(99));
}

fn eval_x(src: &str) -> Value {
    let doc = open_with_builtins(src);
    doc.field("x")
        .unwrap()
        .value()
        .unwrap_or_else(|e| panic!("`{src}`: {e:?}"))
        .clone()
}

#[test]
fn eval_bitwise_operators_on_same_width_operands() {
    for (src, want) in [
        ("x = 0xF0u32 & 0x3Cu32", Value::U32(0x30)),
        ("x = 0xF0u32 | 0x0Fu32", Value::U32(0xFF)),
        ("x = 0xFFu8 ^ 0x0Fu8", Value::U8(0xF0)),
        ("x = 1u32 << 3u32", Value::U32(8)),
        ("x = 256 >> 4", Value::I64(16)),
        ("x = 6 & 3", Value::I64(2)),
        ("x = 1usize << 63", Value::Usize(1 << 63)),
        ("x = 1u128 << 127", Value::U128(1 << 127)),
        ("x = -1i128 >> 127", Value::I128(-1)),
    ] {
        assert_eq!(eval_x(src), want, "{src}");
    }
}

#[test]
fn eval_bitwise_mixed_widths_promote_like_arithmetic() {
    // `& | ^` promote a mixed pair to `i128`, exactly as `+` does.
    assert_eq!(eval_x("x = 0xF0u8 & 0x3Cu16"), Value::I128(0x30));
    assert_eq!(eval_x("x = 1u8 | 2i64"), Value::I128(3));
    // A `u128` above `i128::MAX` has nowhere to promote to.
    let doc = open_with_builtins("x = 340282366920938463463374607431768211455u128 & 1u8");
    let err = doc.field("x").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::TypeMismatch { .. }), "{err:?}");
}

#[test]
fn eval_shift_keeps_the_left_type_whatever_the_amount_type() {
    assert_eq!(eval_x("x = 1u8 << 7u64"), Value::U8(128));
    assert_eq!(eval_x("x = 0x80000000u32 >> 31i8"), Value::U32(1));
    // Bits shifted out are discarded, not an overflow.
    assert_eq!(eval_x("x = 128u8 << 1"), Value::U8(0));
    assert_eq!(eval_x("x = 0xFFu8 >> 4"), Value::U8(0x0F));
}

#[test]
fn eval_signed_shift_right_is_arithmetic() {
    assert_eq!(eval_x("x = -16i8 >> 2"), Value::I8(-4));
    assert_eq!(eval_x("x = -1 >> 63"), Value::I64(-1));
    // Unsigned fills with zeros.
    assert_eq!(eval_x("x = 0x80u8 >> 7"), Value::U8(1));
}

#[test]
fn eval_shift_amount_out_of_range_errors() {
    for (src, ty, bits, amount) in [
        ("x = 1u32 << 32", "u32", 32, "32"),
        ("x = 1u32 >> -1", "u32", 32, "-1"),
        ("x = 1i8 << 8u8", "i8", 8, "8"),
        ("x = 1 >> 64", "i64", 64, "64"),
        (
            "x = 1 << 340282366920938463463374607431768211455u128",
            "i64",
            64,
            "340282366920938463463374607431768211455",
        ),
    ] {
        let doc = open_with_builtins(src);
        let err = doc.field("x").unwrap().value().unwrap_err();
        let EvalError::Arithmetic { fault, .. } = &err else {
            panic!("expected Arithmetic for `{src}`, got {err:?}");
        };
        assert_eq!(
            *fault,
            ArithmeticFault::ShiftOutOfRange {
                ty: ty.into(),
                bits,
                amount: amount.into(),
            },
            "{src}"
        );
    }
}

#[test]
fn eval_bitwise_not_flips_within_the_operand_type() {
    assert_eq!(eval_x("x = ~0u8"), Value::U8(255));
    assert_eq!(eval_x("x = ~0x0Fu16"), Value::U16(0xFFF0));
    assert_eq!(eval_x("x = ~0"), Value::I64(-1));
    assert_eq!(eval_x("x = ~5i8"), Value::I8(-6));
}

#[test]
fn eval_bitwise_on_float_or_bool_is_a_type_mismatch() {
    for src in [
        "x = 1.0 & 1",
        "x = 1 | 2.0",
        "x = true ^ false",
        "x = 1 << 1.0",
        "x = 1.5 >> 1",
        "x = true << 1",
    ] {
        let doc = open_with_builtins(src);
        let err = doc.field("x").unwrap().value().unwrap_err();
        assert!(
            matches!(err, EvalError::TypeMismatch { .. }),
            "`{src}`: {err:?}"
        );
    }
    for src in ["x = ~1.5", "x = ~true"] {
        let doc = open_with_builtins(src);
        let err = doc.field("x").unwrap().value().unwrap_err();
        assert!(
            matches!(err, EvalError::UnaryTypeMismatch { .. }),
            "`{src}`: {err:?}"
        );
    }
}

#[test]
fn eval_bitwise_precedence_against_comparison_and_arithmetic() {
    assert_eq!(eval_x("x = 6 & 3 == 2"), Value::Bool(true));
    assert_eq!(eval_x("x = 1 | 2 ^ 3 & 4 << 1 + 1"), Value::I64(3));
    assert_eq!(eval_x("x = 1 << 2 + 1"), Value::I64(8));
}

#[test]
fn eval_table_cell_bitor_inside_parens() {
    let doc = Document::open(
        r#"
        @table("flag")
        type Flag { name: utf8  mask: i64 }

        @block("set")
        type Set { @children("flag") flags: list<Flag> }

        set s {
          flags:
            | "rw" | (1 | 2) |
            | "x"  | 1 << 2  |
        }
        "#,
        "test",
    )
    .expect("open");
    let flags = doc.get("set.flags").expect("flags");
    let labels = |i| flags.row(i).unwrap().as_block().unwrap().labels().unwrap();
    assert_eq!(labels(0)[1], Value::I64(3));
    assert_eq!(labels(1)[1], Value::I64(4));
}

#[test]
fn eval_comparison_returns_bool() {
    let doc = open_with_builtins("a = 2 > 1\nb = 2 == 1\nc = 2 != 1");
    assert_eq!(doc.field("a").unwrap().value().unwrap(), &Value::Bool(true));
    assert_eq!(
        doc.field("b").unwrap().value().unwrap(),
        &Value::Bool(false)
    );
    assert_eq!(doc.field("c").unwrap().value().unwrap(), &Value::Bool(true));
}

#[test]
fn eval_short_circuits_logical_and() {
    // `false && nope()` must not invoke the unknown builtin.
    let doc = open_with_builtins("x = false && nope()");
    assert_eq!(
        doc.field("x").unwrap().value().unwrap(),
        &Value::Bool(false)
    );
}

#[test]
fn eval_short_circuits_logical_or() {
    let doc = open_with_builtins("x = true || nope()");
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::Bool(true));
}

#[test]
fn eval_block_with_let_bindings() {
    let doc = open_with_builtins("x = { let a = 2; let b = 3; a + b }");
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::I64(5));
}

#[test]
fn eval_block_inner_let_shadows_field() {
    let doc = open_with_builtins(
        r#"
        n = 100
        x = { let n = 1; n + 2 }
        "#,
    );
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::I64(3));
}

#[test]
fn eval_decorator_positional_arg_evaluates() {
    let doc = open_with_builtins("@logged(add(1, 2)) type X {}");
    let t = doc.type_decl("X").unwrap();
    let d = t.decorators().next().unwrap();
    let pos = d.positional().unwrap();
    assert_eq!(pos, vec![Value::I64(3)]);
}

#[test]
fn eval_user_function_call_returns_body_value() {
    // Function literals are first-class: bind one to a field and call
    // it by name; the body sees the parameter as a local.
    let doc = open_with_builtins(
        r#"
        f = fn(x: i32) -> i32 x
        y = f(3)
        "#,
    );
    // The argument takes the parameter's declared type on the way in.
    assert_eq!(*doc.field("y").unwrap().value().unwrap(), Value::I32(3));
}

#[test]
fn eval_user_function_arity_mismatch() {
    let doc = open_with_builtins(
        r#"
        f = fn(x: i32) -> i32 x
        y = f(1, 2)
        "#,
    );
    let err = doc.field("y").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::BuiltinArity { .. }));
}

// ─── Signature enforcement ─────────────────────────────────────────
//
// A parameter accepts and converts an argument exactly as a field
// declared with its type would; the return value is held to the
// return type the same way.

/// Open `src` against the default builtins, every top-level field
/// `@schemaless`.
fn open_std(src: &str) -> Document {
    Document::open(&laxify_for_tests(src), "test").expect("open")
}

/// The value of field `name`, or its error.
fn read<'d>(doc: &'d Document, name: &str) -> Result<&'d Value, &'d EvalError> {
    doc.field(name).expect("field exists").value()
}

#[test]
fn signature_rejects_wrong_argument_type() {
    let doc = open_std("fn g(x: u8) -> u8 x\nb = g(\"s\")\n");
    let err = read(&doc, "b").unwrap_err();
    assert_eq!(
        err.to_string(),
        "argument 1 ('x') of 'g' expects u8, got utf8"
    );
    let EvalError::ArgumentType { mismatch, .. } = err else {
        panic!("{err:?}");
    };
    assert_eq!(
        **mismatch,
        crate::diagnostics::ArgumentMismatch {
            function: Some("g".into()),
            index: 1,
            param: "x".into(),
            expected: "u8".into(),
            got: "utf8".into(),
        }
    );
}

#[test]
fn signature_names_the_position_and_parameter() {
    let doc = open_std("fn eli(tag: utf8, id: identifier) -> utf8 tag\nb = eli(\"div\", true)\n");
    assert_eq!(
        read(&doc, "b").unwrap_err().to_string(),
        "argument 2 ('id') of 'eli' expects identifier, got bool"
    );
}

#[test]
fn signature_converts_a_string_to_identifier_like_a_field() {
    let doc = open_std("fn ident(id: identifier) -> identifier id\nb = ident(\"intro\")\n");
    assert_eq!(read(&doc, "b").unwrap(), &Value::Identifier("intro".into()));
}

#[test]
fn signature_narrows_integers_that_fit_like_a_field() {
    // `x * 2` mixes an i32 and an i64 and comes out i128; the i32
    // return slot narrows it back, as an `i32` field would.
    let doc = open_std(
        r#"
        let w = fn(x: i32) -> i32 x * 2
        a = w(2)
        b = w(4i128)
        "#,
    );
    assert_eq!(read(&doc, "a").unwrap(), &Value::I32(4));
    assert_eq!(read(&doc, "b").unwrap(), &Value::I32(8));
}

#[test]
fn signature_rejects_an_integer_that_does_not_fit_like_a_field() {
    let doc = open_std("fn g(x: u8) -> u8 x\nb = g(300)\n");
    assert_eq!(
        read(&doc, "b").unwrap_err().to_string(),
        "argument 1 ('x') of 'g' expects u8, got 300, which is out of range for u8"
    );
    // The field rule, for comparison: the same value, the same verdict.
    let field = Document::open("@document\ntype C { b: u8 }\nb = 300\n", "test").expect("open");
    assert!(read(&field, "b").is_err());
}

#[test]
fn signature_return_type_is_enforced() {
    let doc = open_std("fn f(x: i64) -> utf8 x + 1\nb = f(1)\n");
    let err = read(&doc, "b").unwrap_err();
    assert_eq!(err.to_string(), "'f' declared -> utf8 but returned i64");
    assert!(matches!(err, EvalError::ReturnType { .. }), "{err:?}");
}

#[test]
fn signature_return_converts_like_a_field() {
    let doc = open_std("fn f(s: utf8) -> identifier s\nb = f(\"x\")\n");
    assert_eq!(read(&doc, "b").unwrap(), &Value::Identifier("x".into()));
}

#[test]
fn signature_optional_parameter_takes_none_or_its_type() {
    let doc = open_std(
        r#"
        fn greet(name: utf8?, n: i64) -> utf8 if name == none { "anon" } else { name }
        fn ident(id: identifier?) -> identifier? id
        absent  = greet(none, 1)
        present = greet("Ada", 1)
        wrong   = greet(3, 1)
        caught  = try greet(3, 1) catch m => m
        conv    = ident("intro")
        gone    = ident(none)
        "#,
    );
    assert_eq!(read(&doc, "absent").unwrap(), &Value::Utf8("anon".into()));
    assert_eq!(read(&doc, "present").unwrap(), &Value::Utf8("Ada".into()));
    let err = read(&doc, "wrong").unwrap_err();
    assert_eq!(
        err.to_string(),
        "argument 1 ('name') of 'greet' expects utf8?, got i64"
    );
    assert!(matches!(err, EvalError::ArgumentType { .. }), "{err:?}");
    assert_eq!(
        read(&doc, "caught").unwrap(),
        &Value::Utf8("argument 1 ('name') of 'greet' expects utf8?, got i64".into())
    );
    assert_eq!(
        read(&doc, "conv").unwrap(),
        &Value::Identifier("intro".into())
    );
    assert_eq!(read(&doc, "gone").unwrap(), &Value::None);
}

#[test]
fn signature_optional_parameter_still_counts_toward_arity() {
    let doc = open_std("fn f(x: utf8?) -> utf8 \"k\"\nb = f()\n");
    assert!(matches!(
        read(&doc, "b").unwrap_err(),
        EvalError::BuiltinArity { .. }
    ));
}

#[test]
fn signature_optional_return_type() {
    let doc = open_std(
        r#"
        let maybe = fn(b: bool) -> utf8? if b { "yes" } else { none }
        fn bad() -> i64? "s"
        fn conv() -> identifier? "x"
        yes  = maybe(true)
        no   = maybe(false)
        oops = bad()
        id   = conv()
        "#,
    );
    assert_eq!(read(&doc, "yes").unwrap(), &Value::Utf8("yes".into()));
    assert_eq!(read(&doc, "no").unwrap(), &Value::None);
    assert_eq!(
        read(&doc, "oops").unwrap_err().to_string(),
        "'bad' declared -> i64? but returned utf8"
    );
    assert_eq!(read(&doc, "id").unwrap(), &Value::Identifier("x".into()));
}

#[test]
fn signature_optional_shows_in_reflection() {
    let doc = open_std(
        r#"
        fn f(a: utf8?, b: i64) -> list<utf8>? none
        sig = { let s = fn_signature(f); s.signature }
        src = ast_string(f)
        "#,
    );
    assert_eq!(
        read(&doc, "sig").unwrap(),
        &Value::Utf8("fn(a: utf8?, b: i64) -> list<utf8>?".into())
    );
    assert_eq!(
        read(&doc, "src").unwrap(),
        &Value::Utf8("fn(a: utf8?, b: i64) -> list<utf8>? none".into())
    );
}

#[test]
fn signature_optional_parameter_inner_type_must_resolve() {
    let Err(err) = Document::open("@document\ntype C {}\nfn f(x: Nope?) -> i64 1\n", "test") else {
        panic!("open should fail");
    };
    assert!(err.to_string().contains("Nope"), "{err}");
}

#[test]
fn signature_words_any_number_integer_record() {
    let doc = open_std(
        r#"
        union U {
          R { a: i64 }
          P i64
        }
        fn anyf(x: any) -> any x
        fn num(x: number) -> number x
        fn int(x: integer) -> integer x
        fn rec(x: record) -> record x
        any_none   = anyf(none)
        any_str    = anyf("s")
        num_float  = num(1.5)
        num_bad    = num("x")
        int_u8     = int(3u8)
        int_bad    = int(1.5)
        rec_lit    = rec({ a: 1 })
        rec_var    = rec(U::R { a: 1 })
        rec_bad    = rec(3)
        rec_pos    = rec(U::P(1))
        "#,
    );
    assert_eq!(read(&doc, "any_none").unwrap(), &Value::None);
    assert_eq!(read(&doc, "any_str").unwrap(), &Value::Utf8("s".into()));
    assert_eq!(read(&doc, "num_float").unwrap(), &Value::F64(1.5));
    assert_eq!(read(&doc, "int_u8").unwrap(), &Value::U8(3));
    assert!(read(&doc, "rec_lit").is_ok());
    assert!(read(&doc, "rec_var").is_ok());
    assert_eq!(
        read(&doc, "num_bad").unwrap_err().to_string(),
        "argument 1 ('x') of 'num' expects number, got utf8"
    );
    assert_eq!(
        read(&doc, "int_bad").unwrap_err().to_string(),
        "argument 1 ('x') of 'int' expects integer, got f64"
    );
    assert_eq!(
        read(&doc, "rec_bad").unwrap_err().to_string(),
        "argument 1 ('x') of 'rec' expects record, got i64"
    );
    assert_eq!(
        read(&doc, "rec_pos").unwrap_err().to_string(),
        "argument 1 ('x') of 'rec' expects record, got U::P"
    );
}

#[test]
fn signature_interface_parameter_is_structural() {
    let doc = open_std(
        r#"
        interface Named { name: utf8 }
        fn greet(n: Named) -> utf8 n.name
        ok  = greet({ name: "x" })
        bad = greet({ other: 1 })
        "#,
    );
    assert_eq!(read(&doc, "ok").unwrap(), &Value::Utf8("x".into()));
    assert_eq!(
        read(&doc, "bad").unwrap_err().to_string(),
        "argument 1 ('n') of 'greet' expects Named, got record without field 'name'"
    );
}

#[test]
fn signature_reference_parameter_follows_the_field_rule() {
    // A `&T` slot holds a document node, not a value: a reference read
    // from a `&T` field passes, a record value does not.
    let src = r#"
interface Endpoint { host: utf8 }
@block("host") type Host {
  @inline(0) id: identifier
  host: utf8
}
@block("route") type Route {
  @inline(0) id: identifier
  upstream: &Endpoint
}
@document type Config {
  @children("host")  hosts:  list<Host>
  @children("route") routes: list<Route>
}
host cdn { host = "cdn.internal" }
route assets { upstream = hosts.cdn }
fn up(e: &Endpoint) -> bool true
@schemaless via_ref    = up(routes.assets.upstream)
@schemaless via_record = up({ host: "x" })
"#;
    let doc = Document::open(src, "test").expect("open");
    assert_eq!(read(&doc, "via_ref").unwrap(), &Value::Bool(true));
    assert_eq!(
        read(&doc, "via_record").unwrap_err().to_string(),
        "argument 1 ('e') of 'up' expects &Endpoint, got record"
    );
}

#[test]
fn signature_function_parameter_checks_arity() {
    let doc = open_std(
        r#"
        fn apply(g: fn(i64) -> i64, x: i64) -> i64 g(x)
        ok  = apply(fn(a: i64) -> i64 a + 1, 1)
        bad = apply(fn(a: i64, b: i64) -> i64 a, 1)
        nf  = apply(3, 1)
        "#,
    );
    assert_eq!(read(&doc, "ok").unwrap(), &Value::I64(2));
    assert_eq!(
        read(&doc, "bad").unwrap_err().to_string(),
        "argument 1 ('g') of 'apply' expects fn(i64) -> i64, got fn(i64, i64) -> i64"
    );
    assert_eq!(
        read(&doc, "nf").unwrap_err().to_string(),
        "argument 1 ('g') of 'apply' expects fn(i64) -> i64, got i64"
    );
}

#[test]
fn signature_error_is_recoverable_by_try() {
    let doc = open_std("fn g(x: u8) -> u8 x\nb = try g(\"s\") catch e => e\n");
    assert_eq!(
        read(&doc, "b").unwrap(),
        &Value::Utf8("argument 1 ('x') of 'g' expects u8, got utf8".into())
    );
}

#[test]
fn signature_is_checked_for_callbacks_a_builtin_calls() {
    let doc = open_std(
        r#"
        fn add(acc: i64, x: i64) -> i64 acc + x
        anon  = map([1, 2], fn(x: utf8) -> utf8 x)
        named = fold(["a"], 0, add)
        inner = map([[1]], fn(xs: list<i64>) -> list<utf8> map(xs, fn(x: i64) -> utf8 x))
        fine  = fold([1, 2, 3], 0, add)
        "#,
    );
    assert_eq!(
        read(&doc, "anon").unwrap_err().to_string(),
        "argument 1 ('x') of fn literal expects utf8, got i64"
    );
    // A callback passed by name keeps the name its binding gave it.
    assert_eq!(
        read(&doc, "named").unwrap_err().to_string(),
        "argument 2 ('x') of 'add' expects i64, got utf8"
    );
    assert_eq!(
        read(&doc, "inner").unwrap_err().to_string(),
        "fn literal declared -> utf8 but returned i64"
    );
    assert_eq!(read(&doc, "fine").unwrap(), &Value::I64(6));
}

#[test]
fn signature_argument_error_points_at_the_argument() {
    let src = "fn f(a: i64, b: i64) -> i64 a\n@schemaless r = { let s = \"x\"; f(1, s) }\n";
    let doc = Document::open(src, "test").expect("open");
    let err = read(&doc, "r").unwrap_err();
    let EvalError::ArgumentType { mismatch, span, .. } = err else {
        panic!("{err:?}");
    };
    assert_eq!(mismatch.index, 2);
    assert_eq!(span.offset(), src.find(", s)").unwrap() + 2);
    assert_eq!(span.len(), 1);
}

#[test]
fn signature_return_error_points_at_the_body() {
    let src = "fn f(x: i64) -> utf8 x + 1\n@schemaless r = f(1)\n";
    let doc = Document::open(src, "test").expect("open");
    let err = read(&doc, "r").unwrap_err();
    let EvalError::ReturnType { span, .. } = err else {
        panic!("{err:?}");
    };
    assert_eq!(span.offset(), src.find("x + 1").unwrap());
}

// ─── A derived record fills a slot typed with its ancestor ────────
//
// A block read as a value is a record tagged with its schema. A slot
// typed with a named type takes it when the tag is that type or extends
// it, transitively and across files; the record keeps its own tag.

/// The CPU family the lineage tests share: `Cpu2` extends `CpuBase`
/// directly, `Cpu3` through `Mid`, and `Gpu` is unrelated.
const CPUS: &str = r#"
type CpuBase { features: list<utf8> }
type Mid extends CpuBase {}
type Gpu { features: list<utf8> }
@block("cpu2") type Cpu2 extends CpuBase { @inline(0) id: identifier  cmov: bool }
@block("cpu3") type Cpu3 extends Mid { @inline(0) id: identifier }
@block("base") type BaseBlock { @inline(0) id: identifier  features: list<utf8> }
"#;

/// [`CPUS`], a `@document` that adds `fields` to its three block slots,
/// one block of each kind (`cpus.x86`, `old.k7`, `bases.plain`), and
/// `rest`.
fn open_cpus(fields: &str, rest: &str) -> Document {
    let src = format!(
        "{CPUS}\n@document type D {{\n  @children(\"cpu2\") cpus: list<Cpu2>\n  \
         @children(\"cpu3\") old: list<Cpu3>\n  @children(\"base\") bases: list<BaseBlock>\n  \
         {fields}\n}}\ncpu2 x86 {{ features = [\"sse\"]  cmov = true }}\n\
         cpu3 k7 {{ features = [\"mmx\"] }}\nbase plain {{ features = [] }}\n{rest}\n"
    );
    Document::open(&src, "t").expect("open")
}

/// Every schema violation in `doc`, as its message.
fn schema_messages(doc: &Document) -> Vec<String> {
    doc.schema_errors().iter().map(|e| e.to_string()).collect()
}

#[test]
fn derived_block_fills_a_root_field_typed_with_its_parent() {
    let doc = open_cpus("base: CpuBase", "base = cpus.x86");
    assert!(
        schema_messages(&doc).is_empty(),
        "{:?}",
        schema_messages(&doc)
    );
    // Not converted: still a `Cpu2`, with the field `CpuBase` lacks.
    let Value::Record { ty, fields } = read(&doc, "base").unwrap() else {
        panic!("record");
    };
    assert_eq!(ty, &vec!["Cpu2".to_string()]);
    assert_eq!(fields.get("cmov"), Some(&Value::Bool(true)));
}

#[test]
fn derived_block_fills_a_block_field_typed_with_its_parent() {
    let doc = open_cpus(
        "@children(\"holder\") holders: list<Holder>",
        "@block(\"holder\") type Holder { @inline(0) id: identifier  base: CpuBase }\n\
         holder h { base = cpus.x86 }",
    );
    assert!(
        schema_messages(&doc).is_empty(),
        "{:?}",
        schema_messages(&doc)
    );
}

#[test]
fn grandchild_block_fills_a_field_typed_with_its_grandparent() {
    let doc = open_cpus("base: CpuBase\nmid: Mid", "base = old.k7\nmid = old.k7");
    assert!(
        schema_messages(&doc).is_empty(),
        "{:?}",
        schema_messages(&doc)
    );
}

#[test]
fn list_of_a_base_type_holds_derived_records() {
    let doc = open_cpus("all: list<CpuBase>", "all = [cpus.x86, old.k7, none]");
    assert!(
        schema_messages(&doc).is_empty(),
        "{:?}",
        schema_messages(&doc)
    );
}

#[test]
fn union_variant_field_typed_with_a_parent_takes_a_derived_record() {
    let doc = open_cpus(
        "slot: Slot",
        "union Slot { Held { cpu: CpuBase }  Other { gpu: Gpu } }\nslot = { cpu: cpus.x86 }",
    );
    assert!(
        schema_messages(&doc).is_empty(),
        "{:?}",
        schema_messages(&doc)
    );
    let Value::Variant { variant, .. } = read(&doc, "slot").unwrap() else {
        panic!("variant");
    };
    assert_eq!(variant, "Held");
}

#[test]
fn record_of_an_unrelated_type_is_still_refused() {
    let doc = open_cpus(
        "gpu: Gpu\ngpus: list<Gpu>",
        "gpu = cpus.x86\ngpus = [cpus.x86]",
    );
    let msgs = schema_messages(&doc);
    assert!(
        msgs.contains(
            &"field 'gpu' declared as Gpu but value is Cpu2, which does not extend Gpu".to_string()
        ),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.starts_with("field 'gpus' declared as list<Gpu>")),
        "{msgs:?}"
    );
}

#[test]
fn parent_record_does_not_fill_a_slot_typed_with_a_child() {
    // `BaseBlock` has `CpuBase`'s shape but extends nothing, and `Cpu2`
    // extends `CpuBase` directly, so it is `Mid`'s sibling, not its child.
    let doc = open_cpus("c2: Cpu2\nmid: Mid", "c2 = bases.plain\nmid = cpus.x86");
    let msgs = schema_messages(&doc);
    assert!(
        msgs.contains(
            &"field 'c2' declared as Cpu2 but value is BaseBlock, which does not extend Cpu2"
                .to_string()
        ),
        "{msgs:?}"
    );
    assert!(
        msgs.contains(
            &"field 'mid' declared as Mid but value is Cpu2, which does not extend Mid".to_string()
        ),
        "{msgs:?}"
    );
}

#[test]
fn block_of_the_parent_kind_does_not_fill_a_child_slot() {
    let doc = Document::open(
        r#"
        @block("part") type Part { @inline(0) id: identifier  features: list<utf8> }
        @block("cpu") type Cpu extends Part { cmov: bool }
        @document type D {
          @children("part") parts: list<Part>
          @children("cpu") cpus: list<Cpu>
          only: Cpu
          up: Part
          r: bool
        }
        fn cpu_only(c: Cpu) -> bool c.cmov
        part generic { features = [] }
        cpu p6 { features = ["x87"]  cmov = true }
        only = parts.generic
        up = cpus.p6
        r = cpu_only(parts.generic)
        "#,
        "t",
    )
    .unwrap();
    assert_eq!(
        schema_messages(&doc),
        vec!["field 'only' declared as Cpu but value is Part, which does not extend Cpu"]
    );
    assert_eq!(
        read(&doc, "r").unwrap_err().to_string(),
        "argument 1 ('c') of 'cpu_only' expects Cpu, got Part, which does not extend Cpu"
    );
}

#[test]
fn signature_parameter_typed_with_a_parent_takes_a_derived_block() {
    let doc = open_cpus(
        "flags: list<utf8>\ncmov: bool\nold_flags: list<utf8>",
        "fn feats(c: CpuBase) -> list<utf8> c.features\n\
         fn has_cmov(c: CpuBase) -> bool c.cmov\n\
         flags = feats(cpus.x86)\ncmov = has_cmov(cpus.x86)\nold_flags = feats(old.k7)",
    );
    assert_eq!(
        read(&doc, "flags").unwrap(),
        &Value::list(vec![Value::Utf8("sse".into())])
    );
    // The body reads a field only the derived type declares.
    assert_eq!(read(&doc, "cmov").unwrap(), &Value::Bool(true));
    assert_eq!(
        read(&doc, "old_flags").unwrap(),
        &Value::list(vec![Value::Utf8("mmx".into())])
    );
}

#[test]
fn signature_return_and_list_types_take_derived_blocks() {
    let doc = open_cpus(
        "back: CpuBase\nn: i64",
        "fn first(cs: list<CpuBase>) -> CpuBase head(cs)\n\
         fn count(cs: list<CpuBase>) -> i64 len(cs)\n\
         back = first([cpus.x86])\nn = count([cpus.x86, old.k7])",
    );
    let Value::Record { ty, .. } = read(&doc, "back").unwrap() else {
        panic!("record");
    };
    assert_eq!(ty, &vec!["Cpu2".to_string()]);
    assert_eq!(read(&doc, "n").unwrap(), &Value::I64(2));
}

#[test]
fn signature_refuses_unrelated_and_parent_records() {
    let doc = open_cpus(
        "g: list<utf8>\nc: bool\nr: CpuBase",
        "fn gf(x: Gpu) -> list<utf8> x.features\n\
         fn c2(x: Cpu2) -> bool true\n\
         fn as_gpu(x: CpuBase) -> Gpu x\n\
         g = gf(cpus.x86)\nc = c2(bases.plain)\nr = as_gpu(cpus.x86)",
    );
    assert_eq!(
        read(&doc, "g").unwrap_err().to_string(),
        "argument 1 ('x') of 'gf' expects Gpu, got Cpu2, which does not extend Gpu"
    );
    assert_eq!(
        read(&doc, "c").unwrap_err().to_string(),
        "argument 1 ('x') of 'c2' expects Cpu2, got BaseBlock, which does not extend Cpu2"
    );
    let err = read(&doc, "r").unwrap_err();
    assert!(matches!(err, EvalError::ReturnType { .. }), "{err:?}");
    assert!(
        err.to_string().contains("Cpu2, which does not extend Gpu"),
        "{err}"
    );
}

#[test]
fn untagged_record_literal_still_fills_any_plain_named_type() {
    let doc = open_cpus("c2: Cpu2", "c2 = { features: [], cmov: true, id: \"x\" }");
    assert!(
        schema_messages(&doc).is_empty(),
        "{:?}",
        schema_messages(&doc)
    );
}

#[test]
fn derived_block_fills_a_parent_declared_in_an_imported_file() {
    let doc = open_with_libs(
        "import <lib.wcl>\n\
         @block(\"cpu2\") type Cpu2 extends CpuBase { @inline(0) id: identifier  cmov: bool }\n\
         @document type D { @children(\"cpu2\") cpus: list<Cpu2>  base: CpuBase  f: list<utf8> }\n\
         cpu2 x86 { features = [\"sse\"]  cmov = true }\n\
         base = cpus.x86\nf = feats(cpus.x86)\n",
        &[(
            "lib.wcl",
            "type CpuBase { features: list<utf8> }\nfn feats(c: CpuBase) -> list<utf8> c.features\n",
        )],
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    assert_eq!(
        doc.field("f").unwrap().value().unwrap(),
        &Value::list(vec![Value::Utf8("sse".into())])
    );
}

#[test]
fn derived_block_fills_a_namespaced_parent_in_an_imported_file() {
    let doc = open_with_libs(
        "import <isa.wcl>\nuse isa.CpuBase\n\
         @block(\"cpu2\") type Cpu2 extends CpuBase { @inline(0) id: identifier }\n\
         @document type D { @children(\"cpu2\") cpus: list<Cpu2>  a: CpuBase  b: isa.CpuBase }\n\
         cpu2 x86 { features = [\"sse\"] }\n\
         a = cpus.x86\nb = cpus.x86\n",
        &[(
            "isa.wcl",
            "namespace isa\ntype CpuBase { features: list<utf8> }\n",
        )],
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

// ─── Lazy data access (DataRef / Document::get) ───────────────────

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

#[test]
fn get_resolves_top_level_field() {
    let doc = open("port = 8080");
    let r = doc.get("port").expect("port should resolve");
    assert_eq!(r.value().unwrap(), Value::I64(8080));
}

#[test]
fn get_resolves_nested_block_path() {
    let doc = open(r#"service "web" { port = 9090 }"#);
    let r = doc
        .get("service.port")
        .expect("service.port should resolve");
    assert_eq!(r.value().unwrap(), Value::I64(9090));
}

#[test]
fn get_resolves_deeply_nested_path() {
    let doc = open(
        r#"
        service "web" {
          metadata {
            region = "us-east-1"
          }
        }
        "#,
    );
    let r = doc
        .get("service.metadata.region")
        .expect("path should resolve");
    assert_eq!(r.value().unwrap(), Value::Utf8("us-east-1".into()));
}

#[test]
fn get_returns_none_for_missing_segment() {
    let doc = open(r#"service "web" { port = 1 }"#);
    assert!(doc.get("service.missing").is_none());
    assert!(doc.get("nonexistent").is_none());
}

#[test]
fn get_intermediate_node_is_not_a_leaf() {
    let doc = open(r#"service "web" { port = 1 }"#);
    let svc = doc.get("service").expect("service block");
    let err = svc.value().unwrap_err();
    assert!(matches!(err, EvalError::NotALeaf { .. }));
}

#[test]
fn get_descends_into_type_decl_field() {
    let doc = open("type User { name: utf8 age: u32 }");
    let f = doc.get("User.name").expect("User.name");
    assert_eq!(f.kind(), "type_field");
}

#[test]
fn get_descends_into_union_variant() {
    let doc = open("union Shape { Circle { r: f64 } Square none }");
    let v = doc.get("Shape.Circle").expect("variant");
    assert_eq!(v.kind(), "variant");
    let r = doc.get("Shape.Circle.r").expect("variant field");
    assert_eq!(r.kind(), "type_field");
}

#[test]
fn get_descends_into_symbol_set_entry() {
    let doc = open("symbol_set Color { red green }");
    let s = doc.get("Color.red").expect("symbol entry");
    assert_eq!(s.kind(), "symbol_entry");
}

#[test]
fn block_labels_cached_across_calls() {
    // Inspect the labels OnceLock directly: empty before first call,
    // populated after.
    let doc = open(r#"my_block first "two" 3 { x = 1 }"#);
    let b = doc.block("my_block").unwrap();
    let labels_cell = match &b.cells.kind {
        ItemCellKind::Block { labels, .. } => labels,
        _ => unreachable!(),
    };
    assert!(labels_cell.get().is_none());
    let v1 = b.labels().unwrap();
    assert!(labels_cell.get().is_some());
    let v2 = b.labels().unwrap();
    assert_eq!(v1, v2);
}

#[test]
fn decorator_positional_cached_across_calls() {
    let counter = Arc::new(AtomicUsize::new(0));
    let bumper = {
        let c = counter.clone();
        crate::functions::from_fn(move || {
            c.fetch_add(1, AtomicOrdering::Relaxed);
            7i64
        })
    };
    let mut env = Environment::empty();
    env.add_builtin("bump", bumper);

    let doc = Document::open_with(r#"@x(bump()) type T {}"#, "test", &env).expect("open");
    let t = doc.type_decl("T").unwrap();
    let d = t.decorators().next().unwrap();
    let _ = d.positional().unwrap();
    let _ = d.positional().unwrap();
    let _ = d.positional().unwrap();
    assert_eq!(counter.load(AtomicOrdering::Relaxed), 1);
}

#[test]
fn decorator_named_arg_cached_across_calls() {
    let counter = Arc::new(AtomicUsize::new(0));
    let bumper = {
        let c = counter.clone();
        crate::functions::from_fn(move || {
            c.fetch_add(1, AtomicOrdering::Relaxed);
            3i64
        })
    };
    let mut env = Environment::empty();
    env.add_builtin("bump", bumper);

    let doc = Document::open_with(r#"@x(amount = bump()) type T {}"#, "test", &env).expect("open");
    let t = doc.type_decl("T").unwrap();
    let d = t.decorators().next().unwrap();
    let _ = d.named_arg("amount").unwrap().unwrap();
    let _ = d.named_arg("amount").unwrap().unwrap();
    let _ = d.named_arg("amount").unwrap().unwrap();
    assert_eq!(counter.load(AtomicOrdering::Relaxed), 1);
}

// ─── Nested-block schema (`@child` / `@children`) ─────────────────

fn open_nested() -> Document {
    Document::open(
        r#"
        @block("service", max_children = 50)
        type Service {
          @inline(0) id: identifier
          @child("config")             config:  Config
          @children("route", max = 32) routes:  list<Route>
        }

        @block("config")
        type Config { region: utf8  tier: symbol }

        @block("route")
        type Route {
          @inline(0) path: utf8
          method: utf8
        }

        service web {
          config { region = "us-east-1"  tier = :gold }
          route "/api"     { method = "GET" }
          route "/healthz" { method = "GET" }
        }
        "#,
        "test",
    )
    .expect("open")
}

#[test]
fn typefield_reports_child_kind() {
    let doc = open_nested();
    let svc = doc.type_decl("Service").unwrap();
    assert_eq!(
        svc.field("config").unwrap().child_block_kind().as_deref(),
        Some("config")
    );
    assert_eq!(
        svc.field("routes")
            .unwrap()
            .children_block_kind()
            .as_deref(),
        Some("route")
    );
    assert_eq!(svc.field("routes").unwrap().children_max(), Some(32));
}

#[test]
fn typedecl_reports_max_children_and_allowed_set() {
    let doc = open_nested();
    let svc = doc.type_decl("Service").unwrap();
    assert_eq!(svc.max_children(), Some(50));
    let mut allowed = svc.allowed_child_kinds();
    allowed.sort();
    assert_eq!(allowed, vec!["config".to_string(), "route".to_string()]);
}

#[test]
fn data_ref_resolves_child_field_to_nested_block() {
    let doc = open_nested();
    let cfg = doc.get("service.config").expect("service.config");
    assert_eq!(cfg.kind(), "block");
    let region = cfg.get("region").expect("region");
    assert_eq!(region.value().unwrap(), Value::Utf8("us-east-1".into()));
}

#[test]
fn data_ref_resolves_children_field_to_block_list() {
    let doc = open_nested();
    let routes = doc.get("service.routes").expect("service.routes");
    assert_eq!(routes.kind(), "block_list");
    assert_eq!(routes.len(), Some(2));
    let first = routes.children().next().unwrap();
    let method = first.get("method").unwrap().value().unwrap();
    assert_eq!(method, Value::Utf8("GET".into()));
}

#[test]
fn raw_ast_view_still_works() {
    // Block::blocks() / Block::field() (raw AST) keep their
    // structural semantics regardless of schema.
    let doc = open_nested();
    let svc = doc.block("service").unwrap();
    let raw_kinds: Vec<&str> = svc.blocks().map(|b| b.kind()).collect();
    assert_eq!(raw_kinds, vec!["config", "route", "route"]);
}

#[test]
fn schema_errors_empty_for_clean_block() {
    let doc = open_nested();
    let svc = doc.block("service").unwrap();
    assert!(svc.schema_errors().is_empty());
}

#[test]
fn schema_errors_missing_required_child() {
    let doc = Document::open(
        r#"
        @block("service") type Service {
          @child("config") config: Config
        }
        @block("config") type Config {}
        service web {}
        "#,
        "test",
    )
    .expect("open");
    let svc = doc.block("service").unwrap();
    let errs = svc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::MissingRequired,
                ..
            }
        )),
        "expected MissingRequired, got {errs:?}"
    );
}

#[test]
fn schema_errors_disallowed_child_kind() {
    let doc = Document::open(
        r#"
        @block("service") type Service {
          @child("config") config: Config?
        }
        @block("config") type Config {}
        service web { config {}  rogue {} }
        "#,
        "test",
    )
    .expect("open");
    let svc = doc.block("service").unwrap();
    let errs = svc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::DisallowedChild,
                ..
            }
        )),
        "expected DisallowedChild, got {errs:?}"
    );
}

#[test]
fn schema_errors_children_max_violated() {
    let doc = Document::open(
        r#"
        @block("service") type Service {
          @children("route", max = 1) routes: list<Route>
        }
        @block("route") type Route {}
        service web { route {} route {} }
        "#,
        "test",
    )
    .expect("open");
    let svc = doc.block("service").unwrap();
    let errs = svc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::ChildrenTooMany,
                ..
            }
        )),
        "expected ChildrenTooMany, got {errs:?}"
    );
}

#[test]
fn schema_errors_block_max_children_violated() {
    let doc = Document::open(
        r#"
        @block("service", max_children = 1) type Service {
          @children("route") routes: list<Route>
        }
        @block("route") type Route {}
        service web { route {} route {} }
        "#,
        "test",
    )
    .expect("open");
    let svc = doc.block("service").unwrap();
    let errs = svc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::BlockChildrenOverflow,
                ..
            }
        )),
        "expected BlockChildrenOverflow, got {errs:?}"
    );
}

#[test]
fn schema_errors_cached_after_first_call() {
    let doc = open_nested();
    let svc = doc.block("service").unwrap();
    let p1 = svc.schema_errors().as_ptr();
    let p2 = svc.schema_errors().as_ptr();
    assert_eq!(p1, p2, "schema_errors should be cached (same Vec address)");
}

// ─── Computed @children (splice) ──────────────────────────────────
//
// A `@children(kind)` slot may be authored as a value expression
// (`field = map(data, …)`) instead of nested block literals; each list
// element is materialised into a value-backed synthetic child block.

fn open_splice() -> Document {
    Document::open(
        r#"
        @document
        type Doc { @children("service") services: list<Service> }

        @block("service")
        type Service {
          @inline(0) id: identifier
          @children("route") routes: list<Route>
        }

        @block("route")
        type Route {
          @inline(0) path: utf8
          method: utf8?
        }

        let paths = ["/api", "/healthz", "/metrics"]

        service web {
          routes = map(paths, fn(p: utf8) -> Route { { path: p } })
        }
        "#,
        "test",
    )
    .expect("open")
}

#[test]
fn computed_children_project_to_block_list() {
    let doc = open_splice();
    let routes = doc.get("service.routes").expect("service.routes");
    assert_eq!(routes.kind(), "block_list");
    assert_eq!(routes.len(), Some(3), "three spliced children");
}

#[test]
fn computed_children_are_label_addressable_and_schema_completed() {
    let doc = open_splice();
    // Addressable by first label (the @inline(0) `path`), like a static
    // nested block.
    let route = doc.get("service.routes./healthz").expect("/healthz route");
    assert_eq!(route.kind(), "block");
    // A synthetic child behaves exactly like a statically-nested one: its
    // `@inline(0)` value lands in the label, and an omitted optional field
    // is simply absent at the AST/view layer (schema-completion to `none`
    // happens later, at lowering time).
    let b = route.as_block().expect("block view");
    let label = b.labels().unwrap();
    assert_eq!(label.first(), Some(&Value::Utf8("/healthz".into())));
    assert!(
        b.field("method").is_none(),
        "an omitted optional is absent, like a static block"
    );
}

#[test]
fn computed_children_appear_in_blocks_after_static() {
    // `Block::blocks()` (the render-path walk) surfaces spliced children
    // after any literal nested blocks, in source order.
    let doc = Document::open(
        r#"
        @document
        type Doc { @children("service") services: list<Service> }
        @block("service")
        type Service { @children("route") routes: list<Route> }
        @block("route")
        type Route { @inline(0) path: utf8 }
        let extra = ["/b", "/c"]
        service {
          route "/a"
          routes = map(extra, fn(p: utf8) -> Route { { path: p } })
        }
        "#,
        "test",
    )
    .expect("open");
    let svc = doc.block("service").unwrap();
    let labels: Vec<String> = svc
        .blocks()
        .filter(|b| b.kind() == "route")
        .map(|b| match &b.labels().unwrap()[0] {
            Value::Utf8(s) => s.clone(),
            other => panic!("expected utf8 label, got {other:?}"),
        })
        .collect();
    assert_eq!(labels, vec!["/a", "/b", "/c"]);
}

#[test]
fn inline_field_set_by_name_resolves_like_the_label() {
    // An `@inline(N)` field may be written either as the positional label
    // (`shape "x"`) or as an explicit `text = "x"` field; both must resolve to
    // the same value (a diagram `node { text = … }` relied on this).
    let doc = Document::open(
        r#"
        @document
        type Doc { @children("shape") shapes: list<Shape> }
        @block("shape")
        type Shape { @inline(0) text: utf8  id: identifier? }
        shape { id = a  text = "Named" }
        shape "Inline" { id = b }
        "#,
        "test",
    )
    .expect("open");
    let text_of = |b: &crate::doc::Block<'_>| match b.to_record_value().unwrap() {
        Value::Record { fields, .. } => fields.get("text").cloned().unwrap(),
        other => panic!("expected record, got {other:?}"),
    };
    let shapes: Vec<_> = doc.blocks().filter(|b| b.kind() == "shape").collect();
    assert_eq!(text_of(&shapes[0]), Value::Utf8("Named".into()));
    assert_eq!(text_of(&shapes[1]), Value::Utf8("Inline".into()));
}

#[test]
fn computed_children_non_list_is_schema_error() {
    let doc = Document::open(
        r#"
        @document
        type Doc { @children("service") services: list<Service> }
        @block("service")
        type Service { @children("route") routes: list<Route> }
        @block("route")
        type Route { @inline(0) path: utf8 }
        service { routes = 42 }
        "#,
        "test",
    )
    .expect("open");
    let errs = doc.block("service").unwrap().schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::FieldTypeMismatch,
                ..
            }
        )),
        "expected FieldTypeMismatch for a non-list @children splice, got {errs:?}"
    );
}

#[test]
fn computed_children_clean_splice_has_no_schema_errors() {
    let doc = open_splice();
    assert!(
        doc.block("service").unwrap().schema_errors().is_empty(),
        "a well-formed splice should not flag a value-vs-type mismatch"
    );
}

#[test]
fn computed_children_union_slot_infers_variants_by_shape() {
    // A `@children(SomeUnion)` slot spliced from bare records coerces
    // each record to its matching variant by shape (the same matcher the
    // static union-children path uses).
    let doc = Document::open(
        r#"
        @document
        type Doc { @children("chart") charts: list<Chart> }
        union Series { Of { name: utf8  values: list<f64> } }
        @block("chart")
        type Chart { @children(Series) series: list<Series> }
        let data = [ { name: "a", values: [1.0, 2.0] }, { name: "b", values: [3.0] } ]
        chart { series = data }
        "#,
        "test",
    )
    .expect("open");
    let series = doc.get("chart.series").expect("chart.series");
    let vals = series.value().expect("variant list value");
    let Value::List(items) = vals else {
        panic!("expected a list, got {vals:?}");
    };
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .all(|v| matches!(v, Value::Variant { variant, .. } if variant == "Of")),
        "each record should infer the `Of` variant, got {items:?}"
    );
}

// ─── Value-binding scope frame (component slots / repeater loop var) ──

#[test]
fn binding_scope_frame_resolves_injected_name() {
    use std::sync::Arc;
    let doc = Document::open(
        r#"
        @schemaless outer {
          inner { greeting = label }
        }
        "#,
        "test",
    )
    .expect("open");
    let outer = doc.block("outer").unwrap();
    let bindings = Arc::new(vec![("label".to_string(), Value::Utf8("hi".into()))]);
    let groups = outer.expand_bodies(&outer, vec![bindings]);
    let inner = groups[0].iter().find(|b| b.kind() == "inner").unwrap();
    assert_eq!(
        inner.field("greeting").unwrap().value().unwrap(),
        &Value::Utf8("hi".into()),
        "an injected binding resolves in a child block's field expression"
    );
}

#[test]
fn binding_scope_frame_is_read_by_interpolation() {
    use std::sync::Arc;
    let doc = Document::open(
        r#"
        @schemaless outer {
          inner { msg = $"value is ${v}" }
        }
        "#,
        "test",
    )
    .expect("open");
    let outer = doc.block("outer").unwrap();
    let bindings = Arc::new(vec![("v".to_string(), Value::I64(42))]);
    let groups = outer.expand_bodies(&outer, vec![bindings]);
    let inner = groups[0].iter().find(|b| b.kind() == "inner").unwrap();
    assert_eq!(
        inner.field("msg").unwrap().value().unwrap(),
        &Value::Utf8("value is 42".into()),
        "${{…}} interpolation reads the injected binding"
    );
}

#[test]
fn binding_scope_frame_shadows_outer_field() {
    use std::sync::Arc;
    // A binding named like an ancestor field shadows it (innermost wins),
    // matching `let` shadowing semantics.
    let doc = Document::open(
        r#"
        @schemaless outer {
          x = "from-field"
          inner { picked = x }
        }
        "#,
        "test",
    )
    .expect("open");
    let outer = doc.block("outer").unwrap();
    // Without bindings, `x` resolves to the outer field.
    let plain = outer.block("inner").unwrap();
    assert_eq!(
        plain.field("picked").unwrap().value().unwrap(),
        &Value::Utf8("from-field".into())
    );
    // With a binding, the binding wins.
    let bindings = Arc::new(vec![("x".to_string(), Value::Utf8("from-binding".into()))]);
    let groups = outer.expand_bodies(&outer, vec![bindings]);
    let inner = groups[0].iter().find(|b| b.kind() == "inner").unwrap();
    assert_eq!(
        inner.field("picked").unwrap().value().unwrap(),
        &Value::Utf8("from-binding".into())
    );
}

#[test]
fn expand_bodies_gives_each_set_independent_caches() {
    use std::sync::Arc;
    // Two binding sets over the same body must NOT collide in the
    // field-value cache (the bug fresh per-expansion cells fix).
    let doc = Document::open(
        r#"
        @schemaless outer {
          inner { v = label }
        }
        "#,
        "test",
    )
    .expect("open");
    let outer = doc.block("outer").unwrap();
    let sets = vec![
        Arc::new(vec![("label".to_string(), Value::Utf8("one".into()))]),
        Arc::new(vec![("label".to_string(), Value::Utf8("two".into()))]),
    ];
    let groups = outer.expand_bodies(&outer, sets);
    let v0 = groups[0]
        .iter()
        .find(|b| b.kind() == "inner")
        .unwrap()
        .field("v")
        .unwrap()
        .value()
        .unwrap()
        .clone();
    let v1 = groups[1]
        .iter()
        .find(|b| b.kind() == "inner")
        .unwrap()
        .field("v")
        .unwrap()
        .value()
        .unwrap()
        .clone();
    assert_eq!(v0, Value::Utf8("one".into()));
    assert_eq!(
        v1,
        Value::Utf8("two".into()),
        "second set must not see the first's cached value"
    );
}

#[test]
fn schemaless_block_passes_validation() {
    // Strict mode: un-schema'd kinds normally error
    // `UnregisteredKind`, but `@schemaless` opts out.
    let doc = Document::open(r#"@schemaless random "label" { x = 1 }"#, "test").expect("open");
    let b = doc.block("random").unwrap();
    assert!(b.schema_errors().is_empty());
}

#[test]
fn unschemad_block_surfaces_unregistered_kind() {
    // The opposite of `schemaless_block_passes_validation` —
    // without `@schemaless`, the un-registered kind itself is
    // an error.
    let doc = Document::open(r#"random "label" { x = 1 }"#, "test").expect("open");
    let b = doc.block("random").unwrap();
    let errs = b.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::UnregisteredKind,
                ..
            }
        )),
        "expected UnregisteredKind, got {errs:?}"
    );
}

// ─── List literals + required_children ───────────────────────────

#[test]
fn eval_list_literal_to_value_list() {
    let doc = open("x = [1, 2, 3]");
    assert_eq!(
        doc.field("x").unwrap().value().unwrap(),
        &Value::List(std::sync::Arc::new(vec![
            Value::I64(1),
            Value::I64(2),
            Value::I64(3)
        ]))
    );
}

#[test]
fn eval_empty_list_literal() {
    let doc = open("x = []");
    assert_eq!(
        doc.field("x").unwrap().value().unwrap(),
        &Value::List(std::sync::Arc::new(vec![]))
    );
}

#[test]
fn eval_nested_list_literal() {
    let doc = open("x = [[1, 2], [3, 4]]");
    let v = doc.field("x").unwrap().value().unwrap();
    let Value::List(outer) = v else {
        panic!("expected outer list")
    };
    assert_eq!(outer.len(), 2);
    assert_eq!(
        outer[0],
        Value::List(std::sync::Arc::new(vec![Value::I64(1), Value::I64(2)]))
    );
}

#[test]
fn eval_list_literal_resolves_identifiers() {
    let doc = open("a = 1\nb = 2\nx = [a, b, 3]");
    assert_eq!(
        doc.field("x").unwrap().value().unwrap(),
        &Value::List(std::sync::Arc::new(vec![
            Value::I64(1),
            Value::I64(2),
            Value::I64(3)
        ]))
    );
}

#[test]
fn eval_identifier_list_field_keeps_bare_names_opaque() {
    // A `list<identifier>`-typed field is the element-wise lift of a
    // scalar `identifier` field: bare-id elements stay opaque names
    // (so they can reference shapes/blocks by id) instead of resolving
    // as bindings. Without the declared type they'd error as unresolved
    // references — see `eval_list_literal_resolves_identifiers`.
    let src = r#"
@document
type Root { members: list<identifier> }
members = [shop, stripe]
"#;
    let doc = Document::open(src, "test").expect("open");
    assert_eq!(
        doc.field("members").unwrap().value().unwrap(),
        &Value::List(std::sync::Arc::new(vec![
            Value::Identifier("shop".into()),
            Value::Identifier("stripe".into()),
        ]))
    );
}

#[test]
fn eval_decorator_arg_with_list_literal() {
    let doc = open(r#"@v(items = [1, 2, 3]) type T {}"#);
    let t = doc.type_decl("T").unwrap();
    let d = t.decorators().next().unwrap();
    let arg = d.named_arg("items").unwrap().unwrap();
    assert_eq!(
        arg,
        Value::List(std::sync::Arc::new(vec![
            Value::I64(1),
            Value::I64(2),
            Value::I64(3)
        ]))
    );
}

#[test]
fn required_children_reads_list_arg() {
    let doc = open(
        r#"
        @block("service", required_children = ["config", "audit"])
        type Service {
          @child("config")  config:  Config?
          @child("audit")   audit:   Audit?
        }
        @block("config") type Config {}
        @block("audit")  type Audit {}
        "#,
    );
    let svc = doc.type_decl("Service").unwrap();
    assert_eq!(
        svc.required_children(),
        vec!["config".to_string(), "audit".to_string()]
    );
}

#[test]
fn required_children_present_no_error() {
    let doc = open(
        r#"
        @block("service", required_children = ["config"])
        type Service {
          @child("config") config: Config?
        }
        @block("config") type Config {}
        service web { config {} }
        "#,
    );
    let svc = doc.block("service").unwrap();
    assert!(svc.schema_errors().is_empty(), "{:?}", svc.schema_errors());
}

#[test]
fn required_children_missing_errors() {
    let doc = open(
        r#"
        @block("service", required_children = ["config"])
        type Service {
          @child("config") config: Config?
        }
        @block("config") type Config {}
        service web {}
        "#,
    );
    let svc = doc.block("service").unwrap();
    let errs = svc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::MissingRequired,
                message,
                ..
            } if message.contains("required child kind 'config'")
        )),
        "expected MissingRequired for kind 'config', got {errs:?}"
    );
}

// ─── Tables (`@table` + pipe-row syntax) ─────────────────────────

fn open_table_doc() -> Document {
    Document::open(
        r#"
        @table("user")
        type User { name: utf8  age: u32  active: bool }

        @block("db")
        type DB { @children("user") users: list<User> }

        db production {
          users:
            | "alice" | 30 | true |
            | "bob"   | 25 | false |
            | "cara"  | 42 | true |
        }
        "#,
        "test",
    )
    .expect("open")
}

#[test]
fn table_schema_lookup() {
    let doc = open_table_doc();
    assert!(doc.table_schema("user").is_some());
    assert!(doc.table_schema("nope").is_none());
}

#[test]
fn child_kind_table_yields_data_kind_table() {
    let doc = open_table_doc();
    let users = doc.get("db.users").expect("db.users");
    assert_eq!(users.kind(), "table");
}

#[test]
fn row_count_matches_source_rows() {
    let doc = open_table_doc();
    let users = doc.get("db.users").unwrap();
    assert_eq!(users.row_count(), Some(3));
    assert_eq!(users.len(), Some(3));
}

#[test]
fn row_returns_block_with_labels() {
    let doc = open_table_doc();
    let users = doc.get("db.users").unwrap();
    let alice = users.row(0).expect("row 0");
    assert_eq!(alice.kind(), "block");
    let block = alice.as_block().unwrap();
    let labels = block.labels().unwrap();
    assert_eq!(labels.len(), 3);
    assert_eq!(labels[0], Value::Utf8("alice".into()));
    // Number literals default to i64 — element-type coercion to the
    // schema's u32 isn't done in this pass.
    assert_eq!(labels[1], Value::I64(30));
    assert_eq!(labels[2], Value::Bool(true));
}

#[test]
fn column_projects_named_field() {
    let doc = open_table_doc();
    let users = doc.get("db.users").unwrap();
    let names = users.column("name").unwrap();
    assert_eq!(
        names,
        vec![
            Value::Utf8("alice".into()),
            Value::Utf8("bob".into()),
            Value::Utf8("cara".into()),
        ]
    );
    let ages = users.column("age").unwrap();
    assert_eq!(ages, vec![Value::I64(30), Value::I64(25), Value::I64(42)]);
}

#[test]
fn child_kind_block_still_yields_blocklist() {
    // When the kind isn't @table-schema'd, @children still returns
    // a plain DataKind::BlockList.
    let doc = Document::open(
        r#"
        @block("route") type Route { @inline(0) path: utf8 }
        @block("service") type Service { @children("route") routes: list<Route> }
        service web { route "/api" {} route "/healthz" {} }
        "#,
        "test",
    )
    .expect("open");
    let routes = doc.get("service.routes").unwrap();
    assert_eq!(routes.kind(), "block_list");
}

#[test]
fn mixed_rows_and_blocks_in_same_children_field() {
    // Both literal `user { name=...; ... }` blocks and pipe-row
    // entries under `users:` contribute to the same projection.
    let doc = Document::open(
        r#"
        @table("user") type User { name: utf8  age: u32 }
        @block("db") type DB { @children("user") users: list<User> }
        db x {
          users:
            | "row-a" | 1 |
            | "row-b" | 2 |
          user { name = "block-c"  age = 3 }
        }
        "#,
        "test",
    )
    .expect("open");
    let users = doc.get("db.users").unwrap();
    // BlockList because mixing with a `@block`-form? No — User is
    // @table; result is still Table.
    assert_eq!(users.kind(), "table");
    // Three entries total: two synthesised rows + one literal
    // block.
    assert_eq!(users.row_count(), Some(3));
    let names = users.column("name").unwrap();
    assert_eq!(
        names,
        vec![
            Value::Utf8("row-a".into()),
            Value::Utf8("row-b".into()),
            Value::Utf8("block-c".into()),
        ]
    );
}

#[test]
fn row_column_count_mismatch_errors() {
    let doc = Document::open(
        r#"
        @table("user") type User { name: utf8  age: u32 }
        @block("db") type DB { @children("user") users: list<User> }
        db x {
          users:
            | "alice" | 30 |
            | "bob"   |
        }
        "#,
        "test",
    )
    .expect("open");
    let users = doc.get("db.users").unwrap();
    let bob = users.row(1).unwrap().as_block().unwrap();
    let errs = bob.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::ChildrenTooFew,
                ..
            }
        )),
        "expected ChildrenTooFew for short row, got {errs:?}"
    );
}

#[test]
fn required_children_non_string_entries_ignored() {
    let doc = open(
        r#"
        @block("service", required_children = ["config", 42, true])
        type Service { @child("config") config: Config? }
        @block("config") type Config {}
        service web { config {} }
        "#,
    );
    let svc = doc.type_decl("Service").unwrap();
    // Only the string entry survives.
    assert_eq!(svc.required_children(), vec!["config".to_string()]);
}

// ─── References (scope-aware lookup + parent/self) ────────────────

fn open_refs() -> Document {
    Document::open(
        r#"
        @table("user") type User { name: utf8  age: u32 }
        @block("db") type DB {
          @children("user") users: list<User>
          active: &User
          pinned: &User
        }
        db production {
          users:
            | "alice" | 30 |
            | "bob"   | 25 |
            | "cara"  | 42 |
          active = users.alice
          pinned = users.bob
        }
        "#,
        "refs",
    )
    .expect("open refs")
}

#[test]
fn parser_accepts_self_and_parent_in_expression_position() {
    let doc = Document::open(
        r#"
        @schemaless anchor = 1
        @schemaless x = parent
        @schemaless y = self
        "#,
        "test",
    )
    .expect("parses");
    // Just confirm the field eval path triggers — `parent` at
    // doc root errors, `self` resolves to the document.
    let parent_err = doc.field("x").unwrap().value().unwrap_err();
    assert!(
        matches!(parent_err, EvalError::UnresolvedReference { .. }),
        "{parent_err:?}"
    );
    // `self` at the doc root yields the document, which is not a
    // leaf so materialise_dataref returns NotALeaf.
    let self_err = doc.field("y").unwrap().value().unwrap_err();
    assert!(
        matches!(self_err, EvalError::NotALeaf { .. }),
        "{self_err:?}"
    );
}

#[test]
fn parent_keyword_remains_valid_as_type_field_name() {
    // Existing source like `type User { parent: &User? }` must
    // keep parsing — `parent`/`self` are contextual keywords,
    // only special in expression atom position.
    let doc = Document::open(r#"type User { parent: &User? }"#, "test").expect("parses");
    let user = doc.type_decl("User").unwrap();
    assert!(user.field("parent").is_some());
}

#[test]
fn ref_field_reference_returns_dataref_navigator() {
    let doc = open_refs();
    let active = doc.get("db.active").expect("db.active present");
    let target = active
        .reference()
        .expect("reference() returns Some for &T field")
        .expect("ref resolves");
    // The target is the synthesised row block for "alice".
    let labels = target.as_block().unwrap().labels().unwrap();
    assert_eq!(labels.first(), Some(&Value::Utf8("alice".into())));
}

#[test]
fn ref_field_value_auto_derefs_to_target_leaf() {
    // `pinned = users.bob` resolves to the bob row (a Block).
    // Reading the field surfaces a `Value::DataPath` carrying the
    // source-level segments so reflective builtins
    // (`decorator_names`, …) can keep walking. Host code that
    // wants a `DataRef` should call `.reference()` instead.
    let doc = open_refs();
    let pinned = doc.get("db.pinned").expect("db.pinned present");
    let v = pinned.value().expect("ref field reads as a DataPath value");
    match v {
        Value::DataPath { kind, segments } => {
            assert_eq!(kind, "block");
            assert_eq!(segments, vec!["users".to_string(), "bob".to_string()]);
        }
        other => panic!("expected Value::DataPath, got {other:?}"),
    }
}

#[test]
fn non_ref_field_keeps_value_path() {
    // `count = 3` is a plain leaf assignment; no reference.
    let doc = Document::open("@schemaless count = 3", "t").unwrap();
    let count = doc.field("count").unwrap();
    assert_eq!(count.value().unwrap(), &Value::I64(3));
    assert!(count.reference().is_none());
}

#[test]
fn unresolved_member_path_errors_only_when_value_called() {
    // `&User` field whose RHS dotted path points to nothing.
    let doc = Document::open(
        r#"
        @block("db") type DB { dangling: &Sentinel }
        type Sentinel {}
        db x { dangling = somewhere.nowhere }
        "#,
        "t",
    )
    .expect("opens (validation is lazy)");
    let db = doc.block("db").unwrap();
    let dangling = db.field("dangling").unwrap();
    let r = dangling.reference().expect("&T field");
    match r {
        Ok(_) => panic!("expected UnresolvedReference"),
        Err(e) => assert!(matches!(e, EvalError::UnresolvedReference { .. }), "{e:?}"),
    }
}

#[test]
fn self_inside_block_returns_current_block_dataref() {
    // `self` inside a block resolves to the enclosing block.
    // Reading a child of that DataRef should produce the same
    // value as reading the child directly.
    let doc = Document::open(
        r#"
        @block("svc") type Svc { port: u32  echo: &Svc }
        svc web { port = 8080  echo = self }
        "#,
        "t",
    )
    .expect("opens");
    let svc = doc.get("svc").unwrap();
    let echo = svc.child("echo").unwrap();
    let target = echo.reference().unwrap().unwrap();
    // self → enclosing svc block; reading port through it.
    let port = target.child("port").unwrap().value().unwrap();
    // `port: u32` — the literal takes its declared type.
    assert_eq!(port, Value::U32(8080));
}

#[test]
fn parent_in_nested_block_walks_up_one_level() {
    let doc = Document::open(
        r#"
        @block("outer") type Outer { name: utf8 @child("inner") inner: Inner? }
        @block("inner") type Inner { up: &Outer }
        outer top { name = "the-top"  inner { up = parent } }
        "#,
        "t",
    )
    .expect("opens");
    let up = doc.get("outer.inner.up").unwrap();
    let target = up.reference().unwrap().unwrap();
    let name = target.child("name").unwrap().value().unwrap();
    assert_eq!(name, Value::Utf8("the-top".into()));
}

// ─── Strict schema validation ─────────────────────────────────────

#[test]
fn doc_schema_resolves_when_present() {
    let doc = Document::open(
        r#"
        @document type Root { name: utf8 }
        @schemaless name = "x"
        "#,
        "t",
    )
    .expect("opens");
    assert!(doc.doc_schema().is_some());
    assert_eq!(doc.doc_schema().unwrap().name(), "Root");
}

#[test]
fn doc_schema_absent_returns_none() {
    let doc = Document::open("@schemaless name = \"x\"", "t").unwrap();
    assert!(doc.doc_schema().is_none());
}

#[test]
fn multiple_document_decls_surface_error() {
    let doc = Document::open(
        r#"
        @document type A { x: utf8 }
        @document type B { y: utf8 }
        "#,
        "t",
    )
    .expect("opens");
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::MultipleDocumentSchemas,
                ..
            }
        )),
        "{errs:?}"
    );
}

#[test]
fn top_level_field_without_doc_schema_errors_on_value() {
    let doc = Document::open(r#"orphan = "x""#, "t").unwrap();
    let err = doc.field("orphan").unwrap().value().unwrap_err();
    assert!(
        matches!(
            err,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::NoDocumentSchema,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn top_level_field_with_matching_doc_schema_resolves() {
    let doc = Document::open(
        r#"
        @document type Cfg { name: utf8 }
        name = "alpha"
        "#,
        "t",
    )
    .unwrap();
    assert_eq!(
        doc.field("name").unwrap().value().unwrap(),
        &Value::Utf8("alpha".into())
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn top_level_field_with_schemaless_decorator_resolves() {
    let doc = Document::open(r#"@schemaless port = 8080"#, "t").unwrap();
    assert_eq!(
        doc.field("port").unwrap().value().unwrap(),
        &Value::I64(8080)
    );
}

#[test]
fn top_level_unregistered_block_kind_errors() {
    let doc = Document::open(r#"random "x" { y = 1 }"#, "t").unwrap();
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::NoDocumentSchema
                    | crate::diagnostics::SchemaViolationKind::UnregisteredKind,
                ..
            }
        )),
        "{errs:?}"
    );
}

#[test]
fn top_level_block_kind_disallowed_by_doc_schema_errors() {
    let doc = Document::open(
        r#"
        @document type Cfg { @child("svc") svc: Svc }
        @block("svc") type Svc { @inline(0) id: utf8 }
        @block("other") type Other {}
        other "x" {}
        "#,
        "t",
    )
    .unwrap();
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::DisallowedChild,
                ..
            }
        )),
        "{errs:?}"
    );
}

// ─── Document-schema composition (issue #10) ──────────────────────

/// Open `user_src` as the root document with each `(key, src)` pair
/// registered as a system-importable library file (`import <key>`).
/// Mirrors how `wcl wdoc` serves its embedded stdlib.
fn open_with_libs(user_src: &str, libs: &[(&str, &str)]) -> Document {
    let mut reg = Registry::new();
    for (key, src) in libs {
        reg.register(key.to_string(), src.to_string());
    }
    let loader = reg.loader(disk_loader());
    Document::open_at_with_loader(user_src, "t", None, &Environment::new(), loader).expect("opens")
}

const LIB_PAGE: &str = r#"
@document type LibRoot { @children("page") pages: list<Page> }
@block("page") type Page { @inline(0) id: utf8 }
"#;

#[test]
fn imported_document_alone_governs_root() {
    // Backward compatibility: with only the imported (library)
    // @document and no root-authored one, the root is validated
    // against the library schema exactly as before.
    let doc = open_with_libs(
        "import <lib.wcl>\npage \"home\" {}\n",
        &[("lib.wcl", LIB_PAGE)],
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn imported_document_still_rejects_unknown_kind() {
    let doc = open_with_libs(
        "import <lib.wcl>\nwidget \"x\" {}\n",
        &[("lib.wcl", LIB_PAGE)],
    );
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::UnregisteredKind
                    | crate::diagnostics::SchemaViolationKind::DisallowedChild,
                ..
            }
        )),
        "{errs:?}"
    );
}

#[test]
fn root_document_composes_with_imported_library_schema() {
    // The user declares their *own* @document at the root; it merges
    // with the imported library @document. Both the library's `page`
    // block and the user's own `widget` block are allowed, with no
    // MultipleDocumentSchemas error.
    let user = r#"
        import <lib.wcl>
        @document type UserRoot { @children("widget") widgets: list<Widget> }
        @block("widget") type Widget { @inline(0) id: utf8 }
        page "home" {}
        widget "side" {}
    "#;
    let doc = open_with_libs(user, &[("lib.wcl", LIB_PAGE)]);
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn two_imported_documents_merge_without_conflict() {
    let lib1 = r#"
        @document type R1 { @children("page") pages: list<Page> }
        @block("page") type Page { @inline(0) id: utf8 }
    "#;
    let lib2 = r#"
        @document type R2 { @children("note") notes: list<Note> }
        @block("note") type Note { @inline(0) id: utf8 }
    "#;
    let user = "import <lib1.wcl>\nimport <lib2.wcl>\npage \"h\" {}\nnote \"n\" {}\n";
    let doc = open_with_libs(user, &[("lib1.wcl", lib1), ("lib2.wcl", lib2)]);
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn root_field_declared_only_by_user_document_resolves() {
    // The lazy field path must also consult the merged schema: a
    // top-level field declared by the user's own @document (not the
    // imported one) resolves without UnknownField.
    let user = r#"
        import <lib.wcl>
        @document type UserRoot { title: utf8 }
        title = "hello"
    "#;
    let doc = open_with_libs(user, &[("lib.wcl", LIB_PAGE)]);
    assert_eq!(
        doc.field("title").unwrap().value().unwrap(),
        &Value::Utf8("hello".into())
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn root_field_declared_only_by_imported_document_resolves() {
    let lib = r#"
        @document type LibRoot { title: utf8 }
    "#;
    let doc = open_with_libs("import <lib.wcl>\ntitle = \"x\"\n", &[("lib.wcl", lib)]);
    assert_eq!(
        doc.field("title").unwrap().value().unwrap(),
        &Value::Utf8("x".into())
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn connections_field_resolves_across_imported_files() {
    // A `@connections` field declared on an imported `@document` must be
    // name-resolvable from a *different* file, exactly like a `@children`
    // field. The page lib imports first so its `@document` sorts ahead of
    // the connection-bearing one — the buggy `doc_schema()` lookup would
    // pick that wrong schema and fail with `unresolved reference`.
    let page_lib = r#"
        @document type LibRoot { @children("page") pages: list<Page> }
        @block("page") type Page { @inline(0) id: utf8 }
    "#;
    let model = r#"
        @block("system") type System { @inline(0) id: utf8  name: utf8 }
        @block("user")   type User   { @inline(0) id: utf8  name: utf8 }
        symbol_set RelKind { uses }
        connection PersonToSystem: User -> System : RelKind
        @document type Model {
            @children("system")          systems: list<System>
            @children("user")            users:   list<User>
            @connections(PersonToSystem) person_to_system: list<PersonToSystem>
        }
        system "web"      { name = "Web" }
        user   "customer" { name = "Customer" }
        customer -> web :uses
    "#;
    // `edges` / `users_count` are authored in the user-root file — a
    // different file than the @document + arrows (model.wcl). The
    // root-authored @document declares them so they're legal top-level
    // fields; it composes with the imported library schemas.
    let user = "import <page.wcl>\nimport <model.wcl>\n\
         @document type UserRoot { edges: i64  users_count: i64 }\n\
         edges = len(person_to_system)\nusers_count = len(users)\n";
    let doc = open_with_libs(user, &[("page.wcl", page_lib), ("model.wcl", model)]);
    // The @connections read (the bug) and the @children control must both
    // resolve to 1.
    assert_eq!(doc.field("edges").unwrap().value().unwrap(), &Value::I64(1));
    assert_eq!(
        doc.field("users_count").unwrap().value().unwrap(),
        &Value::I64(1)
    );
}

#[test]
fn connection_operand_label_referencing_connections_field_terminates() {
    // A block whose identifying label is computed from the `@connections`
    // field must not send connection-operand resolution into unbounded
    // recursion (projection → operand resolution → label eval → projection
    // → … stack overflow). The reentrancy guard suppresses projection while
    // a label is being evaluated for operand identification, so evaluation
    // terminates instead.
    let src = r#"
        @block("system") type System { @inline(0) id: utf8 }
        @block("user")   type User   { @inline(0) id: utf8 }
        symbol_set RelKind { uses }
        connection PersonToSystem: User -> System : RelKind
        @document type Model {
            @children("system")          systems: list<System>
            @children("user")            users:   list<User>
            @connections(PersonToSystem) person_to_system: list<PersonToSystem>
            count: i64
        }
        system "web"                                {}
        system $"sys-${len(person_to_system)}"      {}
        user   "customer"                           {}
        customer -> web :uses
        count = len(person_to_system)
    "#;
    let doc = open_with_libs(src, &[]);
    // Must return (not overflow). The block with the self-referential label
    // simply fails to match during operand resolution and is skipped; the
    // single `customer -> web` arrow projects to one edge.
    assert_eq!(doc.field("count").unwrap().value().unwrap(), &Value::I64(1));
}

/// Schema shared by the `@dynamic` projection tests: a `@dynamic`
/// connection plus a document that projects it, one literal `node "a"`,
/// and a literal `probe` field that surfaces the projected `edges` list
/// (a projected field isn't a literal `Field`, so `doc.field("edges")`
/// can't read it directly — `probe = edges` materialises it).
const DYNAMIC_CONN_SRC: &str = r#"
    @block("node") type Node { @inline(0) id: utf8 }
    symbol_set EdgeKind { default flow }
    @dynamic
    connection Edge: Node -> Node : EdgeKind
    @document type Model {
        @children("node") nodes: list<Node>
        @connections(Edge) edges: list<Edge>
        probe: list<Edge>
    }
    node "a" {}
    probe = edges
"#;

fn edge_records(doc: &Document) -> Vec<(String, String, String)> {
    let Value::List(items) = doc.field("probe").unwrap().value().unwrap().clone() else {
        panic!("probe field is not a list");
    };
    std::sync::Arc::unwrap_or_clone(items)
        .into_iter()
        .map(|v| {
            let Value::Record { fields, .. } = v else {
                panic!("edge is not a record");
            };
            let endpoint = |f: &Value| match f {
                Value::Identifier(s) | Value::Utf8(s) | Value::Ascii(s) => s.clone(),
                other => panic!("unexpected endpoint value: {other:?}"),
            };
            let Value::Symbol(kind) = fields.get("kind").unwrap().clone() else {
                panic!("kind is not a symbol");
            };
            (
                endpoint(fields.get("source").unwrap()),
                endpoint(fields.get("destination").unwrap()),
                kind,
            )
        })
        .collect()
}

#[test]
fn dynamic_connection_projects_raw_endpoint_for_unresolved_operand() {
    // `a` is a literal node; `gen_b` is not — it stands in for an id a
    // `wdoc_repeater` would generate. Under a `@dynamic` connection the
    // edge is still projected, carrying the raw `gen_b` string so a
    // downstream consumer can match it against a generated shape id.
    let src = format!("{DYNAMIC_CONN_SRC}\n        a -> gen_b\n");
    let doc = open(&src);
    assert_eq!(
        edge_records(&doc),
        vec![("a".to_string(), "gen_b".to_string(), "default".to_string())]
    );
}

#[test]
fn dynamic_connection_projects_when_both_operands_unresolved() {
    // Both endpoints are generated ids (FK between two repeater columns).
    let src = format!("{DYNAMIC_CONN_SRC}\n        gen_a -> gen_b :flow\n");
    let doc = open(&src);
    assert_eq!(
        edge_records(&doc),
        vec![("gen_a".to_string(), "gen_b".to_string(), "flow".to_string())]
    );
}

#[test]
fn non_dynamic_connection_fails_the_read_on_unresolved_operand() {
    // Same shape WITHOUT `@dynamic`: `gen_b` names no block, so reading
    // the projection fails with the violation `wcl check` reports rather
    // than returning the edges with that one silently dropped.
    let src = DYNAMIC_CONN_SRC.replace("@dynamic\n    ", "");
    let src = format!("{src}\n        a -> gen_b\n");
    let doc = open(&src);
    let error = doc.field("probe").unwrap().value().unwrap_err();
    assert!(
        matches!(
            error,
            EvalError::SchemaViolation {
                kind: SchemaViolationKind::UnknownConnectionOperand,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "connection destination 'gen_b' does not name a block in scope"
    );
    assert!(
        doc.schema_errors().contains(error),
        "the read reports the strict check's violation: {:#?}",
        doc.schema_errors()
    );
}

#[test]
fn connection_operand_resolves_block_by_opaque_label_not_by_reference() {
    // A connection operand identifies a block by its label *name*, treated
    // as an opaque literal — not by resolving that name as a reference.
    // Here a node's label (`src_name`) collides with a top-level field of a
    // different value; the node's identity stays `src_name` (so
    // `src_name -> target` projects) rather than the field's `"shadow"`.
    // `match_block_first_label` keeps this O(1) via `eval_literal` (resolving
    // each label as a reference instead is what made the operand-index build
    // pathologically slow on a large document).
    let src = r#"
        @block("node") type Node { @inline(0) id: identifier }
        symbol_set EdgeKind { default flow }
        connection Edge: Node -> Node : EdgeKind
        @document type Model {
            @children("node") nodes: list<Node>
            @connections(Edge) edges: list<Edge>
            src_name: utf8
            probe: list<Edge>
        }
        src_name = "shadow"
        node src_name {}
        node target {}
        src_name -> target :flow
        probe = edges
    "#;
    let doc = open(src);
    assert_eq!(
        edge_records(&doc),
        vec![(
            "src_name".to_string(),
            "target".to_string(),
            "flow".to_string()
        )]
    );
}

fn has_unknown_operand_error(doc: &Document) -> bool {
    doc.schema_errors().iter().any(|e| {
        matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::UnknownConnectionOperand,
                ..
            }
        )
    })
}

#[test]
fn validate_suppresses_unknown_operand_for_dynamic_connection() {
    // `wcl check` must NOT flag `a -> gen_b` when Edge is `@dynamic`:
    // `gen_b` may be a render-time-generated id.
    let src = format!("{DYNAMIC_CONN_SRC}\n        a -> gen_b\n");
    let doc = open(&src);
    assert!(
        !has_unknown_operand_error(&doc),
        "a @dynamic connection should not flag a generated-id operand:\n{:?}",
        doc.schema_errors()
    );
}

#[test]
fn validate_keeps_unknown_operand_error_without_dynamic() {
    // Drop `@dynamic` and the same statement must still be flagged — static
    // diagrams keep full typo-catching.
    let src = DYNAMIC_CONN_SRC.replace("@dynamic\n    ", "");
    let src = format!("{src}\n        a -> gen_b\n");
    let doc = open(&src);
    assert!(
        has_unknown_operand_error(&doc),
        "a non-@dynamic connection must still flag an unresolved operand"
    );
}

fn has_unknown_connection_error(doc: &Document) -> bool {
    doc.schema_errors().iter().any(|e| {
        matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::UnknownConnection,
                ..
            }
        )
    })
}

#[test]
fn interface_connection_endpoint_spans_every_conforming_pair() {
    // `connection Rel: &Entity -> &Entity` admits any pair of blocks
    // whose concrete types implement `Entity` — one schema for all pairs.
    let src = r#"
        @block("component") type Component { @inline(0) id: identifier  name: utf8 }
        @block("procedure") type Procedure { @inline(0) id: identifier  name: utf8 }
        interface Entity { name: utf8 }
        symbol_set RelKind { implements }
        connection Rel: &Entity -> &Entity : RelKind
        @document type M {
            @children("component") comps: list<Component>
            @children("procedure") procs: list<Procedure>
            @connections(Rel) rels: list<Rel>
        }
        component "auth" { name = "Auth" }
        procedure "login" { name = "Login" }
        auth -> login :implements
    "#;
    let doc = Document::open(src, "test").unwrap();
    assert!(
        !has_unknown_connection_error(&doc),
        "&Iface endpoint should admit Component -> Procedure: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn interface_connection_endpoint_rejects_non_conforming_operand() {
    // A block whose concrete type does NOT implement the endpoint
    // interface is still rejected (no silent acceptance).
    let src = r#"
        @block("component") type Component { @inline(0) id: identifier  name: utf8 }
        @block("gadget") type Gadget { @inline(0) id: identifier }
        interface Entity { name: utf8 }
        symbol_set RelKind { implements }
        connection Rel: &Entity -> &Entity : RelKind
        @document type M {
            @children("component") comps: list<Component>
            @children("gadget") gadgets: list<Gadget>
            @connections(Rel) rels: list<Rel>
        }
        component "auth" { name = "Auth" }
        gadget "g1" {}
        auth -> g1 :implements
    "#;
    let doc = Document::open(src, "test").unwrap();
    assert!(
        has_unknown_connection_error(&doc),
        "a non-conforming operand (Gadget) must be rejected: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn union_connection_endpoint_admits_variant_members() {
    // `connection Rel: AnyEnt -> AnyEnt` admits any pair whose concrete
    // types are variant members of the union.
    let src = r#"
        @block("component") type Component { @inline(0) id: identifier  name: utf8 }
        @block("procedure") type Procedure { @inline(0) id: identifier  name: utf8 }
        union AnyEnt { C Component  P Procedure }
        symbol_set RelKind { implements }
        connection Rel: AnyEnt -> AnyEnt : RelKind
        @document type M {
            @children("component") comps: list<Component>
            @children("procedure") procs: list<Procedure>
            @connections(Rel) rels: list<Rel>
        }
        component "auth" { name = "Auth" }
        procedure "login" { name = "Login" }
        auth -> login :implements
    "#;
    let doc = Document::open(src, "test").unwrap();
    assert!(
        !has_unknown_connection_error(&doc),
        "union endpoint should admit Component -> Procedure: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn second_root_document_still_errors_alongside_import() {
    // A *root-authored* second @document is still an error even when a
    // library one is imported — only one root-authored @document per
    // namespace is allowed.
    let user = r#"
        import <lib.wcl>
        @document type A { x: utf8 }
        @document type B { y: utf8 }
    "#;
    let doc = open_with_libs(user, &[("lib.wcl", LIB_PAGE)]);
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::MultipleDocumentSchemas,
                ..
            }
        )),
        "{errs:?}"
    );
}

// A library that lives in its own `namespace wdoc`, declaring a couple
// of block kinds — models the wdoc stdlib for the namespace-collision
// tests below (issue #14).
const LIB_NS: &str = r#"
namespace wdoc
@document type Site {
    @children("page") pages: list<Page>
    @children("process") procs: list<Process>
}
@block("page") type Page { @inline(0) id: utf8 }
@block("process") type Process { @inline(0) text: utf8  x: f64? }
"#;

#[test]
fn user_block_kind_shadows_imported_same_kind() {
    // Issue #14: a user `@block("process")` deterministically wins over
    // the imported (stdlib) one for a bare `process` reference — no
    // silent collision. `cost` is a MyProcess-only field.
    let user = r#"
        import <wdoc.wcl>
        @block("process") type MyProcess { @inline(0) text: utf8  cost: i64 }
        process "mine" { cost = 5 }
    "#;
    let doc = open_with_libs(user, &[("wdoc.wcl", LIB_NS)]);
    let s = doc.block_schema("process").expect("process schema");
    assert_eq!(s.name(), "MyProcess");
    assert!(!s.is_imported(), "local declaration should win");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn qualified_kind_selects_imported_namespace() {
    // `wdoc::process` explicitly selects the imported stdlib `Process`,
    // even though a local `@block("process")` shadows the bare kind.
    let user = r#"
        import <wdoc.wcl>
        @block("process") type MyProcess { @inline(0) text: utf8  cost: i64 }
    "#;
    let doc = open_with_libs(user, &[("wdoc.wcl", LIB_NS)]);
    let s = doc
        .block_schema_in(&["wdoc".to_string()], "process", &[])
        .expect("qualified process schema");
    assert_eq!(s.name(), "Process");
    assert!(s.is_imported(), "qualifier should select the imported one");
}

#[test]
fn bare_kind_falls_back_to_imported_when_not_shadowed() {
    // No local `page` declaration ⇒ a bare `page` resolves to the
    // imported stdlib `Page` (the no-collision case is unchanged).
    let doc = open_with_libs("import <wdoc.wcl>\n", &[("wdoc.wcl", LIB_NS)]);
    let s = doc.block_schema("page").expect("page schema");
    assert_eq!(s.name(), "Page");
    assert!(s.is_imported());
}

#[test]
fn user_plus_imported_same_kind_is_not_a_duplicate_error() {
    // A user `@block("process")` alongside the imported one lives in a
    // *different* namespace, so it is NOT a DuplicateBlockKind error.
    let user = r#"
        import <wdoc.wcl>
        @block("process") type MyProcess { @inline(0) text: utf8  cost: i64 }
    "#;
    let doc = open_with_libs(user, &[("wdoc.wcl", LIB_NS)]);
    assert!(
        !doc.schema_errors().iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::DuplicateBlockKind,
                ..
            }
        )),
        "{:?}",
        doc.schema_errors()
    );
}

#[test]
fn duplicate_root_block_kind_same_namespace_errors() {
    // Two root-authored `@block("foo")` in the same namespace are
    // genuinely ambiguous ⇒ DuplicateBlockKind.
    let doc = Document::open(
        r#"
        @block("foo") type A { @inline(0) id: utf8 }
        @block("foo") type B { @inline(0) id: utf8 }
        "#,
        "t",
    )
    .expect("opens");
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::DuplicateBlockKind,
                ..
            }
        )),
        "{errs:?}"
    );
}

// ─── Namespace-scoped resolution across files ─────────────────────
//
// Regression tests for the namespaced-schema bugs a multi-namespace
// document model exposed: a bare kind must prefer its own namespace's
// declaration even when the declaration and the instance live in
// *different files*
// (independent of root import order), and `connection` dispatch must
// resolve endpoint types relative to the declaring file's namespace.

/// A library whose `decision` kind collides with `lib2`'s below.
const COLLIDING_NS: &str = r#"
namespace other
@document type OtherRoot { @children("card") cards: list<Card> }
@block("card") type Card { @inline(0) id: utf8 }
@block("decision") type OtherDecision { @inline(0) id: utf8  shape: utf8 }
"#;

const LIB2_SCHEMA: &str = r#"
namespace lib2
@block("decision") type Decision { @inline(0) id: utf8  name: utf8 }
@document type Model2 { @children("decision") decisions: list<Decision> }
"#;

const LIB2_DATA: &str = "namespace lib2\ndecision \"d1\" { name = \"First\" }\n";

#[test]
fn same_namespace_kind_wins_across_files_regardless_of_import_order() {
    // The `@block("decision")` declaration and the instance live in
    // *different files* of the same namespace (`lib2`), while another
    // imported library (`other`) declares a colliding kind. The
    // instance must resolve to lib2's schema whichever library the
    // root imports first — `name` is a lib2.Decision-only field, so
    // the wrong winner surfaces as UnknownField.
    for user in [
        "import <colliding.wcl>\nimport <lib2_schema.wcl>\nimport <lib2_data.wcl>\n",
        "import <lib2_schema.wcl>\nimport <lib2_data.wcl>\nimport <colliding.wcl>\n",
    ] {
        let doc = open_with_libs(
            user,
            &[
                ("colliding.wcl", COLLIDING_NS),
                ("lib2_schema.wcl", LIB2_SCHEMA),
                ("lib2_data.wcl", LIB2_DATA),
            ],
        );
        let block = doc
            .blocks()
            .find(|b| b.kind() == "decision")
            .expect("decision block");
        let schema = block.schema().expect("decision schema");
        assert_eq!(schema.full_name(), "lib2.Decision", "for root:\n{user}");
        assert!(
            doc.schema_errors().is_empty(),
            "for root:\n{user}\n{:?}",
            doc.schema_errors()
        );
    }
}

/// `namespace lib` schema library owning blocks, a connection and the
/// `@document` slots that project it.
const CONN_LIB: &str = r#"
namespace lib
@block("adr") type Adr { @inline(0) id: utf8  name: utf8 }
symbol_set LibRelKind { affects }
connection AdrAffectsAdr : Adr -> Adr : LibRelKind
@document type Model {
    @children("adr") adrs: list<Adr>
    @connections(AdrAffectsAdr) adr_affects: list<AdrAffectsAdr>
}
"#;

#[test]
fn namespaced_connection_dispatches_for_root_namespace_arrows() {
    // connection + endpoint types + @connections slot all live in
    // `namespace lib`; the data (blocks + arrow) is authored in the
    // root namespace. The arrow must dispatch to lib's connection
    // schema (`no connection schema accepts` was the bug) and the
    // projected slot must populate.
    let user = r#"
        import <conn_lib.wcl>
        @document type UserRoot { edges: i64 }
        adr "a1" { name = "First" }
        adr "a2" { name = "Second" }
        a1 -> a2 :affects
        edges = len(adr_affects)
    "#;
    let doc = open_with_libs(user, &[("conn_lib.wcl", CONN_LIB)]);
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    assert_eq!(doc.field("edges").unwrap().value().unwrap(), &Value::I64(1));
}

#[test]
fn namespaced_arrows_and_qualified_instances_dispatch() {
    // Arrows authored inside a `namespace lib` data file, plus a
    // root-file `lib::adr`-qualified instance wired by a root-file
    // arrow. Both must dispatch through lib's connection schema.
    let lib_data = r#"
namespace lib
adr "a1" { name = "First" }
adr "a2" { name = "Second" }
a1 -> a2 :affects
"#;
    let user = r#"
        import <conn_lib.wcl>
        import <lib_data.wcl>
        @document type UserRoot { edges: i64 }
        lib::adr "a3" { name = "Third" }
        a1 -> a3 :affects
        edges = len(adr_affects)
    "#;
    let doc = open_with_libs(
        user,
        &[("conn_lib.wcl", CONN_LIB), ("lib_data.wcl", lib_data)],
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    assert_eq!(doc.field("edges").unwrap().value().unwrap(), &Value::I64(2));
}

#[test]
fn nested_block_kind_unregistered_errors_on_schema_errors() {
    // Parent schema explicitly allows `unregistered` as a child
    // (so DisallowedChild doesn't fire), but `unregistered` has
    // no @block/@table declaration — that's the UnregisteredKind
    // violation.
    let doc = Document::open(
        r#"
        @document type Cfg { @child("svc") svc: Svc }
        @block("svc") type Svc { @child("unregistered") nested: Whatever? }
        type Whatever {}
        svc "x" { unregistered { y = 1 } }
        "#,
        "t",
    )
    .unwrap();
    let svc = doc.block("svc").unwrap();
    let nested = svc.block("unregistered").unwrap();
    let errs = nested.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::UnregisteredKind,
                ..
            }
        )),
        "{errs:?}"
    );
}

#[test]
fn nested_block_under_schemaless_parent_silently_passes() {
    let doc = Document::open(
        r#"
        @document type Cfg { @child("wrapper") wrapper: Wrapper }
        @block("wrapper") type Wrapper {}
        @schemaless wrapper "x" { whatever { junk = 1 } }
        "#,
        "t",
    )
    .unwrap();
    // @schemaless on `wrapper "x"` silences the kid's
    // UnregisteredKind that would otherwise fire on `whatever`.
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn field_not_in_block_schema_errors_on_value() {
    let doc = Document::open(
        r#"
        @document type Cfg { @child("svc") svc: Svc }
        @block("svc") type Svc { name: utf8 }
        svc "x" { name = "ok"  surprise = 1 }
        "#,
        "t",
    )
    .unwrap();
    let svc = doc.block("svc").unwrap();
    let err = svc.field("surprise").unwrap().value().unwrap_err();
    assert!(
        matches!(
            err,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::UnknownField,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn field_marked_schemaless_resolves_even_when_unknown() {
    let doc = Document::open(
        r#"
        @document type Cfg { @child("svc") svc: Svc }
        @block("svc") type Svc { name: utf8 }
        svc "x" { name = "ok"  @schemaless surprise = 1 }
        "#,
        "t",
    )
    .unwrap();
    let svc = doc.block("svc").unwrap();
    let v = svc.field("surprise").unwrap().value().unwrap();
    assert_eq!(v, &Value::I64(1));
}

#[test]
fn schemaless_type_declaration_opens_all_instances() {
    // `@schemaless` on the *type* propagates to every instance: an
    // undeclared field resolves (no membership error) and the strict
    // validator passes — exactly as if each instance were marked
    // `@schemaless`. (Powers open, dynamic kinds like `wdoc_instance`,
    // whose forwarded fields can't be declared up front.)
    let doc = Document::open(
        r#"
        @document type Cfg { @child("svc") svc: Svc }
        @block("svc") @schemaless type Svc { name: utf8 }
        svc "x" { name = "ok"  surprise = 1 }
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let svc = doc.block("svc").unwrap();
    // The declared field still reads, and the undeclared one resolves
    // instead of erroring with UnknownField.
    assert_eq!(
        svc.field("name").unwrap().value().unwrap(),
        &Value::Utf8("ok".into())
    );
    assert_eq!(
        svc.field("surprise").unwrap().value().unwrap(),
        &Value::I64(1)
    );
}

#[test]
fn schemaless_document_field_declaration_exempts_the_root_field() {
    // `@schemaless` on a `@document` type's field opts the root field out
    // of the value-vs-type check, as on a `@block` type's field: the
    // strict walk passes and the lazy read hands the value back as
    // written. Regression: the root path used to check it anyway.
    let doc = Document::open(
        r#"
        @document type D { @schemaless host: utf8 }
        host = { a: 1 }
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    assert!(matches!(
        doc.field("host").unwrap().value().unwrap(),
        Value::Record { .. }
    ));
}

#[test]
fn schemaless_block_field_declaration_still_exempts_the_block_field() {
    let doc = Document::open(
        r#"
        @document type D { @children("b") bs: list<B> }
        @block("b") type B { @inline(0) id: identifier  @schemaless host: utf8  port: utf8 }
        b x { host = { a: 1 }  port = "80" }
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let b = doc.block("b").unwrap();
    assert!(matches!(
        b.field("host").unwrap().value().unwrap(),
        Value::Record { .. }
    ));
}

#[test]
fn schemaless_annotations_on_a_document_field_still_checks_its_value() {
    // The narrow form exempts decorators only; the value is still held to
    // its declared type, on the root as in a block.
    for src in [
        r#"
        @document type D { @schemaless(annotations = true) host: utf8 }
        host = { a: 1 }
        "#,
        r#"
        @document type D { @children("b") bs: list<B> }
        @block("b") type B { @inline(0) id: identifier  @schemaless(annotations = true) host: utf8 }
        b x { host = { a: 1 } }
        "#,
    ] {
        let doc = Document::open(src, "t").unwrap();
        let messages: Vec<String> = doc.schema_errors().iter().map(|e| e.to_string()).collect();
        assert_eq!(
            messages,
            ["field 'host' declared as utf8 but value is record"],
            "{src}"
        );
    }
}

#[test]
fn schemaless_document_type_is_refused_at_open() {
    // Every visible `@document` merges into one root schema, so a waiver
    // on one of them has nothing to open: it fails at open, in either
    // decorator order.
    for src in [
        "@document @schemaless type D { host: utf8 }",
        "@schemaless\n@document\ntype D { host: utf8 }",
    ] {
        let msg = open_syntax_message(src);
        assert!(
            msg.contains("@schemaless cannot open the @document type 'D'"),
            "{msg}"
        );
    }
}

#[test]
fn schemaless_annotations_only_is_allowed_on_a_document_type() {
    let doc = open("@document @schemaless(annotations = true) type D { host: utf8 }\nhost = \"x\"");
    assert!(doc.schema_errors().is_empty());
}

#[test]
fn schemaless_on_a_root_field_assignment_waives_the_document_schema() {
    // Written on the assignment rather than the declaration, `@schemaless`
    // means the root field needs no `@document` declaration at all, and
    // its value goes unchecked even where one declares it.
    let doc = Document::open(
        r#"
        @document type D { host: utf8 }
        @schemaless host = { a: 1 }
        @schemaless ids = [1, 2]
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    assert!(doc.field("ids").unwrap().value().is_ok());
}

// ─── Interfaces and `extends` ─────────────────────────────────────

#[test]
fn interface_declares_and_lookup_returns_some() {
    let doc = Document::open(
        r#"
        interface Drawable { bounds: utf8 }
        "#,
        "t",
    )
    .unwrap();
    let iface = doc.interface("Drawable").expect("interface present");
    assert_eq!(iface.name(), "Drawable");
    let fields: Vec<_> = iface.fields().map(|f| f.name().to_string()).collect();
    assert_eq!(fields, vec!["bounds".to_string()]);
}

#[test]
fn type_and_interface_with_same_name_clash() {
    let err = Document::open(
        r#"
        type Foo { x: utf8 }
        interface Foo { x: utf8 }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("duplicate declaration"), "{msg}");
}

#[test]
fn interface_in_bare_position_errors_at_open() {
    let err = Document::open(
        r#"
        interface Drawable { x: utf8 }
        type Holder { bare: Drawable }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("must be used through a reference"), "{msg}");
}

#[test]
fn interface_in_reference_position_resolves() {
    Document::open(
        r#"
        interface Drawable { x: utf8 }
        type Holder { d: &Drawable }
        "#,
        "t",
    )
    .expect("opens");
}

#[test]
fn interface_inside_list_under_reference_is_allowed() {
    Document::open(
        r#"
        interface Drawable { x: utf8 }
        type Holder { ds: list<&Drawable> }
        "#,
        "t",
    )
    .expect("opens");
}

#[test]
fn interface_in_function_param_under_reference_is_allowed() {
    Document::open(
        r#"
        interface Drawable { x: utf8 }
        type Holder { f: fn(&Drawable) -> i32 }
        "#,
        "t",
    )
    .expect("opens");
}

#[test]
fn extends_unknown_parent_errors_at_open() {
    let err = Document::open(
        r#"
        type Dog extends Animal { breed: utf8 }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("unknown extends target"), "{msg}");
}

#[test]
fn cyclic_extends_errors_at_open() {
    let err = Document::open(
        r#"
        type A extends B {}
        type B extends A {}
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("cyclic extends"), "{msg}");
}

#[test]
fn extends_conflicting_field_types_errors_at_open() {
    let err = Document::open(
        r#"
        type A { x: utf8 }
        type B { x: i32 }
        type C extends A, B { y: utf8 }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("conflicting type for field"), "{msg}");
}

#[test]
fn extends_redeclaration_same_type_allowed() {
    Document::open(
        r#"
        type Animal { name: utf8 }
        type Dog extends Animal { name: utf8  breed: utf8 }
        "#,
        "t",
    )
    .expect("opens");
}

#[test]
fn extends_redeclaration_different_type_errors() {
    let err = Document::open(
        r#"
        type Animal { name: utf8 }
        type Dog extends Animal { name: i32  breed: utf8 }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(msg.contains("conflicting type for field"), "{msg}");
}

#[test]
fn type_decl_effective_fields_includes_ancestors() {
    let doc = Document::open(
        r#"
        type Animal { name: utf8  age: u32 }
        type Dog extends Animal { breed: utf8 }
        "#,
        "t",
    )
    .unwrap();
    let dog = doc.type_decl("Dog").unwrap();
    let names: Vec<_> = dog
        .effective_fields()
        .into_iter()
        .map(|f| f.name().to_string())
        .collect();
    assert_eq!(names, vec!["name", "age", "breed"]);
}

#[test]
fn type_decl_extends_lists_parents_in_order() {
    let doc = Document::open(
        r#"
        type A { x: utf8 }
        interface B { y: utf8 }
        type C extends A, B { z: utf8 }
        "#,
        "t",
    )
    .unwrap();
    let c = doc.type_decl("C").unwrap();
    let parents: Vec<String> = c.extends().iter().map(|p| p.join(".")).collect();
    assert_eq!(parents, vec!["A".to_string(), "B".to_string()]);
}

// ─── Instances write inherited fields (#297) ──────────────────────

/// The schema-violation kinds in `errs`, in order.
fn violation_kinds(errs: &[EvalError]) -> Vec<SchemaViolationKind> {
    errs.iter()
        .filter_map(|e| match e {
            EvalError::SchemaViolation { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect()
}

#[test]
fn block_instance_writes_inherited_field() {
    // The issue's `p6.wcl`: `features` comes from `CpuBase`.
    let doc = Document::open(
        r#"
        type CpuBase { features: list<utf8> }
        @block("cpu2") type Cpu2 extends CpuBase { @inline(0) id: identifier  cmov: bool }
        @document type D { @children("cpu2") cpu2s: list<Cpu2> }
        cpu2 p6 { features = ["x87"]  cmov = true }
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let cpu = doc.block("cpu2").unwrap();
    let x87 = Value::list(vec![Value::Utf8("x87".into())]);
    assert_eq!(cpu.field("features").unwrap().value().unwrap(), &x87);
    let typed = cpu
        .typed_field("features")
        .expect("inherited field projects");
    assert_eq!(typed.value().unwrap(), x87);
}

#[test]
fn inherited_required_field_missing_is_reported() {
    let doc = Document::open(
        r#"
        @block("cfg") type Cfg {}
        type Base { vendor: utf8  @child("cfg") cfg: Cfg }
        @block("cpu", required_fields = ["vendor"]) type Cpu extends Base { @inline(0) id: identifier }
        @document type D { @children("cpu") cpus: list<Cpu> }
        cpu k5 {}
        "#,
        "t",
    )
    .unwrap();
    let errs = doc.schema_errors();
    assert_eq!(
        violation_kinds(&errs),
        vec![
            SchemaViolationKind::MissingRequired,
            SchemaViolationKind::MissingRequired
        ],
        "{errs:?}"
    );
    let text = format!("{errs:?}");
    assert!(text.contains("missing required field 'vendor'"), "{text}");
    assert!(text.contains("missing required child 'cfg'"), "{text}");
}

#[test]
fn inherited_field_with_wrong_value_type_is_reported() {
    let doc = Document::open(
        r#"
        symbol_set Level { low  high }
        type Base { vendor: utf8  level: Level? }
        @block("cpu") type Cpu extends Base { @inline(0) id: identifier }
        @document type D { @children("cpu") cpus: list<Cpu> }
        cpu bad { vendor = 1  level = :medium }
        "#,
        "t",
    )
    .unwrap();
    let errs = doc.schema_errors();
    assert_eq!(
        violation_kinds(&errs),
        vec![
            SchemaViolationKind::FieldTypeMismatch,
            SchemaViolationKind::SymbolNotInSet
        ],
        "{errs:?}"
    );
}

#[test]
fn inherited_default_applies_to_instance() {
    let doc = Document::open(
        r#"
        type Sized { @default(64) width: u32 }
        @block("box") type Box extends Sized { @inline(0) id: identifier }
        @document type D { @children("box") boxes: list<Box> }
        box plain {}
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let b = doc.block("box").unwrap();
    assert_eq!(
        b.typed_field("width").unwrap().value().unwrap(),
        Value::I64(64)
    );
    let Value::Record { fields, .. } = b.to_record_value().unwrap() else {
        panic!("block reifies to a record");
    };
    assert_eq!(fields.get("width"), Some(&Value::I64(64)));
}

#[test]
fn redeclared_inherited_field_takes_the_childs_decorators() {
    // The child drops the parent's `@default` and `@min`, and makes the
    // field optional: its declaration wins whole, nothing is merged.
    let doc = Document::open(
        r#"
        type Sized { @default(64) @min(8) width: u32 }
        @block("box") type Box extends Sized { @inline(0) id: identifier  width: u32? }
        @document type D { @children("box") boxes: list<Box> }
        box small { width = 4 }
        box plain {}
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let plain = doc
        .blocks()
        .find(|b| b.labels().unwrap()[0] == Value::Identifier("plain".into()))
        .unwrap();
    assert_eq!(
        plain.typed_field("width").unwrap().value().unwrap(),
        Value::None
    );
    let width = doc
        .type_decl("Box")
        .unwrap()
        .effective_field("width")
        .unwrap();
    assert!(width.optional());
    assert_eq!(width.decorators().count(), 0);
}

#[test]
fn grandparent_fields_reach_the_instance() {
    let doc = Document::open(
        r#"
        type Root { vendor: utf8  @default(64) width: u32 }
        type Mid extends Root { features: list<utf8> }
        @block("cpu") type Cpu extends Mid { @inline(0) id: identifier }
        @document type D { @children("cpu") cpus: list<Cpu> }
        cpu p6 { vendor = "intel"  features = ["x87"] }
        cpu bad { vendor = 1  surprise = true }
        "#,
        "t",
    )
    .unwrap();
    let errs = doc.schema_errors();
    assert_eq!(
        violation_kinds(&errs),
        vec![
            SchemaViolationKind::UnknownField,
            SchemaViolationKind::FieldTypeMismatch
        ],
        "{errs:?}"
    );
    let p6 = doc.block("cpu").unwrap();
    assert_eq!(
        p6.typed_field("width").unwrap().value().unwrap(),
        Value::I64(64)
    );
}

#[test]
fn strict_and_lazy_paths_agree_on_inherited_fields() {
    let doc = Document::open(
        r#"
        type Base { port: u16 }
        @block("svc") type Svc extends Base { @inline(0) id: identifier }
        @document type D { @children("svc") svcs: list<Svc> }
        svc ok { port = 80 }
        svc big { port = 70000 }
        svc odd { bogus = 1 }
        "#,
        "t",
    )
    .unwrap();
    let strict = violation_kinds(&doc.schema_errors());
    let mut lazy = Vec::new();
    for b in doc.blocks() {
        for f in b.fields() {
            if let Err(e) = f.value() {
                lazy.extend(violation_kinds(std::slice::from_ref(e)));
            }
        }
    }
    assert_eq!(
        strict,
        vec![
            SchemaViolationKind::FieldTypeMismatch,
            SchemaViolationKind::UnknownField
        ]
    );
    assert_eq!(strict, lazy);
    // The accepted inherited field is narrowed to its declared type on read.
    let ok = doc.block("svc").unwrap();
    assert_eq!(ok.field("port").unwrap().value().unwrap(), &Value::U16(80));
}

#[test]
fn later_parent_wins_a_shared_field() {
    let doc = Document::open(
        r#"
        type A { tag = "from-a" }
        type B { tag = "from-b" }
        @block("ab") type AB extends A, B { @inline(0) id: identifier }
        @document type D { @children("ab") abs: list<AB> }
        ab one {}
        "#,
        "t",
    )
    .unwrap();
    let ab = doc.type_decl("AB").unwrap();
    let listed = ab
        .effective_fields()
        .into_iter()
        .find(|f| f.name() == "tag")
        .unwrap();
    let looked_up = ab.effective_field("tag").unwrap();
    assert_eq!(listed.default_value(), Some(Value::Utf8("from-b".into())));
    assert_eq!(looked_up.default_value(), listed.default_value());
    let one = doc.block("ab").unwrap();
    assert_eq!(
        one.typed_field("tag").unwrap().value().unwrap(),
        Value::Utf8("from-b".into())
    );
}

#[test]
fn inherited_and_own_inline_slots_both_map_labels() {
    let doc = Document::open(
        r#"
        type Named { @inline(0) name: utf8 }
        @block("item") type Item extends Named { @inline(1) qty: u32 }
        @document type D { @children("item") items: list<Item> }
        item "bolt" 12
        "#,
        "t",
    )
    .unwrap();
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let item = doc.block("item").unwrap();
    let Value::Record { fields, .. } = item.to_record_value().unwrap() else {
        panic!("block reifies to a record");
    };
    assert_eq!(fields.get("name"), Some(&Value::Utf8("bolt".into())));
    assert_eq!(fields.get("qty"), Some(&Value::I64(12)));
}

#[test]
fn decorator_schema_inherits_argument_slots() {
    let doc = Document::open(
        r#"
        type Bounds { @inline(0) min: i64  @inline(1) max: i64 }
        @decorator("range") type Range extends Bounds { step: i64? }
        @document type D { @range(1, 10, step = 2) a: i64  @range(1) b: i64 }
        a = 1
        b = 2
        "#,
        "t",
    )
    .unwrap();
    let errs = doc.schema_errors();
    assert_eq!(
        violation_kinds(&errs),
        vec![SchemaViolationKind::MissingRequired],
        "{errs:?}"
    );
    assert!(format!("{errs:?}").contains("missing required argument 'max'"));
    let decl = doc.doc_schema().unwrap();
    let range = decl
        .field("a")
        .unwrap()
        .decorators()
        .find(|d| d.full_name() == "range")
        .unwrap();
    assert_eq!(range.resolved_arg_value("max"), Some(Ok(Value::I64(10))));
}

#[test]
fn table_row_columns_lead_with_inherited_fields() {
    let doc = Document::open(
        r#"
        type Person { name: utf8 }
        @table("user") type User extends Person { age: u32 }
        @block("db") type DB { @children("user") users: list<User> }
        db main {
          users:
            | "alice" | 30 |
        }
        user "short" {}
        "#,
        "t",
    )
    .unwrap();
    let users = doc.get("db.users").expect("db.users");
    assert_eq!(
        users.column("name").unwrap(),
        vec![Value::Utf8("alice".into())]
    );
    assert_eq!(users.column("age").unwrap(), vec![Value::I64(30)]);
    // The written-out row form counts the inherited column too.
    let errs = doc.block("user").unwrap().schema_errors().to_vec();
    assert!(
        format!("{errs:?}").contains("table row for 'user' has 1 values, expected 2"),
        "{errs:?}"
    );
}

#[test]
fn inherited_inline_slot_collision_errors_at_open() {
    let err = Document::open(
        r#"
        type Named { @inline(0) name: utf8 }
        @block("item") type Item extends Named { @inline(0) code: utf8 }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(
        msg.contains("fields 'name' and 'code' of 'Item' both claim @inline(0)"),
        "{msg}"
    );
}

#[test]
fn redeclared_inline_field_keeps_its_slot_without_collision() {
    // Same name, same slot: an override, not a second claimant.
    Document::open(
        r#"
        type Named { @inline(0) name: utf8 }
        @block("item") type Item extends Named { @inline(0) name: utf8 }
        "#,
        "t",
    )
    .expect("an override is not a collision");
}

#[test]
fn duplicate_inline_slot_on_one_type_errors_at_open() {
    let err = Document::open(
        r#"@block("thing") type Thing { @inline(0) a: utf8  @inline(0) b: utf8 }"#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(
        msg.contains("fields 'a' and 'b' of 'Thing' both claim @inline(0)"),
        "{msg}"
    );
}

// ─── extends checks across imported files ─────────────────────────

/// Open `user_src` with each `(key, src)` registered as an
/// `import <key>` library, expecting the open to fail.
fn open_err_with_libs(user_src: &str, libs: &[(&str, &str)]) -> ParseError {
    let mut reg = Registry::new();
    for (key, src) in libs {
        reg.register(key.to_string(), src.to_string());
    }
    let loader = reg.loader(disk_loader());
    match Document::open_at_with_loader(user_src, "t", None, &Environment::new(), loader) {
        Ok(_) => panic!("expected the open to fail"),
        Err(e) => e,
    }
}

/// The one syntax error `err` carries: its message, the file it renders
/// against, and the source text its span covers.
fn sole_error(err: &ParseError) -> (String, String, String) {
    let errs: Vec<_> = err.syntax_errors().collect();
    assert_eq!(errs.len(), 1, "reported once: {err:?}");
    let e = errs[0];
    let text = e.src.inner();
    let (start, len) = (e.span.offset(), e.span.len());
    (
        e.message.clone(),
        e.src.name().to_string(),
        text[start..start + len].to_string(),
    )
}

const LIB_PART: &str = "type Part { width: u32  @inline(0) id: identifier }\n";

#[test]
fn imported_parent_conflicting_redeclaration_errors_at_open() {
    let err = open_err_with_libs(
        "import <parts.wcl>\n@block(\"mcu\") type Mcu extends Part { width: u16? }\n",
        &[("parts.wcl", LIB_PART)],
    );
    let (msg, file, at) = sole_error(&err);
    assert!(
        msg.contains("conflicting type for field 'width' in 'Mcu' (across extends)"),
        "{msg}"
    );
    // The parent's end is named in the message: its type and its file.
    assert!(
        msg.contains("'Part' in <wcl-system>/parts.wcl declares it as u32"),
        "{msg}"
    );
    // The caret is on the child's field, in the child's file.
    assert_eq!(file, "t");
    assert_eq!(at, "width: u16?");
}

#[test]
fn imported_parent_inline_slot_clash_errors_at_open() {
    let err = open_err_with_libs(
        "import <parts.wcl>\n@block(\"mcu\") type Mcu extends Part { @inline(0) name: utf8 }\n",
        &[("parts.wcl", LIB_PART)],
    );
    let (msg, file, at) = sole_error(&err);
    assert!(
        msg.contains("fields 'id' and 'name' of 'Mcu' both claim @inline(0)"),
        "{msg}"
    );
    assert!(
        msg.contains("'Part' in <wcl-system>/parts.wcl declares 'id'"),
        "{msg}"
    );
    assert_eq!(file, "t");
    assert_eq!(at, "name: utf8");
}

#[test]
fn imported_parent_compatible_override_is_accepted() {
    // Same type (optionality is not compared) and the same field on the
    // same slot: an override, not a conflict.
    let doc = open_with_libs(
        "import <parts.wcl>\n\
         @block(\"mcu\") type Mcu extends Part { width: u32?  @inline(0) id: identifier }\n\
         @document type Cfg { @children(\"mcu\") mcus: list<Mcu> }\n\
         mcu \"m0\" {}\n",
        &[("parts.wcl", LIB_PART)],
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn grandparent_in_a_third_file_is_checked() {
    // root -> mid.wcl -> base.wcl, every hop a different file, under a
    // namespace so the parents resolve the way the runtime walk does.
    let base = "namespace shapes\ntype Named { name: utf8 }\n";
    let mid = "namespace shapes\nimport <base.wcl>\ntype Part extends Named { width: u32 }\n";
    let err = open_err_with_libs(
        "import <mid.wcl>\ntype Mcu extends shapes.Part { name: i32 }\n",
        &[("base.wcl", base), ("mid.wcl", mid)],
    );
    let (msg, file, at) = sole_error(&err);
    assert!(
        msg.contains("conflicting type for field 'name' in 'Mcu' (across extends)"),
        "{msg}"
    );
    assert!(
        msg.contains("'shapes.Named' in <wcl-system>/base.wcl declares it as utf8"),
        "{msg}"
    );
    assert_eq!(file, "t");
    assert_eq!(at, "name: i32");
}

#[test]
fn two_imported_parents_disagreeing_point_at_the_later_one() {
    let err = open_err_with_libs(
        "import <a.wcl>\nimport <b.wcl>\ntype C extends A, B {}\n",
        &[
            ("a.wcl", "type A { x: utf8 }\n"),
            ("b.wcl", "type B { x: i32 }\n"),
        ],
    );
    let (msg, file, at) = sole_error(&err);
    assert!(
        msg.contains("conflicting type for field 'x' in 'C' (across extends)"),
        "{msg}"
    );
    assert!(
        msg.contains("'A' in <wcl-system>/a.wcl declares it as utf8"),
        "{msg}"
    );
    assert_eq!(file, "<wcl-system>/b.wcl");
    assert_eq!(at, "x: i32");
}

#[test]
fn extends_cycle_across_files_errors_at_open() {
    // The library's `B` names the root's `A`, which names `B` back.
    let err = open_err_with_libs(
        "import <lib.wcl>\ntype A extends B {}\n",
        &[("lib.wcl", "type B extends A {}\n")],
    );
    let (msg, file, _) = sole_error(&err);
    assert!(msg.contains("cyclic extends graph involving"), "{msg}");
    assert_eq!(file, "t");
}

#[test]
fn conflict_inside_an_imported_file_renders_against_that_file() {
    let lib = "type Base { n: utf8 }\ntype Mid extends Base { n: i32 }\n";
    let err = open_err_with_libs(
        "import <lib.wcl>\ntype Leaf extends Mid {}\n",
        &[("lib.wcl", lib)],
    );
    let (msg, file, at) = sole_error(&err);
    // Reported on the declaration that introduces it, not on `Leaf`; both
    // ends are in one file, so the message names no other file.
    assert_eq!(
        msg,
        "conflicting type for field 'n' in 'Mid' (across extends)"
    );
    assert_eq!(file, "<wcl-system>/lib.wcl");
    assert_eq!(at, "n: i32");
}

#[test]
fn same_file_extends_errors_are_reported_once() {
    let conflict = Document::open(
        "type Animal { name: utf8 }\ntype Dog extends Animal { name: i32 }\ntype Pup extends Dog {}\n",
        "t",
    )
    .unwrap_err();
    let (msg, _, at) = sole_error(&conflict);
    assert_eq!(
        msg,
        "conflicting type for field 'name' in 'Dog' (across extends)"
    );
    assert_eq!(at, "name: i32");

    let slot = Document::open(
        "type Named { @inline(0) name: utf8 }\n@block(\"item\") type Item extends Named { @inline(0) code: utf8 }\n",
        "t",
    )
    .unwrap_err();
    let (msg, _, _) = sole_error(&slot);
    assert_eq!(
        msg,
        "fields 'name' and 'code' of 'Item' both claim @inline(0)"
    );
}

// ─── declaration checks inside imported files ─────────────────────

/// `path` as written segments.
fn segs(path: &str) -> Vec<String> {
    path.split('.').map(str::to_string).collect()
}

#[test]
fn unknown_field_type_in_an_imported_file_errors_against_that_file() {
    let err = open_err_with_libs(
        "import <lib.wcl>\n",
        &[("lib.wcl", "type T { x: bogus }\n")],
    );
    let (msg, file, at) = sole_error(&err);
    assert_eq!(msg, "unknown type 'bogus'");
    // Rendered against the imported file's text and span, not the root's.
    assert_eq!(file, "<wcl-system>/lib.wcl");
    assert_eq!(at, "bogus");
}

#[test]
fn unknown_type_in_an_imported_function_signature_errors_at_open() {
    let err = open_err_with_libs(
        "import <lib.wcl>\n",
        &[("lib.wcl", "let f = fn(x: Missing) -> i32 1\n")],
    );
    let (msg, file, at) = sole_error(&err);
    assert_eq!(msg, "unknown type 'Missing'");
    assert_eq!(file, "<wcl-system>/lib.wcl");
    assert_eq!(at, "Missing");
}

#[test]
fn the_other_declaration_rules_reach_imported_files() {
    let cases: &[(&str, &str)] = &[
        (
            "interface I { n: i32 }\ntype T { i: I }\n",
            "interface 'I' must be used through a reference (`&I`)",
        ),
        (
            "union U { A none A none }\n",
            "duplicate variant 'A' in union 'U'",
        ),
        (
            "symbol_set S { a a }\n",
            "duplicate symbol 'a' in symbol_set 'S'",
        ),
        (
            "type T {}\nconnection C: T -> T : Nope\n",
            "unknown symbol_set 'Nope' in connection 'C'",
        ),
        (
            "type T extends Nowhere {}\n",
            "unknown extends target 'Nowhere' in 'T'",
        ),
    ];
    for (lib, want) in cases {
        let err = open_err_with_libs("import <lib.wcl>\n", &[("lib.wcl", lib)]);
        let (msg, file, _) = sole_error(&err);
        assert_eq!(&msg, want, "for {lib:?}");
        assert_eq!(file, "<wcl-system>/lib.wcl", "for {lib:?}");
    }
}

#[test]
fn a_connection_kind_may_name_a_symbol_set_from_another_file() {
    let doc = open_with_libs(
        "import <kinds.wcl>\nimport <graph.wcl>\n",
        &[
            ("kinds.wcl", "symbol_set Link { wire }\n"),
            (
                "graph.wcl",
                "type Node {}\nconnection Edge: Node -> Node : Link\n",
            ),
        ],
    );
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn a_transitive_import_is_checked() {
    // root -> a.wcl -> b.wcl; the mistake is two hops away.
    let err = open_err_with_libs(
        "import <a.wcl>\n",
        &[
            ("a.wcl", "import <b.wcl>\ntype A { b: B }\n"),
            ("b.wcl", "type B { x: Nope }\n"),
        ],
    );
    let (msg, file, at) = sole_error(&err);
    assert_eq!(msg, "unknown type 'Nope'");
    assert_eq!(file, "<wcl-system>/b.wcl");
    assert_eq!(at, "Nope");
}

#[test]
fn a_file_imported_twice_is_reported_once() {
    // A diamond loads `shared.wcl` once, so its mistake is reported once.
    let err = open_err_with_libs(
        "import <a.wcl>\nimport <b.wcl>\n",
        &[
            ("a.wcl", "import <shared.wcl>\n"),
            ("b.wcl", "import <shared.wcl>\n"),
            ("shared.wcl", "type S { x: Nope }\n"),
        ],
    );
    let (_, file, _) = sole_error(&err);
    assert_eq!(file, "<wcl-system>/shared.wcl");
}

#[test]
fn an_imported_file_resolves_bare_names_in_its_own_namespace() {
    let doc = open_with_libs(
        "import <lib.wcl>\n",
        &[(
            "lib.wcl",
            "namespace shapes\ntype Point { x: i32 }\ntype Line { a: Point  f: fn(Point) -> Point? }\n",
        )],
    );
    // The runtime resolves the same name the same way.
    assert_eq!(
        doc.resolve_path_in(&segs("Point"), &segs("shapes")),
        Some(segs("shapes.Point"))
    );
}

#[test]
fn a_root_use_alias_reaches_into_an_imported_file() {
    let doc = open_with_libs(
        "import <lib.wcl>\nimport <geo.wcl>\nuse geo.Point as P\n",
        &[
            ("geo.wcl", "namespace geo\ntype Point { x: i32 }\n"),
            ("lib.wcl", "namespace shapes\ntype Line { a: P }\n"),
        ],
    );
    assert_eq!(
        doc.resolve_path_in(&segs("P"), &segs("shapes")),
        Some(segs("geo.Point"))
    );
}

#[test]
fn an_imported_files_own_use_binds_nothing() {
    let geo = ("geo.wcl", "namespace geo\ntype Point { x: i32 }\n");
    // At runtime the alias resolves nowhere, from the file that wrote it...
    let doc = open_with_libs(
        "import <lib.wcl>\n",
        &[
            geo,
            (
                "lib.wcl",
                "namespace shapes\nimport <geo.wcl>\nuse geo.Point as P\n",
            ),
        ],
    );
    assert_eq!(doc.resolve_path_in(&segs("P"), &segs("shapes")), None);
    // ...so a declaration naming it fails the open, in that file.
    let err = open_err_with_libs(
        "import <lib.wcl>\n",
        &[
            geo,
            (
                "lib.wcl",
                "namespace shapes\nimport <geo.wcl>\nuse geo.Point as P\ntype Line { a: P }\n",
            ),
        ],
    );
    let (msg, file, at) = sole_error(&err);
    assert_eq!(msg, "unknown type 'P'");
    assert_eq!(file, "<wcl-system>/lib.wcl");
    assert_eq!(at, "P");
}

#[test]
fn a_namespace_split_across_files_resolves_when_loaded_together() {
    // The wdoc stdlib's shape: `el.wcl` names `Html` from a sibling part of
    // the same namespace without importing it; a prelude loads both.
    let libs = [
        ("prelude.wcl", "import <html.wcl>\nimport <el.wcl>\n"),
        (
            "html.wcl",
            "namespace ui\nunion Html { Text { s: utf8 } }\n",
        ),
        (
            "el.wcl",
            "namespace ui\ntype El { body: list<Html> }\nlet el = fn(s: utf8) -> list<Html> []\n",
        ),
    ];
    open_with_libs("import <prelude.wcl>\n", &libs);
    // Loaded alone, the part names a type nothing declares.
    let err = open_err_with_libs("import <el.wcl>\n", &libs);
    let (msg, file, _) = sole_error(&err);
    assert_eq!(msg, "unknown type 'Html'");
    assert_eq!(file, "<wcl-system>/el.wcl");
}

fn open_interfaces_doc() -> Document {
    Document::open(
        r#"
        interface Drawable { tag: utf8  rank: i32 }
        type Animal { name: utf8 }
        type Dog extends Animal { breed: utf8 }
        @block("animal") type AnimalBlock extends Animal { @inline(0) id: utf8 }
        @block("dog") type DogBlock extends Dog {
            @inline(0) id: utf8
            tag:  utf8
            rank: i32
        }
        @block("widget") type WidgetBlock {
            @inline(0) id: utf8
            tag: utf8
            rank: i32
        }
        @block("partial") type PartialBlock {
            @inline(0) id: utf8
            tag: utf8
            // missing `rank`
        }
        @document
        type Cfg {
            @child("animal") animal: AnimalBlock?
            @child("dog") dog: DogBlock?
            @child("widget") widget: WidgetBlock?
            @child("partial") partial: PartialBlock?
            ref_animal: &Animal
            ref_dog_as_animal: &Animal
            ref_widget_as_drawable: &Drawable
            ref_dog_as_drawable: &Drawable
            ref_partial_as_drawable: &Drawable
            ref_widget_as_animal: &Animal
        }
        animal "alice" {}
        dog "spot" { tag = "alpha"  rank = 1 }
        widget "w1" { tag = "alpha"  rank = 1 }
        partial "p1" { tag = "alpha" }
        ref_animal              = animal
        ref_dog_as_animal       = dog
        ref_widget_as_drawable  = widget
        ref_dog_as_drawable     = dog
        ref_partial_as_drawable = partial
        ref_widget_as_animal    = widget
        "#,
        "t",
    )
    .expect("opens")
}

#[test]
fn descendant_satisfies_ancestor_reference() {
    // `dog.spot` (DogBlock extends Dog extends Animal) read
    // through `&Animal` should resolve.
    let doc = open_interfaces_doc();
    let f = doc.field("ref_dog_as_animal").unwrap();
    f.reference()
        .expect("&T field exposes reference()")
        .expect("dog target accepted as Animal");
}

#[test]
fn exact_match_resolves_through_reference() {
    let doc = open_interfaces_doc();
    let f = doc.field("ref_animal").unwrap();
    f.reference()
        .expect("&T field")
        .expect("animal matches Animal exactly");
}

#[test]
fn conformant_target_resolves_through_interface_reference() {
    // WidgetBlock has tag + rank → satisfies Drawable.
    let doc = open_interfaces_doc();
    let f = doc.field("ref_widget_as_drawable").unwrap();
    f.reference()
        .expect("&Drawable field")
        .expect("WidgetBlock conforms to Drawable");
}

#[test]
fn target_missing_field_errors_interface_not_implemented() {
    // PartialBlock has `tag` but no `rank` → fails Drawable.
    let doc = open_interfaces_doc();
    let f = doc.field("ref_partial_as_drawable").unwrap();
    let r = f.reference().expect("&Drawable");
    match r {
        Ok(_) => panic!("expected InterfaceNotImplemented"),
        Err(e) => assert!(
            matches!(
                e,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::InterfaceNotImplemented,
                    ..
                }
            ),
            "{e:?}"
        ),
    }
}

#[test]
fn sibling_target_errors_through_reference() {
    // WidgetBlock has no `extends Animal` chain → fails &Animal.
    let doc = open_interfaces_doc();
    let f = doc.field("ref_widget_as_animal").unwrap();
    let r = f.reference().expect("&Animal");
    match r {
        Ok(_) => panic!("expected InterfaceNotImplemented"),
        Err(e) => assert!(
            matches!(
                e,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::InterfaceNotImplemented,
                    ..
                }
            ),
            "{e:?}"
        ),
    }
}

#[test]
fn dog_inherited_fields_also_satisfy_drawable_via_self_fields() {
    // DogBlock declares its own tag/rank, so it implements
    // Drawable directly. (The Animal-extends chain doesn't
    // contribute Drawable shape.)
    let doc = open_interfaces_doc();
    let f = doc.field("ref_dog_as_drawable").unwrap();
    f.reference()
        .expect("&Drawable")
        .expect("DogBlock implements Drawable");
}

#[test]
fn children_interface_accepts_extending_type() {
    // `@children(Renderable)` accepts any nested block whose @block
    // type transitively `extends Renderable`.
    let doc = Document::open(
        r#"
        @document type Site { @children("parent") parents: list<Parent> }
        interface Renderable { x: i64 }
        @block("a") type A extends Renderable { x: i64 }
        @block("parent") type Parent {
          @children(Renderable) kids: list<Renderable>
        }
        parent root { a { x = 1 } a { x = 2 } }
        "#,
        "test",
    )
    .expect("open");
    let errs = doc.schema_errors();
    assert!(errs.is_empty(), "expected no schema errors, got {errs:?}");
}

#[test]
fn children_interface_rejects_non_extending_type() {
    // Block kind `b` has a @block schema but no `extends Renderable`
    // chain — child should be rejected.
    let doc = Document::open(
        r#"
        @document type Site { @children("parent") parents: list<Parent> }
        interface Renderable { x: i64 }
        @block("a") type A extends Renderable { x: i64 }
        @block("b") type B { x: i64 }
        @block("parent") type Parent {
          @children(Renderable) kids: list<Renderable>
        }
        parent root { a { x = 1 } b { x = 2 } }
        "#,
        "test",
    )
    .expect("open");
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::DisallowedChild,
                ..
            }
        )),
        "expected DisallowedChild, got {errs:?}"
    );
}

#[test]
fn children_interface_accepts_indirect_extends_chain() {
    // C extends B extends Renderable — c blocks must still be accepted.
    let doc = Document::open(
        r#"
        @document type Site { @children("parent") parents: list<Parent> }
        interface Renderable { x: i64 }
        type B extends Renderable { x: i64 }
        @block("c") type C extends B { x: i64 }
        @block("parent") type Parent {
          @children(Renderable) kids: list<Renderable>
        }
        parent root { c { x = 1 } }
        "#,
        "test",
    )
    .expect("open");
    let errs = doc.schema_errors();
    assert!(errs.is_empty(), "expected no schema errors, got {errs:?}");
}

#[test]
fn interface_function_field_accepts_different_param_type() {
    // Interface declares `lower: fn(&I) -> i64`; impl narrows the
    // param to its own concrete type. Conformance must allow this —
    // function fields use return-type-only matching.
    let doc = Document::open(
        r#"
        interface I {
          x: i64
          lower: fn(&I) -> i64
        }
        @block("widget") type Widget extends I {
          @inline(0) id: utf8
          x: i64
          lower: fn(Widget) -> i64
        }
        @document type Cfg {
          @child("widget") widget: Widget?
          ref_w_as_i: &I
        }
        widget "w1" {
          x = 1
          lower = fn(w: Widget) -> i64 [ w.x + 1 ]
        }
        ref_w_as_i = widget
        "#,
        "t",
    )
    .expect("open");
    let f = doc.field("ref_w_as_i").unwrap();
    f.reference()
        .expect("&I field")
        .expect("Widget conforms to I despite narrowed lower param");
}

#[test]
fn interface_function_field_rejects_non_function_impl() {
    // Interface declares a function field; impl declares a scalar of
    // the same name. The Function/non-Function split is caught by the
    // strict-equality fallback inside the relaxed helper.
    let doc = Document::open(
        r#"
        interface I {
          x: i64
          lower: fn(&I) -> i64
        }
        @block("widget") type Widget {
          @inline(0) id: utf8
          x: i64
          lower: i64
        }
        @document type Cfg {
          @child("widget") widget: Widget?
          ref_w_as_i: &I
        }
        widget "w1" {
          x = 1
          lower = 7
        }
        ref_w_as_i = widget
        "#,
        "t",
    )
    .expect("open");
    let f = doc.field("ref_w_as_i").unwrap();
    let r = f.reference().expect("&I");
    match r {
        Ok(_) => panic!("expected InterfaceNotImplemented when impl field is not a function"),
        Err(e) => assert!(
            matches!(
                e,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::InterfaceNotImplemented,
                    ..
                }
            ),
            "{e:?}"
        ),
    }
}

#[test]
fn inline_default_fn_literal_infers_function_type() {
    let doc = Document::open(
        r#"
        @block("widget") type Widget {
          @inline(0) id: utf8
          x: i64
          plus_one = fn(w: Widget) -> i64 [ w.x + 1 ]
        }
        @document type Cfg { @child("widget") widget: Widget? }
        widget "w1" { x = 5 }
        "#,
        "t",
    )
    .expect("open");
    let widget_type = doc.type_decl("Widget").expect("Widget type");
    let plus_one = widget_type.field("plus_one").expect("plus_one field");
    let val = plus_one.default_value().expect("inline default value");
    let Value::Function(_) = val else {
        panic!("expected Value::Function, got {val:?}");
    };
}

#[test]
fn inline_default_primitive_infers_builtin_type() {
    let doc = Document::open(
        r#"
        type Q { port = 8080u32 }
        "#,
        "t",
    )
    .expect("open");
    let q = doc.type_decl("Q").expect("Q type");
    let port = q.field("port").expect("port field");
    assert_eq!(port.default_value(), Some(Value::U32(8080)));
}

#[test]
fn inline_default_rejects_non_inferable_rhs() {
    let err = Document::open(
        r#"
        type X { y = some_name }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(
        msg.contains("cannot infer type") && msg.contains("@default"),
        "{msg}"
    );
}

#[test]
fn inline_default_rejects_redundant_at_default_decorator() {
    let err = Document::open(
        r#"
        type X {
          @default(7)
          y = 8
        }
        "#,
        "t",
    )
    .unwrap_err();
    let msg = format!("{err:?}");
    assert!(
        msg.contains("inline `=` default and `@default(...)`"),
        "{msg}"
    );
}

#[test]
fn inline_default_satisfies_interface_function_field() {
    // `lower` on interface requires a function-typed field; impl
    // provides it via `lower = fn(...) -> ...` and inferred type.
    let doc = Document::open(
        r#"
        interface I {
          x: i64
          lower: fn(&I) -> i64
        }
        @block("widget") type Widget extends I {
          @inline(0) id: utf8
          x: i64
          lower = fn(w: Widget) -> i64 [ w.x ]
        }
        @document type Cfg {
          @child("widget") widget: Widget?
          ref_w_as_i: &I
        }
        widget "w1" { x = 3 }
        ref_w_as_i = widget
        "#,
        "t",
    )
    .expect("open");
    let f = doc.field("ref_w_as_i").unwrap();
    f.reference()
        .expect("&I")
        .expect("Widget conforms via inline-default function");
}

// ── `let` items (top-level & block-scoped composition helpers) ──────

#[test]
fn top_level_let_resolves_in_field() {
    let doc = open(
        r#"
        let base = 10
        x = base + 5
        "#,
    );
    assert_eq!(doc.field("x").unwrap().value().unwrap(), &Value::I64(15));
}

#[test]
fn let_is_not_addressable_as_document_data() {
    let doc = open(
        r#"
        let base = 10
        x = base + 5
        "#,
    );
    // The helper resolves in expressions but is invisible to queries.
    assert!(
        doc.get("base").is_none(),
        "let should not be path-addressable"
    );
    assert!(doc.field("base").is_none(), "let is not a field");
    let names: Vec<&str> = doc.fields().map(|f| f.name()).collect();
    assert!(
        !names.contains(&"base"),
        "let must not appear in fields(): {names:?}"
    );
    assert!(names.contains(&"x"));
}

#[test]
fn block_level_let_scopes_to_its_block() {
    let doc = open(
        r#"
        @schemaless cfg conf {
          let n = 3
          count = n * 2
        }
        "#,
    );
    let cfg = doc.block("cfg").unwrap();
    assert_eq!(cfg.field("count").unwrap().value().unwrap(), &Value::I64(6));
    // The let isn't a field of the block, nor path-addressable.
    assert!(cfg.field("n").is_none());
    assert!(doc.get("cfg.n").is_none());
    assert!(
        !cfg.fields().any(|f| f.name() == "n"),
        "block let leaked into fields()"
    );
}

#[test]
fn let_bound_function_composes_a_field() {
    let doc = open(
        r#"
        let double = fn(n: i64) -> i64 n * 2
        y = double(21)
        "#,
    );
    assert_eq!(doc.field("y").unwrap().value().unwrap(), &Value::I64(42));
}

#[test]
fn top_level_let_visible_inside_blocks() {
    let doc = open(
        r#"
        let scale = fn(n: i64) -> i64 n * 10
        @schemaless cfg conf {
          let n = 3
          label = scale(n)
        }
        "#,
    );
    let cfg = doc.block("cfg").unwrap();
    assert_eq!(
        cfg.field("label").unwrap().value().unwrap(),
        &Value::I64(30)
    );
}

#[test]
fn let_inside_schemad_block_is_not_a_schema_violation() {
    // `n` is a let helper inside a schema'd block; it must not be
    // flagged as an unknown field, and `count` (which uses it) must
    // still validate/evaluate.
    let doc = Document::open(
        r#"
        @document type Doc { @children("cfg") cfgs: list<Cfg> }
        @block("cfg") type Cfg { count: i64 }
        cfg { let n = 3  count = n * 2 }
        "#,
        "test",
    )
    .expect("open");
    let cfg = doc.block("cfg").unwrap();
    assert!(
        cfg.schema_errors().is_empty(),
        "let triggered schema errors: {:?}",
        cfg.schema_errors()
    );
    assert_eq!(cfg.field("count").unwrap().value().unwrap(), &Value::I64(6));
    assert!(
        doc.schema_errors().is_empty(),
        "document schema errors: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn let_cycle_surfaces_as_cycle_error() {
    let doc = open(
        r#"
        let a = b
        let b = a
        x = a
        "#,
    );
    let err = doc.field("x").unwrap().value().unwrap_err();
    assert!(
        matches!(err, EvalError::Cycle { .. }),
        "expected Cycle, got {err:?}"
    );
}

#[test]
fn same_named_field_resolves_outward_not_self() {
    // `a = a` inside a nested block means the *outer* `a`, not the
    // field being defined: a mid-evaluation match is skipped by
    // `scope_lookup` so the walk continues outward (the wdoc
    // counterpart is a component slot bound from a same-named repeater
    // variable, `op = op`). Regression: this used to be a false
    // "cycle while evaluating 'a'".
    let doc = open(
        r#"
        @schemaless
        outer {
          a = 7
          inner {
            a = a
          }
        }
        "#,
    );
    let v = doc.get("outer.inner.a").unwrap().value().unwrap();
    assert_eq!(v, Value::I64(7));
}

#[test]
fn self_reference_with_no_outer_binding_is_still_a_cycle() {
    // With nothing outward to resolve to, `a = a` falls back to the
    // skipped mid-evaluation match and reports the genuine cycle.
    let doc = open(
        r#"
        @schemaless
        blk {
          a = a
        }
        "#,
    );
    let err = doc.get("blk.a").unwrap().value().unwrap_err();
    assert!(
        matches!(err, EvalError::Cycle { .. }),
        "expected Cycle, got {err:?}"
    );
}

#[test]
fn inner_let_shadows_outer() {
    let doc = open(
        r#"
        let v = 1
        @schemaless cfg conf {
          let v = 2
          out = v
        }
        top = v
        "#,
    );
    assert_eq!(doc.field("top").unwrap().value().unwrap(), &Value::I64(1));
    let cfg = doc.block("cfg").unwrap();
    assert_eq!(cfg.field("out").unwrap().value().unwrap(), &Value::I64(2));
}

// ── Value-type interface introspection (check_value_implements_iface) ──
//
// Bare `Value::Record`s (e.g. connection projections) are now
// structurally checked against an interface's fields, alongside the
// pre-existing variant-with-record-payload path.

fn record_value(pairs: &[(&str, Value)]) -> Value {
    let fields = pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into();
    Value::Record {
        ty: Vec::new(),
        fields,
    }
}

#[test]
fn bare_record_satisfies_interface() {
    let doc = open("interface Named {\n  label: utf8\n}\n");
    let rec = record_value(&[("label", Value::Utf8("hi".to_string()))]);
    doc.check_value_implements_iface(&rec, &["Named".to_string()], crate::ast::Span::new(0, 0))
        .expect("record carrying `label: utf8` satisfies Named");
}

#[test]
fn bare_record_missing_field_is_rejected() {
    let doc = open("interface Named {\n  label: utf8\n}\n");
    let rec = record_value(&[("other", Value::Utf8("hi".to_string()))]);
    let err = doc
        .check_value_implements_iface(&rec, &["Named".to_string()], crate::ast::Span::new(0, 0))
        .expect_err("record missing `label` should fail");
    assert!(
        matches!(err, EvalError::VariantShapeMismatch { .. }),
        "{err:?}"
    );
}

#[test]
fn bare_record_wrong_field_type_is_rejected() {
    let doc = open("interface Named {\n  label: utf8\n}\n");
    let rec = record_value(&[("label", Value::I64(3))]);
    let err = doc
        .check_value_implements_iface(&rec, &["Named".to_string()], crate::ast::Span::new(0, 0))
        .expect_err("record whose `label` isn't utf8 should fail");
    assert!(
        matches!(err, EvalError::VariantShapeMismatch { .. }),
        "{err:?}"
    );
}

#[test]
fn variant_construction_omits_optional_field() {
    // Explicit `Union::Variant { … }` may leave out an optional (`?`)
    // field; it defaults to `none`.
    let doc = open("union U { V { a: i64  b: utf8? } }\nx = U::V { a: 1 }\n");
    let v = doc.field("x").unwrap().value().unwrap().clone();
    match v {
        Value::Variant {
            variant,
            payload: crate::value::VariantPayload::Record(m),
            ..
        } => {
            assert_eq!(variant, "V");
            assert_eq!(m.get("a"), Some(&Value::I64(1)));
            assert_eq!(m.get("b"), Some(&Value::None));
        }
        other => panic!("expected variant, got {other:?}"),
    }
}

#[test]
fn variant_construction_missing_required_field_errors() {
    // A missing *required* field is still a shape mismatch.
    let doc = open("union U { V { a: i64  b: utf8? } }\nx = U::V { b: \"hi\" }\n");
    let err = doc.field("x").unwrap().value();
    assert!(
        matches!(err, Err(EvalError::VariantShapeMismatch { .. })),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------------
// Optional fields accept an explicit `none`
// ---------------------------------------------------------------------------
//
// `?` lives on the field declaration, not in `TypeRef`, so
// `value_matches_type_ref` answers `false` for `none` against every concrete
// type. Every value-vs-declared-type check therefore goes through
// `value_matches_declared`, which adds the optional rule: writing absence out
// is as legal as omitting the field.

#[test]
fn optional_document_field_accepts_explicit_none() {
    let doc = Document::open(
        r#"
        @document type Doc { note: utf8?  other: utf8 }
        note = none
        other = "x"
        "#,
        "test",
    )
    .expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn optional_block_field_accepts_explicit_none() {
    let doc = Document::open(
        r#"
        @block("b") type B { @inline(0) id: identifier  note: utf8? }
        @document type Doc { @children("b") bs: list<B> }
        b x { note = none }
        "#,
        "test",
    )
    .expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn required_field_still_rejects_none() {
    let doc = Document::open(
        r#"
        @document type Doc { note: utf8 }
        note = none
        "#,
        "test",
    )
    .expect("open");
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::FieldTypeMismatch,
                ..
            }
        )),
        "expected FieldTypeMismatch, got {errs:?}"
    );
}

#[test]
fn optional_field_still_rejects_a_wrongly_typed_value() {
    // Optionality excuses `none`, not everything else.
    let doc = Document::open(
        r#"
        @document type Doc { n: i64? }
        n = "not a number"
        "#,
        "test",
    )
    .expect("open");
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| matches!(
            e,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::FieldTypeMismatch,
                ..
            }
        )),
        "expected FieldTypeMismatch, got {errs:?}"
    );
}

#[test]
fn constraints_do_not_fire_on_an_optional_none() {
    // An absent optional has no value to bound: `@min` / `@non_empty`
    // apply to the `T`, not to its absence.
    let doc = Document::open(
        r#"
        @document type Doc { @min(5) n: i64?  @non_empty s: utf8? }
        n = none
        s = none
        "#,
        "test",
    )
    .expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn variant_dispatch_matches_through_an_optional_none() {
    // A bare record that spells out an optional slot as `none` still
    // dispatches to the variant whose shape it has.
    let doc = Document::open(
        r#"
        union Shape {
          Circle { radius: f64  label: utf8? }
          Square { side: f64 }
        }
        @document type Doc { s: Shape }
        s = { radius: 5.0, label: none }
        "#,
        "test",
    )
    .expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    let v = doc.field("s").unwrap().value().unwrap().clone();
    match v {
        Value::Variant { variant, .. } => assert_eq!(variant, "Circle"),
        other => panic!("expected variant, got {other:?}"),
    }
}

#[test]
fn interface_is_satisfied_by_an_optional_none() {
    let doc = Document::open(
        r#"
        interface Meta { id: utf8  note: utf8? }
        type Holder { m: &Meta }
        @document type Doc { h: Holder }
        h = { m: { id: "a", note: none } }
        "#,
        "test",
    )
    .expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
}

#[test]
fn non_record_value_passes_through_permissively() {
    // Scalars carry no field map, so they're not introspected.
    let doc = open("interface Named {\n  label: utf8\n}\n");
    doc.check_value_implements_iface(
        &Value::I64(1),
        &["Named".to_string()],
        crate::ast::Span::new(0, 0),
    )
    .expect("a scalar passes through (no runtime type tag to check)");
}

// --- Bare-record literals shape-inferred to union variants --------------

const SHAPE_DOC: &str = r#"
@document
type Cfg { @child("chart") c: Chart }

@block("chart")
type Chart { series: list<S> }

union S { Of { name: utf8  values: list<f64> } }
"#;

#[test]
fn bare_record_field_infers_variant() {
    let src =
        format!("{SHAPE_DOC}\nchart {{ series = [ {{ name: \"x\", values: [1.0, 2.0] }} ] }}\n");
    let doc = Document::open(&src, "test").expect("open");
    let chart = doc.block("chart").expect("chart block");
    let series = chart.field("series").expect("series field");
    let value = series.value().expect("series value");
    let Value::List(items) = value else {
        panic!("expected a list, got {value:?}");
    };
    assert_eq!(items.len(), 1);
    match &items[0] {
        Value::Variant {
            union,
            variant,
            payload: crate::value::VariantPayload::Record(map),
        } => {
            assert_eq!(union, &vec!["S".to_string()]);
            assert_eq!(variant, "Of");
            assert_eq!(map.get("name"), Some(&Value::Utf8("x".to_string())));
        }
        other => panic!("bare record was not inferred to a variant: {other:?}"),
    }
}

#[test]
fn explicit_variant_form_still_works() {
    let src =
        format!("{SHAPE_DOC}\nchart {{ series = [ S::Of {{ name: \"x\", values: [1.0] }} ] }}\n");
    let doc = Document::open(&src, "test").expect("open");
    let value = doc
        .block("chart")
        .unwrap()
        .field("series")
        .unwrap()
        .value()
        .expect("series value");
    let Value::List(items) = value else {
        panic!("expected a list, got {value:?}");
    };
    assert!(matches!(&items[0], Value::Variant { variant, .. } if variant == "Of"));
}

#[test]
fn bare_record_no_matching_variant_is_rejected() {
    // Field set that matches no variant shape surfaces VariantNoMatch.
    let src = format!("{SHAPE_DOC}\nchart {{ series = [ {{ bogus: 1 }} ] }}\n");
    let doc = Document::open(&src, "test").expect("open");
    let err = doc
        .block("chart")
        .unwrap()
        .field("series")
        .unwrap()
        .value()
        .expect_err("a record matching no variant should fail");
    assert!(
        matches!(
            err,
            EvalError::SchemaViolation {
                kind: crate::diagnostics::SchemaViolationKind::VariantNoMatch,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn fn_call_arg_bare_record_is_coerced() {
    // A bare record passed to a `list<S>` parameter is coerced before
    // the body pattern-matches it as a variant.
    let src = format!(
        "{SHAPE_DOC}\n\
         let pick = fn(xs: list<S>) -> utf8 match at(xs, 0) {{ \
           S::Of {{ name, .. }} => name, _ => \"none\" }}\n\
         @schemaless picked = pick([ {{ name: \"yo\", values: [2.0] }} ])\n"
    );
    let doc = Document::open(&src, "test").expect("open");
    let picked = doc
        .field("picked")
        .expect("picked field")
        .value()
        .expect("picked value");
    assert_eq!(picked, &Value::Utf8("yo".to_string()));
}

#[test]
fn untyped_bare_record_stays_a_record() {
    // No declared union type → the value is an anonymous record.
    let doc = open("x = { a: 1, b: \"hi\" }\n");
    let x = doc.field("x").expect("x field").value().expect("x value");
    match x {
        Value::Record { fields, .. } => {
            assert_eq!(fields.get("a"), Some(&Value::I64(1)));
            assert_eq!(fields.get("b"), Some(&Value::Utf8("hi".to_string())));
        }
        other => panic!("expected an anonymous record, got {other:?}"),
    }
}

// ─── Document-root `@children` projection (issue 13) ──────────────
// A `@children`/`@child` field declared on a `@document` schema collects
// matching top-level blocks, resolvable by name from any expression and
// consumable as ordinary list/record values by builtins (`len`, `map`, …).

const ROOT_CHILDREN_DOC: &str = r#"
@block("concept")
type Concept { @inline(0) id: identifier  name: utf8 }

@document
type Wiki {
  @children("concept") concepts: list<Concept>
  count: i64
  names: list<utf8>
}

count = len(concepts)
names = map(concepts, fn(c: Concept) -> utf8 c.name)

concept "intro"  { name = "Intro" }
concept "second" { name = "Second" }
"#;

#[test]
fn root_children_resolve_to_block_list() {
    let doc = Document::open(ROOT_CHILDREN_DOC, "test").expect("open");
    let concepts = doc.get("concepts").expect("concepts resolves at root");
    assert_eq!(concepts.kind(), "block_list");
    assert_eq!(concepts.len(), Some(2));
}

#[test]
fn root_children_consumable_by_len_in_expression() {
    // A bare reference to the children slot reifies to a list value, so
    // `len(concepts)` works exactly as it would over a literal list.
    let doc = Document::open(ROOT_CHILDREN_DOC, "test").expect("open");
    let count = doc
        .get("count")
        .expect("count")
        .value()
        .expect("count value");
    assert_eq!(count, Value::I64(2));
}

#[test]
fn root_children_consumable_by_map_to_records() {
    // Each collected block reifies to a record, so `c.name` member access
    // works inside `map`.
    let doc = Document::open(ROOT_CHILDREN_DOC, "test").expect("open");
    let names = doc
        .get("names")
        .expect("names")
        .value()
        .expect("names value");
    assert_eq!(
        names,
        Value::List(std::sync::Arc::new(vec![
            Value::Utf8("Intro".into()),
            Value::Utf8("Second".into()),
        ]))
    );
}

#[test]
fn root_children_top_level_let_closes_over_them() {
    // A top-level `let` body resolves children through the same root path.
    let src = r#"
@block("concept")
type Concept { @inline(0) id: identifier }

@document
type Wiki {
  @children("concept") concepts: list<Concept>
  n: i64
}

let total = len(concepts)
n = total

concept "a"
concept "b"
concept "c"
"#;
    let doc = Document::open(src, "test").expect("open");
    let n = doc.get("n").expect("n").value().expect("n value");
    assert_eq!(n, Value::I64(3));
}

#[test]
fn root_children_empty_is_zero_not_unresolved() {
    let src = r#"
@block("concept")
type Concept { @inline(0) id: identifier }

@document
type Wiki {
  @children("concept") concepts: list<Concept>
  count: i64
}

count = len(concepts)
"#;
    let doc = Document::open(src, "test").expect("open");
    let count = doc
        .get("count")
        .expect("count")
        .value()
        .expect("count value");
    assert_eq!(count, Value::I64(0));
}

#[test]
fn root_projections_memoised_references_agree() {
    // Two references to a root `@connections` slot and a union
    // `@children` slot: the second is served from the projection memo
    // and must observe the same value as the first.
    let src = r#"
@block("node") type Node { @inline(0) id: utf8 }
symbol_set EdgeKind { default flow }
connection Edge: Node -> Node : EdgeKind
union Entry { N { w: i64 } }
@block("box") type BoxT { w: i64 }

@document
type Model {
  @children("node") nodes: list<Node>
  @children("box") boxes: list<BoxT>
  @children(Entry) entries: list<Entry>
  @connections(Edge) edges: list<Edge>
  e1: list<Edge>
  e2: list<Edge>
  c1: list<Entry>
  c2: list<Entry>
}

node "a" {}
node "b" {}
box { w = 1 }
a -> b
e1 = edges
e2 = edges
c1 = entries
c2 = entries
"#;
    let doc = Document::open(src, "test").expect("open");
    let e1 = doc.field("e1").unwrap().value().unwrap().clone();
    let e2 = doc.field("e2").unwrap().value().unwrap().clone();
    assert_eq!(e1, e2, "memoised @connections reference must agree");
    let Value::List(edges) = &e1 else {
        panic!("edges should be a list, got {e1:?}");
    };
    assert_eq!(edges.len(), 1, "one projected edge");
    let c1 = doc.field("c1").unwrap().value().unwrap().clone();
    let c2 = doc.field("c2").unwrap().value().unwrap().clone();
    assert_eq!(c1, c2, "memoised union @children reference must agree");
    let Value::List(entries) = &c1 else {
        panic!("entries should be a list, got {c1:?}");
    };
    assert_eq!(
        entries.len(),
        1,
        "the box block dispatches to Entry::N, nodes have no matching shape"
    );
}

// ─── Builtin-callee shadowing semantics (lock the eval_call fast path) ──

#[test]
fn root_let_fn_shadows_builtin_in_call_position() {
    // A root `let` binding a function under a builtin's name wins over
    // the builtin — from a root field and from inside another user fn.
    let doc = Document::open(
        r#"
        let map = fn(xs: list<i64>, f: i64) -> utf8 "user"
        let call_it = fn(z: i64) -> utf8 map([3], z)
        @schemaless direct = map([1, 2], 0)
        @schemaless via_closure = call_it(0)
        "#,
        "test",
    )
    .expect("open");
    assert_eq!(
        doc.field("direct").unwrap().value().unwrap(),
        &Value::Utf8("user".into())
    );
    assert_eq!(
        doc.field("via_closure").unwrap().value().unwrap(),
        &Value::Utf8("user".into())
    );
}

#[test]
fn block_let_fn_shadows_builtin_inside_block_only() {
    // `Document::open` (not the lax `open` helper): the non-shadowed
    // path must dispatch to the *real* builtin registry.
    let doc = Document::open(
        r#"
        @schemaless outer {
          let flatten = fn(xs: list<i64>) -> utf8 "user"
          inside = flatten([1])
        }
        @schemaless outside = flatten([[1], [2]])
        "#,
        "test",
    )
    .expect("open");
    let outer = doc.block("outer").unwrap();
    assert_eq!(
        outer.field("inside").unwrap().value().unwrap(),
        &Value::Utf8("user".into()),
        "a block-level let shadows the builtin inside its block"
    );
    assert_eq!(
        doc.field("outside").unwrap().value().unwrap(),
        &Value::List(std::sync::Arc::new(vec![Value::I64(1), Value::I64(2)])),
        "outside the block the real builtin still dispatches"
    );
}

#[test]
fn non_function_binding_does_not_shadow_builtin_call() {
    // A *non-function* binding under a builtin's name does not shadow
    // it in call position (lookup_function falls through to the
    // builtin registry).
    let doc = Document::open(
        r#"
        let len = 5
        @schemaless n = len("abc")
        "#,
        "test",
    )
    .expect("open");
    assert_eq!(doc.field("n").unwrap().value().unwrap(), &Value::I64(3));
}

#[test]
fn in_block_imported_let_fn_shadows_builtin() {
    // A lazily in-block-imported `let` binding a function under a
    // builtin's name shadows it inside that block — invisible to any
    // open-time scan of the root + eager imports.
    let doc = open_with_libs(
        r#"
        @schemaless outer {
          import <shadow.wcl>
          picked = map([1], 0)
        }
        "#,
        &[(
            "shadow.wcl",
            r#"let map = fn(xs: list<i64>, f: i64) -> utf8 "user""#,
        )],
    );
    let outer = doc.block("outer").unwrap();
    assert_eq!(
        outer.field("picked").unwrap().value().unwrap(),
        &Value::Utf8("user".into()),
        "an in-block-imported let fn shadows the builtin inside the block"
    );
}

#[test]
fn binding_scope_frame_fn_shadows_builtin() {
    use std::sync::Arc;
    // A renderer-injected binding (component slot / repeater loop var)
    // holding a function under a builtin's name shadows the builtin.
    let doc = Document::open(
        r#"
        @schemaless fnsrc = fn(xs: list<i64>, f: i64) -> utf8 "user"
        @schemaless outer {
          inner { picked = map([1], 0) }
        }
        "#,
        "test",
    )
    .expect("open");
    let fv = doc.field("fnsrc").unwrap().value().unwrap().clone();
    let outer = doc.block("outer").unwrap();
    let bindings = Arc::new(vec![("map".to_string(), fv)]);
    let groups = outer.expand_bodies(&outer, vec![bindings]);
    let inner = groups[0].iter().find(|b| b.kind() == "inner").unwrap();
    assert_eq!(
        inner.field("picked").unwrap().value().unwrap(),
        &Value::Utf8("user".into()),
        "an injected fn binding shadows the builtin in a child block"
    );
}

fn open_by_ref() -> Document {
    Document::open(
        r#"
        @document
        type Doc { @children("server") servers: list<Server> }

        @block("server")
        type Server {
          @inline(0) name: identifier
          region: utf8?
          @child("body") overview: Body?
        }

        @block("body") @by_ref
        type Body {
          @children("note") notes: list<Note>
        }

        @block("note")
        type Note { @inline(0) text: utf8 }

        server web01 {
          region = "us-east"
          body { note "primary frontend" }
        }
        server web02 {
          region = "eu-west"
          body { note "replica" }
        }
        "#,
        "test",
    )
    .expect("open")
}

#[test]
fn by_ref_child_slot_reifies_to_resolvable_datapath() {
    let doc = open_by_ref();
    // Reifying a server record (the per-element step a `wdoc_repeater` runs
    // over `each = servers`) carries its own `@by_ref` body as a
    // root-resolvable reference rather than inlined content.
    let v = doc
        .block("server")
        .unwrap()
        .to_record_value_at(&["servers".to_string(), "web01".to_string()])
        .unwrap();
    let Value::Record { fields, .. } = v else {
        panic!("element is not a record");
    };
    // Scalars survive faithfully; the body is a reference, not a record.
    assert_eq!(fields.get("region"), Some(&Value::Utf8("us-east".into())));
    match fields.get("overview") {
        Some(Value::DataPath { segments, .. }) => {
            assert_eq!(segments, &["servers", "web01", "overview"]);
        }
        other => panic!("overview reified to {other:?}, expected a DataPath"),
    }
}

#[test]
fn by_ref_datapath_resolves_to_body_block_children() {
    let doc = open_by_ref();
    // The emitted reference re-resolves from document root to the live body
    // block, whose nested children are reachable as real block views.
    let body = doc
        .get("servers.web01.overview")
        .expect("resolve overview ref")
        .as_block()
        .expect("body block");
    assert_eq!(body.kind(), "body");
    let notes: Vec<String> = body
        .blocks()
        .filter(|b| b.kind() == "note")
        .map(|b| match &b.labels().unwrap()[0] {
            Value::Utf8(s) => s.clone(),
            other => panic!("expected utf8 label, got {other:?}"),
        })
        .collect();
    assert_eq!(notes, vec!["primary frontend"]);
    // The second server resolves independently to its own body.
    let body2 = doc
        .get("servers.web02.overview")
        .unwrap()
        .as_block()
        .unwrap();
    let note2 = body2.blocks().find(|b| b.kind() == "note").unwrap();
    assert_eq!(note2.labels().unwrap()[0], Value::Utf8("replica".into()));
}

#[test]
fn by_ref_numeric_labelled_body_nested_one_level_resolves() {
    // Regression for the nested-record bug: a `@by_ref` body on a record with
    // a NUMERIC `@inline(0)` label (a step number), itself nested in another
    // record's `@children`, must reify to a full root-resolvable path and
    // re-resolve. Previously the numeric label produced an empty base so the
    // body collapsed to `DataPath(["body"])` and failed to resolve.
    let doc = Document::open(
        r#"
        @document
        type Doc { @children("tut") tuts: list<Tut> }
        @block("tut")
        type Tut { @inline(0) id: identifier  @children("tstep") steps: list<TStep> }
        @block("tstep") @by_ref
        type TStep { @inline(0) n: u32  @children("note") notes: list<Note> }
        @block("note")
        type Note { @inline(0) text: utf8 }

        tut t1 {
          tstep 1 { note "step one" }
          tstep 2 { note "step two" }
        }
        "#,
        "test",
    )
    .expect("open");

    // Reify the tut (the per-element step a repeater runs over `each = tuts`);
    // its `steps` list carries each step as a resolvable reference whose path
    // includes the numeric label.
    let tut = doc
        .block("tut")
        .unwrap()
        .to_record_value_at(&["tuts".to_string(), "t1".to_string()])
        .unwrap();
    let Value::Record { fields, .. } = tut else {
        panic!("tut is not a record");
    };
    let Some(Value::List(steps)) = fields.get("steps") else {
        panic!("steps did not reify to a list");
    };
    match &steps[0] {
        Value::DataPath { segments, .. } => {
            assert_eq!(segments, &["tuts", "t1", "steps", "1"]);
        }
        other => panic!("step reified to {other:?}, expected a @by_ref DataPath"),
    }

    // And the emitted path re-resolves from document root via the numeric
    // label segment "1" (matched against the `u32` label).
    let step = doc.get("tuts.t1.steps.1").unwrap().as_block().unwrap();
    assert_eq!(step.kind(), "tstep");
    let note = step.blocks().find(|b| b.kind() == "note").unwrap();
    assert_eq!(note.labels().unwrap()[0], Value::Utf8("step one".into()));
}

#[test]
fn by_ref_direct_member_access_yields_datapath() {
    let doc = open_by_ref();
    // A direct member chain to a `@by_ref` block also evaluates to the
    // reference (not an inlined record), so `project servers.web01.overview`
    // works at page scope, not just through a repeater binding.
    let dr = doc.get("servers.web01.overview").unwrap();
    match dr.value() {
        Ok(Value::DataPath { segments, .. }) => {
            assert_eq!(segments, &["servers", "web01", "overview"]);
        }
        // `Document::get` lands on the block directly; the by-ref rule fires
        // in the value-reifying path, so assert via that path too.
        _ => {
            let v = doc
                .block("server")
                .unwrap()
                .to_record_value_at(&["servers".to_string(), "web01".to_string()])
                .unwrap();
            let Value::Record { fields, .. } = v else {
                panic!("not a record")
            };
            assert!(matches!(
                fields.get("overview"),
                Some(Value::DataPath { .. })
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// `TypeField::shape` — the typed reading of a field's declared type
// ---------------------------------------------------------------------------

/// The schema field named `field` on the type declared as `decl`.
fn shape_of<'a>(doc: &'a Document, decl: &str, field: &str) -> FieldShape<'a> {
    doc.type_decl(decl)
        .unwrap_or_else(|| panic!("no type {decl}"))
        .effective_fields()
        .into_iter()
        .find(|f| f.name() == field)
        .unwrap_or_else(|| panic!("no field {field} on {decl}"))
        .shape()
}

fn shapes_doc() -> Document {
    Document::open(
        r#"
type NodeId = identifier
type Label = NodeId
symbol_set Kind { module store }
type Inner { name: utf8 }

// A declaration whose NAME begins with the `fn` keyword's letters. It is
// a block type, not a function — only the rendering says otherwise.
type fnord { name: utf8 }

@block("thing")
type Thing {
  @inline(0) id: NodeId
  plain: identifier
  title: utf8
  tags: list<Label>
  numbers: list<u32>
  kind: Kind?
  inner: Inner?
  boxed: fnord?
  lower: fn(utf8) -> utf8
  matrix: tensor<f64, [2, 2]>
  linked: &Inner?
}

@document
type D { @children("thing") things: list<Thing> }
"#,
        "test.wcl",
    )
    .expect("open")
}

#[test]
fn field_shape_reads_builtin_scalars_and_lists() {
    let doc = shapes_doc();
    assert_eq!(
        shape_of(&doc, "Thing", "plain").builtin(),
        Some(BuiltinType::Identifier)
    );
    assert_eq!(
        shape_of(&doc, "Thing", "title").builtin(),
        Some(BuiltinType::Utf8)
    );
    assert_eq!(
        shape_of(&doc, "Thing", "numbers")
            .list_element()
            .and_then(FieldShape::builtin),
        Some(BuiltinType::U32)
    );
}

/// A type alias is transparent. `id: NodeId` where `type NodeId =
/// identifier` IS an identifier field; only its *rendering* is `NodeId`,
/// which is why comparing the printed type silently loses it.
#[test]
fn field_shape_sees_through_type_aliases() {
    let doc = shapes_doc();
    let id = doc
        .type_decl("Thing")
        .unwrap()
        .effective_fields()
        .into_iter()
        .find(|f| f.name() == "id")
        .unwrap();
    assert_eq!(id.type_ref().to_string(), "NodeId", "the printed form");
    assert_eq!(id.shape().builtin(), Some(BuiltinType::Identifier));

    // Through a chain, and inside a list.
    assert_eq!(
        shape_of(&doc, "Thing", "tags")
            .list_element()
            .and_then(FieldShape::builtin),
        Some(BuiltinType::Identifier)
    );
}

/// A declaration whose name merely starts with `fn` is a block, not a
/// function — the distinction `starts_with("fn")` on the rendering cannot
/// make.
#[test]
fn field_shape_separates_functions_from_types_named_like_them() {
    let doc = shapes_doc();
    assert!(shape_of(&doc, "Thing", "lower").is_function());
    let boxed = shape_of(&doc, "Thing", "boxed");
    assert!(!boxed.is_function());
    assert!(matches!(boxed, FieldShape::Block(d) if d.name() == "fnord"));
}

#[test]
fn field_shape_names_the_remaining_forms() {
    let doc = shapes_doc();
    assert!(matches!(
        shape_of(&doc, "Thing", "kind"),
        FieldShape::Symbols(ss) if ss.name() == "Kind"
    ));
    assert!(matches!(
        shape_of(&doc, "Thing", "inner"),
        FieldShape::Block(d) if d.name() == "Inner"
    ));
    assert!(matches!(
        shape_of(&doc, "Thing", "matrix"),
        FieldShape::Tensor(e) if e.builtin() == Some(BuiltinType::F64)
    ));
    assert!(matches!(
        shape_of(&doc, "Thing", "linked"),
        FieldShape::Reference(e) if matches!(*e, FieldShape::Block(_))
    ));
    // None of the container shapes answer `builtin()` — that accessor
    // means "this field holds one builtin scalar", nothing looser.
    assert_eq!(shape_of(&doc, "Thing", "tags").builtin(), None);
    assert_eq!(shape_of(&doc, "Thing", "inner").builtin(), None);
}

/// A cyclic alias can't be peeled. The walk is capped rather than
/// hanging, and says it gave up — guessing a shape here would be the
/// silent misclassification the type exists to end.
#[test]
fn field_shape_says_so_when_an_alias_cycle_defeats_it() {
    let doc = Document::open(
        "type A = B\ntype B = A\ntype T { x: A }\n@document\ntype D { }\n",
        "test.wcl",
    )
    .expect("open");
    let shape = shape_of(&doc, "T", "x");
    assert!(matches!(shape, FieldShape::Unresolved(_)), "{shape:?}");
    // And it answers for nothing: not a scalar, not a list, not a fn.
    assert_eq!(shape.builtin(), None);
    assert!(shape.list_element().is_none());
    assert!(!shape.is_function());
}

// ── `@contextual` and the expander callback ──────────────────────────
//
// A `@contextual` block's placement is decided by context, not by kind,
// and its children are generated by the host's `Expander`. These tests
// use a miniature host vocabulary — a `loop` that repeats its body once
// per element of `each` — so nothing here depends on wdoc's.

/// A test host's expander: `loop` repeats its body once per element of
/// `each`, binding the element to `it`. Every other kind generates
/// nothing, exactly as a real host's would.
struct LoopExpander;

impl crate::Expander for LoopExpander {
    fn expand<'a>(&self, block: &Block<'a>) -> Vec<Block<'a>> {
        if block.kind() != "loop" {
            return Vec::new();
        }
        let Some(Value::List(items)) = block.field("each").and_then(|f| f.value().ok().cloned())
        else {
            return Vec::new();
        };
        let sets = std::sync::Arc::unwrap_or_clone(items)
            .into_iter()
            .map(|el| std::sync::Arc::new(vec![("it".to_string(), el)]))
            .collect();
        block
            .expand_bodies(block, sets)
            .into_iter()
            .flatten()
            .collect()
    }
}

const CONTEXTUAL_SRC: &str = r#"
@document("d") type D { @children("deck") decks: list<Deck> }
@block("deck") type Deck {
  @inline(0) name: identifier
  @children("card") cards: list<Card>
}
@block("card") type Card { title: utf8 }
@block("loop") @contextual type Loop {
  @schemaless each: list<Item>
  @children("card") cards: list<Card>
}
type Item {}

deck main {
  card { title = "literal" }
  loop { each = ["a", "b"]
    card { title = it }
  }
}
"#;

fn open_contextual(with_expander: bool) -> Document {
    let mut env = Environment::new();
    if with_expander {
        env.set_expander(std::sync::Arc::new(LoopExpander));
    }
    Document::open_with(CONTEXTUAL_SRC, "test", &env).expect("open")
}

#[test]
fn contextual_block_is_legal_wherever_children_are_allowed() {
    // `loop` is not among `deck`'s declared child kinds, yet placing one
    // there is legal: `@contextual` — not a hardcoded kind list — is what
    // exempts it.
    let doc = open_contextual(true);
    assert!(
        doc.schema_errors().is_empty(),
        "a @contextual block is legal inside a block that allows children: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn contextual_block_body_is_not_recursed_into() {
    // A body only has meaning once expanded with bindings, so the child
    // walk does not validate it in place — `bogus` would otherwise be an
    // UnknownField on `card`.
    let src = CONTEXTUAL_SRC.replace("card { title = it }", "card { bogus = 1 }");
    let mut env = Environment::new();
    env.set_expander(std::sync::Arc::new(LoopExpander));
    let doc = Document::open_with(&src, "test", &env).expect("open");
    assert!(
        doc.schema_errors().is_empty(),
        "a @contextual body is validated at expansion, not in place: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn expander_generated_children_reach_the_children_projection() {
    let doc = open_contextual(true);
    let deck = doc.block("deck").expect("deck block");
    let cards = deck.typed_field("cards").expect("cards slot");
    let titles: Vec<String> = cards
        .children()
        .map(
            |c| match c.as_block().unwrap().field("title").unwrap().value() {
                Ok(Value::Utf8(s)) => s.clone(),
                other => panic!("unexpected title {other:?}"),
            },
        )
        .collect();
    assert_eq!(
        titles,
        vec!["literal", "a", "b"],
        "the literal child and the expander's two generated ones share the slot"
    );
}

#[test]
fn missing_expander_errors_when_generated_children_are_demanded() {
    // Opening the document is fine — parse and format never demand an
    // expansion.
    let doc = open_contextual(false);
    let deck = doc.block("deck").expect("deck block");
    // Demanding the slot is where it fails, and the error names the kind
    // whose expander is missing.
    let err = deck
        .typed_field("cards")
        .expect("cards slot")
        .value()
        .expect_err("a missing expander is a hard error");
    assert!(
        matches!(&err, EvalError::MissingExpander { kind, .. } if kind == "loop"),
        "expected MissingExpander naming 'loop', got {err:?}"
    );
}

#[test]
fn missing_expander_is_not_readable_as_an_empty_slot() {
    // The failure must survive every way the slot is read. Walking it
    // has to surface the error too — a consumer that iterates children
    // would otherwise take "no expander" for "no children", the quietly
    // incomplete answer the whole hard-error design exists to prevent.
    let doc = open_contextual(false);
    let deck = doc.block("deck").expect("deck block");
    let cards = deck.typed_field("cards").expect("cards slot");
    let walked: Vec<_> = cards.children().collect();
    assert_eq!(walked.len(), 1, "the failure is what the walk yields");
    assert!(
        matches!(walked[0].value(), Err(EvalError::MissingExpander { .. })),
        "iterating a failed projection surfaces the error, not an empty list"
    );
}

/// `CONTEXTUAL_SRC` with its one `loop` replaced by `depth` nested
/// loops, each repeating its body once per element of `each`.
fn nested_loops_src(depth: usize, each: &str) -> String {
    let mut body = "card { title = \"leaf\" }".to_string();
    for _ in 0..depth {
        body = format!("loop {{ each = {each}\n {body}\n }}");
    }
    CONTEXTUAL_SRC.replace(
        "  loop { each = [\"a\", \"b\"]\n    card { title = it }\n  }\n",
        &format!("{body}\n"),
    )
}

/// Demand `deck`'s `cards` slot, which expands every nested loop.
fn demand_cards(src: &str) -> Result<usize, EvalError> {
    let mut env = Environment::new();
    env.set_expander(std::sync::Arc::new(LoopExpander));
    let doc = Document::open_with(src, "test", &env).expect("open");
    let deck = doc.block("deck").expect("deck block");
    let cards = deck.typed_field("cards").expect("cards slot");
    // A block slot is not a leaf, so `value()` only answers when the
    // projection itself failed.
    match cards.value() {
        Err(e @ EvalError::ExpansionLimit { .. }) => Err(e.clone()),
        _ => Ok(cards.len().expect("a projected slot has a length")),
    }
}

#[test]
fn nested_expansion_within_the_caps_generates_every_block() {
    // 1 literal card + 2^4 generated ones.
    assert_eq!(demand_cards(&nested_loops_src(4, "[1, 2]")), Ok(17));
}

#[test]
fn nested_expansion_past_the_depth_cap_is_an_error_not_empty() {
    // Regression: past MAX_EXPANSION_DEPTH the expansion silently
    // returned no children, so the slot quietly lost them.
    let err = demand_cards(&nested_loops_src(40, "[1]")).expect_err("depth cap fires");
    assert!(
        matches!(&err, EvalError::ExpansionLimit { limit, .. } if limit.contains("depth")),
        "expected the depth limit, got {err:?}"
    );
}

#[test]
fn nested_expansion_fan_out_is_capped() {
    // 10^6 generated blocks from six levels of ten: the total cap stops
    // the walk long before that.
    let err = demand_cards(&nested_loops_src(6, "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]"))
        .expect_err("total cap fires");
    assert!(
        matches!(&err, EvalError::ExpansionLimit { limit, .. } if limit.contains("generated blocks")),
        "expected the total limit, got {err:?}"
    );
}

#[test]
fn missing_expander_does_not_affect_blocks_that_generate_nothing() {
    // No expander, and no `@contextual` child: the projection is the
    // ordinary literal-block one, so nothing errors.
    let src = CONTEXTUAL_SRC.replace(
        "  loop { each = [\"a\", \"b\"]\n    card { title = it }\n  }\n",
        "",
    );
    assert!(!src.contains("loop {"), "the loop instance was removed");
    let doc = Document::open_with(&src, "test", &Environment::new()).expect("open");
    let deck = doc.block("deck").expect("deck block");
    assert_eq!(
        deck.typed_field("cards").expect("cards slot").len(),
        Some(1),
        "an ordinary child projection needs no expander"
    );
    assert!(
        !deck.is_contextual(),
        "a plain @block kind is not contextual"
    );
    assert!(
        deck.expand_children()
            .expect("no expansion demanded")
            .is_empty(),
        "a non-contextual block generates nothing, expander or not"
    );
}

// ─── @declares_kind: kinds declared by an instance ────────────────────
//
// A `@block` type carrying `@declares_kind` means "instances of this
// type declare new block kinds". Kind lookup falls back to a schema
// derived from the declarer's params, so an instance of a declared kind
// is an ordinary block: the generic membership / required-field checks
// apply to it, with no consumer vocabulary anywhere in the language.

const DECLARES_KIND_SRC: &str = r#"
@document("d") type D {
  @children("widget") widgets: list<Widget>
  @children("screen") screens: list<Screen>
}
@block("widget") @declares_kind(name = 0, params = "params", body = "body")
type Widget {
  @inline(0) name: identifier
  @children("param") params: list<Param>
  @child("body") body: WidgetBody
}
@block("param") type Param {
  @inline(0) name: identifier
  default: utf8?
}
@block("body") @schemaless type WidgetBody {}
@block("screen") type Screen {
  @inline(0) name: identifier
}

widget metric_card {
  param label
  param value
  param status { default = "ok" }
  body {}
}

screen dash {
  metric_card { label = "CPU"  value = 42 }
}
"#;

fn declares_kind_doc(src: &str) -> Document {
    Document::open_with(src, "test", &Environment::new()).expect("open")
}

#[test]
fn declares_kind_derives_a_block_schema_from_the_params() {
    let doc = declares_kind_doc(DECLARES_KIND_SRC);
    let schema = doc
        .block_schema("metric_card")
        .expect("an instance-declared kind resolves through kind lookup");
    assert!(schema.is_derived(), "the schema came from the derivation");
    assert_eq!(schema.name(), "metric_card");
    let names: Vec<&str> = schema.fields().map(|f| f.name()).collect();
    assert_eq!(names, ["label", "value", "status"], "one field per param");
    assert!(
        !schema.field("label").expect("label").optional(),
        "a param with no default is required"
    );
    assert!(
        schema.field("status").expect("status").optional(),
        "a param carrying a default is optional"
    );
    assert_eq!(schema.required_fields(), ["label", "value"]);
}

#[test]
fn block_slot_marker_not_a_literal_type_name_separates_content_holes() {
    let src = r#"
@document("d") type D { @children("maker") makers: list<Maker> }
@block("maker") @declares_kind(name = 0, params = "slots")
type Maker {
  @inline(0) name: identifier
  @children("slot") slots: list<Slot>
}
@block("slot") type Slot {
  @inline(0) name: identifier
  @schemaless default: utf8?
}
@block_slot type Hole {}
type content {}

maker panel {
  slot body: Hole
  slot value: content
}
"#;
    let doc = declares_kind_doc(src);
    let schema = doc.block_schema("panel").expect("derived panel schema");
    assert!(
        schema.field("body").is_none(),
        "a type marked @block_slot is a host-owned nested hole"
    );
    assert!(
        schema.field("value").is_some(),
        "an unrelated type literally named content remains an ordinary scalar slot"
    );
    assert_eq!(schema.required_fields(), ["value"]);
}

/// A declarer holding `slot` params and `wdoc_slot` children. The names
/// are wdoc's; the language gives neither any meaning of its own.
const PARAM_ALIAS_SRC: &str = r#"
@document("d") type D { @children("maker") makers: list<Maker> }
@block("maker") @declares_kind(name = 0, params = "slots")
type Maker {
  @inline(0) name: identifier
  @children("slot") slots: list<Slot>
  @children("wdoc_slot") legacy: list<Legacy>
}
@block("slot") type Slot {
  @inline(0) name: identifier
  @schemaless default: utf8?
}
@block("wdoc_slot") type Legacy {
  @inline(0) name: identifier
  default: utf8?
}

maker panel {
  slot title
  wdoc_slot status { default = "ok" }
  slot content: utf8
}
"#;

#[test]
fn a_param_kind_alias_is_only_a_param_when_the_host_registers_it() {
    let plain = declares_kind_doc(PARAM_ALIAS_SRC);
    let schema = plain.block_schema("panel").expect("derived panel schema");
    let names: Vec<&str> = schema.fields().map(|f| f.name()).collect();
    assert_eq!(
        names,
        ["title", "content"],
        "without a registration `wdoc_slot` is an ordinary child block, and \
         a slot named `content` is an ordinary scalar param"
    );

    let mut env = Environment::new();
    env.add_param_kind_alias("slot", "wdoc_slot");
    let hosted = Document::open_with(PARAM_ALIAS_SRC, "test", &env).expect("open");
    let schema = hosted.block_schema("panel").expect("derived panel schema");
    let names: Vec<&str> = schema.fields().map(|f| f.name()).collect();
    assert_eq!(names, ["title", "status", "content"]);
    assert!(schema.field("status").expect("status").optional());
    assert_eq!(schema.required_fields(), ["title", "content"]);
}

#[test]
fn a_derived_schema_is_reachable_through_the_typed_introspection_api() {
    // The constraint from the spec: derived schemas must be readable
    // through the same typed surface as declared ones — a consumer that
    // learns a field's shape must not have to know where it came from.
    use crate::ast::BuiltinType;
    let doc = declares_kind_doc(DECLARES_KIND_SRC);
    let schema = doc.block_schema("metric_card").expect("derived schema");
    let shape = schema.field("label").expect("label").shape();
    assert_eq!(shape.builtin(), Some(BuiltinType::Utf8));
    assert!(
        doc.type_decls().all(|t| t.name() != "metric_card"),
        "a derived schema is not a declaration: it stays out of type_decls()"
    );
}

#[test]
fn declares_kind_reads_its_contract_off_the_decorator() {
    let doc = declares_kind_doc(DECLARES_KIND_SRC);
    let widget = doc.block_schema("widget").expect("declarer type");
    let contract = widget.declares_kind().expect("@declares_kind is indexed");
    assert_eq!(contract.name_slot, 0);
    assert_eq!(contract.params_field, "params");
    assert_eq!(contract.body_field.as_deref(), Some("body"));
    assert!(
        doc.block_schema("screen")
            .expect("screen type")
            .declares_kind()
            .is_none(),
        "an ordinary @block type declares no kinds"
    );
    let declarer = doc
        .kind_declarer("metric_card")
        .expect("the declaring block resolves back from the kind");
    assert_eq!(declarer.kind(), "widget");
}

#[test]
fn an_unknown_param_on_an_instance_is_an_unknown_field() {
    // The hard constraint the deleted `validate_component_instance`
    // protected: a typo'd param is still caught, now by the generic
    // membership check, for any consumer using the decorator.
    let src = DECLARES_KIND_SRC.replace("label = \"CPU\"", "labell = \"CPU\"");
    let doc = declares_kind_doc(&src);
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| {
            matches!(
                e,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::UnknownField,
                    ..
                }
            ) && format!("{e}").contains("labell")
                && format!("{e}").contains("metric_card")
        }),
        "expected an UnknownField naming the param and the kind: {errs:?}"
    );
}

#[test]
fn a_missing_required_param_is_a_missing_required_field() {
    let src = DECLARES_KIND_SRC.replace("label = \"CPU\"  value = 42", "value = 42");
    let doc = declares_kind_doc(&src);
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| {
            matches!(
                e,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::MissingRequired,
                    ..
                }
            ) && format!("{e}").contains("label")
        }),
        "expected a MissingRequired naming the param: {errs:?}"
    );
    // The param that carries a default stays optional.
    assert!(
        !format!("{errs:?}").contains("'status'"),
        "a defaulted param is not required: {errs:?}"
    );
}

#[test]
fn a_well_formed_instance_and_its_content_pass() {
    let doc = declares_kind_doc(DECLARES_KIND_SRC);
    assert!(
        doc.schema_errors().is_empty(),
        "a filled instance is an ordinary block: {:?}",
        doc.schema_errors()
    );
    // An instance's own nested blocks are content the host places, so
    // the child walk stops at the instance rather than reading them as
    // disallowed children.
    let src = DECLARES_KIND_SRC.replace(
        "metric_card { label = \"CPU\"  value = 42 }",
        "metric_card { label = \"CPU\"  value = 42\n    screen inner {}\n  }",
    );
    let doc = declares_kind_doc(&src);
    assert!(
        doc.schema_errors().is_empty(),
        "an instance's nested content is not walked as its children: {:?}",
        doc.schema_errors()
    );
}

#[test]
fn an_instance_declared_kind_is_contextual() {
    // Placement is decided by context: the derived schema carries
    // `@contextual`, so an instance is legal where its kind is named by
    // no parent's `@children`.
    let doc = declares_kind_doc(DECLARES_KIND_SRC);
    let screen = doc.block("screen").expect("screen block");
    let instance = screen.blocks().next().expect("the instance");
    assert!(
        instance.is_contextual(),
        "an instance expands, so it is contextual"
    );
}

#[test]
fn a_declared_kind_colliding_with_a_declared_type_is_an_error() {
    let src = DECLARES_KIND_SRC.replace(
        "@block(\"screen\") type Screen {",
        "@block(\"metric_card\") type MetricCard { label: utf8 }\n@block(\"screen\") type Screen {",
    );
    let doc = declares_kind_doc(&src);
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| {
            matches!(
                e,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::DeclaredKindCollision,
                    ..
                }
            ) && format!("{e}").contains("metric_card")
        }),
        "expected a DeclaredKindCollision: {errs:?}"
    );
}

#[test]
fn a_kind_nothing_declares_is_still_unregistered() {
    // The derivation adds kinds; it does not open the door to every
    // kind. A bare block naming nothing keeps its UnregisteredKind.
    let src = DECLARES_KIND_SRC.replace("metric_card { label", "metric_cards { label");
    let doc = declares_kind_doc(&src);
    let errs = doc.schema_errors();
    assert!(
        errs.iter().any(|e| format!("{e}").contains("metric_cards")),
        "an undeclared kind is still a violation: {errs:?}"
    );
}

fn laxify_for_tests(src: &str) -> String {
    // Parse the source once with an empty environment to identify
    // the offsets of top-level `Item::Field` and `Item::Block`
    // name tokens, then insert `@schemaless ` before each. The
    // resulting source parses identically but exempts every
    // top-level value from strict-validation.
    let Ok(d) = Document::open_with(src, "tmp-laxify", &Environment::empty()) else {
        return src.to_string();
    };
    // Only laxify top-level fields. Tests that use un-schema'd
    // top-level blocks are expected to write `@schemaless` (or a
    // real `@block` declaration) explicitly — there are far fewer
    // of them, and most snippets that use blocks already declare
    // matching `@block` schemas inline.
    let mut insertions: Vec<usize> = Vec::new();
    for item in &d.ast.items {
        if let ast::Item::Field(f) = item
            && !has_schemaless(&f.decorators)
        {
            insertions.push(f.span.start);
        }
    }
    if insertions.is_empty() {
        return src.to_string();
    }
    insertions.sort_unstable();
    let mut out = String::with_capacity(src.len() + insertions.len() * 12);
    let mut cursor = 0;
    for pos in insertions {
        out.push_str(&src[cursor..pos]);
        out.push_str("@schemaless ");
        cursor = pos;
    }
    out.push_str(&src[cursor..]);
    out
}

/// `n` filler fields, enough (at 40) to push a block body or a type past
/// the size where by-name lookups switch from a scan to a name index.
fn filler_fields(n: usize) -> String {
    (0..n).map(|i| format!("filler{i} = {i}\n")).collect()
}

#[test]
fn block_lookups_keep_first_match_and_let_shadowing_at_any_width() {
    // The same body, narrow (scanned) and wide (indexed), must resolve
    // every name identically: the first duplicate wins, and a `let`
    // shadows a same-named field.
    for filler in [0, 40] {
        let src = format!(
            r#"
            b {{
              {pad}
              a = 1
              a = 2
              c = a
              let d = 5
              d = 7
              e = d
              inner {{ v = 1 }}
              inner {{ v = 2 }}
              w = inner.v
            }}
            "#,
            pad = filler_fields(filler)
        );
        let doc = open(&src);
        let b = doc.block("b").unwrap();
        let value = |name: &str| b.field(name).unwrap().value().unwrap().clone();
        assert_eq!(value("a"), Value::I64(1), "filler {filler}");
        assert_eq!(value("c"), Value::I64(1), "filler {filler}");
        assert_eq!(value("d"), Value::I64(7), "filler {filler}");
        assert_eq!(value("e"), Value::I64(5), "filler {filler}");
        assert_eq!(value("w"), Value::I64(1), "filler {filler}");
        let inner = b.block("inner").unwrap();
        assert_eq!(
            inner.field("v").unwrap().value().unwrap(),
            &Value::I64(1),
            "filler {filler}"
        );
        assert!(b.field("missing").is_none());
        assert!(b.block("missing").is_none());
        assert!(b.field("inner").is_none(), "a block is not a field");
    }
}

#[test]
fn wide_block_own_items_shadow_its_in_block_import() {
    let src = format!(
        r#"
        @schemaless outer {{
          {pad}
          import <lib.wcl>
          own = 2
          sum = shared + own
        }}
        "#,
        pad = filler_fields(40)
    );
    let doc = open_with_libs(&src, &[("lib.wcl", "shared = 10\nown = 99\n")]);
    let outer = doc.block("outer").unwrap();
    assert_eq!(outer.field("own").unwrap().value().unwrap(), &Value::I64(2));
    assert_eq!(
        outer.field("shared").unwrap().value().unwrap(),
        &Value::I64(10)
    );
    assert_eq!(
        outer.field("sum").unwrap().value().unwrap(),
        &Value::I64(12)
    );
}

#[test]
fn wide_document_schema_validates_every_top_level_field() {
    let schema_fields: String = (0..40).map(|i| format!("f{i}: i64\n")).collect();
    let fields: String = (0..40).map(|i| format!("f{i} = {i}\n")).collect();
    let ok = format!("@document type Root {{\n{schema_fields}}}\n{fields}");
    let doc = Document::open(&ok, "t").expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    assert_eq!(doc.field("f39").unwrap().value().unwrap(), &Value::I64(39));

    let bad = format!("{ok}stray = 1\n");
    let doc = Document::open(&bad, "t").expect("open");
    let errors = doc.schema_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("stray"), "{}", errors[0]);
}

// ---- member access through a field holding a record ----

/// Open `src` under its own `@document` schema, asserting it validates.
fn open_strict(src: &str) -> Document {
    let doc = Document::open(src, "t").expect("open");
    assert!(doc.schema_errors().is_empty(), "{:?}", doc.schema_errors());
    doc
}

/// The value at dotted `path`, read through `Document::get`.
fn get_value(doc: &Document, path: &str) -> Value {
    doc.get(path)
        .unwrap_or_else(|| panic!("no such path: {path}"))
        .value()
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn member_access_reads_typed_root_field_record() {
    let doc = open_strict(
        r#"
        type Host { name: utf8  port: u16 }
        @document type D { host: Host  label: utf8 }
        host = { name: "web", port: 80u16 }
        label = host.name
        "#,
    );
    assert_eq!(get_value(&doc, "label"), Value::Utf8("web".into()));
    assert_eq!(get_value(&doc, "host.name"), Value::Utf8("web".into()));
    assert_eq!(get_value(&doc, "host.port"), Value::U16(80));
}

#[test]
fn member_access_reads_untyped_root_field_record() {
    let doc = open(
        r#"
        host = { name: "web", port: 80 }
        label = host.name
        "#,
    );
    assert_eq!(
        doc.field("label").unwrap().value().unwrap(),
        &Value::Utf8("web".into())
    );
    assert_eq!(get_value(&doc, "host.port"), Value::I64(80));
}

#[test]
fn member_access_reads_let_record_unchanged() {
    let doc = open_strict(
        r#"
        @document type D { label: utf8 }
        let h = { name: "web" }
        label = h.name
        "#,
    );
    assert_eq!(get_value(&doc, "label"), Value::Utf8("web".into()));
}

#[test]
fn member_access_reads_root_field_holding_block_record() {
    let doc = open_strict(
        r#"
        @block("cpu") type CpuBase { @inline(0) id: identifier  cores: u32 }
        @document type D {
          @children("cpu") cpu2s: list<CpuBase>
          base: CpuBase
          n: u32
        }
        cpu p6 { cores = 6u32 }
        base = cpu2s.p6
        n = base.cores
        "#,
    );
    assert_eq!(get_value(&doc, "n"), Value::U32(6));
    assert_eq!(get_value(&doc, "base.cores"), Value::U32(6));
}

#[test]
fn member_access_chains_through_nested_records() {
    let doc = open_strict(
        r#"
        type C { c: i64 }
        type B { b: C }
        @document type D { a: B  x: i64 }
        a = { b: { c: 7 } }
        x = a.b.c
        "#,
    );
    assert_eq!(get_value(&doc, "x"), Value::I64(7));
    assert_eq!(get_value(&doc, "a.b.c"), Value::I64(7));
}

#[test]
fn member_access_on_a_list_field_still_fails() {
    // A list has no fields; the path stays unresolved, and the error
    // names the list's type.
    let doc = open(
        r#"
        xs = [{ n: 1 }, { n: 2 }]
        y = xs.n
        "#,
    );
    let err = doc.field("y").unwrap().value().unwrap_err();
    assert!(
        matches!(&err, EvalError::NoSuchField { path, record, .. }
            if path == "xs.n" && record == "value of type 'list'"),
        "{err:?}"
    );
    assert!(doc.get("xs.n").is_none());
}

#[test]
fn member_access_reads_record_field_inside_namespace() {
    let doc = open_strict(
        r#"
        namespace net
        type Host { name: utf8 }
        @document type D { host: Host  label: utf8 }
        host = { name: "web" }
        label = host.name
        "#,
    );
    assert_eq!(get_value(&doc, "label"), Value::Utf8("web".into()));
    assert_eq!(get_value(&doc, "host.name"), Value::Utf8("web".into()));
}

#[test]
fn member_access_reads_record_through_self_in_block() {
    let doc = open_strict(
        r#"
        type XY { y: i64 }
        @block("box") type Box { @inline(0) id: identifier  x: XY  z: i64 }
        @document type D { @children("box") boxes: list<Box> }
        box b1 {
          x = { y: 3 }
          z = self.x.y
        }
        "#,
    );
    assert_eq!(get_value(&doc, "boxes.b1.z"), Value::I64(3));
    assert_eq!(get_value(&doc, "boxes.b1.x.y"), Value::I64(3));
}

#[test]
fn member_access_reads_variant_record_payload_on_root_field() {
    let doc = open_strict(
        r#"
        union Shape { Circle { radius: f64 } Polygon i32 }
        @document type D { shape: Shape  r: f64 }
        shape = Shape::Circle { radius: 5.0 }
        r = shape.radius
        "#,
    );
    assert_eq!(get_value(&doc, "r"), Value::F64(5.0));
    assert_eq!(get_value(&doc, "shape.radius"), Value::F64(5.0));
}

#[test]
fn member_access_missing_record_field_names_field_and_type() {
    let doc = Document::open(
        r#"
        type Host { name: utf8  port: u16 }
        @document type D { host: Host  label: utf8 }
        host = { name: "web", port: 80u16 }
        label = host.nope
        "#,
        "t",
    )
    .expect("open");
    let err = doc.field("label").unwrap().value().unwrap_err();
    assert!(
        matches!(err, EvalError::NoSuchField { field, record, .. }
            if field == "nope" && record == "record of type 'Host'"),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        "unresolved reference 'host.nope': record of type 'Host' has no field 'nope'"
    );
    // `get` reports a missing step as no path at all.
    assert!(doc.get("host.nope").is_none());
}

#[test]
fn member_access_missing_variant_field_names_the_variant() {
    let doc = open(
        r#"
        union Shape { Circle { radius: f64 } }
        shape = Shape::Circle { radius: 5.0 }
        bad = shape.diameter
        "#,
    );
    let err = doc.field("bad").unwrap().value().unwrap_err();
    assert!(
        matches!(err, EvalError::NoSuchField { record, .. } if record == "variant 'Shape::Circle'"),
        "{err:?}"
    );
}

#[test]
fn member_access_through_failing_field_reports_its_error() {
    // Navigating through a field that fails surfaces that failure, not
    // "unresolved reference".
    let doc = open(
        r#"
        host = 1 + "a"
        label = host.name
        "#,
    );
    let err = doc.field("label").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::TypeMismatch { .. }), "{err:?}");
    assert!(doc.get("host.name").unwrap().value().is_err());
}

#[test]
fn member_access_keeps_block_paths_first() {
    // A path naming a block, or a field of a block, resolves as before.
    let doc = open(
        r#"
        svc web { port = 80 }
        p = svc.port
        "#,
    );
    assert_eq!(doc.field("p").unwrap().value().unwrap(), &Value::I64(80));
    assert_eq!(get_value(&doc, "svc.port"), Value::I64(80));
}

// ─── the declared type of a record read out of a typed slot ──────

/// The record a missing-field error names for root field `field`.
fn missing_field_record(doc: &Document, field: &str) -> String {
    match doc.field(field).unwrap().value().unwrap_err() {
        EvalError::NoSuchField { record, .. } => record.clone(),
        other => panic!("{field}: {other:?}"),
    }
}

/// A `Row` list and a `Cfg` record, both written as literals, for the
/// escape-route tests below to read out of.
fn open_typed_slots(doc_fields: &str, root: &str) -> Document {
    Document::open(
        &format!(
            r#"
            type Row {{ name: utf8  inner: Db }}
            type Db {{ host: utf8 }}
            type Cfg {{ db: Db  dbs: list<Db> }}
            union Shape {{ Sq Db  Wide {{ db: Db }} }}
            @document type D {{
              rows: list<Row>
              cfg: Cfg
              shape: Shape
              wide: Shape
              {doc_fields}
            }}
            rows = [{{ name: "a", inner: {{ host: "h" }} }}]
            cfg = {{ db: {{ host: "h" }}, dbs: [{{ host: "h" }}] }}
            shape = Shape::Sq({{ host: "h" }})
            wide = Shape::Wide {{ db: {{ host: "h" }} }}
            {root}
            "#
        ),
        "t",
    )
    .expect("open")
}

#[test]
fn missing_field_names_the_declared_element_type() {
    let doc = open_typed_slots(
        "a: utf8  h: utf8  f: utf8  s: utf8  m: utf8  t: utf8",
        r#"
        a = at(rows, 0).nope
        h = head(rows).nope
        f = find(rows, fn(r: Row) -> bool r.name == "a").nope
        s = at(sort_by(rows, fn(r: Row) -> utf8 r.name), 0).nope
        m = max_by(filter(rows, fn(r: Row) -> bool true), fn(r: Row) -> utf8 r.name).nope
        t = at(take(reverse(rows), 1), 0).nope
        "#,
    );
    for field in ["a", "h", "f", "s", "m", "t"] {
        assert_eq!(
            missing_field_record(&doc, field),
            "record of type 'Row'",
            "{field}"
        );
    }
    let err = doc.field("a").unwrap().value().unwrap_err();
    assert_eq!(
        err.to_string(),
        "unresolved reference 'at(rows, 0).nope': record of type 'Row' has no field 'nope'"
    );
}

#[test]
fn missing_field_names_the_declared_parameter_type() {
    // The list itself is untyped: the parameter's annotation names it.
    let doc = open_typed_slots(
        "m: list<utf8>  f: utf8  e: list<utf8>",
        r#"
        m = { let xs = [{ name: "a" }]; map(xs, fn(r: Row) -> utf8 r.nope) }
        f = fold(rows, "", fn(acc: utf8, r: Row) -> utf8 r.nope)
        e = map(rows, fn(r: Row) -> utf8 r.inner.nope)
        "#,
    );
    assert_eq!(missing_field_record(&doc, "m"), "record of type 'Row'");
    assert_eq!(missing_field_record(&doc, "f"), "record of type 'Row'");
    assert_eq!(missing_field_record(&doc, "e"), "record of type 'Db'");
}

#[test]
fn missing_field_names_the_declared_return_type() {
    let doc = open_typed_slots(
        "c: utf8  l: utf8  b: utf8",
        r#"
        fn mk() -> Row ({ name: "a", inner: { host: "h" } })
        c = mk().nope
        l = (fn() -> Db ({ host: "h" }))().nope
        b = { let r = mk(); r }.nope
        "#,
    );
    assert_eq!(missing_field_record(&doc, "c"), "record of type 'Row'");
    assert_eq!(missing_field_record(&doc, "l"), "record of type 'Db'");
    assert_eq!(missing_field_record(&doc, "b"), "record of type 'Row'");
}

#[test]
fn missing_field_names_the_type_a_let_was_bound_from() {
    let doc = open_typed_slots(
        "l: utf8  n: utf8  x: utf8  k: utf8  a: utf8",
        r#"
        l = { let r = at(rows, 0); r.nope }
        n = { let xs = rows; at(xs, 0).nope }
        x = { let d = cfg.db; d.nope }
        k = match at(rows, 0) { r => r.nope }
        a = match cfg.db { d @ _ if true => d.nope, _ => "" }
        "#,
    );
    assert_eq!(missing_field_record(&doc, "l"), "record of type 'Row'");
    assert_eq!(missing_field_record(&doc, "n"), "record of type 'Row'");
    assert_eq!(missing_field_record(&doc, "x"), "record of type 'Db'");
    // A name bound to the whole scrutinee takes the scrutinee's type.
    assert_eq!(missing_field_record(&doc, "k"), "record of type 'Row'");
    assert_eq!(missing_field_record(&doc, "a"), "record of type 'Db'");
}

#[test]
fn missing_field_names_the_declared_type_of_a_nested_record() {
    let doc = open_typed_slots(
        "d: utf8  l: utf8  i: utf8  c: utf8",
        r#"
        d = cfg.db.nope
        l = at(cfg.dbs, 0).nope
        i = at(rows, 0).inner.nope
        c = (if true { cfg } else { cfg }).db.nope
        "#,
    );
    for field in ["d", "l", "i", "c"] {
        assert_eq!(
            missing_field_record(&doc, field),
            "record of type 'Db'",
            "{field}"
        );
    }
}

#[test]
fn missing_field_names_a_variant_payload_type() {
    let doc = open_typed_slots(
        "p: utf8  r: utf8  i: utf8",
        r#"
        p = match shape { Shape::Sq(d) => d.nope, _ => "" }
        r = match wide { Shape::Wide { db } => db.nope, _ => "" }
        i = if let Shape::Sq(d) = shape { d.nope } else { "" }
        "#,
    );
    for field in ["p", "r", "i"] {
        assert_eq!(
            missing_field_record(&doc, field),
            "record of type 'Db'",
            "{field}"
        );
    }
}

#[test]
fn missing_field_with_no_declared_type_stays_a_record() {
    // Nothing declared the literal: the error says only `record`.
    let doc = Document::open(
        r#"
        @document type D { u: utf8  m: utf8 }
        u = { let xs = [{ name: "a" }]; at(xs, 0).nope }
        m = (if true { { a: 1 } } else { { b: 2 } }).nope
        "#,
        "t",
    )
    .expect("open");
    assert_eq!(missing_field_record(&doc, "u"), "record");
    assert_eq!(missing_field_record(&doc, "m"), "record");
}

#[test]
fn a_record_read_out_of_a_typed_slot_keeps_its_value() {
    // The declared type only words the error: the element is the same
    // untagged literal, equal to one written anywhere, printed the same,
    // and filling a slot of an unrelated named type as before.
    let doc = open_strict(
        r#"
        type Row { name: utf8 }
        type Other { name: utf8 }
        @document type D {
          rows: list<Row>
          first: Other
          same: bool
          others: list<Other>
        }
        rows = [{ name: "a" }]
        first = at(rows, 0)
        same = at(rows, 0) == { name: "a" }
        others = rows
        "#,
    );
    let first = get_value(&doc, "first");
    assert!(
        matches!(&first, Value::Record { ty, .. } if ty.is_empty()),
        "{first:?}"
    );
    assert_eq!(get_value(&doc, "same"), Value::Bool(true));
    // Printed as the literal it was written as, with no type name.
    let literal = Value::record(
        Vec::new(),
        std::collections::BTreeMap::from([("name".to_string(), Value::Utf8("a".into()))]),
    );
    assert_eq!(first, literal);
    assert_eq!(first.to_string(), literal.to_string());
}

/// The message of the error reading root field `field` raises.
fn read_error(doc: &Document, field: &str) -> String {
    doc.field(field).unwrap().value().unwrap_err().to_string()
}

#[test]
fn argument_type_error_names_the_declared_type_of_a_record() {
    let doc = open_typed_slots(
        "a: utf8  d: utf8  i: utf8  w: utf8  p: utf8",
        r#"
        interface Sized { width: i64 }
        interface Named { name: i64 }
        fn f(n: utf8) -> utf8 n
        fn sz(s: Sized) -> utf8 "ok"
        fn nm(s: Named) -> utf8 "ok"
        fn via(r: Row) -> utf8 f(r)
        a = f(at(rows, 0))
        d = f(cfg.db)
        i = sz(head(rows))
        w = nm(head(rows))
        p = via(at(rows, 0))
        "#,
    );
    assert_eq!(
        read_error(&doc, "a"),
        "argument 1 ('n') of 'f' expects utf8, got record of type 'Row'"
    );
    assert_eq!(
        read_error(&doc, "d"),
        "argument 1 ('n') of 'f' expects utf8, got record of type 'Db'"
    );
    assert_eq!(
        read_error(&doc, "i"),
        "argument 1 ('s') of 'sz' expects Sized, got record of type 'Row' without field 'width'"
    );
    assert_eq!(
        read_error(&doc, "w"),
        "argument 1 ('s') of 'nm' expects Named, got record of type 'Row' whose field 'name' \
         is utf8, not i64"
    );
    // A parameter's annotation names the record it passes on.
    assert_eq!(
        read_error(&doc, "p"),
        "argument 1 ('n') of 'f' expects utf8, got record of type 'Row'"
    );
    // The error keeps its kind and its span on the argument.
    let err = doc.field("a").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ArgumentType { .. }), "{err:?}");
}

#[test]
fn return_type_error_names_the_declared_type_of_a_record() {
    let doc = open_typed_slots(
        "r: utf8  c: utf8  l: utf8",
        r#"
        fn g(r: Row) -> utf8 r
        fn h() -> utf8 cfg.db
        fn k(r: Row) -> utf8 { let x = r.inner; x }
        r = g(at(rows, 0))
        c = h()
        l = k(at(rows, 0))
        "#,
    );
    assert_eq!(
        read_error(&doc, "r"),
        "'g' declared -> utf8 but returned record of type 'Row'"
    );
    assert_eq!(
        read_error(&doc, "c"),
        "'h' declared -> utf8 but returned record of type 'Db'"
    );
    assert_eq!(
        read_error(&doc, "l"),
        "'k' declared -> utf8 but returned record of type 'Db'"
    );
    let err = doc.field("r").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ReturnType { .. }), "{err:?}");
}

#[test]
fn field_type_error_names_the_declared_type_of_a_record() {
    let doc = Document::open(
        r#"
        type Row { name: utf8 }
        @block("svc") type Svc { @inline(0) id: identifier  label: utf8 }
        @document type D {
          rows: list<Row>
          label: utf8
          @children("svc") svcs: list<Svc>
        }
        rows = [{ name: "a" }]
        label = at(rows, 0)
        svc s { label = head(rows) }
        "#,
        "t",
    )
    .expect("open");
    let messages: Vec<String> = doc.schema_errors().iter().map(|e| e.to_string()).collect();
    assert_eq!(
        messages,
        [
            "field 'label' declared as utf8 but value is record of type 'Row'",
            "field 'label' declared as utf8 but value is record of type 'Row'",
        ]
    );
}

#[test]
fn type_errors_on_an_undeclared_record_still_say_record() {
    // Nothing declares the literal, or only a value class does: `record`.
    let doc = open_std(
        r#"
        fn f(n: utf8) -> utf8 n
        fn g() -> utf8 ({ a: 1 })
        fn q(x: record) -> utf8 f(x)
        fn mf(x: any) -> utf8 x.nope
        a = f({ name: "a" })
        r = g()
        c = q({ name: "a" })
        m = mf({ name: "a" })
        "#,
    );
    assert_eq!(
        read_error(&doc, "a"),
        "argument 1 ('n') of 'f' expects utf8, got record"
    );
    assert_eq!(
        read_error(&doc, "r"),
        "'g' declared -> utf8 but returned record"
    );
    assert_eq!(
        read_error(&doc, "c"),
        "argument 1 ('n') of 'f' expects utf8, got record"
    );
    assert_eq!(missing_field_record(&doc, "m"), "record");
}

#[test]
fn type_errors_on_a_tagged_record_name_its_own_type() {
    let doc = Document::open(
        r#"
        type Row { name: utf8 }
        @block("svc") type Svc { @inline(0) id: identifier  port: i64 }
        @document type D {
          @children("svc") svcs: list<Svc>
          a: utf8
          r: utf8
        }
        svc web { port = 1 }
        fn f(n: utf8) -> utf8 n
        fn g(s: Row) -> utf8 at(svcs, 0)
        a = f(at(svcs, 0))
        r = g({ name: "x" })
        "#,
        "t",
    )
    .expect("open");
    assert_eq!(
        read_error(&doc, "a"),
        "argument 1 ('n') of 'f' expects utf8, got Svc"
    );
    assert_eq!(
        read_error(&doc, "r"),
        "'g' declared -> utf8 but returned Svc"
    );
}

#[test]
fn callback_argument_error_names_the_declared_element_type() {
    // Every builtin that hands its callback an element of its first
    // argument names the element type that argument declares.
    let builtins = [
        "map", "filter", "any", "all", "find", "sort_by", "max_by", "min_by", "group_by",
    ];
    let fields: String = builtins
        .iter()
        .map(|b| format!("{b}_r: list<utf8>  "))
        .collect();
    let root: String = builtins
        .iter()
        .map(|b| format!("{b}_r = {b}(rows, fn(n: utf8) -> utf8 n)\n"))
        .collect();
    let doc = open_typed_slots(&fields, &root);
    for b in builtins {
        assert_eq!(
            read_error(&doc, &format!("{b}_r")),
            "argument 1 ('n') of fn literal expects utf8, got record of type 'Row'",
            "{b}"
        );
        let err = doc.field(&format!("{b}_r")).unwrap().value().unwrap_err();
        assert!(
            matches!(err, EvalError::ArgumentType { .. }),
            "{b}: {err:?}"
        );
    }
}

#[test]
fn callback_argument_error_names_a_list_literal_element_by_its_own_expression() {
    let doc = open_typed_slots(
        "l: list<utf8>  u: list<utf8>",
        r#"
        l = map([1, at(rows, 0)], fn(n: i64) -> utf8 "x")
        u = map([{ name: "z" }], fn(n: utf8) -> utf8 n)
        "#,
    );
    assert_eq!(
        read_error(&doc, "l"),
        "argument 1 ('n') of fn literal expects i64, got record of type 'Row'"
    );
    // Nothing declares the literal element.
    assert_eq!(
        read_error(&doc, "u"),
        "argument 1 ('n') of fn literal expects utf8, got record"
    );
}

#[test]
fn fold_callback_names_the_accumulator_and_the_element_apart() {
    let doc = open_typed_slots(
        "e: i64  a: utf8  later: utf8  rows2: list<Row>",
        r#"
        rows2 = [{ name: "a", inner: { host: "h" } }, { name: "b", inner: { host: "h" } }]
        e = fold(rows, 0, fn(acc: i64, n: utf8) -> i64 acc)
        a = fold([1], cfg.db, fn(acc: utf8, n: i64) -> utf8 acc)
        later = fold(rows2, "s", fn(acc: utf8, n: Row) -> Row n)
        "#,
    );
    // The element comes from the list argument.
    assert_eq!(
        read_error(&doc, "e"),
        "argument 2 ('n') of fn literal expects utf8, got record of type 'Row'"
    );
    // The first accumulator is the initial value.
    assert_eq!(
        read_error(&doc, "a"),
        "argument 1 ('acc') of fn literal expects utf8, got record of type 'Db'"
    );
    // Later accumulators are what the callback declared it returns.
    assert_eq!(
        read_error(&doc, "later"),
        "argument 1 ('acc') of fn literal expects utf8, got record of type 'Row'"
    );
}

#[test]
fn callback_argument_error_on_an_undeclared_or_tagged_record_is_unchanged() {
    let doc = Document::open(
        r#"
        @block("svc") type Svc { @inline(0) id: identifier  port: i64 }
        @document type D {
          @children("svc") svcs: list<Svc>
          t: list<utf8>
          u: list<utf8>
          v: list<utf8>
        }
        svc web { port = 1 }
        fn pass(xs: list<any>) -> list<any> xs
        t = map(svcs, fn(n: utf8) -> utf8 n)
        u = map(pass([{ a: 1 }]), fn(n: utf8) -> utf8 n)
        v = map([{ a: 1 }], fn(n: any) -> utf8 n)
        "#,
        "t",
    )
    .expect("open");
    assert_eq!(
        read_error(&doc, "t"),
        "argument 1 ('n') of fn literal expects utf8, got Svc"
    );
    // A value class names no type.
    assert_eq!(
        read_error(&doc, "u"),
        "argument 1 ('n') of fn literal expects utf8, got record"
    );
    assert_eq!(
        read_error(&doc, "v"),
        "fn literal declared -> utf8 but returned record"
    );
}

#[test]
fn refused_list_names_the_declared_type_of_its_record_element() {
    let doc = open_typed_slots(
        "a: utf8  l: utf8  n: utf8  r: list<utf8>  b: utf8  t: utf8",
        r#"
        fn f(n: list<utf8>) -> utf8 "x"
        fn h(n: list<list<utf8>>) -> utf8 "x"
        fn g(r: list<Row>) -> list<utf8> r
        a = f(rows)
        l = f(["x", at(rows, 0)])
        n = h([rows])
        r = g(rows)
        b = f([{ name: "z" }])
        t = f(cfg.dbs)
        "#,
    );
    assert_eq!(
        read_error(&doc, "a"),
        "argument 1 ('n') of 'f' expects list<utf8>, got a list whose element [0] is \
         record of type 'Row'"
    );
    // A list literal's element is named by its own expression.
    assert_eq!(
        read_error(&doc, "l"),
        "argument 1 ('n') of 'f' expects list<utf8>, got a list whose element [1] is \
         record of type 'Row'"
    );
    assert_eq!(
        read_error(&doc, "n"),
        "argument 1 ('n') of 'h' expects list<list<utf8>>, got a list whose element [0] \
         is a list whose element [0] is record of type 'Row'"
    );
    assert_eq!(
        read_error(&doc, "r"),
        "'g' declared -> list<utf8> but returned a list whose element [0] is record of \
         type 'Row'"
    );
    // Nothing declares the literal: `record`.
    assert_eq!(
        read_error(&doc, "b"),
        "argument 1 ('n') of 'f' expects list<utf8>, got a list whose element [0] is record"
    );
    assert_eq!(
        read_error(&doc, "t"),
        "argument 1 ('n') of 'f' expects list<utf8>, got a list whose element [0] is \
         record of type 'Db'"
    );
    let err = doc.field("a").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ArgumentType { .. }), "{err:?}");
    let err = doc.field("r").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ReturnType { .. }), "{err:?}");
}

#[test]
fn refused_list_of_tagged_records_names_its_own_type() {
    let doc = Document::open(
        r#"
        @block("svc") type Svc { @inline(0) id: identifier  port: i64 }
        @document type D {
          @children("svc") svcs: list<Svc>
          a: utf8
        }
        svc web { port = 1 }
        fn f(n: list<utf8>) -> utf8 "x"
        a = f(svcs)
        "#,
        "t",
    )
    .expect("open");
    assert_eq!(
        read_error(&doc, "a"),
        "argument 1 ('n') of 'f' expects list<utf8>, got a list whose element [0] is Svc"
    );
}

/// A document whose root fields and one block field each hold a list
/// against a list type: some refused for an element, some accepted.
fn open_list_fields() -> Document {
    Document::open(
        r#"
        type Row { name: utf8 }
        @block("svc") type Svc { @inline(0) id: identifier  port: i64 }
        @block("holder") type Holder { @inline(0) id: identifier  items: list<utf8> }
        @document type D {
          rows: list<Row>
          out: list<utf8>
          nums: list<utf8>
          tagged: list<utf8>
          nested: list<list<utf8>>
          lit: list<utf8>
          small: list<u8>
          empty: list<utf8>
          ok: list<utf8>
          @children("svc") svcs: list<Svc>
          @children("holder") holders: list<Holder>
        }
        rows = [{ name: "a" }]
        svc web { port = 1 }
        out = rows
        nums = ["a", 1]
        tagged = svcs
        nested = [rows]
        lit = [{ name: "b" }]
        small = [1, 300]
        empty = []
        ok = ["a", none]
        holder h { items = rows }
        "#,
        "t",
    )
    .expect("open")
}

#[test]
fn field_type_error_names_the_bad_element_of_a_list() {
    let doc = open_list_fields();
    let messages: Vec<String> = doc.schema_errors().iter().map(|e| e.to_string()).collect();
    assert_eq!(
        messages,
        [
            "field 'out' declared as list<utf8> but value is a list whose element [0] is \
             record of type 'Row'",
            "field 'nums' declared as list<utf8> but value is a list whose element [1] is i64",
            // A block names its own schema.
            "field 'tagged' declared as list<utf8> but value is a list whose element [0] is Svc",
            "field 'nested' declared as list<list<utf8>> but value is a list whose element [0] \
             is a list whose element [0] is record of type 'Row'",
            // Nothing declares the literal: `record`.
            "field 'lit' declared as list<utf8> but value is a list whose element [0] is record",
            // A number that does not fit keeps its own wording.
            "field 'small' declared as list<u8> but element [1] holds 300, which is out of \
             range for u8",
            "field 'items' declared as list<utf8> but value is a list whose element [0] is \
             record of type 'Row'",
        ]
    );
    for error in doc.schema_errors() {
        assert!(
            matches!(
                error,
                EvalError::SchemaViolation {
                    kind: crate::diagnostics::SchemaViolationKind::FieldTypeMismatch,
                    ..
                }
            ),
            "{error:?}"
        );
    }
}

#[test]
fn list_field_element_errors_agree_between_strict_and_lazy_paths() {
    let doc = open_list_fields();
    let strict: Vec<String> = doc.schema_errors().iter().map(|e| e.to_string()).collect();
    // A block's own lazy schema check words its field as the strict walk does.
    let holder = doc.block("holder").unwrap();
    let lazy: Vec<String> = holder
        .schema_errors()
        .iter()
        .map(|e| e.to_string())
        .collect();
    assert_eq!(lazy.len(), 1, "{lazy:?}");
    assert!(strict.contains(&lazy[0]), "{lazy:?} not in {strict:?}");
    // A root field read lazily fails only for a number that does not fit,
    // with the strict walk's message.
    let read = doc.field("small").unwrap().value().unwrap_err().to_string();
    assert!(strict.contains(&read), "{read} not in {strict:?}");
    for name in ["out", "nums", "tagged", "nested", "lit", "empty", "ok"] {
        assert!(doc.field(name).unwrap().value().is_ok(), "{name}");
    }
}

// ─── member access through `&T` references ───────────────────────

/// A three-service chain: `web` points at `api`, `api` at `db`, and `db`
/// carries a nested `tls` block. Each test adds its own `@document`
/// fields and root items.
fn open_service_chain(doc_fields: &str, root: &str) -> Document {
    open_strict(&format!(
        r#"
        @block("tls") type Tls {{ cert: utf8 }}
        @block("service") type Service {{
          @inline(0) id: identifier
          host: utf8
          upstream: &Service?
          @child("tls") tls: Tls?
        }}
        @document type D {{
          @children("service") services: list<Service>
          {doc_fields}
        }}
        service db  {{ host = "db.local"  tls {{ cert = "db.pem" }} }}
        service api {{ host = "api.local"  upstream = services.db }}
        service web {{ host = "web.local"  upstream = services.api }}
        {root}
        "#
    ))
}

#[test]
fn member_access_follows_a_reference_to_a_block() {
    let doc = open_service_chain(
        "h: utf8  own: utf8",
        r#"
        h = services.web.upstream.host
        own = services.web.host
        "#,
    );
    assert_eq!(get_value(&doc, "h"), Value::Utf8("api.local".into()));
    // The block's own fields still win over anything behind it.
    assert_eq!(get_value(&doc, "own"), Value::Utf8("web.local".into()));
}

#[test]
fn member_access_follows_a_reference_through_self() {
    let doc = open_strict(
        r#"
        @block("service") type Service {
          @inline(0) id: identifier
          host: utf8
          upstream: &Service?
          upstream_host: utf8?
        }
        @document type D { @children("service") services: list<Service> }
        service db  { host = "db.local" }
        service api {
          host = "api.local"
          upstream = services.db
          upstream_host = self.upstream.host
        }
        "#,
    );
    assert_eq!(
        get_value(&doc, "services.api.upstream_host"),
        Value::Utf8("db.local".into())
    );
}

#[test]
fn member_access_chains_references() {
    let doc = open_service_chain("hh: utf8", "hh = services.web.upstream.upstream.host");
    assert_eq!(get_value(&doc, "hh"), Value::Utf8("db.local".into()));
}

#[test]
fn member_access_follows_a_reference_into_a_nested_block() {
    let doc = open_service_chain("cert: utf8", "cert = services.api.upstream.tls.cert");
    assert_eq!(get_value(&doc, "cert"), Value::Utf8("db.pem".into()));
}

#[test]
fn get_follows_references() {
    let doc = open_service_chain("", "");
    assert_eq!(
        get_value(&doc, "services.web.upstream.host"),
        Value::Utf8("api.local".into())
    );
    assert_eq!(
        get_value(&doc, "services.web.upstream.upstream.tls.cert"),
        Value::Utf8("db.pem".into())
    );
    // The reference itself still reads back as the path it names.
    assert!(matches!(
        get_value(&doc, "services.web.upstream"),
        Value::DataPath { ref kind, .. } if kind == "block"
    ));
    assert!(doc.get("services.web.upstream.nope").is_none());
}

#[test]
fn member_access_follows_a_reference_held_as_a_value() {
    // Through a local, and out of the record a block reifies to.
    let doc = open_service_chain(
        "l: utf8  r: utf8",
        r#"
        l = { let u = services.web.upstream; u.upstream.host }
        r = at([services.web], 0).upstream.host
        "#,
    );
    assert_eq!(get_value(&doc, "l"), Value::Utf8("db.local".into()));
    assert_eq!(get_value(&doc, "r"), Value::Utf8("api.local".into()));
}

#[test]
fn member_access_through_a_dangling_reference_names_it() {
    let doc = open_strict(
        r#"
        @block("service") type Service {
          @inline(0) id: identifier
          host: utf8
          upstream: &Service?
        }
        @document type D { @children("service") services: list<Service>  h: utf8 }
        service web { host = "web.local"  upstream = services.ghost }
        h = services.web.upstream.host
        "#,
    );
    let err = doc.field("h").unwrap().value().unwrap_err();
    assert!(
        matches!(&err, EvalError::UnresolvedReference { path, .. } if path == "services.ghost"),
        "{err:?}"
    );
    assert!(
        doc.get("services.web.upstream.host")
            .unwrap()
            .value()
            .is_err()
    );
}

#[test]
fn member_access_through_a_looping_reference_terminates() {
    let doc = open_strict(
        r#"
        @block("service") type Service {
          @inline(0) id: identifier
          host: utf8
          upstream: &Service?
        }
        @document type D { @children("service") services: list<Service>  h: utf8 }
        service a { host = "a"  upstream = self.upstream.upstream }
        h = services.a.upstream.host
        "#,
    );
    let err = doc.field("h").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::Cycle { .. }), "{err:?}");
    assert!(
        doc.get("services.a.upstream.host")
            .unwrap()
            .value()
            .is_err()
    );
}

#[test]
fn member_access_on_a_declaration_reference_is_unchanged() {
    // A `&T` naming a type is a handle to the declaration, not a block:
    // it is not followed.
    let doc = open_strict(
        r#"
        type Row { score: i64 }
        @block("probe") type Probe { @inline(0) id: identifier  target: &Row }
        @document type D { @children("probe") probes: list<Probe>  s: utf8 }
        probe p { target = Row }
        s = probes.p.target.score
        "#,
    );
    let err = doc.field("s").unwrap().value().unwrap_err();
    assert!(
        matches!(&err, EvalError::UnresolvedReference { path, .. } if path == "probes.p.target.score"),
        "{err:?}"
    );
    assert!(doc.get("probes.p.target.score").is_none());
}

// ─── member access on any expression's value ─────────────────────

#[test]
fn member_access_reads_a_call_result() {
    let doc = open_std(
        r#"
        let rows = [{ name: "a" }, { name: "b" }]
        x = at(rows, 1).name
        "#,
    );
    assert_eq!(get_value(&doc, "x"), Value::Utf8("b".into()));
}

#[test]
fn member_access_reads_paren_if_block_match_and_literal_receivers() {
    let doc = open_std(
        r#"
        let rows = [{ name: "a" }, { name: "b" }]
        p = (at(rows, 0)).name
        i = (if len(rows) > 1 { at(rows, 1) } else { at(rows, 0) }).name
        b = { let r = at(rows, 0); r }.name
        m = (match 2 { 2 => { name: "two" }, _ => { name: "other" } }).name
        r = { name: "lit", inner: { zone: "z" } }.inner.zone
        "#,
    );
    assert_eq!(get_value(&doc, "p"), Value::Utf8("a".into()));
    assert_eq!(get_value(&doc, "i"), Value::Utf8("b".into()));
    assert_eq!(get_value(&doc, "b"), Value::Utf8("a".into()));
    assert_eq!(get_value(&doc, "m"), Value::Utf8("two".into()));
    assert_eq!(get_value(&doc, "r"), Value::Utf8("z".into()));
}

#[test]
fn member_access_reads_a_block_reified_by_an_expression() {
    let doc = open_service_chain(
        "p: utf8",
        "p = (if true { services.db } else { services.web }).host",
    );
    assert_eq!(get_value(&doc, "p"), Value::Utf8("db.local".into()));
}

#[test]
fn member_then_call_calls_a_function_valued_field() {
    // `f(x).g(y)` is `(f(x).g)(y)`.
    let doc = open(
        r#"
        type Ops { scale: fn(i64) -> i64 }
        fn ops(k: i64) -> Ops { { scale: fn(x: i64) -> i64 x * k } }
        x = ops(3).scale(7)
        "#,
    );
    assert_eq!(get_value(&doc, "x"), Value::I64(21));
}

#[test]
fn member_access_on_a_call_result_missing_a_field_names_the_record() {
    let doc = open_std(
        r#"
        let rows = [{ name: "a" }]
        h = at(rows, 0).nope
        "#,
    );
    let err = doc.field("h").unwrap().value().unwrap_err();
    assert!(
        matches!(&err, EvalError::NoSuchField { path, field, .. }
            if path == "at(rows, 0).nope" && field == "nope"),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        "unresolved reference 'at(rows, 0).nope': record has no field 'nope'"
    );
}

#[test]
fn member_access_on_a_non_record_value_names_its_type() {
    let doc = open(
        r#"
        n = (1 + 2).name
        l = [1, 2].name
        s = "abc".len
        "#,
    );
    for (field, ty) in [("n", "i64"), ("l", "list"), ("s", "utf8")] {
        let err = doc.field(field).unwrap().value().unwrap_err();
        let want = format!("value of type '{ty}'");
        assert!(
            matches!(&err, EvalError::NoSuchField { record, .. } if *record == want),
            "{field}: {err:?}"
        );
    }
}

// ─── declaration checks inside lazily imported files ──────────────

/// Every import failure the two check walks report, deduplicated the way
/// `wcl check --eval` sees them: the schema pass's, then the forced
/// walk's (which leaves out what the schema pass reported).
fn lazy_import_failures(doc: &Document) -> Vec<EvalError> {
    doc.schema_diagnostics()
        .into_iter()
        .chain(doc.eval_diagnostics())
        .map(|(error, _)| error)
        .filter(|error| matches!(error, EvalError::ImportFailed { .. }))
        .collect()
}

/// The sole import failure `doc`'s checks report, as (message, file the
/// error renders against, the text its span covers).
fn sole_lazy_failure(doc: &Document) -> (String, String, String) {
    let failures = lazy_import_failures(doc);
    assert_eq!(failures.len(), 1, "reported once: {failures:#?}");
    let EvalError::ImportFailed { message, span, .. } = &failures[0] else {
        unreachable!("filtered to import failures")
    };
    let source = failures[0]
        .origin()
        .expect("an import failure names its file");
    let text = source.inner();
    let (start, len) = (span.offset(), span.len());
    (
        message.clone(),
        source.name().to_string(),
        text[start..start + len].to_string(),
    )
}

/// A schemaless block that splices `frag.wcl` in.
const SPLICES_FRAG: &str = "@schemaless outer {\n  import <frag.wcl>\n}\n";

#[test]
fn unknown_field_type_in_a_lazy_import_is_reported_when_it_loads() {
    let doc = open_with_libs(SPLICES_FRAG, &[("frag.wcl", "type T { x: bogus }\n")]);
    let (msg, file, at) = sole_lazy_failure(&doc);
    assert_eq!(msg, "unknown type 'bogus'");
    // Rendered against the fragment's text and span, not the root's.
    assert_eq!(file, "<wcl-system>/frag.wcl");
    assert_eq!(at, "bogus");
}

#[test]
fn unknown_signature_type_in_a_lazy_import_is_reported() {
    let doc = open_with_libs(
        SPLICES_FRAG,
        &[("frag.wcl", "let f = fn(x: Missing) -> i32 1\n")],
    );
    let (msg, file, at) = sole_lazy_failure(&doc);
    assert_eq!(msg, "unknown type 'Missing'");
    assert_eq!(file, "<wcl-system>/frag.wcl");
    assert_eq!(at, "Missing");
}

#[test]
fn unknown_extends_parent_in_a_lazy_import_is_reported() {
    let doc = open_with_libs(SPLICES_FRAG, &[("frag.wcl", "type T extends Nowhere {}\n")]);
    let (msg, file, _) = sole_lazy_failure(&doc);
    assert_eq!(msg, "unknown extends target 'Nowhere' in 'T'");
    assert_eq!(file, "<wcl-system>/frag.wcl");
}

#[test]
fn the_other_declaration_rules_reach_lazy_imports() {
    let cases: &[(&str, &str)] = &[
        (
            "interface I { n: i32 }\ntype T { i: I }\n",
            "interface 'I' must be used through a reference (`&I`)",
        ),
        (
            "union U { A none A none }\n",
            "duplicate variant 'A' in union 'U'",
        ),
        (
            "symbol_set S { a a }\n",
            "duplicate symbol 'a' in symbol_set 'S'",
        ),
        ("type T extends T {}\n", "'T' cannot extend itself"),
    ];
    for (frag, want) in cases {
        let doc = open_with_libs(SPLICES_FRAG, &[("frag.wcl", frag)]);
        let (msg, file, _) = sole_lazy_failure(&doc);
        assert_eq!(&msg, want, "for {frag:?}");
        assert_eq!(file, "<wcl-system>/frag.wcl", "for {frag:?}");
    }
}

#[test]
fn a_lazy_import_conflicting_with_a_root_ancestor_is_reported() {
    let doc = open_with_libs(
        &format!("type Animal {{ name: utf8 }}\n{SPLICES_FRAG}"),
        &[("frag.wcl", "type Dog extends Animal { name: i32 }\n")],
    );
    let (msg, file, at) = sole_lazy_failure(&doc);
    assert_eq!(
        msg,
        "conflicting type for field 'name' in 'Dog' (across extends); \
         'Animal' in t declares it as utf8"
    );
    assert_eq!(file, "<wcl-system>/frag.wcl");
    assert_eq!(at, "name: i32");
}

#[test]
fn a_lazy_import_may_name_a_type_the_root_declares() {
    let doc = open_with_libs(
        &format!("type Port {{ n: u16 }}\n{SPLICES_FRAG}"),
        &[(
            "frag.wcl",
            "type Service { port: Port }\ntype Web extends Port {}\nloaded = true\n",
        )],
    );
    assert!(
        lazy_import_failures(&doc).is_empty(),
        "{:#?}",
        lazy_import_failures(&doc)
    );
    assert!(doc.eval_errors().is_empty(), "{:#?}", doc.eval_errors());
    assert!(doc.block("outer").unwrap().field("loaded").is_some());
}

#[test]
fn a_lazy_import_may_name_its_own_and_its_imports_declarations() {
    let doc = open_with_libs(
        SPLICES_FRAG,
        &[
            (
                "frag.wcl",
                "import <ports.wcl>\ntype Service { port: Port  peer: Peer }\ntype Peer { host: utf8 }\nloaded = true\n",
            ),
            ("ports.wcl", "namespace net\ntype Port { n: u16 }\n"),
        ],
    );
    assert!(
        lazy_import_failures(&doc).is_empty(),
        "{:#?}",
        lazy_import_failures(&doc)
    );
    assert!(doc.block("outer").unwrap().field("loaded").is_some());
}

#[test]
fn a_lazy_import_failure_is_reported_once() {
    // Two blocks splice the same broken file, and a field in each reads a
    // name that resolution has to look for past the failed import.
    let doc = open_with_libs(
        "@schemaless a {\n  import <frag.wcl>\n  x = missing\n}\n\
         @schemaless b {\n  import <frag.wcl>\n  y = gone\n}\n",
        &[("frag.wcl", "type T { x: bogus }\n")],
    );
    let (msg, ..) = sole_lazy_failure(&doc);
    assert_eq!(msg, "unknown type 'bogus'");
}

#[test]
fn the_schema_walk_reports_a_lazy_import_it_loads() {
    let doc = open_with_libs(
        "@document type Root { @child(\"svc\") svc: Svc }\n\
         @block(\"svc\") type Svc { port: u16? }\n\
         svc {\n  import <frag.wcl>\n}\n",
        &[("frag.wcl", "type T { x: bogus }\n")],
    );
    let failures: Vec<_> = doc
        .schema_errors()
        .into_iter()
        .filter(|e| matches!(e, EvalError::ImportFailed { .. }))
        .collect();
    assert_eq!(failures.len(), 1, "{failures:#?}");
    // The forced walk leaves out what the schema walk already reported.
    assert!(
        doc.eval_errors()
            .iter()
            .all(|e| !matches!(e, EvalError::ImportFailed { .. })),
        "{:#?}",
        doc.eval_errors()
    );
}

#[test]
fn a_name_looked_up_past_a_failed_lazy_import_fails_with_it() {
    let doc = open_with_libs(
        "@schemaless outer {\n  import <frag.wcl>\n  own = 1\n  x = missing\n  y = own\n}\n\
         @schemaless outside = outer.port\n",
        &[("frag.wcl", "type T { x: bogus }\nport = 80\n")],
    );
    let outer = doc.block("outer").unwrap();
    // A name the block binds itself does not need the import.
    assert_eq!(outer.field("y").unwrap().value().unwrap(), &Value::I64(1));
    // A name it does not bind might have been in the import.
    let err = outer.field("x").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ImportFailed { .. }), "{err:?}");
    // So might a member read from outside the block.
    let err = doc.field("outside").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ImportFailed { .. }), "{err:?}");
    // The views leave the failed file's items out and say why.
    assert!(outer.field("port").is_none());
    assert_eq!(outer.import_errors().len(), 1);
}

#[test]
fn try_catches_a_failed_lazy_import() {
    let doc = open_with_libs(
        "@schemaless outer {\n  import <frag.wcl>\n  x = try missing catch e => e\n}\n",
        &[("frag.wcl", "type T { x: bogus }\n")],
    );
    let outer = doc.block("outer").unwrap();
    let Value::Utf8(caught) = outer.field("x").unwrap().value().unwrap() else {
        panic!("try binds the message")
    };
    assert!(
        caught.contains("failed to import 'frag.wcl': unknown type 'bogus'"),
        "{caught}"
    );
}

/// Connection schema shared by the operand-resolution tests below.
const SHAPES: &str = "symbol_set Kind { default }\n\
    connection Edge: Shape -> Shape : Kind\n\
    @block(\"shape\") type Shape { id: identifier }\n\
    @block(\"group\") type Group {\n  @children(\"shape\") shapes: list<Shape>\n  @connections(Edge) edges: list<Edge>\n}\n";

#[test]
fn a_root_connection_operand_past_a_failed_lazy_import_fails_with_it() {
    let doc = open_with_libs(
        &format!(
            "{SHAPES}@document type Site {{\n  @children(\"group\") groups: list<Group>\n  @connections(Edge) edges: list<Edge>\n}}\n\
             group {{\n  shape {{ id = a }}\n  import <frag.wcl>\n}}\n\
             a -> b\n"
        ),
        &[("frag.wcl", "type T { x: bogus }\nshape { id = b }\n")],
    );
    let err = doc.get("edges").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ImportFailed { .. }), "{err:?}");
}

#[test]
fn a_block_connection_operand_past_a_failed_lazy_import_fails_with_it() {
    let doc = open_with_libs(
        &format!(
            "{SHAPES}@document type Site {{ @children(\"group\") groups: list<Group> }}\n\
             group {{\n  shape {{ id = a }}\n  import <frag.wcl>\n  a -> b\n}}\n"
        ),
        &[("frag.wcl", "type T { x: bogus }\nshape { id = b }\n")],
    );
    let group = doc.block("group").unwrap();
    let err = group.typed_field("edges").unwrap().value().unwrap_err();
    assert!(matches!(err, EvalError::ImportFailed { .. }), "{err:?}");
}

#[test]
fn a_missing_lazy_import_renders_against_the_importing_file() {
    let doc = open_with_libs("@schemaless outer {\n  import <nope.wcl>\n}\n", &[]);
    let (_, file, at) = sole_lazy_failure(&doc);
    assert_eq!(file, "t");
    assert_eq!(at, "nope.wcl");
}

// ─── @declares_kind: base, labels and value types ─────────────────────

const DECLARES_KIND_BASE_SRC: &str = r#"
@document("d") type D {
  @children("maker") makers: list<Maker>
  @children("screen") screens: list<Screen>
}
interface Placed { id: identifier?  x: f64?  size: f64? }
@block("maker") @declares_kind(name = 0, params = "slots", base = "Placed")
type Maker {
  @inline(0) name: identifier
  @children("slot") slots: list<Slot>
}
@block("slot") type Slot { @inline(0) name: identifier  @schemaless default: utf8? }
@block("dot") type Dot extends Placed {}
connection Link: &Placed -> &Placed : LinkKind
symbol_set LinkKind { plain }
@block("screen") type Screen {
  @inline(0) name: identifier
  @children(Placed) children: list<Placed>
  @connections(Link) links: list<Link>
}
maker panel {
  @inline(0) slot title: utf8
  @inline(1) slot note: utf8 = "n"
  slot size: utf8 = "big"
  slot count: i64 = 0
}
"#;

fn base_errors(body: &str) -> Vec<String> {
    let src = format!("{DECLARES_KIND_BASE_SRC}\nscreen s {{\n{body}\n}}\n");
    declares_kind_doc(&src)
        .schema_errors()
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn a_declared_kind_extends_the_contract_base() {
    let doc = declares_kind_doc(DECLARES_KIND_BASE_SRC);
    let schema = doc.block_schema("panel").expect("derived");
    assert!(schema.is_descendant_of("Placed"));
    let size = schema.effective_field("size").expect("size");
    assert_eq!(size.type_ref().to_string(), "utf8", "the param wins");
    assert_eq!(
        base_errors("panel \"T\" { id = a  x = 1.0  size = \"s\" }\ndot { id = b }\na -> b"),
        Vec::<String>::new()
    );
}

#[test]
fn an_inline_param_takes_a_label() {
    assert_eq!(base_errors("panel \"T\" \"N\""), Vec::<String>::new());
    let missing = base_errors("panel { note = \"n\" }");
    assert!(
        missing[0].contains("missing required field 'title'"),
        "{missing:?}"
    );
    let extra = base_errors("panel \"T\" \"N\" \"X\"");
    assert!(
        extra[0].contains("has 3 labels, but its params take 2"),
        "{extra:?}"
    );
}

#[test]
fn a_param_value_is_checked_against_its_type() {
    let errs = base_errors("panel \"T\" { count = \"many\" }");
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(errs[0].contains("count"), "{errs:?}");
}

#[test]
fn a_for_without_a_host_says_so() {
    let errs = base_errors("for a in [1] { dot }");
    assert!(
        errs[0].contains("'for' has no meaning in this document"),
        "{errs:?}"
    );
}

#[test]
fn a_block_on_the_line_of_another_is_named() {
    let errors = base_errors("panel \"T\" \"N\" dot { id = b }");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("`dot` on the line of `panel` is one more label of it, not a block"),
        "{errors:?}"
    );
}

#[test]
fn a_let_in_an_expanded_body_sees_the_names_bound_there() {
    let doc = Document::open(
        r#"
@block("for") @schemaless @contextual
type Loop {}
for n in [1, 2] {
  let twice = n * 2
  item { value = twice }
}
"#,
        "t.wcl",
    )
    .expect("opens");
    let body = doc.blocks().next().expect("loop");
    let sets = [1_i64, 2]
        .map(|n| std::sync::Arc::new(vec![("n".to_string(), Value::I64(n))]))
        .to_vec();
    let values: Vec<Value> = body
        .expand_bodies(&body, sets)
        .iter()
        .flatten()
        .map(|b| {
            b.field("value")
                .expect("value")
                .value()
                .expect("evaluates")
                .clone()
        })
        .collect();
    assert_eq!(values, [Value::I64(2), Value::I64(4)]);
}
