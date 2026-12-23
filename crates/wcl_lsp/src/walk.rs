//! Static AST walker that finds every local-scope binding (function
//! parameter, `let` binding) whose enclosing scope spans a given byte
//! offset.
//!
//! The wcl_lang library doesn't expose a generic visitor; the LSP only
//! needs this one slice of it, so we hand-roll a recursive descent that
//! prunes subtrees not containing the offset and accumulates bindings
//! in outer-to-inner order. Callers can dedup with later (inner)
//! entries shadowing earlier ones.

use wcl_lang::Span;
use wcl_lang::ast::{
    Expr, Field, FunctionLit, Item, LetBinding, MarkupBody, MarkupElse, MarkupIf, MarkupKind,
    MarkupName, Parameter, Pattern, TemplatePart, TypeField, UnionVariant, VariantArgs,
    VariantBody, VariantPatArgs,
};

#[derive(Debug, Clone, PartialEq, Eq)]
/// What a decorator is attached to: the syntactic position
/// `@applies_to` names, plus the block kind when the target is a
/// block. Drives applicability filtering in completion.
pub(crate) struct DecoratorTarget {
    /// The `@applies_to` position name (`field`, `block`, `type`, …).
    pub position: &'static str,
    /// Kind of the enclosing block, when the target is one.
    pub block_kind: Option<String>,
}

/// Find the declaration/data node immediately following an `@` that was
/// removed from an otherwise parseable buffer. When the marker sits inside
/// a declaration or block body, the search stays inside that body rather
/// than leaking past its closing brace to an unrelated later item.
pub(crate) fn decorator_target_after(items: &[Item], marker: usize) -> Option<DecoratorTarget> {
    target_in_items(items, marker)
}

/// Find what the decorator at `marker` is attached to, recursing into
/// block bodies.
fn target_in_items(items: &[Item], marker: usize) -> Option<DecoratorTarget> {
    for item in items {
        if !contains(item.span(), marker) {
            continue;
        }
        return match item {
            Item::Block(block) => target_in_items(&block.items, marker),
            Item::TypeDecl(decl) => target_in_type_fields(&decl.fields, marker),
            Item::InterfaceDecl(decl) => target_in_type_fields(&decl.fields, marker),
            Item::UnionDecl(decl) => target_in_union(&decl.variants, marker),
            Item::SymbolSetDecl(decl) => decl
                .symbols
                .iter()
                .filter(|symbol| target_anchor(symbol.span) >= marker)
                .min_by_key(|symbol| target_anchor(symbol.span))
                .map(|_| target("symbol", None)),
            _ => None,
        };
    }

    items
        .iter()
        .filter_map(item_target)
        .filter(|(anchor, _)| *anchor >= marker)
        .min_by_key(|(anchor, _)| *anchor)
        .map(|(_, target)| target)
}

/// Find a decorator target among a type or interface's fields.
fn target_in_type_fields(fields: &[TypeField], marker: usize) -> Option<DecoratorTarget> {
    fields
        .iter()
        .filter(|field| target_anchor(field.span) >= marker)
        .min_by_key(|field| target_anchor(field.span))
        .map(|_| target("type_field", None))
}

/// Find a decorator target among a union's variants and their fields.
fn target_in_union(variants: &[UnionVariant], marker: usize) -> Option<DecoratorTarget> {
    for variant in variants {
        if contains(variant.span, marker) {
            return match &variant.body {
                VariantBody::Record { fields, .. } => target_in_type_fields(fields, marker),
                _ => None,
            };
        }
    }
    variants
        .iter()
        .filter(|variant| target_anchor(variant.span) >= marker)
        .min_by_key(|variant| target_anchor(variant.span))
        .map(|_| target("variant", None))
}

/// The anchor offset and decorator target for one item.
fn item_target(item: &Item) -> Option<(usize, DecoratorTarget)> {
    let (span, position, block_kind) = match item {
        Item::Field(node) => (node.span, "field", None),
        Item::Let(node) if node.fn_syntax => (node.span, "fn", None),
        Item::Block(node) => (node.span, "block", Some(node.kind.clone())),
        Item::TypeDecl(node) => (node.span, "type", None),
        Item::InterfaceDecl(node) => (node.span, "interface", None),
        Item::UnionDecl(node) => (node.span, "union", None),
        Item::SymbolSetDecl(node) => (node.span, "symbol_set", None),
        Item::ConnectionDecl(node) => (node.span, "connection", None),
        _ => return None,
    };
    Some((target_anchor(span), target(position, block_kind)))
}

/// Shorthand constructor for a decorator target.
fn target(position: &'static str, block_kind: Option<String>) -> DecoratorTarget {
    DecoratorTarget {
        position,
        block_kind,
    }
}

/// The offset a decorator must precede to be considered attached to
/// the item at `span`.
fn target_anchor(span: Span) -> usize {
    span.start
}

#[derive(Default)]
/// Local bindings visible at one offset: what a completion or hover
/// request can resolve without consulting the document index.
pub(crate) struct EnclosingScopes<'a> {
    /// Parameters of the enclosing function literals.
    pub params: Vec<&'a Parameter>,
    /// Bindings of the enclosing block expressions.
    pub lets: Vec<&'a LetBinding>,
    /// Names bound by `match` / `if let` patterns whose arm body spans
    /// the offset, as `(name, declaration-span)`. Distinct from `lets`
    /// because pattern bindings aren't `LetBinding`s.
    pub bindings: Vec<(&'a str, Span)>,
    /// The markup body whose next item would start at the offset.
    pub markup: Option<MarkupSpot<'a>>,
}

/// A place in a markup literal where an element or an attribute can go.
#[derive(Clone, Copy)]
pub(crate) struct MarkupSpot<'a> {
    /// The literal's vocabulary (`html`).
    pub vocabulary: &'a str,
    /// The element around the offset, `None` at the root of the literal.
    /// A quoted element is `*`, the name its declaration goes by.
    pub element: Option<&'a str>,
}

/// Collect every local binding in scope at `offset`.
pub(crate) fn enclosing_scopes_at<'a>(items: &'a [Item], offset: usize) -> EnclosingScopes<'a> {
    let mut out = EnclosingScopes::default();
    for item in items {
        walk_item(item, offset, &mut out);
    }
    out
}

/// Descend into one item, collecting bindings whose scope covers
/// `offset`.
fn walk_item<'a>(item: &'a Item, offset: usize, out: &mut EnclosingScopes<'a>) {
    match item {
        Item::Field(f) => walk_field(f, offset, out),
        Item::Let(l) => walk_expr(&l.value, offset, out),
        Item::Block(b) => {
            if !contains(b.span, offset) {
                return;
            }
            for lbl in &b.labels {
                walk_expr(lbl, offset, out);
            }
            for inner in &b.items {
                walk_item(inner, offset, out);
            }
        }
        // Top-level decls don't have user-writable expression bodies
        // that contain function/block scopes (decorator args do, but
        // those are exprs covered by walk_field on a separate path).
        _ => {}
    }
}

/// Descend into a field's expression.
fn walk_field<'a>(f: &'a Field, offset: usize, out: &mut EnclosingScopes<'a>) {
    if !contains(f.span, offset) {
        return;
    }
    walk_expr(&f.expr, offset, out);
}

/// Descend into an expression, collecting the parameters, `let`
/// bindings and pattern bindings whose scope covers `offset`.
fn walk_expr<'a>(expr: &'a Expr, offset: usize, out: &mut EnclosingScopes<'a>) {
    match expr {
        Expr::Block {
            lets, tail, span, ..
        } => {
            if !contains(*span, offset) {
                return;
            }
            // Only let-bindings whose `=`-rhs ends *before* the offset
            // are in scope at the offset. Including a let whose value
            // span overlaps the cursor would suggest the binding
            // inside its own initialiser.
            for lb in lets {
                if lb.span.end <= offset {
                    out.lets.push(lb);
                }
                walk_expr(&lb.value, offset, out);
            }
            walk_expr(tail, offset, out);
        }
        Expr::Function(lit) => {
            let FunctionLit {
                params, body, span, ..
            } = lit.as_ref();
            if !contains(*span, offset) {
                return;
            }
            for p in params {
                out.params.push(p);
            }
            walk_expr(body, offset, out);
        }
        Expr::Call {
            callee, args, span, ..
        } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(callee, offset, out);
            for a in args {
                walk_expr(a, offset, out);
            }
        }
        Expr::Binary { lhs, rhs, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(lhs, offset, out);
            walk_expr(rhs, offset, out);
        }
        Expr::Unary { operand, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(operand, offset, out);
        }
        Expr::Member { recv, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(recv, offset, out);
        }
        Expr::Paren { inner, span } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(inner, offset, out);
        }
        Expr::ListLit { elements, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            for e in elements {
                walk_expr(e, offset, out);
            }
        }
        Expr::If {
            cond,
            then_block,
            else_block,
            span,
        } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(cond, offset, out);
            walk_expr(then_block, offset, out);
            if let Some(else_block) = else_block {
                walk_expr(else_block, offset, out);
            }
        }
        Expr::IfLet {
            pattern,
            scrut,
            then_block,
            else_block,
            span,
        } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(scrut, offset, out);
            // Pattern bindings are in scope inside `then_block`.
            if contains_in_expr(then_block, offset) {
                push_pattern_bindings(pattern, out);
            }
            walk_expr(then_block, offset, out);
            walk_expr(else_block, offset, out);
        }
        Expr::Match {
            scrut, arms, span, ..
        } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(scrut, offset, out);
            for arm in arms {
                if !contains(arm.span, offset) {
                    continue;
                }
                for pat in &arm.patterns {
                    push_pattern_bindings(pat, out);
                }
                if let Some(g) = &arm.guard {
                    walk_expr(g, offset, out);
                }
                walk_expr(&arm.body, offset, out);
            }
        }
        Expr::Try {
            body,
            binder,
            binder_span,
            handler,
            span,
        } => {
            if !contains(*span, offset) {
                return;
            }
            walk_expr(body, offset, out);
            // The catch binding is in scope inside the handler only.
            if contains(expr_span(handler), offset) {
                out.bindings.push((binder.as_str(), *binder_span));
            }
            walk_expr(handler, offset, out);
        }
        Expr::Variant { args, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            match args {
                VariantArgs::Unit => {}
                VariantArgs::Positional(e) => walk_expr(e, offset, out),
                VariantArgs::Record { fields: named, .. } => {
                    for n in named {
                        walk_expr(&n.value, offset, out);
                    }
                }
            }
        }
        Expr::Record { fields, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            for f in fields {
                walk_expr(&f.value, offset, out);
            }
        }
        Expr::InterpolatedString { parts, span, .. } => {
            if !contains(*span, offset) {
                return;
            }
            for p in parts {
                if let TemplatePart::Expr(e) = p {
                    walk_expr(e, offset, out);
                }
            }
        }
        // The body checks the offset against its own braces.
        Expr::Markup(markup) => {
            let spot = MarkupSpot {
                vocabulary: &markup.vocabulary,
                element: None,
            };
            walk_markup(&markup.body, spot, offset, out);
        }
        // Atoms — no sub-expressions to descend into.
        _ => {}
    }
}

/// Descend into a markup body, whose items belong to `spot`.
fn walk_markup<'a>(
    body: &'a MarkupBody,
    spot: MarkupSpot<'a>,
    offset: usize,
    out: &mut EnclosingScopes<'a>,
) {
    if offset <= body.span.start || offset >= body.span.end {
        return;
    }
    out.markup = Some(spot);
    for item in &body.items {
        // A binding is visible to the items after it.
        if let MarkupKind::Let {
            name, name_span, ..
        } = &item.kind
            && item.span.end <= offset
        {
            out.bindings.push((name, *name_span));
        }
        if !contains(item.span, offset) {
            continue;
        }
        match &item.kind {
            MarkupKind::Node(node) => {
                if contains(node.name.span(), offset) {
                    continue;
                }
                out.markup = None;
                if let Some(label) = &node.label {
                    walk_expr(label, offset, out);
                }
                if let Some(body) = &node.body {
                    let element = Some(match &node.name {
                        MarkupName::Known(name, _) => name.as_str(),
                        MarkupName::Quoted(..) => "*",
                    });
                    walk_markup(body, MarkupSpot { element, ..spot }, offset, out);
                }
            }
            MarkupKind::Attr { name, value } => {
                if !contains(name.span(), offset) {
                    out.markup = None;
                    walk_expr(value, offset, out);
                }
            }
            MarkupKind::Let { value, .. } => {
                out.markup = None;
                walk_expr(value, offset, out);
            }
            MarkupKind::For {
                binder,
                binder_span,
                iter,
                body,
            } => {
                out.markup = None;
                walk_expr(iter, offset, out);
                if contains(body.span, offset) {
                    out.bindings.push((binder, *binder_span));
                }
                walk_markup(body, spot, offset, out);
            }
            MarkupKind::If(branch) => {
                out.markup = None;
                walk_markup_if(branch, spot, offset, out);
            }
            MarkupKind::Spread(expr) | MarkupKind::Text(expr) => {
                out.markup = None;
                walk_expr(expr, offset, out);
            }
            // A form this server does not know holds nothing it can offer.
            _ => {}
        }
    }
}

/// Descend into a markup conditional.
fn walk_markup_if<'a>(
    branch: &'a MarkupIf,
    spot: MarkupSpot<'a>,
    offset: usize,
    out: &mut EnclosingScopes<'a>,
) {
    walk_expr(&branch.cond, offset, out);
    if let Some(pattern) = &branch.pattern
        && contains(branch.then_body.span, offset)
    {
        push_pattern_bindings(pattern, out);
    }
    walk_markup(&branch.then_body, spot, offset, out);
    match &branch.otherwise {
        Some(MarkupElse::Body(body)) => walk_markup(body, spot, offset, out),
        Some(MarkupElse::If(branch)) => walk_markup_if(branch, spot, offset, out),
        None => {}
    }
}

/// Collect the names a pattern binds into `out.bindings`. Recurses
/// through `name @ inner` and into variant sub-patterns so a binding
/// nested inside a destructuring (`Some(x)`, `Point { x, y }`) is
/// surfaced too. Wildcards and literals bind nothing.
fn push_pattern_bindings<'a>(pat: &'a Pattern, out: &mut EnclosingScopes<'a>) {
    match pat {
        Pattern::Binding { name, span } => out.bindings.push((name.as_str(), *span)),
        Pattern::At { name, inner, span } => {
            out.bindings.push((name.as_str(), *span));
            push_pattern_bindings(inner, out);
        }
        Pattern::Variant { args, .. } => match args {
            VariantPatArgs::Positional(inner) => push_pattern_bindings(inner, out),
            VariantPatArgs::Record { fields, .. } => {
                for (_, sub) in fields {
                    push_pattern_bindings(sub, out);
                }
            }
            VariantPatArgs::Unit => {}
        },
        // Wildcards and literals bind nothing; a pattern form this server
        // does not know is treated the same way.
        _ => {}
    }
}

/// Whether a span covers an offset.
fn contains(span: wcl_lang::ast::Span, offset: usize) -> bool {
    offset >= span.start && offset <= span.end
}

/// Cheap span check that pulls a span out of any `Expr` variant.
fn contains_in_expr(expr: &Expr, offset: usize) -> bool {
    let span = expr_span(expr);
    offset >= span.start && offset <= span.end
}

/// The source span of any expression, whatever its variant.
fn expr_span(expr: &Expr) -> wcl_lang::ast::Span {
    use wcl_lang::ast::Span;
    match expr {
        Expr::InterpolatedString { span, .. }
        | Expr::Call { span, .. }
        | Expr::Binary { span, .. }
        | Expr::Unary { span, .. }
        | Expr::Block { span, .. }
        | Expr::Paren { span, .. }
        | Expr::ListLit { span, .. }
        | Expr::Member { span, .. }
        | Expr::If { span, .. }
        | Expr::IfLet { span, .. }
        | Expr::Match { span, .. }
        | Expr::Try { span, .. }
        | Expr::Variant { span, .. }
        | Expr::Record { span, .. } => *span,
        Expr::SelfKw(s) | Expr::ParentKw(s) => *s,
        Expr::Function(f) => f.span,
        Expr::Identifier(_, s) => *s,
        Expr::Markup(m) => m.span,
        _ => Span::new(0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wcl_lang::parse_for_edit;

    fn ast(src: &str) -> wcl_lang::ast::Source {
        parse_for_edit(src, "test.wcl").expect("parse ok")
    }

    #[test]
    fn let_binding_visible_inside_block() {
        let src = "x = {\n  let a = 1;\n  let b = 2;\n  a + b\n}\n";
        let s = ast(src);
        let cursor = src.find("a + b").unwrap() + 1;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        let names: Vec<_> = scopes.lets.iter().map(|l| l.name.as_str()).collect();
        assert!(names.contains(&"a"), "{names:?}");
        assert!(names.contains(&"b"), "{names:?}");
    }

    #[test]
    fn let_binding_not_visible_in_its_own_initialiser() {
        let src = "x = {\n  let a = 1;\n  let b = a + 1;\n  b\n}\n";
        let s = ast(src);
        // Cursor sits on the `a` in `let b = a + 1`.
        let cursor = src.find("let b = a").unwrap() + "let b = ".len();
        let scopes = enclosing_scopes_at(&s.items, cursor);
        let names: Vec<_> = scopes.lets.iter().map(|l| l.name.as_str()).collect();
        assert!(names.contains(&"a"), "{names:?}");
        assert!(!names.contains(&"b"), "{names:?}");
    }

    #[test]
    fn fn_params_visible_in_body() {
        let src = "x = fn (a: i32, b: i32) -> i32 { a + b }\n";
        let s = ast(src);
        let cursor = src.find("a + b").unwrap() + 1;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        let names: Vec<_> = scopes.params.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"a"), "{names:?}");
        assert!(names.contains(&"b"), "{names:?}");
    }

    #[test]
    fn nothing_visible_outside_any_scope() {
        let src = "x = {\n  let a = 1;\n  a\n}\ny = 2\n";
        let s = ast(src);
        let cursor = src.find("y = 2").unwrap() + 1;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        assert!(scopes.lets.is_empty());
        assert!(scopes.params.is_empty());
    }

    fn binding_names<'a>(scopes: &EnclosingScopes<'a>) -> Vec<&'a str> {
        scopes.bindings.iter().map(|(n, _)| *n).collect()
    }

    #[test]
    fn match_record_binding_visible_in_arm_body() {
        let src = "x = match c1 {\n  Shape::Circle { radius, .. } => radius,\n  _ => 0.0,\n}\n";
        let s = ast(src);
        let cursor = src.find("=> radius").unwrap() + 3;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        assert!(
            binding_names(&scopes).contains(&"radius"),
            "{:?}",
            binding_names(&scopes)
        );
    }

    #[test]
    fn match_binding_arm_visible_in_body() {
        let src = "x = match tag {\n  :red => :stop,\n  other => other,\n}\n";
        let s = ast(src);
        let cursor = src.find("=> other").unwrap() + 3;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        assert!(
            binding_names(&scopes).contains(&"other"),
            "{:?}",
            binding_names(&scopes)
        );
    }

    #[test]
    fn match_at_binding_visible_in_body() {
        let src = "x = match c1 {\n  shape @ Shape::Circle { .. } => shape,\n  _ => 0,\n}\n";
        let s = ast(src);
        let cursor = src.find("=> shape").unwrap() + 3;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        assert!(
            binding_names(&scopes).contains(&"shape"),
            "{:?}",
            binding_names(&scopes)
        );
    }

    #[test]
    fn if_let_binding_visible_in_then_block() {
        let src = "x = if let Shape::Circle { radius, .. } = c1 { radius } else { 0.0 }\n";
        let s = ast(src);
        let cursor = src.find("{ radius }").unwrap() + 2;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        assert!(
            binding_names(&scopes).contains(&"radius"),
            "{:?}",
            binding_names(&scopes)
        );
    }

    #[test]
    fn match_binding_not_visible_outside() {
        let src = "x = match tag {\n  other => other,\n}\ny = 2\n";
        let s = ast(src);
        let cursor = src.find("y = 2").unwrap() + 1;
        let scopes = enclosing_scopes_at(&s.items, cursor);
        assert!(scopes.bindings.is_empty(), "{:?}", binding_names(&scopes));
    }
}
