//! Markup literals: what a vocabulary declares, and what its elements
//! build.
//!
//! A vocabulary is an ordinary union carrying `@markup("name")`. Its
//! `Element` variant is what every element becomes, and an optional
//! `Text` variant what a string becomes:
//!
//! ```wcl
//! @markup("html", open = ["data_", "aria_"])
//! union Html {
//!   Element { tag: utf8  id: identifier?  attrs: list<list<utf8>>?  children: list<Html> }
//!   Text { value: utf8 }
//! }
//! ```
//!
//! `tag`, `label`, `attrs` and `children` are filled by role. Any other
//! field of `Element` takes the attribute of its own name; the rest of
//! the attributes go to `attrs` as `[name, value]` pairs, in order. Types
//! carrying `@element("html", ["a", …])` say which elements exist and
//! which attributes each one takes; one named `*` is what a quoted element
//! is read against, and without it those go unchecked.
//!
//! Both halves are checked twice by one rule. [`Document::markup_errors`]
//! reads every literal in the source, reached or not, for what is wrong
//! whatever the data; evaluation then checks the values.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use miette::NamedSource;

use crate::ast::{
    self, BuiltinType, Expr, MarkupBody, MarkupElse, MarkupIf, MarkupKind, MarkupLit, MarkupName,
    MarkupNode, Span, TypeRef,
};
use crate::diagnostics::{EvalError, SchemaViolationKind};
use crate::value::{Value, VariantPayload};

use super::eval::EvalCtx;
use super::eval_ops::as_bool;
use super::eval_stack::MAX_EVAL_DEPTH;
use super::expr_nodes::{ExprNode, visit_expr_nodes};
use super::imports::is_system_source;
use super::{Decorator, Document, ResolvedType, match_pat, span_of, value_depth};

/// The variant an element becomes.
const ELEMENT: &str = "Element";
/// The variant a string becomes.
const TEXT: &str = "Text";

/// A vocabulary as its declarations describe it.
pub(super) struct Vocabulary {
    /// The union's fully-qualified name, tagging every node built.
    union: Vec<String>,
    /// The `Element` variant's fields beyond the four filled by role: the
    /// attributes kept out of `attrs`, each with its declared type.
    direct: Vec<(String, TypeRef)>,
    /// Whether `Element` has a `label` field. Without one, a label is the
    /// element's first child.
    label: bool,
    /// The `Text` variant's field, when the union has one.
    text: Option<String>,
    /// Prefixes any attribute name may start with (`data-`).
    open: Vec<String>,
    /// Whether a string is taken as written whatever the attribute's
    /// declared type.
    raw_strings: bool,
    /// Whether an attribute may be repeated on one element.
    repeat: bool,
    /// The elements, by name as written.
    elements: HashMap<String, Arc<Element>>,
}

/// One declared element.
struct Element {
    /// Whether it takes no content.
    void: bool,
    /// Its attributes, by name as written.
    attrs: Arc<HashMap<String, Attribute>>,
}

/// One declared attribute.
struct Attribute {
    /// The declared type.
    ty: TypeRef,
    /// The namespace the type was written in.
    ns: Vec<String>,
    /// Whether the attribute may be left out.
    optional: bool,
}

/// What an attribute's value comes to.
enum AttrValue {
    /// `none`, or a `false` flag: the attribute is left out.
    Absent,
    /// The items of a list, or one item for a single value.
    Items(Vec<String>),
    /// Groups of items, from a list that holds lists.
    Groups(Vec<String>),
}

impl AttrValue {
    /// The value as one string: items set apart by spaces, groups by
    /// commas.
    fn joined(self) -> Option<String> {
        match self {
            AttrValue::Absent => None,
            AttrValue::Items(items) => Some(items.join(" ")),
            AttrValue::Groups(groups) => Some(groups.join(", ")),
        }
    }
}

/// The element whose body is being evaluated.
#[derive(Default)]
struct Open {
    /// Its attributes so far.
    attrs: Vec<(String, AttrValue)>,
    /// Its children so far.
    children: Vec<Value>,
}

/// The names an element's body is read against.
#[derive(Clone, Copy)]
struct Within<'v> {
    /// The vocabulary.
    vocabulary: &'v Vocabulary,
    /// The element's name; `None` at the root of the literal, where there
    /// is no element for an attribute to belong to.
    element: Option<&'v str>,
    /// The element's declaration; `None` when its attributes are not
    /// checked.
    declared: Option<&'v Element>,
}

/// A name as WCL declares it, spelled as markup spells it.
fn hyphenated(name: &str) -> String {
    name.replace('_', "-")
}

/// A markup violation at `span`.
fn violation(kind: SchemaViolationKind, message: String, span: Span) -> EvalError {
    EvalError::schema_violation(kind, message, span)
}

/// `; did you mean 'x'?`, when a known name is close to `name`.
fn hint<'n>(name: &str, known: impl Iterator<Item = &'n String>) -> String {
    known
        .map(|known| (crate::edit::levenshtein(name, known), known))
        .filter(|(distance, _)| *distance <= 2)
        .min()
        .map_or_else(String::new, |(_, known)| {
            format!("; did you mean '{known}'?")
        })
}

/// A decorator's argument, given by position or by name.
fn argument(decorator: &Decorator<'_>, name: &str) -> Option<Value> {
    decorator.resolved_arg_value(name)?.ok()
}

/// Whether a decorator carries `name = true`.
fn flag(decorator: &Decorator<'_>, name: &str) -> bool {
    matches!(argument(decorator, name), Some(Value::Bool(true)))
}

/// A decorator argument read as text.
fn decorator_text(value: Option<Value>) -> Option<String> {
    match value? {
        Value::Utf8(text) | Value::Identifier(text) | Value::Symbol(text) => Some(text),
        _ => None,
    }
}

/// The strings of a list-valued decorator argument.
fn decorator_list(value: Option<Value>) -> Vec<String> {
    match value {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|item| decorator_text(Some(item.clone())))
            .collect(),
        other => decorator_text(other).into_iter().collect(),
    }
}

impl Vocabulary {
    /// An element declared under `name`, or the error that there is none.
    fn element(&self, name: &str, span: Span) -> Result<&Element, EvalError> {
        self.elements.get(name).map(Arc::as_ref).ok_or_else(|| {
            violation(
                SchemaViolationKind::UnknownElement,
                format!(
                    "'{name}' is not a known element{}",
                    hint(name, self.elements.keys())
                ),
                span,
            )
        })
    }

    /// The declaration a quoted element is read against: the one named
    /// `*`. A vocabulary without it leaves quoted elements unchecked.
    fn quoted(&self) -> Option<&Element> {
        self.elements.get("*").map(Arc::as_ref)
    }

    /// Whether `name` starts with a prefix the vocabulary leaves open.
    fn is_open(&self, name: &str) -> bool {
        self.open.iter().any(|prefix| {
            name.strip_prefix(prefix.as_str())
                .is_some_and(|rest| !rest.is_empty())
        })
    }
}

impl<'v> Within<'v> {
    /// The declaration of attribute `name`, `None` for one that is not
    /// checked, or the error that the element has no such attribute.
    fn attribute(self, name: &MarkupName) -> Result<Option<&'v Attribute>, EvalError> {
        let span = name.span();
        let Some(element) = self.element else {
            return Err(violation(
                SchemaViolationKind::UnknownAttribute,
                "an attribute needs an element around it".to_string(),
                span,
            ));
        };
        let (MarkupName::Known(name, _), Some(declared)) = (name, self.declared) else {
            return Ok(None);
        };
        let name = hyphenated(name);
        if let Some(attribute) = declared.attrs.get(&name) {
            return Ok(Some(attribute));
        }
        if self.vocabulary.is_open(&name) {
            return Ok(None);
        }
        Err(violation(
            SchemaViolationKind::UnknownAttribute,
            format!(
                "'{element}' has no attribute '{name}'{}",
                hint(&name, declared.attrs.keys())
            ),
            span,
        ))
    }
}

/// A scalar as attribute text, or `None` for a value with no such form.
/// A symbol is a keyword and swaps `_` for `-`; the unit `pct` is `%`,
/// which has no spelling as a name.
fn scalar_text(value: &Value) -> Option<String> {
    Some(match value {
        Value::Utf8(text) | Value::Ascii(text) | Value::Identifier(text) => text.clone(),
        Value::Symbol(name) => hyphenated(name),
        Value::Bool(flag) => flag.to_string(),
        Value::PendingUnit { magnitude, unit } => {
            let unit = if unit == "pct" { "%" } else { unit };
            format!("{}{unit}", scalar_text(magnitude)?)
        }
        // Display drops the `.0` an integral float carries in WCL.
        Value::F64(number) => format!("{number}"),
        Value::F32(number) => format!("{number}"),
        number if number.is_numeric() => crate::functions::format_value(number),
        _ => return None,
    })
}

/// The value of an expression that needs no evaluation: a literal, or a
/// list of literals.
fn literal_value(expr: &Expr) -> Option<Value> {
    match expr {
        Expr::ListLit { elements, .. } => elements
            .iter()
            .map(literal_value)
            .collect::<Option<Vec<_>>>()
            .map(|items| Value::List(Arc::new(items))),
        Expr::Paren { inner, .. } => literal_value(inner),
        _ => Document::eval_value_literal(expr),
    }
}

impl Document {
    /// The elements `vocabulary` declares, spelled as markup spells them
    /// and in alphabetical order. Empty when no such vocabulary is
    /// declared.
    pub fn markup_elements(&self, vocabulary: &str) -> Vec<&str> {
        let Ok(vocabulary) = self.vocabulary(vocabulary, Span::new(0, 0)) else {
            return Vec::new();
        };
        let mut names: Vec<&str> = vocabulary
            .elements
            .keys()
            .map(String::as_str)
            .filter(|name| *name != "*")
            .collect();
        names.sort_unstable();
        names
    }

    /// The attributes `element` takes in `vocabulary`, each with its type,
    /// spelled as markup spells them and in alphabetical order. A name the
    /// vocabulary does not declare is read as a quoted element.
    pub fn markup_attributes(
        &self,
        vocabulary: &str,
        element: &str,
    ) -> Vec<(&str, ResolvedType<'_>)> {
        let Ok(vocabulary) = self.vocabulary(vocabulary, Span::new(0, 0)) else {
            return Vec::new();
        };
        let declared = vocabulary
            .elements
            .get(&hyphenated(element))
            .map(Arc::as_ref)
            .or_else(|| vocabulary.quoted());
        let mut attributes: Vec<_> = declared
            .into_iter()
            .flat_map(|element| element.attrs.iter())
            .map(|(name, attribute)| (name.as_str(), self.resolve_in(&attribute.ty, &attribute.ns)))
            .collect();
        attributes.sort_unstable_by_key(|(name, _)| *name);
        attributes
    }

    /// The vocabulary called `name`, or the error that none is declared.
    fn vocabulary(&self, name: &str, span: Span) -> Result<&Vocabulary, EvalError> {
        let all = self.vocabularies.get_or_init(|| self.build_vocabularies());
        all.get(name).ok_or_else(|| {
            violation(
                SchemaViolationKind::UnknownElement,
                if all.is_empty() {
                    format!(
                        "no markup vocabulary '{name}' is declared; import the library that \
                         declares it with `@markup`"
                    )
                } else {
                    format!(
                        "no markup vocabulary '{name}' is declared{}",
                        hint(name, all.keys())
                    )
                },
                span,
            )
        })
    }

    /// Read every `@markup` union and `@element` type. A declaration the
    /// author wrote comes before an embedded library's, so an `@element`
    /// of the author's replaces the library's of the same name.
    fn build_vocabularies(&self) -> HashMap<String, Vocabulary> {
        let (library, authored): (Vec<_>, Vec<_>) = self
            .all_sources()
            .into_iter()
            .partition(|source| is_system_source(source.path));
        let sources: Vec<_> = authored.into_iter().chain(library).collect();
        let fqn = |ns: &[String], name: &[String]| -> String {
            ns.iter().chain(name).cloned().collect::<Vec<_>>().join(".")
        };
        let mut out: HashMap<String, Vocabulary> = HashMap::new();
        for source in &sources {
            for item in source.items {
                let ast::Item::UnionDecl(union) = item else {
                    continue;
                };
                let Some(view) = self.union_decl(&fqn(source.file_ns, &union.name)) else {
                    continue;
                };
                for decorator in view.decorators().filter(|d| d.full_name() == "markup") {
                    let Some(name) = decorator_text(argument(&decorator, "name")) else {
                        continue;
                    };
                    let Ok(variants) = self.effective_variants_of(view.ast) else {
                        continue;
                    };
                    let fields = |variant: &str| {
                        variants
                            .iter()
                            .find(|v| v.name == variant)
                            .and_then(|v| match &v.body {
                                ast::VariantBody::Record { fields, .. } => Some(fields.as_slice()),
                                _ => None,
                            })
                    };
                    let Some(element) = fields(ELEMENT) else {
                        continue;
                    };
                    out.entry(name).or_insert_with(|| Vocabulary {
                        union: view.ast.name.clone(),
                        direct: element
                            .iter()
                            .filter(|f| {
                                !matches!(f.name.as_str(), "tag" | "label" | "attrs" | "children")
                            })
                            .map(|f| (f.name.clone(), f.ty.clone()))
                            .collect(),
                        label: element.iter().any(|f| f.name == "label"),
                        text: fields(TEXT).and_then(|f| f.first()).map(|f| f.name.clone()),
                        open: decorator_list(argument(&decorator, "open"))
                            .iter()
                            .map(|prefix| hyphenated(prefix))
                            .collect(),
                        raw_strings: flag(&decorator, "raw_strings"),
                        repeat: flag(&decorator, "repeat"),
                        elements: HashMap::new(),
                    });
                }
            }
        }
        for source in &sources {
            for item in source.items {
                let ast::Item::TypeDecl(ty) = item else {
                    continue;
                };
                if !ty.decorators.iter().any(|d| d.name.join(".") == "element") {
                    continue;
                }
                let Some(view) = self.type_decl(&fqn(source.file_ns, &ty.name)) else {
                    continue;
                };
                let attrs: HashMap<String, Attribute> = view
                    .effective_fields()
                    .into_iter()
                    .map(|field| {
                        (
                            hyphenated(field.name()),
                            Attribute {
                                ty: field.type_ref().clone(),
                                ns: field.file_ns.to_vec(),
                                optional: field.optional(),
                            },
                        )
                    })
                    .collect();
                let attrs = Arc::new(attrs);
                for decorator in view.decorators().filter(|d| d.full_name() == "element") {
                    let Some(vocabulary) = decorator_text(argument(&decorator, "vocabulary"))
                        .and_then(|name| out.get_mut(&name))
                    else {
                        continue;
                    };
                    let element = Arc::new(Element {
                        void: flag(&decorator, "void"),
                        attrs: Arc::clone(&attrs),
                    });
                    for name in decorator_list(argument(&decorator, "names")) {
                        vocabulary
                            .elements
                            .entry(hyphenated(&name))
                            .or_insert_with(|| Arc::clone(&element));
                    }
                }
            }
        }
        out
    }

    /// Every markup mistake that shows without evaluating anything:
    /// unknown elements and attributes, content in an element that takes
    /// none, and literal values of the wrong type. Evaluation reports the
    /// same mistakes, but only in markup it reaches.
    pub(super) fn markup_errors(&self) -> Vec<(EvalError, NamedSource<Arc<str>>)> {
        let mut out = Vec::new();
        for source in self.all_sources() {
            let mut errors = Vec::new();
            visit_expr_nodes(source.items, &mut |node| {
                let ExprNode::Markup(markup) = node else {
                    return;
                };
                match self.vocabulary(&markup.vocabulary, markup.vocabulary_span) {
                    Ok(vocabulary) => self.check_markup_body(
                        &markup.body,
                        Within {
                            vocabulary,
                            element: None,
                            declared: None,
                        },
                        &mut errors,
                    ),
                    Err(error) => errors.push(error),
                }
            });
            if !errors.is_empty() {
                let source = self.named_source_for_view(source);
                out.extend(errors.into_iter().map(|error| (error, source.clone())));
            }
        }
        out
    }

    /// [`markup_errors`](Self::markup_errors) for one body.
    fn check_markup_body(
        &self,
        body: &MarkupBody,
        within: Within<'_>,
        errors: &mut Vec<EvalError>,
    ) {
        let mut seen = HashSet::new();
        for item in &body.items {
            match &item.kind {
                MarkupKind::Node(node) => self.check_markup_node(node, item.span, within, errors),
                MarkupKind::Attr { name, value } => {
                    if let MarkupName::Known(known, _) = name
                        && !within.vocabulary.repeat
                        && !seen.insert(hyphenated(known))
                    {
                        errors.push(repeated(&hyphenated(known), name.span()));
                    }
                    match within.attribute(name) {
                        Err(error) => errors.push(error),
                        Ok(attribute) => {
                            if let (Some(value), Some(attribute)) =
                                (literal_value(value), attribute)
                                && let Err(expected) =
                                    self.admits(within.vocabulary, attribute, &value)
                            {
                                errors.push(wrong_value(name, &value, &expected, item.span));
                            }
                        }
                    }
                }
                MarkupKind::For { body, .. } => self.check_markup_body(body, within, errors),
                MarkupKind::If(branch) => self.check_markup_if(branch, within, errors),
                MarkupKind::Text(_) => {
                    if let Some(error) = no_text(within.vocabulary, item.span) {
                        errors.push(error);
                    }
                }
                MarkupKind::Let { .. } | MarkupKind::Spread(_) => {}
            }
        }
    }

    /// [`markup_errors`](Self::markup_errors) for a conditional.
    fn check_markup_if(&self, branch: &MarkupIf, within: Within<'_>, errors: &mut Vec<EvalError>) {
        self.check_markup_body(&branch.then_body, within, errors);
        match &branch.otherwise {
            Some(MarkupElse::Body(body)) => self.check_markup_body(body, within, errors),
            Some(MarkupElse::If(branch)) => self.check_markup_if(branch, within, errors),
            None => {}
        }
    }

    /// [`markup_errors`](Self::markup_errors) for one element.
    fn check_markup_node(
        &self,
        node: &MarkupNode,
        span: Span,
        within: Within<'_>,
        errors: &mut Vec<EvalError>,
    ) {
        let vocabulary = within.vocabulary;
        let (name, declared) = match &node.name {
            MarkupName::Known(name, name_span) => {
                let name = hyphenated(name);
                match vocabulary.element(&name, *name_span) {
                    Ok(element) => (name, Some(element)),
                    Err(error) => {
                        errors.push(error);
                        (name, None)
                    }
                }
            }
            MarkupName::Quoted(name, _) => (
                match name {
                    Expr::Utf8(name) => name.clone(),
                    _ => "this element".to_string(),
                },
                vocabulary.quoted(),
            ),
        };
        if let Some(element) = declared {
            let items = node.body.iter().flat_map(|body| &body.items);
            let has_content = items.clone().any(|item| {
                matches!(
                    item.kind,
                    MarkupKind::Node(_) | MarkupKind::Text(_) | MarkupKind::Spread(_)
                )
            });
            if element.void && (has_content || (node.label.is_some() && !vocabulary.label)) {
                errors.push(void_content(&name, span));
            }
            // An attribute inside an `if` or a `for` may still supply it.
            let mut given = HashSet::new();
            let mut open_ended = false;
            for item in items {
                match &item.kind {
                    MarkupKind::Attr {
                        name: MarkupName::Known(name, _),
                        ..
                    } => {
                        given.insert(hyphenated(name));
                    }
                    MarkupKind::If(_) | MarkupKind::For { .. } => open_ended = true,
                    _ => {}
                }
            }
            if !open_ended {
                errors.extend(missing_attributes(&name, element, &given, node.name.span()));
            }
        }
        if let Some(body) = &node.body {
            self.check_markup_body(
                body,
                Within {
                    vocabulary,
                    element: Some(&name),
                    declared,
                },
                errors,
            );
        }
    }

    /// Whether `attribute` takes `value`; `Err` says what it wants.
    fn admits(
        &self,
        vocabulary: &Vocabulary,
        attribute: &Attribute,
        value: &Value,
    ) -> Result<(), String> {
        self.admits_type(vocabulary, &attribute.ty, &attribute.ns, value)
    }

    /// [`admits`](Self::admits) for a type written in namespace `ns`.
    fn admits_type(
        &self,
        vocabulary: &Vocabulary,
        ty: &TypeRef,
        ns: &[String],
        value: &Value,
    ) -> Result<(), String> {
        let is_text = matches!(value, Value::Utf8(_) | Value::Ascii(_));
        if matches!(value, Value::None) || (is_text && vocabulary.raw_strings) {
            return Ok(());
        }
        let units = self.units_of(ty, ns);
        if let Value::PendingUnit { unit, .. } = value {
            if units.contains(unit) {
                return Ok(());
            }
            // A union may still name a type with the unit; a type with
            // none of its own falls through to that.
            if !units.is_empty() {
                return Err(format!(
                    "a number with one of the units {}",
                    units.join(", ")
                ));
            }
        } else if !units.is_empty() && value.is_numeric() && value.as_f64() != Some(0.0) {
            return Err(format!("a unit on the number: one of {}", units.join(", ")));
        }
        // The end of the alias chain, whose own items keep their aliases:
        // a `list<Length>` must still find the units of `Length`.
        let chain = self.alias_chain_in(ty, ns);
        let (resolved, ns) = match chain.last() {
            Some(link) => (link.ast.alias.as_ref().unwrap_or(ty), link.file_ns),
            None => (ty, ns),
        };
        let fits = match resolved {
            TypeRef::List(item) => {
                return match value {
                    // A list inside the list is one comma-separated group.
                    Value::List(items) => items.iter().try_for_each(|value| match value {
                        Value::List(group) => group
                            .iter()
                            .try_for_each(|value| self.admits_type(vocabulary, item, ns, value)),
                        value => self.admits_type(vocabulary, item, ns, value),
                    }),
                    value => self.admits_type(vocabulary, item, ns, value),
                };
            }
            // Text takes any scalar: an attribute is text in the end.
            TypeRef::Builtin(BuiltinType::Utf8) => {
                scalar_text(value).is_some() && !matches!(value, Value::PendingUnit { .. })
            }
            TypeRef::Builtin(BuiltinType::Bool) => matches!(value, Value::Bool(_)),
            TypeRef::Builtin(BuiltinType::Symbol) => matches!(value, Value::Symbol(_)),
            TypeRef::Builtin(BuiltinType::Identifier) => {
                is_text || matches!(value, Value::Identifier(_) | Value::Symbol(_))
            }
            TypeRef::Builtin(BuiltinType::F32 | BuiltinType::F64) => value.is_numeric(),
            TypeRef::Named { path, .. } => {
                let fqn = self
                    .resolve_path_in(path, ns)
                    .unwrap_or_else(|| path.clone())
                    .join(".");
                if let Some(set) = self.symbol_set(&fqn) {
                    let word = match value {
                        Value::Symbol(word) => Some(word.clone()),
                        Value::Utf8(word) | Value::Ascii(word) => Some(word.replace('-', "_")),
                        _ => None,
                    };
                    if word.is_some_and(|word| set.has(&word)) {
                        return Ok(());
                    }
                    let members: Vec<_> = set.symbols().map(|s| format!(":{}", s.name())).collect();
                    return Err(if members.len() > 12 {
                        let near = scalar_text(value).map_or_else(String::new, |word| {
                            hint(&format!(":{}", word.replace('-', "_")), members.iter())
                        });
                        match near.strip_prefix("; ") {
                            Some(near) => format!("a member of {} ({near})", path.join(".")),
                            None => format!("a member of {}", path.join(".")),
                        }
                    } else {
                        format!("one of {}", members.join(", "))
                    });
                }
                if let Some(union) = self.union_decl(&fqn) {
                    // The declared alternatives, tried in order.
                    let mut wanted = Vec::new();
                    for variant in &union.ast.variants {
                        if let ast::VariantBody::TypeRef { ty, .. } = &variant.body {
                            match self.admits_type(vocabulary, ty, union.file_ns, value) {
                                Ok(()) => return Ok(()),
                                Err(expected) => wanted.push(expected),
                            }
                        }
                    }
                    return Err(wanted.join(", or "));
                }
                super::types::value_matches_type_ref(self, value, resolved)
            }
            _ => super::types::value_matches_type_ref(self, value, resolved),
        };
        if fits {
            Ok(())
        } else {
            Err(match resolved {
                TypeRef::Builtin(BuiltinType::Bool) => "true or false".to_string(),
                TypeRef::Builtin(BuiltinType::Utf8) => "text".to_string(),
                other => other.to_string(),
            })
        }
    }

    /// The units `ty`'s alias chain declares with `@unit`.
    fn units_of(&self, ty: &TypeRef, ns: &[String]) -> Vec<String> {
        self.alias_chain_in(ty, ns)
            .iter()
            .flat_map(|link| &link.ast.decorators)
            .filter(|decorator| decorator.name.join(".") == "unit")
            .filter_map(|decorator| match decorator.positional.first() {
                Some(Expr::Utf8(unit)) => Some(unit.clone()),
                _ => None,
            })
            .collect()
    }

    /// `E::Markup` arm: the list of nodes the literal's elements build.
    pub(super) fn eval_markup<'a>(
        &'a self,
        markup: &MarkupLit,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let origin = |error: EvalError| match self
            .source_of_expr_node(std::ptr::from_ref(markup) as usize)
        {
            Some(source) => error.with_origin(&source),
            None => error,
        };
        let vocabulary = self
            .vocabulary(&markup.vocabulary, markup.vocabulary_span)
            .map_err(origin)?;
        let mut root = Open::default();
        let within = Within {
            vocabulary,
            element: None,
            declared: None,
        };
        self.eval_markup_body(&markup.body, within, &mut root, ctx)
            .map_err(origin)?;
        let span = markup.span;
        value_depth::checked(Value::List(Arc::new(root.children)), span).map_err(origin)
    }

    /// Evaluate a body into the element it belongs to.
    fn eval_markup_body<'a>(
        &'a self,
        body: &MarkupBody,
        within: Within<'_>,
        open: &mut Open,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<(), EvalError> {
        // A body nests without passing through `eval_in`, whose check
        // this repeats.
        if crate::stack::is_low() {
            return Err(EvalError::eval_depth_exceeded(MAX_EVAL_DEPTH, body.span));
        }
        let mut frame = ctx.push_frame();
        for item in &body.items {
            match &item.kind {
                MarkupKind::Node(node) => {
                    let built = self.eval_markup_node(node, item.span, within, &mut frame)?;
                    open.children.push(built);
                }
                MarkupKind::Attr { name, value } => {
                    self.eval_markup_attr(name, value, item.span, within, open, &mut frame)?;
                }
                MarkupKind::Let { name, value, .. } => {
                    let bound = self.eval_in(value, &mut frame)?.bound_as(name);
                    frame.bind(name.clone(), bound, None);
                }
                MarkupKind::For {
                    binder, iter, body, ..
                } => match self.eval_in(iter, &mut frame)? {
                    Value::None => {}
                    Value::List(items) => {
                        for value in items.iter() {
                            let mut turn = frame.push_frame();
                            turn.bind(binder.clone(), value.clone(), None);
                            self.eval_markup_body(body, within, open, &mut turn)?;
                        }
                    }
                    other => {
                        return Err(violation(
                            SchemaViolationKind::FieldTypeMismatch,
                            format!("'for' walks a list, got {}", other.type_name()),
                            item.span,
                        ));
                    }
                },
                MarkupKind::If(branch) => {
                    self.eval_markup_if(branch, item.span, within, open, &mut frame)?;
                }
                MarkupKind::Spread(value) => {
                    let value = self.eval_in(value, &mut frame)?;
                    self.splice(within.vocabulary, value, item.span, &mut open.children)?;
                }
                MarkupKind::Text(text) => {
                    if let Some(error) = no_text(within.vocabulary, item.span) {
                        return Err(error);
                    }
                    let value = self.eval_in(text, &mut frame)?;
                    self.splice(within.vocabulary, value, item.span, &mut open.children)?;
                }
            }
        }
        Ok(())
    }

    /// Evaluate a conditional into the element around it.
    fn eval_markup_if<'a>(
        &'a self,
        branch: &MarkupIf,
        span: Span,
        within: Within<'_>,
        open: &mut Open,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<(), EvalError> {
        let value = self.eval_in(&branch.cond, ctx)?;
        let taken = match &branch.pattern {
            Some(pattern) => match match_pat::match_pattern(pattern, &value) {
                Some(bindings) => {
                    let mut frame = ctx.push_frame();
                    self.bind_pattern(&mut frame, pattern, &branch.cond, &value, bindings);
                    return self.eval_markup_body(&branch.then_body, within, open, &mut frame);
                }
                None => false,
            },
            None => as_bool(&value, ast::BinOp::And, span)?,
        };
        if taken {
            return self.eval_markup_body(&branch.then_body, within, open, ctx);
        }
        match &branch.otherwise {
            Some(MarkupElse::Body(body)) => self.eval_markup_body(body, within, open, ctx),
            Some(MarkupElse::If(branch)) => self.eval_markup_if(branch, span, within, open, ctx),
            None => Ok(()),
        }
    }

    /// Evaluate an attribute into the element around it.
    fn eval_markup_attr<'a>(
        &'a self,
        name: &MarkupName,
        value: &Expr,
        span: Span,
        within: Within<'_>,
        open: &mut Open,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<(), EvalError> {
        let attribute = within.attribute(name)?;
        let value = self.eval_in(value, ctx)?;
        if let Some(attribute) = attribute {
            self.admits(within.vocabulary, attribute, &value)
                .map_err(|expected| wrong_value(name, &value, &expected, span))?;
        }
        let text = match name {
            MarkupName::Known(name, _) => hyphenated(name),
            MarkupName::Quoted(name, _) => self.quoted_name(name, ctx)?,
        };
        if !within.vocabulary.repeat && open.attrs.iter().any(|(given, _)| *given == text) {
            return Err(repeated(&text, name.span()));
        }
        let flag = attribute.is_some_and(|a| {
            matches!(
                self.resolve_alias_in(&a.ty, &a.ns),
                TypeRef::Builtin(BuiltinType::Bool)
            )
        });
        let value = match value {
            Value::None => AttrValue::Absent,
            // A declared flag is there or not there; anywhere else (an
            // `aria-` attribute) `false` is a word of its own.
            Value::Bool(true) if flag => AttrValue::Items(vec![String::new()]),
            Value::Bool(false) if flag => AttrValue::Absent,
            Value::List(items) => {
                let grouped = items.iter().any(|item| matches!(item, Value::List(_)));
                let mut out = Vec::with_capacity(items.len());
                for item in items.iter() {
                    match item {
                        Value::None => {}
                        Value::List(group) => {
                            let words: Option<Vec<_>> = group.iter().map(scalar_text).collect();
                            out.push(
                                words
                                    .ok_or_else(|| no_text_form(name, item, span))?
                                    .join(" "),
                            );
                        }
                        item => {
                            out.push(
                                scalar_text(item).ok_or_else(|| no_text_form(name, item, span))?,
                            );
                        }
                    }
                }
                if grouped {
                    AttrValue::Groups(out)
                } else {
                    AttrValue::Items(out)
                }
            }
            value => AttrValue::Items(vec![
                scalar_text(&value).ok_or_else(|| no_text_form(name, &value, span))?,
            ]),
        };
        open.attrs.push((text, value));
        Ok(())
    }

    /// Evaluate a quoted name, which may hold interpolation.
    fn quoted_name<'a>(&'a self, name: &Expr, ctx: &mut EvalCtx<'a>) -> Result<String, EvalError> {
        match self.eval_in(name, ctx)? {
            Value::Utf8(name) | Value::Ascii(name) => Ok(name),
            other => Err(violation(
                SchemaViolationKind::FieldTypeMismatch,
                format!("a quoted name must be utf8, got {}", other.type_name()),
                span_of(name),
            )),
        }
    }

    /// Evaluate one element to its node.
    fn eval_markup_node<'a>(
        &'a self,
        node: &MarkupNode,
        span: Span,
        within: Within<'_>,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let vocabulary = within.vocabulary;
        let (tag, declared) = match &node.name {
            MarkupName::Known(name, name_span) => {
                let name = hyphenated(name);
                let element = vocabulary.element(&name, *name_span)?;
                (name, Some(element))
            }
            MarkupName::Quoted(name, _) => (self.quoted_name(name, ctx)?, vocabulary.quoted()),
        };
        let mut open = Open::default();
        let mut label = Value::None;
        if let Some(expr) = &node.label {
            let value = self.eval_in(expr, ctx)?;
            if !vocabulary.label {
                self.splice(vocabulary, value, span, &mut open.children)?;
            } else if !matches!(value, Value::None) {
                label = Value::Utf8(scalar_text(&value).ok_or_else(|| {
                    violation(
                        SchemaViolationKind::FieldTypeMismatch,
                        format!(
                            "the label of '{tag}' must be text, got {}",
                            value.type_name()
                        ),
                        span,
                    )
                })?);
            }
        }
        if let Some(body) = &node.body {
            let inner = Within {
                vocabulary,
                element: Some(&tag),
                declared,
            };
            self.eval_markup_body(body, inner, &mut open, ctx)?;
        }
        if let Some(element) = declared {
            if element.void && !open.children.is_empty() {
                return Err(void_content(&tag, span));
            }
            let given = open.attrs.iter().map(|(name, _)| name.clone()).collect();
            if let Some(error) = missing_attributes(&tag, element, &given, node.name.span())
                .into_iter()
                .next()
            {
                return Err(error);
            }
        }
        Ok(vocabulary.build(tag, label, open))
    }

    /// Place a value among an element's children: a node as it is, a
    /// scalar as text, each item of a list in turn, and nothing for
    /// `none`.
    fn splice(
        &self,
        vocabulary: &Vocabulary,
        value: Value,
        span: Span,
        children: &mut Vec<Value>,
    ) -> Result<(), EvalError> {
        match value {
            Value::None => Ok(()),
            Value::List(items) => crate::stack::with_room(|| {
                items
                    .iter()
                    .try_for_each(|item| self.splice(vocabulary, item.clone(), span, children))
            }),
            Value::Variant { ref union, .. }
                if *union == vocabulary.union
                    || super::types::value_matches_type_ref(
                        self,
                        &value,
                        &TypeRef::named(vocabulary.union.clone()),
                    ) =>
            {
                children.push(value);
                Ok(())
            }
            value => match (&vocabulary.text, scalar_text(&value)) {
                (Some(field), Some(text)) => {
                    children.push(Value::Variant {
                        union: vocabulary.union.clone(),
                        variant: TEXT.to_string(),
                        payload: VariantPayload::Record(Arc::new(
                            [(field.clone(), Value::Utf8(text))].into(),
                        )),
                    });
                    Ok(())
                }
                (text, _) => Err(violation(
                    SchemaViolationKind::FieldTypeMismatch,
                    format!(
                        "only {}{} may be placed here, got {}",
                        vocabulary.union.join("."),
                        if text.is_some() {
                            " nodes and text"
                        } else {
                            " nodes"
                        },
                        value.type_name()
                    ),
                    span,
                )),
            },
        }
    }
}

impl Vocabulary {
    /// The `Element` value for a finished element.
    fn build(&self, tag: String, label: Value, open: Open) -> Value {
        let mut fields: std::collections::BTreeMap<String, Value> = self
            .direct
            .iter()
            .map(|(name, _)| (name.clone(), Value::None))
            .collect();
        let mut attrs = Vec::with_capacity(open.attrs.len());
        for (name, value) in open.attrs {
            let field = name.replace('-', "_");
            if let Some((_, ty)) = self.direct.iter().find(|(direct, _)| *direct == field) {
                let value = match (ty, value) {
                    (_, AttrValue::Absent) => Value::None,
                    (TypeRef::List(_), AttrValue::Items(items) | AttrValue::Groups(items)) => {
                        Value::List(Arc::new(items.into_iter().map(Value::Utf8).collect()))
                    }
                    (TypeRef::Builtin(BuiltinType::Identifier), value) => {
                        value.joined().map_or(Value::None, Value::Identifier)
                    }
                    (_, value) => value.joined().map_or(Value::None, Value::Utf8),
                };
                fields.insert(field, value);
            } else if let Some(value) = value.joined() {
                attrs.push(Value::List(Arc::new(vec![
                    Value::Utf8(name),
                    Value::Utf8(value),
                ])));
            }
        }
        fields.insert("tag".to_string(), Value::Utf8(tag));
        if self.label {
            fields.insert("label".to_string(), label);
        }
        fields.insert("attrs".to_string(), Value::List(Arc::new(attrs)));
        fields.insert("children".to_string(), Value::List(Arc::new(open.children)));
        Value::Variant {
            union: self.union.clone(),
            variant: ELEMENT.to_string(),
            payload: VariantPayload::Record(Arc::new(fields)),
        }
    }
}

/// The error for a value an attribute does not take.
fn wrong_value(name: &MarkupName, value: &Value, expected: &str, span: Span) -> EvalError {
    let name = match name {
        MarkupName::Known(name, _) => hyphenated(name),
        MarkupName::Quoted(..) => "this attribute".to_string(),
    };
    let got = match value {
        Value::Utf8(text) => format!("\"{text}\""),
        Value::Symbol(word) => format!(":{word}"),
        value => scalar_text(value).unwrap_or_else(|| value.type_name().to_string()),
    };
    violation(
        SchemaViolationKind::FieldTypeMismatch,
        format!("'{name}' takes {expected}, got {got}"),
        span,
    )
}

/// The error for a value that has no form as attribute text.
fn no_text_form(name: &MarkupName, value: &Value, span: Span) -> EvalError {
    wrong_value(
        name,
        value,
        "text, a number, a symbol or a list of them",
        span,
    )
}

/// The error for text in a vocabulary that has none.
fn no_text(vocabulary: &Vocabulary, span: Span) -> Option<EvalError> {
    vocabulary.text.is_none().then(|| {
        violation(
            SchemaViolationKind::UnexpectedExtraChild,
            "text has no meaning here; a quoted name needs '{ }' or '=' after it".to_string(),
            span,
        )
    })
}

/// The error for an attribute given twice.
fn repeated(name: &str, span: Span) -> EvalError {
    violation(
        SchemaViolationKind::UnknownAttribute,
        format!("attribute '{name}' is given twice"),
        span,
    )
}

/// The error for content in an element that takes none.
fn void_content(name: &str, span: Span) -> EvalError {
    violation(
        SchemaViolationKind::UnexpectedExtraChild,
        format!("'{name}' takes no content"),
        span,
    )
}

/// The errors for attributes `element` requires and was not given.
fn missing_attributes(
    name: &str,
    element: &Element,
    given: &HashSet<String>,
    span: Span,
) -> Vec<EvalError> {
    let mut missing: Vec<_> = element
        .attrs
        .iter()
        .filter(|(attr, declared)| !declared.optional && !given.contains(*attr))
        .map(|(attr, _)| attr)
        .collect();
    missing.sort();
    missing
        .into_iter()
        .map(|attr| {
            violation(
                SchemaViolationKind::MissingRequired,
                format!("'{name}' needs the attribute '{attr}'"),
                span,
            )
        })
        .collect()
}
