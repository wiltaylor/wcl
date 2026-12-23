//! Markup literals: `html { … }`, `css { … }`, and any vocabulary a
//! document declares with `@markup`.
//!
//! The language knows the shape — elements, attributes, text, and the
//! control flow between them — and nothing about what a name means. The
//! vocabulary's own declarations say which elements and attributes exist,
//! so the same nodes serve every one.

use super::{Comment, Expr, Pattern, Span, Trivia};

/// A markup literal: `vocabulary { … }`.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupLit {
    /// The vocabulary the elements are drawn from (`html`).
    pub vocabulary: String,
    /// Source span of the vocabulary name.
    pub vocabulary_span: Span,
    /// The elements at the root of the literal.
    pub body: MarkupBody,
    /// Source span of the whole literal.
    pub span: Span,
}

/// The `{ … }` of a markup literal, an element or a control-flow item.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupBody {
    /// What the body holds, in source order.
    pub items: Vec<MarkupItem>,
    /// Whether the author kept the body on one line, which the printer
    /// respects.
    pub one_line: bool,
    /// Comments and blank lines after the last item, before `}`.
    pub trailing_trivia: Vec<Trivia>,
    /// Source span including both braces.
    pub span: Span,
}

/// One entry of a [`MarkupBody`].
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupItem {
    /// What the entry is.
    pub kind: MarkupKind,
    /// Source span of the entry.
    pub span: Span,
    /// Comments and blank lines printed above the entry.
    pub leading_trivia: Vec<Trivia>,
    /// A same-line comment printed after the entry.
    pub trailing_comment: Option<Comment>,
}

/// The forms a [`MarkupItem`] takes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MarkupKind {
    /// An element: `a "Home" { href = "/" }`.
    Node(Box<MarkupNode>),
    /// An attribute of the enclosing element: `href = "/"`.
    Attr {
        /// The attribute's name.
        name: MarkupName,
        /// Its value.
        value: Expr,
    },
    /// `let name = expr`, visible to the items after it.
    Let {
        /// The bound name.
        name: String,
        /// Source span of the name.
        name_span: Span,
        /// The bound value.
        value: Expr,
    },
    /// `for name in list { … }`: the body once for each item.
    For {
        /// The name bound to each item.
        binder: String,
        /// Source span of the name.
        binder_span: Span,
        /// The list walked. `none` counts as empty.
        iter: Expr,
        /// Repeated for each item.
        body: MarkupBody,
    },
    /// `if cond { … } else { … }`, or the `if let` form.
    If(Box<MarkupIf>),
    /// `...expr`: the nodes `expr` evaluates to, placed here.
    Spread(Expr),
    /// A string on its own: text.
    Text(Expr),
}

/// An element of a markup literal.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupNode {
    /// The element's name.
    pub name: MarkupName,
    /// The expression between the name and the body: `h2 post.title`.
    pub label: Option<Expr>,
    /// The attributes and children. `None` when the braces are left out.
    pub body: Option<MarkupBody>,
}

/// The name of an element or attribute.
#[derive(Debug, Clone, PartialEq)]
pub enum MarkupName {
    /// A bare name, which the vocabulary must declare. Hyphens are part
    /// of it: `font-size`.
    Known(String, Span),
    /// A quoted name, taken as written: a CSS selector, a custom element,
    /// an attribute the vocabulary does not know.
    Quoted(Expr, Span),
}

impl MarkupName {
    /// Source span of the name.
    pub fn span(&self) -> Span {
        match self {
            MarkupName::Known(_, span) | MarkupName::Quoted(_, span) => *span,
        }
    }
}

/// The conditional form of a [`MarkupItem`].
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupIf {
    /// The pattern of an `if let`; `None` for a plain condition.
    pub pattern: Option<Pattern>,
    /// The condition, or the value an `if let` matches.
    pub cond: Expr,
    /// Placed when the condition holds.
    pub then_body: MarkupBody,
    /// Placed when it does not.
    pub otherwise: Option<MarkupElse>,
}

/// What follows an `else` in markup.
#[derive(Debug, Clone, PartialEq)]
pub enum MarkupElse {
    /// `else { … }`
    Body(MarkupBody),
    /// `else if …`
    If(Box<MarkupIf>),
}

impl MarkupBody {
    /// Every expression the body holds, at any depth: names, labels,
    /// values, conditions, lists and splices.
    pub(crate) fn for_each_expr<'a>(&'a self, visit: &mut impl FnMut(&'a Expr)) {
        for item in &self.items {
            match &item.kind {
                MarkupKind::Node(node) => {
                    if let MarkupName::Quoted(name, _) = &node.name {
                        visit(name);
                    }
                    if let Some(label) = &node.label {
                        visit(label);
                    }
                    if let Some(body) = &node.body {
                        body.for_each_expr(visit);
                    }
                }
                MarkupKind::Attr { value, .. } | MarkupKind::Let { value, .. } => visit(value),
                MarkupKind::For { iter, body, .. } => {
                    visit(iter);
                    body.for_each_expr(visit);
                }
                MarkupKind::If(branch) => branch.for_each_expr(visit),
                MarkupKind::Spread(expr) | MarkupKind::Text(expr) => visit(expr),
            }
        }
    }
}

impl MarkupIf {
    /// [`MarkupBody::for_each_expr`] over the condition and both branches.
    fn for_each_expr<'a>(&'a self, visit: &mut impl FnMut(&'a Expr)) {
        visit(&self.cond);
        self.then_body.for_each_expr(visit);
        match &self.otherwise {
            Some(MarkupElse::Body(body)) => body.for_each_expr(visit),
            Some(MarkupElse::If(branch)) => branch.for_each_expr(visit),
            None => {}
        }
    }
}
