//! `textDocument/completion` handler. The cursor's preceding byte
//! decides which catalogue to propose:
//!
//!   - `@` → decorators declared in the document, filtered to the target
//!   - `:` (in type-ref position) → every declared type/union + builtin types
//!   - `&` → same list as `:`
//!   - anything else (manual invoke / identifier letter) → locals in the
//!     enclosing scope, then top-level fields, then registered builtins.

use std::collections::HashSet;

use tower_lsp_server::ls_types::{CompletionItem, CompletionItemKind};
use wcl_lang::{DeclName, Document, SymbolKind, parse_for_edit, parse_for_edit_recovering};

use crate::ctx::Ctx;
use crate::resolve::preceding_non_ws;
use crate::walk;

/// Push a completion item, skipping it when a same-`label` item was
/// already proposed. Centralises the `seen`-set dedup + the
/// `CompletionItem { .. ..Default }` literal repeated by every builder.
fn push_unique(
    out: &mut Vec<CompletionItem>,
    seen: &mut HashSet<String>,
    label: String,
    kind: CompletionItemKind,
    detail: String,
) {
    if seen.insert(label.clone()) {
        out.push(CompletionItem {
            label,
            kind: Some(kind),
            detail: Some(detail),
            ..Default::default()
        });
    }
}

/// Builtin scalar / string type names the user can write in a type
/// position. Mirrors the set parsed by `value::BuiltinType`.
const BUILTIN_TYPES: &[&str] = &[
    "bool", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
    "f32", "f64", "utf8", "ascii", "utf16", "utf32",
];

/// Completion items for the cursor position: decorators after an
/// `@`, otherwise the type names in scope.
pub(crate) fn completions(
    ctx: &Ctx,
    source: &str,
    uri: &str,
    offset: usize,
    root_doc: Option<&Document>,
) -> Vec<CompletionItem> {
    // Parse the source on a best-effort basis: even if it fails (the
    // user is mid-typing), we still emit builtins. The per-file
    // `doc` is what gives us the right local scope for *this* file
    // (namespace, top-level fields). When a root document is also
    // available it contributes cross-file type / decorator / field
    // completions.
    let local_doc = ctx.open(source, uri).ok();
    match preceding_non_ws(source, offset) {
        Some(b'@') => {
            let fallback_doc = (local_doc.is_none() && root_doc.is_none())
                .then(|| ctx.open("", uri).expect("empty completion document opens"));
            let mut context = decorator_context(source, uri, offset);
            if let Some(target) = &context
                && let Some(kind) = target.block_kind.as_deref()
                && ![root_doc, local_doc.as_ref(), fallback_doc.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|doc| doc.block_schema(kind).is_some())
            {
                // A syntactically visible but unknown kind is still an
                // uncertain editing context: keep the complete catalogue.
                context = None;
            }
            decorator_items(
                local_doc.as_ref(),
                root_doc,
                fallback_doc.as_ref(),
                context.as_ref(),
            )
        }
        Some(b':') | Some(b'&') => type_items(local_doc.as_ref(), root_doc),
        _ => identifier_items(local_doc.as_ref(), root_doc, source, uri, offset),
    }
}

/// Completion items for decorator names, filtered to those whose
/// `@applies_to` admits the syntactic position under the cursor.
fn decorator_items(
    local_doc: Option<&Document>,
    root_doc: Option<&Document>,
    fallback_doc: Option<&Document>,
    context: Option<&walk::DecoratorTarget>,
) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for doc in [root_doc, local_doc, fallback_doc].into_iter().flatten() {
        for (label, schema) in doc.declared_decorators() {
            if let Some(target) = context
                && !schema.decorator_applies_to(target.position, target.block_kind.as_deref())
            {
                continue;
            }
            push_unique(
                &mut out,
                &mut seen,
                label,
                CompletionItemKind::FUNCTION,
                format!("decorator (schema: {})", schema.name_segments().join(".")),
            );
        }
    }
    out
}

/// Parse a copy of the buffer with the trigger `@` removed. This repairs the
/// common mid-edit shape without inventing syntax. If repair or target
/// discovery fails, callers deliberately return the unfiltered catalogue.
fn decorator_context(source: &str, uri: &str, offset: usize) -> Option<walk::DecoratorTarget> {
    let prefix = source.get(..offset)?;
    let trigger = prefix.rfind('@')?;
    if !source.get(trigger + 1..offset)?.trim().is_empty() {
        return None;
    }
    let mut repaired = source.to_string();
    repaired.remove(trigger);
    let ast = parse_for_edit(&repaired, uri).ok()?;
    walk::decorator_target_after(&ast.items, trigger)
}

/// Completion items for every type, union, interface and symbol set
/// in scope, taken from the open buffer and the root document.
fn type_items(local_doc: Option<&Document>, root_doc: Option<&Document>) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for name in BUILTIN_TYPES {
        push_unique(
            &mut out,
            &mut seen,
            (*name).to_string(),
            CompletionItemKind::STRUCT,
            "builtin type".to_string(),
        );
    }
    for doc in [root_doc, local_doc].into_iter().flatten() {
        for td in doc.type_decls() {
            push_unique(
                &mut out,
                &mut seen,
                td.name_segments().join("."),
                CompletionItemKind::CLASS,
                "type".to_string(),
            );
        }
        for u in doc.union_decls() {
            push_unique(
                &mut out,
                &mut seen,
                u.name_segments().join("."),
                CompletionItemKind::ENUM,
                "union".to_string(),
            );
        }
        for i in doc.interfaces() {
            push_unique(
                &mut out,
                &mut seen,
                i.name_segments().join("."),
                CompletionItemKind::INTERFACE,
                "interface".to_string(),
            );
        }
    }
    out
}

/// Catalog for an identifier-position cursor (no trigger char).
/// Combines locals (params + let-bindings) from the enclosing scope,
/// top-level field names, and registered builtin functions.
fn identifier_items(
    local_doc: Option<&Document>,
    root_doc: Option<&Document>,
    source: &str,
    uri: &str,
    offset: usize,
) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Locals, from every item that parses: a syntax error elsewhere in
    // the file does not hide the scopes around the cursor.
    let ast = parse_for_edit_recovering(source, uri).source;
    let scopes = walk::enclosing_scopes_at(&ast.items, offset);
    if let Some(spot) = scopes.markup {
        for doc in [root_doc, local_doc].into_iter().flatten() {
            markup_items(doc, spot, &mut out, &mut seen);
        }
        // Only a name, a string or `...` can start a markup item.
        return out;
    }
    // Inner-most first so they outrank outer same-name entries.
    for p in scopes.params.iter().rev() {
        push_unique(
            &mut out,
            &mut seen,
            p.name.clone(),
            CompletionItemKind::VARIABLE,
            "parameter".to_string(),
        );
    }
    for lb in scopes.lets.iter().rev() {
        push_unique(
            &mut out,
            &mut seen,
            lb.name.clone(),
            CompletionItemKind::VARIABLE,
            "let binding".to_string(),
        );
    }
    // Match-arm / if-let pattern bindings (inner-most first).
    for (name, _) in scopes.bindings.iter().rev() {
        push_unique(
            &mut out,
            &mut seen,
            (*name).to_string(),
            CompletionItemKind::VARIABLE,
            "pattern binding".to_string(),
        );
    }

    for doc in [root_doc, local_doc].into_iter().flatten() {
        for rec in doc.symbols().iter() {
            if !matches!(rec.kind, SymbolKind::Field) {
                continue;
            }
            let short = rec.fqn.rsplit('.').next().unwrap_or(&rec.fqn).to_string();
            push_unique(
                &mut out,
                &mut seen,
                short,
                CompletionItemKind::FIELD,
                format!("field — {}", rec.fqn),
            );
        }
        for (name, f) in doc.environment().builtins() {
            let detail = match f.signature() {
                Some(sig) => format!("builtin {sig}"),
                None => format!("builtin fn ({} args)", f.arity()),
            };
            push_unique(
                &mut out,
                &mut seen,
                name.to_string(),
                CompletionItemKind::FUNCTION,
                detail,
            );
        }
    }

    out
}

/// The attributes of the element around the cursor, then every element.
fn markup_items(
    doc: &Document,
    spot: walk::MarkupSpot<'_>,
    out: &mut Vec<CompletionItem>,
    seen: &mut HashSet<String>,
) {
    if let Some(element) = spot.element {
        for (name, _) in doc.markup_attributes(spot.vocabulary, element) {
            push_unique(
                out,
                seen,
                name.to_string(),
                CompletionItemKind::PROPERTY,
                format!("{element} attribute"),
            );
        }
    }
    for name in doc.markup_elements(spot.vocabulary) {
        push_unique(
            out,
            seen,
            name.to_string(),
            CompletionItemKind::CLASS,
            format!("{} element", spot.vocabulary),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wcl_lang::{DecoratorBuilder, Environment, TypeBuilder, Value};

    fn labels(items: Vec<CompletionItem>) -> Vec<String> {
        items.into_iter().map(|c| c.label).collect()
    }

    #[test]
    fn at_prefix_lists_builtin_decorators_and_declared_ones() {
        // Cursor sits right after the standalone `@` on the last line.
        // Trailing newline keeps the document parseable so user-declared
        // decorators show up alongside the builtin ones.
        let src =
            "@decorator(\"max_len\")\ntype MaxLen {\n  value: u64\n}\n@\ntype Trailing {\n}\n";
        let cursor = src.find("\n@\n").unwrap() + 2; // just past the `@`
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            cursor,
            None,
        ));
        assert!(labs.iter().any(|l| l == "block"), "{labs:?}");
        assert!(labs.iter().any(|l| l == "connections"), "{labs:?}");
        assert!(labs.iter().any(|l| l == "max_len"), "{labs:?}");
    }

    #[test]
    fn at_prefix_uses_the_documents_declared_decorators() {
        let mut env = Environment::new();
        env.add_type(
            TypeBuilder::new(["FreshDecorator"])
                .decorator(
                    DecoratorBuilder::new(["decorator"]).positional(Value::Utf8("fresh".into())),
                )
                .build(),
        );
        let root = Document::open_with("", "root.wcl", &env).expect("root document opens");

        let labs = labels(completions(
            &Ctx::new(Default::default()),
            "@",
            "test.wcl",
            1,
            Some(&root),
        ));

        assert!(labs.iter().any(|l| l == "fresh"), "{labs:?}");
    }

    #[test]
    fn at_prefix_filters_decorators_by_the_following_position() {
        let root = Document::open(
            r#"
            @decorator("type_only") @applies_to(on = [:type])
            type TypeOnly {}
            @decorator("block_only") @applies_to(on = [:block])
            type BlockOnly {}
            "#,
            "root.wcl",
        )
        .expect("root document opens");
        let src = "@\ntype Target {}\n";
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            1,
            Some(&root),
        ));

        assert!(labs.iter().any(|l| l == "type_only"), "{labs:?}");
        assert!(!labs.iter().any(|l| l == "block_only"), "{labs:?}");
    }

    #[test]
    fn at_prefix_filters_a_second_decorator_by_the_following_position() {
        let root = Document::open(
            r#"
            @decorator("type_only") @applies_to(on = [:type])
            type TypeOnly {}
            @decorator("block_only") @applies_to(on = [:block])
            type BlockOnly {}
            "#,
            "root.wcl",
        )
        .expect("root document opens");
        let src = "@type_only\n@\ntype Target {}\n";
        let cursor = src.find("\n@\n").unwrap() + 2;
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            cursor,
            Some(&root),
        ));

        assert!(labs.iter().any(|l| l == "type_only"), "{labs:?}");
        assert!(!labs.iter().any(|l| l == "block_only"), "{labs:?}");
    }

    #[test]
    fn an_inapplicable_root_decorator_does_not_shadow_a_legal_local_one() {
        let root = Document::open(
            r#"
            @decorator("shared") @applies_to(on = [:block])
            type RootShared {}
            "#,
            "root.wcl",
        )
        .expect("root document opens");
        let src = r#"
            @decorator("shared") @applies_to(on = [:type])
            type LocalShared {}
            @
            type Target {}
        "#;
        let cursor = src.rfind('@').unwrap() + 1;
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            cursor,
            Some(&root),
        ));

        assert!(labs.iter().any(|l| l == "shared"), "{labs:?}");
    }

    #[test]
    fn a_qualified_same_name_decorator_is_not_applicability_metadata() {
        let root = Document::open(
            r#"
            @decorator("qualified") @vendor.applies_to(on = [:block])
            type Qualified {}
            "#,
            "root.wcl",
        )
        .expect("root document opens");
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            "@\ntype Target {}\n",
            "test.wcl",
            1,
            Some(&root),
        ));

        assert!(labs.iter().any(|l| l == "qualified"), "{labs:?}");
    }

    #[test]
    fn at_prefix_filters_block_decorators_by_kind() {
        let root = Document::open(
            r#"
            @block("vm") type Vm {}
            @block("network") type Network {}
            @decorator("vm_only")
            @applies_to(on = [:block], kinds = ["vm"])
            type VmOnly {}
            @decorator("network_only")
            @applies_to(on = [:block], kinds = ["network"])
            type NetworkOnly {}
            "#,
            "root.wcl",
        )
        .expect("root document opens");
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            "@\nvm guest {}\n",
            "test.wcl",
            1,
            Some(&root),
        ));

        assert!(labs.iter().any(|l| l == "vm_only"), "{labs:?}");
        assert!(!labs.iter().any(|l| l == "network_only"), "{labs:?}");
    }

    #[test]
    fn at_prefix_falls_back_to_the_full_list_for_uncertain_contexts() {
        let root = Document::open(
            r#"
            @decorator("type_only") @applies_to(on = [:type])
            type TypeOnly {}
            @decorator("block_only") @applies_to(on = [:block])
            type BlockOnly {}
            "#,
            "root.wcl",
        )
        .expect("root document opens");

        for src in ["@\n???", "@\nunknown_kind target {}\n"] {
            let labs = labels(completions(
                &Ctx::new(Default::default()),
                src,
                "test.wcl",
                1,
                Some(&root),
            ));
            assert!(labs.iter().any(|l| l == "type_only"), "{src:?}: {labs:?}");
            assert!(labs.iter().any(|l| l == "block_only"), "{src:?}: {labs:?}");
            assert!(!labs.is_empty(), "{src:?}: fallback must never be empty");
        }
    }

    #[test]
    fn colon_prefix_lists_types() {
        // Field type slot is empty (`v: \n`) — still parses as the
        // parser tolerates a missing type? If not, the test relies on
        // the builtins-only fallback. Use complete source to be safe:
        let src = "@document\ntype Root {\n  v: utf8\n}\ntype Other {\n  v: Root\n}\n";
        let cursor = src.find("v: Root").unwrap() + 2; // just past the `:`
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            cursor,
            None,
        ));
        assert!(labs.iter().any(|l| l == "utf8"), "{labs:?}");
        assert!(labs.iter().any(|l| l == "Root"), "{labs:?}");
    }

    #[test]
    fn no_trigger_lists_locals_fields_and_builtins() {
        // Cursor sits in an expression body so `helper` (a let) is in
        // scope; `host` is a top-level field; `len` is a builtin.
        let src = "host = \"a\"\nx = {\n  let helper = 1;\n  he\n}\n";
        let cursor = src.find("  he\n").unwrap() + 4;
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            cursor,
            None,
        ));
        assert!(labs.iter().any(|l| l == "helper"), "{labs:?}");
        assert!(labs.iter().any(|l| l == "host"), "{labs:?}");
        assert!(labs.iter().any(|l| l == "len"), "{labs:?}");
    }

    /// A vocabulary of two elements with one attribute.
    const MARKUP: &str = "@markup(\"m\")\nunion M { Element { tag: utf8 attrs: list<list<utf8>>? children: list<M> } Text { value: utf8 } }\n@element(\"m\", [\"card\", \"row\"])\ntype MCard { tone: Tone? }\nsymbol_set Tone { soft loud }\n";

    /// Completion labels at the first `needle` in `body`, after the
    /// declarations of [`MARKUP`].
    fn markup_labels(body: &str, needle: &str) -> Vec<String> {
        let src = format!("{MARKUP}{body}");
        let cursor = src.find(needle).expect("cursor") + needle.len();
        labels(completions(
            &Ctx::new(Default::default()),
            &src,
            "test.wcl",
            cursor,
            None,
        ))
    }

    #[test]
    fn a_markup_item_lists_the_attributes_and_elements() {
        assert_eq!(
            markup_labels("let f = m {\n  card {\n    ro\n  }\n}\n", "    ro"),
            ["tone", "card", "row"]
        );
        // There is no element to give an attribute to at the root.
        assert_eq!(
            markup_labels("let f = m {\n  ro\n}\n", "  ro"),
            ["card", "row"]
        );
    }

    #[test]
    fn a_markup_value_lists_what_is_in_scope() {
        let labs = markup_labels(
            "let f = fn(p: utf8) -> list<M> m {\n  let one = 1\n  for two in [1] { card { tone = tw } }\n}\n",
            "tone = tw",
        );
        for name in ["p", "one", "two", "len"] {
            assert!(labs.iter().any(|l| l == name), "{name}: {labs:?}");
        }
        assert!(!labs.iter().any(|l| l == "card"), "{labs:?}");
    }

    #[test]
    fn no_trigger_lists_function_params() {
        let src = "x = fn (input: i32) -> i32 { in }\n";
        let cursor = src.find("{ in ").unwrap() + 2;
        let labs = labels(completions(
            &Ctx::new(Default::default()),
            src,
            "test.wcl",
            cursor,
            None,
        ));
        assert!(labs.iter().any(|l| l == "input"), "{labs:?}");
    }
}
