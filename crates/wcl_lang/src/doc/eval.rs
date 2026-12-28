//! Document evaluator: Pratt-tree walker, function-call dispatch,
//! variant construction, scope-chain lookups, and the small
//! per-evaluation state (EvalCtx, LocalsFrame, EvalCaller).
//! Extracted from `doc.rs` so the parent file can stay focused
//! on the public Document API.

use crate::ast::{self, Span};
use crate::diagnostics::EvalError;
use crate::value::{FnParam, FnValue, Value};

use super::declared::{Declared, wants_declared};
use super::eval_ops::{apply_binary, apply_unary, as_bool, describe_expr, format_member_path};
use super::eval_stack::{self, FrameKey, MAX_EVAL_DEPTH};
use super::match_pat;
use super::scope::Scope;
use super::signature::{BuiltinCallback, CallSite};
use super::types::value_matches_declared;
use super::value_depth;
use super::views::{materialise_dataref, materialise_dataref_value};
use super::{Block, Document, expr_to_path_segments, span_of};
use super::{DataKind, DataRef};

/// Per-evaluation mutable state: the local bindings in scope, threaded
/// through expression evaluation. Recursion depth is not tracked here —
/// a context restarts at every field a lookup forces, so the depth that
/// guards the Rust stack lives on the thread's evaluation stack
/// ([`eval_stack`]) instead.
#[derive(Clone)]
pub(crate) struct EvalCtx<'a> {
    /// Stack of name → value bindings introduced by `Block` let-bindings.
    /// Searched right-to-left so the most recent binding shadows older ones.
    locals: Vec<(String, Value)>,
    /// The declared type of each local, index-aligned with `locals`:
    /// a parameter's annotation, or what a `let` or a pattern binding
    /// read its record out of. Diagnostics only — see
    /// [`declared`](super::declared).
    local_types: Vec<Option<Declared>>,
    /// Lexical scope of the expression's evaluation site. Used to
    /// resolve bare identifiers and `self`/`parent`.
    pub(super) scope: Scope<'a>,
}

impl<'a> EvalCtx<'a> {
    /// Start an evaluation context in the given scope, with no locals.
    pub(super) fn new(scope: Scope<'a>) -> Self {
        Self {
            locals: Vec::new(),
            local_types: Vec::new(),
            scope,
        }
    }

    /// Find a local binding, innermost first.
    fn lookup(&self, name: &str) -> Option<&Value> {
        self.locals
            .iter()
            .rev()
            .find_map(|(n, v)| if n == name { Some(v) } else { None })
    }

    /// Whether `name` is bound as a local.
    pub(super) fn is_local(&self, name: &str) -> bool {
        self.locals.iter().any(|(n, _)| n == name)
    }

    /// The declared type the innermost local named `name` carries.
    pub(super) fn lookup_declared(&self, name: &str) -> Option<&Declared> {
        let i = self.locals.iter().rposition(|(n, _)| n == name)?;
        self.local_types.get(i)?.as_ref()
    }

    /// Bind a local, with the type it was declared as when known.
    pub(super) fn bind(&mut self, name: String, value: Value, declared: Option<Declared>) {
        // Captured locals enter `locals` without types; pad to keep the
        // two index-aligned.
        self.local_types.resize(self.locals.len(), None);
        self.locals.push((name, value));
        self.local_types.push(declared);
    }

    /// Push a fresh locals frame and return a guard whose `Drop` impl
    /// pops everything pushed during its lifetime. Used by `Block`,
    /// `IfLet`, `Match`-arm bindings, and function-call frames so an
    /// early `return Err(...)` can't leak bindings into the parent
    /// frame.
    pub(super) fn push_frame(&mut self) -> LocalsFrame<'_, 'a> {
        let base = self.locals.len();
        LocalsFrame { ctx: self, base }
    }
}

/// RAII guard: on drop, truncates the wrapped `EvalCtx`'s `locals`
/// back to the length it had when the guard was created. Deref to the
/// underlying `EvalCtx` so calls like `frame.locals.push(...)` work
/// directly; pass `&mut *frame` where an `&mut EvalCtx<'a>` is
/// expected.
pub(crate) struct LocalsFrame<'c, 'a> {
    /// The context whose locals this guard will truncate.
    ctx: &'c mut EvalCtx<'a>,
    /// Locals length to restore on drop.
    base: usize,
}

impl<'a> std::ops::Deref for LocalsFrame<'_, 'a> {
    type Target = EvalCtx<'a>;
    fn deref(&self) -> &Self::Target {
        self.ctx
    }
}

impl<'a> std::ops::DerefMut for LocalsFrame<'_, 'a> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.ctx
    }
}

impl Drop for LocalsFrame<'_, '_> {
    fn drop(&mut self) {
        self.ctx.locals.truncate(self.base);
        self.ctx.local_types.truncate(self.base);
    }
}

/// Resolve `name` to a `Value::Function`, if it has one bound in the
/// caller's locals or document scope. Returns `None` for anything else
/// (non-function values, missing names) so the caller can decide what
/// fallback to take (e.g. dispatch to a builtin by the same name).
pub(super) fn lookup_function(doc: &Document, ctx: &EvalCtx<'_>, name: &str) -> Option<FnValue> {
    if let Some(Value::Function(fv)) = ctx.lookup(name) {
        return Some(fv.clone());
    }
    // A let-bound or scope-resolved value that fails to evaluate isn't a
    // function — fall through to None so the caller can try a builtin.
    // Use `DataRef::value()` (not `materialise_dataref`) so a `let f =
    // fn(...)` — which resolves to a pre-materialised `VariantValue` —
    // is unwrapped, not just a top-level `f = fn(...)` field.
    let dr = doc.scope_lookup(&ctx.scope, name)?.ok()?;
    match dr.value() {
        Ok(Value::Function(fv)) => Some(fv),
        _ => None,
    }
}

/// Extract a string payload from a builtin argument, or build a
/// `BuiltinTypeMismatch` error explaining what was expected. Used by
/// the `error`/`panic`/`assert` control-flow primitives in
/// `eval_call_builtin`.
fn string_arg_or_err(
    name: &str,
    v: &Value,
    span: Span,
    expected: &str,
) -> Result<String, EvalError> {
    match v {
        Value::Utf8(s) | Value::Ascii(s) => Ok(s.clone()),
        other => Err(EvalError::builtin_type(
            name.to_string(),
            format!("{expected}, got {}", other.type_name()),
            span,
        )),
    }
}

/// Why a value does not satisfy an interface: the first interface field
/// it lacks, or holds a value of the wrong type in.
pub(super) enum IfaceMisfit<'i> {
    /// The value has no field of this name.
    Missing(&'i ast::TypeField),
    /// The value's field does not match the declared type; carries the
    /// field value's type name.
    Mistyped(&'i ast::TypeField, &'static str),
}

impl IfaceMisfit<'_> {
    /// The (expected, got) pair a `VariantShapeMismatch` carries.
    fn shape_mismatch_parts(&self) -> (String, String) {
        match self {
            Self::Missing(f) => (
                format!("interface field '{}'", f.name),
                "missing on value".to_string(),
            ),
            Self::Mistyped(f, got) => (
                format!("interface field '{}': {:?}", f.name, f.ty),
                format!("value field is {got}"),
            ),
        }
    }
}

/// Why `value` does not satisfy interface `iface`, or `None` when it
/// does.
///
/// Values that carry a named field map — a variant with a record
/// payload, or a bare record — are structurally introspected. Other
/// shapes (closures, lists, tensors, scalars, and non-record variant
/// payloads) carry no field map, so they pass through permissively until
/// the language tags them at runtime.
pub(super) fn iface_misfit<'i>(
    doc: &Document,
    value: &Value,
    iface: &'i ast::InterfaceDecl,
) -> Option<IfaceMisfit<'i>> {
    let fields = match value {
        Value::Variant {
            payload: crate::value::VariantPayload::Record(map),
            ..
        } => map,
        Value::Record { fields, .. } => fields,
        _ => return None,
    };
    for f in &iface.fields {
        let Some(v) = fields.get(&f.name) else {
            return Some(IfaceMisfit::Missing(f));
        };
        if !value_matches_declared(doc, v, &f.ty, f.optional) {
            return Some(IfaceMisfit::Mistyped(f, v.type_name()));
        }
    }
    None
}

/// Attach the call site name to a generic call-arity error, so error
/// reporting for `myFn(1, 2)` mentions `myFn`. Other variants pass
/// through unchanged.
fn call_err_at(err: EvalError, name: String, span: Span) -> EvalError {
    match err {
        EvalError::CallArity { expected, got, .. } => {
            EvalError::builtin_arity(name, expected, got, span)
        }
        other => other,
    }
}

/// `Caller` impl used by the evaluator to invoke `Value::Function`
/// callbacks from inside HOF builtins. Holds a back-reference to the
/// document and the live `EvalCtx`, so the call observes (and reuses)
/// the surrounding evaluation's locals and scope.
struct EvalCaller<'a, 'c> {
    /// Document the call resolves names against.
    doc: &'a Document,
    /// The context whose locals this guard will truncate.
    ctx: &'c mut EvalCtx<'a>,
    /// Span the call reports errors against.
    span: Span,
    /// The builtin making the calls, as written: its name and argument
    /// expressions, so a refused callback argument can name the type the
    /// builtin argument it came from declares.
    builtin: &'c str,
    /// The builtin's argument expressions.
    args: &'c [ast::Expr],
    /// Callback calls made so far.
    calls: usize,
    /// If a user-function invocation surfaces an `EvalError`, we stash
    /// it here and return a string from `call_fn` so the builtin can
    /// short-circuit. The dispatch site re-raises the structured error.
    err: Option<EvalError>,
}

impl<'a> crate::functions::Caller for EvalCaller<'a, '_> {
    fn document(&self) -> Option<&crate::Document> {
        Some(self.doc)
    }

    fn call_fn(&mut self, f: &FnValue, args: &[Value]) -> Result<Value, String> {
        let _profile_guard = self
            .doc
            .profile_enter(crate::diagnostics::ProfileKey::UserFn {
                name: String::new(),
            });
        let site = CallSite {
            callback: Some(BuiltinCallback {
                builtin: self.builtin,
                args: self.args,
                call: self.calls,
            }),
            ..CallSite::bare(self.span)
        };
        self.calls += 1;
        match self.doc.invoke_fn_at(f, args, self.ctx, &site) {
            Ok(v) => Ok(v),
            Err(e) => {
                let msg = e.to_string();
                self.err = Some(e);
                Err(msg)
            }
        }
    }

    fn resolve<'r>(&'r self, path: &[String]) -> Option<DataRef<'r>> {
        // Resolve relative to the namespace of the evaluation site (the
        // file the innermost enclosing block lexically lives in), so a
        // reflective builtin called inside an imported/namespaced file
        // sees that file's declarations — and use the longest-FQN-prefix
        // walk so fully-qualified `DataPath` segments (`lib.Gizmo`)
        // resolve as a unit, not segment-by-segment.
        let segs: Vec<&str> = path.iter().map(String::as_str).collect();
        let ctx_ns = self
            .ctx
            .scope
            .frames()
            .last()
            .map(|f| f.file_ns)
            .unwrap_or(&self.doc.file_ns);
        self.doc.resolve_segments_in(&segs, ctx_ns)
    }

    fn decls_in_namespace<'r>(&'r self, ns: &[String]) -> Vec<DataRef<'r>> {
        use crate::doc::DeclName;
        let mut out: Vec<DataRef<'r>> = Vec::new();
        out.extend(
            self.doc
                .type_decls()
                .filter(|d| d.namespace().as_slice() == ns)
                .map(DataRef::from_type),
        );
        out.extend(
            self.doc
                .interfaces()
                .filter(|d| d.namespace().as_slice() == ns)
                .map(DataRef::from_interface),
        );
        out.extend(
            self.doc
                .union_decls()
                .filter(|d| d.namespace().as_slice() == ns)
                .map(DataRef::from_union),
        );
        out.extend(
            self.doc
                .symbol_sets()
                .filter(|d| d.namespace().as_slice() == ns)
                .map(DataRef::from_symbol_set),
        );
        out
    }

    fn decorator_schemas_for_kind<'r>(&'r self, kind: &str) -> Vec<DataRef<'r>> {
        self.doc
            .decorator_schemas_for_block_kind(kind)
            .into_iter()
            .map(DataRef::from_type)
            .collect()
    }

    fn builtin_info(&self, name: &str) -> Option<crate::functions::BuiltinSignature> {
        self.doc
            .environment()
            .builtin(name)
            .map(|b| b.signature_info())
    }

    fn builtin_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .doc
            .environment()
            .builtins()
            .map(|(name, _)| name.to_string())
            .collect();
        names.sort();
        names
    }

    fn unit_factor(&self, type_name: &str, unit: &str) -> Option<f64> {
        let ty = crate::ast::TypeRef::named(type_name.split('.').map(str::to_string).collect());
        self.doc.unit_factor(&ty, unit).and_then(|v| v.as_f64())
    }
}

impl Document {
    /// Scope-aware expression evaluator. Bare identifiers and path
    /// expressions resolve via the supplied [`Scope`] chain, falling
    /// through to the document root. Unresolved names error with
    /// [`EvalError::UnresolvedReference`].
    pub(crate) fn eval_in_scope(
        &self,
        expr: &ast::Expr,
        scope: &Scope<'_>,
    ) -> Result<Value, EvalError> {
        let mut ctx = EvalCtx::new(scope.clone());
        self.eval_in(expr, &mut ctx)
    }

    /// Literal-mode evaluator for contexts that intentionally treat
    /// bare identifiers as opaque names (block labels). Any
    /// non-identifier expression is evaluated through the root scope.
    pub(crate) fn eval_literal(&self, expr: &ast::Expr) -> Result<Value, EvalError> {
        if let ast::Expr::Identifier(s, _) = expr {
            return Ok(Value::Identifier(s.clone()));
        }
        self.eval_in_scope(expr, &Scope::root())
    }

    /// Like [`eval_literal`] but evaluates non-identifier expressions in a
    /// given scope rather than root. Block labels use this so an
    /// interpolated `$"…${slot}…"` label resolves component/repeater
    /// bindings (and any enclosing names) while a bare identifier still
    /// stays an opaque literal name. Behaviour-identical to `eval_literal`
    /// for plain literal labels (their value is scope-independent).
    ///
    /// The one bare name that is not a literal is one the enclosing
    /// expansion bound: inside a component's body or a loop, the name of a
    /// parameter or of the loop variable stands for its value.
    pub(crate) fn eval_literal_in_scope(
        &self,
        expr: &ast::Expr,
        scope: &Scope<'_>,
    ) -> Result<Value, EvalError> {
        if let ast::Expr::Identifier(s, _) = expr {
            return Ok(scope
                .binding(s)
                .cloned()
                .unwrap_or_else(|| Value::Identifier(s.clone())));
        }
        self.eval_in_scope(expr, scope)
    }

    /// Evaluate a `list<identifier>`-typed field. A *bare-identifier list
    /// literal* (`[shop, stripe]`) keeps each element opaque — the
    /// element-wise lift of [`Self::eval_literal_in_scope`], so a list of
    /// shape ids reads just like the scalar `id = web` form rather than
    /// looking each name up as a binding. Any other expression (a
    /// data-derived `members = some.list`) evaluates normally.
    pub(crate) fn eval_identifier_list_in_scope(
        &self,
        expr: &ast::Expr,
        scope: &Scope<'_>,
    ) -> Result<Value, EvalError> {
        if let ast::Expr::ListLit { elements, .. } = expr {
            let mut out = Vec::with_capacity(elements.len());
            for e in elements {
                out.push(self.eval_literal_in_scope(e, scope)?);
            }
            return Ok(Value::List(std::sync::Arc::new(out)));
        }
        self.eval_in_scope(expr, scope)
    }

    /// Back-compat shim — same as `eval_literal`. Used by call sites
    /// that pre-date the scope distinction (decorator args). Bare
    /// identifiers fall through; everything else evaluates at the
    /// document root.
    pub(crate) fn eval(&self, expr: &ast::Expr) -> Result<Value, EvalError> {
        self.eval_literal(expr)
    }

    /// Evaluate a standalone expression against this document's root
    /// scope. Bare identifiers resolve against the document's
    /// top-level fields; unknown names error with
    /// [`EvalError::UnresolvedReference`]. Designed for hosts that
    /// drive ad-hoc evaluation — `wcl repl` and embedded REPLs.
    pub fn eval_expr(&self, expr: &ast::Expr) -> Result<Value, EvalError> {
        let v = self.eval_in_scope(expr, &Scope::root())?;
        // A bare unit literal has no declared type to resolve against.
        if let Value::PendingUnit { unit, .. } = &v {
            return Err(EvalError::unit_without_type(unit.clone(), span_of(expr)));
        }
        Ok(v)
    }

    /// Trivial value-literal expressions: scalar number/bool/string
    /// variants, symbols, `none`. Pulled out of `eval_in` to keep the
    /// big match focused on expressions that actually involve scope or
    /// recursion.
    pub(super) fn eval_value_literal(expr: &ast::Expr) -> Option<Value> {
        use ast::Expr as E;
        Some(match expr {
            E::Bool(b) => Value::Bool(*b),
            E::I8(v) => Value::I8(*v),
            E::I16(v) => Value::I16(*v),
            E::I32(v) => Value::I32(*v),
            E::I64(v) => Value::I64(*v),
            E::I128(v) => Value::I128(*v),
            E::Isize(v) => Value::Isize(*v),
            E::U8(v) => Value::U8(*v),
            E::U16(v) => Value::U16(*v),
            E::U32(v) => Value::U32(*v),
            E::U64(v) => Value::U64(*v),
            E::U128(v) => Value::U128(*v),
            E::Usize(v) => Value::Usize(*v),
            E::F32(v) => Value::F32(*v),
            E::F64(v) => Value::F64(*v),
            E::Utf8(s) => Value::Utf8(s.clone()),
            E::Ascii(s) => Value::Ascii(s.clone()),
            E::Utf16(v) => Value::Utf16(v.clone()),
            E::Utf32(v) => Value::Utf32(v.clone()),
            E::Symbol(s, _) => Value::Symbol(s.clone()),
            E::None => Value::None,
            // A literal unit evaluates to a transient `PendingUnit`; the
            // declared type resolves it (multiplying by its `@unit` factor)
            // in `coerce_value_to_type`. Left unresolved, it is an error.
            E::UnitLiteral { value, unit, .. } => Value::PendingUnit {
                magnitude: Box::new(super::match_pat::number_lit_to_value(value)),
                unit: unit.clone(),
            },
            _ => return None,
        })
    }

    /// Evaluate one expression in the given context — the core of the
    /// evaluator, dispatching on the expression's form.
    ///
    /// Every recursive form's body lives in its own helper, so this
    /// frame stays small: evaluation recurses once per tree level, and
    /// the parser's `MAX_EXPR_DEPTH` is sized against the frame cost
    /// here on a 2 MiB stack.
    pub(super) fn eval_in<'a>(
        &'a self,
        expr: &ast::Expr,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        use ast::Expr as E;
        if let Some(v) = Self::eval_value_literal(expr) {
            return Ok(v);
        }
        // The counted caps can compound past what the thread's stack
        // holds (a deeply nested `fn` body, called deep); running low
        // reports as the depth limit rather than aborting.
        if crate::stack::is_low() {
            return Err(EvalError::eval_depth_exceeded(
                MAX_EVAL_DEPTH,
                span_of(expr),
            ));
        }
        match expr {
            E::InterpolatedString {
                encoding,
                parts,
                span,
            } => self.eval_interpolated(*encoding, parts, *span, ctx),
            E::Function(f) => Self::eval_function_lit(f, ctx),
            E::Identifier(name, _) => self.eval_identifier(name, expr, ctx),
            E::SelfKw(span) => {
                let dr = self.self_dataref(&ctx.scope);
                materialise_dataref(dr, *span)
            }
            E::ParentKw(span) => {
                let dr = self.parent_dataref(&ctx.scope).ok_or_else(|| {
                    EvalError::unresolved_reference("parent at document root", *span)
                })?;
                materialise_dataref(dr, *span)
            }
            E::Member { span, .. } => self.eval_member(expr, *span, ctx),
            E::Paren { inner, .. } => self.eval_in(inner, ctx),
            E::Unary { op, operand, span } => {
                let v = self.eval_in(operand, ctx)?;
                apply_unary(*op, v, *span)
            }
            E::Binary { op, lhs, rhs, span } => self.eval_binary(*op, lhs, rhs, *span, ctx),
            E::Call {
                callee, args, span, ..
            } => self.eval_call(callee, args, *span, ctx),
            E::Block { lets, tail, .. } => self.eval_block(lets, tail, ctx),
            E::ListLit { elements, span, .. } => self.eval_list_lit(elements, *span, ctx),
            E::Record { fields, span, .. } => self.eval_record_lit(fields, *span, ctx),
            E::Markup(markup) => self.eval_markup(markup, ctx),
            E::If {
                cond,
                then_block,
                else_block,
                span,
            } => self.eval_if(cond, then_block, else_block.as_deref(), *span, ctx),
            E::IfLet {
                pattern,
                scrut,
                then_block,
                else_block,
                ..
            } => self.eval_if_let(pattern, scrut, then_block, else_block, ctx),
            E::Try {
                body,
                binder,
                handler,
                ..
            } => self.eval_try(body, binder, handler, ctx),
            E::Match {
                scrut, arms, span, ..
            } => self.eval_match(scrut, arms, *span, ctx),
            E::Variant {
                type_path,
                variant,
                args,
                span,
            } => self.build_variant(type_path, variant, args, *span, ctx),
            // Trivial value literals were handled by `eval_value_literal`
            // at the top of this function.
            E::Bool(_)
            | E::I8(_)
            | E::I16(_)
            | E::I32(_)
            | E::I64(_)
            | E::I128(_)
            | E::Isize(_)
            | E::U8(_)
            | E::U16(_)
            | E::U32(_)
            | E::U64(_)
            | E::U128(_)
            | E::Usize(_)
            | E::F32(_)
            | E::F64(_)
            | E::Utf8(_)
            | E::Ascii(_)
            | E::Utf16(_)
            | E::Utf32(_)
            | E::Symbol(..)
            | E::None
            | E::UnitLiteral { .. } => unreachable!("handled by eval_value_literal"),
        }
    }

    /// `E::InterpolatedString` arm. Joins the literal parts with each
    /// slot's formatted value, then encodes the result.
    fn eval_interpolated<'a>(
        &'a self,
        encoding: crate::lexer::StringEncoding,
        parts: &[ast::TemplatePart],
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        use crate::lexer::StringEncoding as Enc;
        // The result obeys the builtins' output-size limit: a `fn` that
        // recurses on `$"${s}${s}"` doubles a string per call, and would
        // otherwise run the host out of memory within a few dozen calls.
        let append = |joined: &mut String, piece: &str| -> Result<(), EvalError> {
            crate::functions::check_output_bytes(
                "interpolation",
                joined.len().checked_add(piece.len()),
            )
            .map_err(|msg| EvalError::builtin_type("interpolation", msg, span))?;
            joined.push_str(piece);
            Ok(())
        };
        let mut joined = String::new();
        for part in parts {
            match part {
                ast::TemplatePart::Literal(s) => append(&mut joined, s)?,
                ast::TemplatePart::Expr(e) => {
                    let v = self.eval_in(e, ctx)?;
                    append(&mut joined, &crate::functions::format_value(&v))?;
                }
            }
        }
        match encoding {
            Enc::Utf8 => Ok(Value::Utf8(joined)),
            Enc::Ascii => {
                if joined.chars().any(|c| (c as u32) >= 0x80) {
                    Err(EvalError::schema_violation(
                        crate::diagnostics::SchemaViolationKind::FieldTypeMismatch,
                        "interpolated ascii string contains a non-ASCII character",
                        span,
                    ))
                } else {
                    Ok(Value::Ascii(joined))
                }
            }
            Enc::Utf16 => Ok(Value::Utf16(joined.encode_utf16().collect())),
            Enc::Utf32 => Ok(Value::Utf32(joined.chars().collect())),
        }
    }

    /// `E::Identifier` arm. Locals (let-binding scope) shadow
    /// scope-walked names.
    fn eval_identifier<'a>(
        &'a self,
        name: &str,
        expr: &ast::Expr,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        if let Some(v) = ctx.lookup(name) {
            return Ok(v.clone());
        }
        let dr = self
            .scope_lookup(&ctx.scope, name)
            .ok_or_else(|| EvalError::unresolved_reference(name, span_of(expr)))??;
        let span = span_of(expr);
        // A document value nests without any literal around it: a block
        // reads as a record of its fields, which may read other blocks.
        value_depth::checked(
            materialise_dataref_value(dr, vec![name.to_string()], span)?,
            span,
        )
    }

    /// `E::Member` arm. Resolves the whole dotted path to a data
    /// reference, then materialises it.
    fn eval_member<'a>(
        &'a self,
        expr: &ast::Expr,
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let dr = self.eval_to_dataref(expr, ctx)?;
        let segments = bound_data_path_segments(expr, ctx)
            .or_else(|| expr_to_path_segments(expr))
            .unwrap_or_default();
        value_depth::checked(materialise_dataref_value(dr, segments, span)?, span)
    }

    /// `E::Binary` arm, including the short-circuiting operators.
    fn eval_binary<'a>(
        &'a self,
        op: ast::BinOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        // `a ?? b`: the left value unless it is `none` — the
        // right side only evaluates when needed.
        if matches!(op, ast::BinOp::Coalesce) {
            let l = self.eval_in(lhs, ctx)?;
            if !matches!(l, Value::None) {
                return Ok(l);
            }
            return self.eval_in(rhs, ctx);
        }
        // Short-circuit logical ops.
        if matches!(op, ast::BinOp::And | ast::BinOp::Or) {
            let l = self.eval_in(lhs, ctx)?;
            let lb = as_bool(&l, op, span)?;
            let short = matches!(op, ast::BinOp::And) && !lb || matches!(op, ast::BinOp::Or) && lb;
            if short {
                return Ok(Value::Bool(lb));
            }
            let r = self.eval_in(rhs, ctx)?;
            let rb = as_bool(&r, op, span)?;
            return Ok(Value::Bool(rb));
        }
        let l = self.eval_in(lhs, ctx)?;
        let r = self.eval_in(rhs, ctx)?;
        apply_binary(op, l, r, span).map_err(|error| match exponent_split(op, lhs, rhs, span) {
            Some(help) => error.with_type_mismatch_help(help),
            None => error,
        })
    }

    /// `E::ListLit` arm.
    fn eval_list_lit<'a>(
        &'a self,
        elements: &[ast::Expr],
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let out = self.eval_args(elements, ctx)?;
        value_depth::checked(Value::List(std::sync::Arc::new(out)), span)
    }

    /// `E::Record` arm. A bare record literal evaluates to an anonymous
    /// `Value::Record`. When the surrounding context declares a union
    /// type, the consumer (field materialisation, variant args, fn-call
    /// args) coerces it to the matching `Value::Variant` by shape via
    /// `coerce_value_to_type`.
    fn eval_record_lit<'a>(
        &'a self,
        fields: &[ast::NamedArg],
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let mut map = std::collections::BTreeMap::new();
        for f in fields {
            map.insert(f.name.clone(), self.eval_in(&f.value, ctx)?);
        }
        value_depth::checked(Value::record(Vec::new(), map), span)
    }

    /// `E::If` arm.
    fn eval_if<'a>(
        &'a self,
        cond: &ast::Expr,
        then_block: &ast::Expr,
        else_block: Option<&ast::Expr>,
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let c = self.eval_in(cond, ctx)?;
        let b = as_bool(&c, ast::BinOp::And, span)?;
        match (b, else_block) {
            (true, _) => self.eval_in(then_block, ctx),
            // No `else`: the untaken branch is `none`.
            (false, None) => Ok(Value::None),
            (false, Some(e)) => self.eval_in(e, ctx),
        }
    }

    /// `E::Try` arm. Catches every evaluation error from the body —
    /// builtin failures, cycles, propagated field errors — binding its
    /// rendered message to the catch name.
    fn eval_try<'a>(
        &'a self,
        body: &ast::Expr,
        binder: &str,
        handler: &ast::Expr,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        match self.eval_in(body, ctx) {
            Ok(v) => Ok(v),
            Err(e) => {
                let msg = Value::Utf8(e.to_string());
                let mut frame = ctx.push_frame();
                frame.bind(binder.to_string(), msg, None);
                self.eval_in(handler, &mut frame)
            }
        }
    }

    /// `E::Function` arm. Snapshots surrounding locals as the function
    /// value's lexical capture. Document-scope identifiers (fields,
    /// blocks, …) resolve at call time, so they don't need snapshotting.
    fn eval_function_lit(f: &ast::FunctionLit, ctx: &EvalCtx<'_>) -> Result<Value, EvalError> {
        let params: Vec<FnParam> = f
            .params
            .iter()
            .map(|p| FnParam::new(p.name.clone(), p.ty.clone(), p.optional))
            .collect();
        let captured = ctx.locals.clone();
        let literal = FnValue::new(
            params,
            f.return_ty.clone(),
            f.return_optional,
            f.body.clone(),
        )
        .with_captures(captured)
        .with_span(f.span);
        value_depth::checked(Value::Function(literal), f.span)
    }

    /// Evaluate every argument expression left-to-right. Pulled out
    /// because `eval_call` evaluates args in three different sub-paths
    /// (user fn, builtin, dynamic callee) — same loop body each time.
    fn eval_args<'a>(
        &'a self,
        args: &[ast::Expr],
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Vec<Value>, EvalError> {
        let mut out = Vec::with_capacity(args.len());
        for arg in args {
            out.push(self.eval_in(arg, ctx)?);
        }
        Ok(out)
    }

    /// `E::Call` arm. Resolution order: when `callee` is a bare
    /// identifier, prefer a `Value::Function` in locals/scope; fall
    /// back to the builtin registry by name. Any other callee
    /// expression is evaluated and must resolve to a function value.
    fn eval_call<'a>(
        &'a self,
        callee: &ast::Expr,
        args: &[ast::Expr],
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        use ast::Expr as E;
        if let E::Identifier(name, _) = callee {
            // Fast path: a registered builtin whose name provably cannot
            // be shadowed dispatches without the O(document) scope walk
            // `lookup_function` would run per call. `shadow_names` is a
            // superset of every name resolvable from static content; the
            // two dynamic binders it cannot see — renderer-injected
            // bindings and lazy in-block imports — stand the fast path
            // down via the frame checks, as does any same-named local.
            if self.env.builtin(name).is_some()
                && ctx.lookup(name).is_none()
                && !self.shadow_names().contains(name.as_str())
                && ctx.scope.frames().iter().all(|f| {
                    f.bindings
                        .as_ref()
                        .is_none_or(|b| b.iter().all(|(n, _)| n != name))
                        && !f.cells.has_block_imports()
                })
            {
                return self.eval_call_builtin(name, args, span, ctx);
            }
            if let Some(fv) = lookup_function(self, ctx, name) {
                let evald = self.eval_args(args, ctx)?;
                let _profile_guard = self
                    .profile_enter(crate::diagnostics::ProfileKey::UserFn { name: name.clone() });
                let site = CallSite {
                    name: Some(name),
                    args: Some(args),
                    span,
                    callback: None,
                };
                return self
                    .invoke_fn_at(&fv, &evald, ctx, &site)
                    .map_err(|e| call_err_at(e, name.clone(), span));
            }
            return self.eval_call_builtin(name, args, span, ctx);
        }
        let callee_val = self.eval_in(callee, ctx)?;
        let Value::Function(fv) = callee_val else {
            return Err(EvalError::non_callable(span));
        };
        let evald = self.eval_args(args, ctx)?;
        let _profile_guard = self.profile_enter(crate::diagnostics::ProfileKey::UserFn {
            name: String::new(),
        });
        // `steps.scale.apply(7)` calls the function by its member name.
        let site = CallSite {
            name: match callee {
                E::Member { name, .. } => Some(name.as_str()),
                _ => None,
            },
            args: Some(args),
            span,
            callback: None,
        };
        self.invoke_fn_at(&fv, &evald, ctx, &site)
    }

    /// Builtin-call subpath of `eval_call`. Held distinct because it
    /// handles three control-flow primitives (`format`, `error`/`panic`,
    /// `assert`) that don't fit the generic Pure/Hof dispatch.
    fn eval_call_builtin<'a>(
        &'a self,
        name: &str,
        args: &[ast::Expr],
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let Some(builtin) = self.env.builtin(name).cloned() else {
            return Err(EvalError::unknown_builtin(name.to_string(), span));
        };
        // `format(template, ...args)` is variadic — its registered
        // arity (0) is a sentinel that means "skip the arity check".
        if name != "format" && args.len() != builtin.arity {
            return Err(EvalError::builtin_arity(
                name.to_string(),
                builtin.arity,
                args.len(),
                span,
            ));
        }
        let evald = self.eval_args(args, ctx)?;
        let _profile_guard = self.profile_enter(crate::diagnostics::ProfileKey::Builtin {
            name: name.to_string(),
        });
        // Special-case `error(msg)` / `panic(msg)`: raise a structured
        // UserError rather than the generic BuiltinTypeMismatch path.
        // Keeps these primitives first-class without bending the
        // builtin trait machinery.
        if (name == "error" || name == "panic") && evald.len() == 1 {
            let msg = string_arg_or_err(name, &evald[0], span, "expected utf8 string")?;
            return Err(EvalError::user_error(msg, span));
        }
        // `assert(cond, msg)` — when cond is false raise UserError;
        // when true return None.
        if name == "assert" && evald.len() == 2 {
            if matches!(&evald[0], Value::Bool(true)) {
                return Ok(Value::None);
            }
            let msg = string_arg_or_err(name, &evald[1], span, "message must be utf8")?;
            return Err(EvalError::user_error(msg, span));
        }
        // `eval(src)` — parse `src` as a WCL expression and evaluate it in
        // the *current* scope (it sees surrounding let-bindings + document
        // names). Needs `self` + `ctx`, so it's special-cased here rather
        // than going through the registered (stub) builtin body.
        if name == "eval" && evald.len() == 1 {
            let code = string_arg_or_err(name, &evald[0], span, "expected utf8 string")?;
            let expr = crate::parse_expr(&code, "<eval>")
                .map_err(|e| EvalError::builtin_type(name.to_string(), e.to_string(), span))?;
            // Spans inside the result count into `code`, not into any
            // file of the document.
            return self.eval_in(&expr, ctx).map_err(|error| {
                error.with_origin(&miette::NamedSource::new(
                    "<eval>",
                    std::sync::Arc::<str>::from(code),
                ))
            });
        }
        let result = match &builtin.kind {
            crate::functions::BuiltinKind::Pure(body) => (body)(&evald),
            crate::functions::BuiltinKind::Hof(body) => {
                let mut caller = EvalCaller {
                    doc: self,
                    ctx,
                    span,
                    builtin: name,
                    args,
                    calls: 0,
                    err: None,
                };
                let res = (body)(&mut caller, &evald);
                if let Some(e) = caller.err.take() {
                    return Err(e);
                }
                res
            }
        }
        .map_err(|msg| EvalError::builtin_type(name.to_string(), msg, span))?;
        value_depth::checked(result, span)
    }

    /// `E::Block { lets, tail, .. }` arm. Pushes a fresh locals frame,
    /// binds each let in order, evaluates the tail, and pops the frame.
    fn eval_block<'a>(
        &'a self,
        lets: &[ast::LetBinding],
        tail: &ast::Expr,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let mut frame = ctx.push_frame();
        for binding in lets {
            let v = self
                .eval_in(&binding.value, &mut frame)?
                .bound_as(&binding.name);
            // Diagnostics name a record literal's declared type; work it
            // out only when the value holds one.
            let declared = if wants_declared(&v) {
                self.declared_type_of(&binding.value, &frame)
            } else {
                None
            };
            frame.bind(binding.name.clone(), v, declared);
        }
        self.eval_in(tail, &mut frame)
    }

    /// Bind the names a pattern matched, each with the type it was
    /// declared as when its value holds a record literal: a variant's
    /// payload type, or the scrutinee's own for a name bound to the
    /// whole value.
    pub(super) fn bind_pattern<'a>(
        &'a self,
        frame: &mut EvalCtx<'a>,
        pattern: &ast::Pattern,
        scrut: &ast::Expr,
        value: &Value,
        bindings: Vec<(String, Value)>,
    ) {
        // Every type is worked out before anything is bound, so the
        // scrutinee is read in the scope it was evaluated in.
        let mut scrutinee: Option<Option<Declared>> = None;
        let declared: Vec<Option<Declared>> = bindings
            .iter()
            .map(|(name, val)| {
                if !wants_declared(val) {
                    return None;
                }
                self.pattern_binding_declared(pattern, value, name, &mut || {
                    scrutinee
                        .get_or_insert_with(|| self.declared_type_of(scrut, frame))
                        .clone()
                })
            })
            .collect();
        for ((name, val), declared) in bindings.into_iter().zip(declared) {
            frame.bind(name, val, declared);
        }
    }

    /// `E::IfLet` arm. On pattern match, push the bindings as a locals
    /// frame and evaluate `then_block`; otherwise evaluate `else_block`
    /// with no new bindings.
    fn eval_if_let<'a>(
        &'a self,
        pattern: &ast::Pattern,
        scrut: &ast::Expr,
        then_block: &ast::Expr,
        else_block: &ast::Expr,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let v = self.eval_in(scrut, ctx)?;
        if let Some(bindings) = match_pat::match_pattern(pattern, &v) {
            let mut frame = ctx.push_frame();
            self.bind_pattern(&mut frame, pattern, scrut, &v, bindings);
            return self.eval_in(then_block, &mut frame);
        }
        self.eval_in(else_block, ctx)
    }

    /// `E::Match` arm. Tries each `(arm, pattern)` pair in source
    /// order; on a successful match runs the optional guard, then
    /// evaluates the arm body in a locals frame holding the bindings.
    /// The `LocalsFrame` guard makes truncate-on-early-return
    /// automatic, so unlike the previous open-coded version this path
    /// doesn't need repeated manual `truncate()` calls.
    fn eval_match<'a>(
        &'a self,
        scrut: &ast::Expr,
        arms: &[ast::MatchArm],
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        let v = self.eval_in(scrut, ctx)?;
        for arm in arms {
            for pat in &arm.patterns {
                let Some(bindings) = match_pat::match_pattern(pat, &v) else {
                    continue;
                };
                let mut frame = ctx.push_frame();
                self.bind_pattern(&mut frame, pat, scrut, &v, bindings);
                if let Some(guard) = &arm.guard {
                    match self.eval_in(guard, &mut frame)? {
                        Value::Bool(true) => {}
                        Value::Bool(false) => continue,
                        other => {
                            return Err(EvalError::guard_not_bool(
                                other.type_name(),
                                span_of(guard),
                            ));
                        }
                    }
                }
                return self.eval_in(&arm.body, &mut frame);
            }
        }
        Err(EvalError::match_no_arm(span))
    }

    /// Apply a `Value::Function` to the supplied argument values. Swaps
    /// `ctx.locals` for the function's captures and parameters, evaluates
    /// the body, and restores the caller's locals regardless of outcome.
    ///
    /// Closure semantics: the body sees the locals captured where the
    /// literal was written and its own parameters; document-scope names
    /// resolve through the caller's `scope` chain at call time.
    pub(crate) fn invoke_fn_value<'a>(
        &'a self,
        f: &FnValue,
        args: &[Value],
        ctx: &mut EvalCtx<'a>,
        span: Span,
    ) -> Result<Value, EvalError> {
        self.invoke_fn_at(f, args, ctx, &CallSite::bare(span))
    }

    /// [`Self::invoke_fn_value`] for a call written in source: `site`
    /// names the callee and holds the argument expressions, so a
    /// signature error can say which function and point at the argument.
    ///
    /// Each argument is held to its parameter's type and the result to
    /// the return type, under the rule a field declared with that type
    /// follows (see [`signature`](super::signature)).
    pub(crate) fn invoke_fn_at<'a>(
        &'a self,
        f: &FnValue,
        args: &[Value],
        ctx: &mut EvalCtx<'a>,
        site: &CallSite<'_>,
    ) -> Result<Value, EvalError> {
        let span = site.span;
        if args.len() != f.params().len() {
            return Err(EvalError::call_arity(f.params().len(), args.len(), span));
        }
        if let Some(max) = self.env.max_calls()
            && self
                .calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                >= max
        {
            return Err(EvalError::call_limit_exceeded(max, span));
        }
        // A call is one frame on the thread's evaluation stack, sharing
        // its depth cap with the fields and lets calls force in turn, so
        // recursion through a `fn` can't blow the Rust stack.
        let _call = eval_stack::enter(FrameKey::Call)
            .map_err(|_| EvalError::call_depth_exceeded(MAX_EVAL_DEPTH, span))?;
        // The body's locals are its lexical captures, then its parameters
        // — later entries shadow earlier ones on right-to-left lookup.
        // None of the caller's locals: were they visible, every closure
        // literal the body evaluates would capture them as well, so a
        // closure recursing back through its enclosing `fn` would double
        // its captures, and the work of each call, at every level.
        let admitted = self.admit_arguments(f, args, site, ctx)?;
        let mut locals = Vec::with_capacity(f.captured.len() + args.len());
        locals.extend(f.captured.iter().cloned());
        // Captures carry no declared type; a parameter carries its
        // annotation, for diagnostics that name a record's type.
        let ns = self.ctx_ns(ctx);
        let mut local_types = vec![None; locals.len()];
        for (param, value) in f.params().iter().zip(admitted) {
            locals.push((param.name().to_string(), value));
            local_types.push(Some(Declared::new(param.ty().clone(), ns)));
        }
        let caller_locals = std::mem::replace(&mut ctx.locals, locals);
        let caller_types = std::mem::replace(&mut ctx.local_types, local_types);
        // The body may live in another file than the call: name that
        // file, unless something deeper in the body already did. The
        // return check runs before the caller's locals come back, so a
        // refusal can name the type the body's own locals declare.
        let result = self
            .eval_in(&f.body, ctx)
            .map_err(|error| self.with_body_origin(error, &f.body))
            .and_then(|value| self.admit_return(f, value, site, ctx));
        ctx.locals = caller_locals;
        ctx.local_types = caller_types;
        result
    }

    /// Tag `error`, raised while evaluating the function body `body`,
    /// with the file the body was written in. Leaves an error that
    /// already names its file, or one from a body no source holds, as
    /// it is.
    pub(super) fn with_body_origin(
        &self,
        error: EvalError,
        body: &std::sync::Arc<ast::Expr>,
    ) -> EvalError {
        if error.origin().is_some() {
            return error;
        }
        match self.source_of_expr_node(std::sync::Arc::as_ptr(body) as usize) {
            Some(source) => error.with_origin(&source),
            None => error,
        }
    }

    /// Construct a [`Value::Variant`] from a parsed `Type::Variant`
    /// expression. Resolves the union by `type_path` (with the
    /// document's `file_ns` as a candidate prefix), validates the args
    /// shape against the declared variant body, evaluates each arg,
    /// and stashes them into the appropriate `VariantPayload`. Field
    /// *type* checking is left to schema validation.
    pub(crate) fn build_variant<'a>(
        &'a self,
        type_path: &[String],
        variant: &str,
        args: &ast::VariantArgs,
        span: Span,
        ctx: &mut EvalCtx<'a>,
    ) -> Result<Value, EvalError> {
        // Resolve the union through full namespace-aware resolution
        // (own namespace, aliases/wildcards, imported-library namespaces,
        // absolute), falling back to the bare path.
        let resolved = self
            .resolve_path_in(type_path, &self.file_ns)
            .map(|p| p.join("."))
            .unwrap_or_else(|| type_path.join("."));
        let found_union: Option<&ast::UnionDecl> = self
            .union_decl(&resolved)
            .map(|u| u.ast)
            .or_else(|| self.union_decl(&type_path.join(".")).map(|u| u.ast));
        let Some(union_ast) = found_union else {
            return Err(EvalError::unknown_union(type_path.join("."), span));
        };
        let union_fqn = union_ast.name.clone();
        let effective = self.effective_variants_of(union_ast)?;
        let Some(variant_decl) = effective.iter().copied().find(|v| v.name == variant) else {
            return Err(EvalError::unknown_variant(
                union_fqn.join("."),
                variant.to_string(),
                span,
            ));
        };
        let payload = match (&variant_decl.body, args) {
            (ast::VariantBody::Unit, ast::VariantArgs::Unit) => crate::value::VariantPayload::Unit,
            (ast::VariantBody::TypeRef { .. }, ast::VariantArgs::Positional(e)) => {
                let v = self.eval_in(e, ctx)?;
                crate::value::VariantPayload::Positional(Box::new(v))
            }
            (ast::VariantBody::InterfaceRef { iface, .. }, ast::VariantArgs::Positional(e)) => {
                let v = self.eval_in(e, ctx)?;
                self.check_value_implements_iface(&v, iface, span)?;
                crate::value::VariantPayload::Positional(Box::new(v))
            }
            (
                ast::VariantBody::Record {
                    fields: decl_fields,
                    ..
                },
                ast::VariantArgs::Record {
                    fields: named_args, ..
                },
            ) => {
                let mut map = std::collections::BTreeMap::new();
                // Each declared field must be supplied — except an
                // optional (`field?`) one, which defaults to `none` when
                // omitted. The explicit `Union::Variant { … }` form names
                // the variant, so omitting an optional field is
                // unambiguous (unlike bare-record shape inference, which
                // still needs the full field set to pick a variant).
                for decl_field in decl_fields {
                    let Some(arg) = named_args.iter().find(|na| na.name == decl_field.name) else {
                        if decl_field.optional {
                            map.insert(decl_field.name.clone(), Value::None);
                            continue;
                        }
                        return Err(EvalError::variant_shape_mismatch(
                            format!("field '{}'", decl_field.name),
                            "missing",
                            span,
                        ));
                    };
                    let v = self.eval_in(&arg.value, ctx)?;
                    // Coerce a bare record nested in a union-typed
                    // variant field to its matching variant by shape.
                    let v = super::types::coerce_value_to_type(self, v, &decl_field.ty, span)?;
                    map.insert(decl_field.name.clone(), v);
                }
                // Reject extras — keeps the runtime value strictly
                // shaped to the declared variant body.
                for arg in named_args {
                    if !decl_fields.iter().any(|f| f.name == arg.name) {
                        return Err(EvalError::variant_shape_mismatch(
                            format!("declared fields of {}::{}", union_fqn.join("."), variant),
                            format!("unexpected field '{}'", arg.name),
                            span,
                        ));
                    }
                }
                crate::value::VariantPayload::Record(std::sync::Arc::new(map))
            }
            (expected_body, given) => {
                let expected = match expected_body {
                    ast::VariantBody::Unit => "no arguments",
                    ast::VariantBody::TypeRef { .. } => "positional argument",
                    ast::VariantBody::InterfaceRef { .. } => "positional argument (interface ref)",
                    ast::VariantBody::Record { .. } => "record arguments",
                };
                let got = match given {
                    ast::VariantArgs::Unit => "no arguments",
                    ast::VariantArgs::Positional(_) => "positional argument",
                    ast::VariantArgs::Record { .. } => "record arguments",
                };
                return Err(EvalError::variant_shape_mismatch(expected, got, span));
            }
        };
        let value = Value::Variant {
            union: union_fqn,
            variant: variant.to_string(),
            payload,
        };
        value_depth::checked(value, span)
    }

    /// Effective variants of a union: parent unions' variants first
    /// (depth-first across the `extends` chain), then the union's own
    /// variants, deduplicating by name (parent first wins; collisions
    /// are caught separately by validation). Detects cycles and
    /// returns `EvalError::UnionCycle`.
    pub(crate) fn effective_variants_of<'a>(
        &'a self,
        union_ast: &'a ast::UnionDecl,
    ) -> Result<Vec<&'a ast::UnionVariant>, EvalError> {
        let mut out: Vec<&ast::UnionVariant> = Vec::new();
        let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut visiting: std::collections::HashSet<String> = std::collections::HashSet::new();
        self.collect_effective_variants(union_ast, &mut out, &mut seen_names, &mut visiting)?;
        Ok(out)
    }

    /// Resolve a `union extends` parent reference. Prefers the
    /// file-namespace-qualified form (matching how the parent was
    /// indexed) and falls back to the bare path. Returns `None` if
    /// neither form is a registered union.
    fn resolve_parent_union(&self, parent_path: &[String]) -> Option<&ast::UnionDecl> {
        let bare = parent_path.join(".");
        if let Some(resolved) = self.resolve_path_in(parent_path, &self.file_ns)
            && let Some(p) = self.union_decl(&resolved.join("."))
        {
            return Some(p.ast);
        }
        self.union_decl(&bare).map(|p| p.ast)
    }

    /// Compose a union's own variants with those it inherits, bounded so a
    /// cyclic `extends` chain cannot hang the walk.
    fn collect_effective_variants<'a>(
        &'a self,
        u: &'a ast::UnionDecl,
        out: &mut Vec<&'a ast::UnionVariant>,
        seen: &mut std::collections::HashSet<String>,
        visiting: &mut std::collections::HashSet<String>,
    ) -> Result<(), EvalError> {
        let key = u.name.join(".");
        if visiting.contains(&key) {
            return Err(EvalError::union_cycle(key, u.span));
        }
        visiting.insert(key.clone());
        // Parents first (depth-first), then own variants.
        for parent_path in &u.extends {
            let p = self
                .resolve_parent_union(parent_path)
                .ok_or_else(|| EvalError::unknown_union(parent_path.join("."), u.span))?;
            self.collect_effective_variants(p, out, seen, visiting)?;
        }
        for v in &u.variants {
            if seen.insert(v.name.clone()) {
                out.push(v);
            }
            // Collisions silently drop the later definition — declaration
            // validation reports them as DuplicateVariant errors.
        }
        visiting.remove(&key);
        Ok(())
    }

    /// Check that `value`'s effective fields cover the interface's
    /// declared fields with matching types — for `VariantBody::InterfaceRef`.
    ///
    /// Scope: values that carry a named field map — a variant with a
    /// record payload, or a bare `Value::Record` — are structurally
    /// introspected. Other value shapes (closures, lists, tensors,
    /// scalars) pass through permissively, since value→type
    /// introspection for them would require runtime type tags the
    /// language doesn't currently carry.
    pub(crate) fn check_value_implements_iface(
        &self,
        value: &Value,
        iface_path: &[String],
        span: Span,
    ) -> Result<(), EvalError> {
        // Resolve the interface declaration through namespace-aware
        // resolution (own ns, aliases/wildcards, imported namespaces),
        // falling back to the bare path.
        let resolved = self
            .resolve_path_in(iface_path, &self.file_ns)
            .map(|p| p.join("."))
            .unwrap_or_else(|| iface_path.join("."));
        let iface_decl: Option<&ast::InterfaceDecl> = self
            .interface(&resolved)
            .map(|i| i.ast)
            .or_else(|| self.interface(&iface_path.join(".")).map(|i| i.ast));
        let Some(iface) = iface_decl else {
            return Err(EvalError::unknown_union(iface_path.join("."), span));
        };
        match iface_misfit(self, value, iface) {
            None => Ok(()),
            Some(misfit) => {
                let (expected, got) = misfit.shape_mismatch_parts();
                Err(EvalError::variant_shape_mismatch(expected, got, span))
            }
        }
    }

    /// Walk a path expression and return the navigator for its
    /// resolved target.
    pub(crate) fn eval_to_dataref<'a>(
        &'a self,
        expr: &ast::Expr,
        ctx: &EvalCtx<'a>,
    ) -> Result<DataRef<'a>, EvalError> {
        use ast::Expr as E;
        match expr {
            E::Identifier(name, _) => {
                // Locals (let-bindings, function parameters) shadow
                // scope-walked names. Wrap the value as a DataRef so
                // downstream member access can project record/variant
                // fields without re-evaluating the receiver.
                if let Some(v) = ctx.lookup(name) {
                    return self.value_to_dataref(v.clone(), ctx, span_of(expr));
                }
                // Outer `?` turns a missing name into "unresolved
                // reference"; the inner `Result` (a let's eval/cycle
                // error) propagates as-is.
                self.scope_lookup(&ctx.scope, name)
                    .ok_or_else(|| EvalError::unresolved_reference(name, span_of(expr)))?
            }
            E::SelfKw(_) => Ok(self.self_dataref(&ctx.scope)),
            E::ParentKw(span) => self
                .parent_dataref(&ctx.scope)
                .ok_or_else(|| EvalError::unresolved_reference("parent at document root", *span)),
            E::Member { recv, name, span } => {
                let recv_result = self.member_receiver(recv, ctx);
                // A field's children are its value's fields. Those are
                // read last, below, so a dotted path that names a
                // declaration keeps resolving to it.
                if let Ok(recv_dr) = &recv_result
                    && recv_dr.as_field().is_none()
                    && let Some(child) = recv_dr.child(name)
                {
                    return Ok(child);
                }
                // Fall back to resolving the whole dotted path as a
                // (possibly namespaced) FQN: `lib.Gizmo` names a
                // declaration whose `lib` prefix is a namespace, not a
                // resolvable node, so segment-by-segment traversal
                // can't reach it.
                if let Some(segs) = super::expr_to_path_segments(expr) {
                    let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
                    let ctx_ns = ctx
                        .scope
                        .frames()
                        .last()
                        .map(|f| f.file_ns)
                        .unwrap_or(&self.file_ns);
                    if let Some(dr) = self.resolve_segments_in(&segs, ctx_ns) {
                        return Ok(dr);
                    }
                }
                let mut recv_dr = recv_result?;
                // A `&T` field pointing at a block reads the member as if
                // the block had been named directly. So does a reference
                // carried as a value (read out of a record, or returned by
                // a call), re-resolved the way a local holding one is.
                let followed = match recv_dr.inner() {
                    DataKind::VariantValue(v @ Value::DataPath { .. }) => {
                        Some(self.value_to_dataref(v.clone(), ctx, *span))
                    }
                    _ => recv_dr.followed_reference(),
                };
                if let Some(target) = followed {
                    recv_dr = target?;
                    if let Some(child) = recv_dr.child(name) {
                        return Ok(child);
                    }
                }
                // A block whose in-block import failed to load might
                // have had the member in that file.
                if let DataKind::Block(block) = recv_dr.inner()
                    && let Some(failure) = block.import_failure()
                {
                    return Err(failure);
                }
                // Not a document path: read the field out of the
                // receiver's value, when it is a record. A record literal
                // missing the field is named by the type the receiver was
                // declared to produce.
                recv_dr.member(name, &format_member_path(expr), *span, || {
                    self.declared_type_of(recv, ctx)
                        .as_ref()
                        .and_then(Document::declared_record_name)
                })
            }
            E::Paren { inner, .. } => self.eval_to_dataref(inner, ctx),
            other => Err(EvalError::not_a_reference(
                describe_expr(other),
                span_of(other),
            )),
        }
    }

    /// The receiver of a member access, as a navigator. A path
    /// (`a.b`, `self`, `(a)`) walks the document as
    /// [`eval_to_dataref`](Self::eval_to_dataref) does; any other
    /// expression — a call, an `if`, a block, a literal — is evaluated and
    /// its value read, so `at(rows, 0).name` reads the row's `name`.
    fn member_receiver<'a>(
        &'a self,
        recv: &ast::Expr,
        ctx: &EvalCtx<'a>,
    ) -> Result<DataRef<'a>, EvalError> {
        use ast::Expr as E;
        fn is_path(e: &ast::Expr) -> bool {
            match e {
                E::Identifier(..) | E::SelfKw(_) | E::ParentKw(_) | E::Member { .. } => true,
                E::Paren { inner, .. } => is_path(inner),
                _ => false,
            }
        }
        if is_path(recv) {
            return self.eval_to_dataref(recv, ctx);
        }
        // Evaluation pushes and pops its own locals; a copy keeps the
        // caller's context untouched without needing it mutable.
        let mut local = ctx.clone();
        let v = self.eval_in(recv, &mut local)?;
        self.value_to_dataref(v, ctx, span_of(recv))
    }

    /// Wrap an evaluated value as a navigator. A reference handle
    /// (`Value::DataPath`) re-resolves to the node it names, so member
    /// access walks on from there; any other value is a leaf whose
    /// record fields member access can read.
    fn value_to_dataref<'a>(
        &'a self,
        v: Value,
        ctx: &EvalCtx<'a>,
        span: Span,
    ) -> Result<DataRef<'a>, EvalError> {
        let Value::DataPath { segments, .. } = &v else {
            return Ok(DataRef::from_variant_value(v));
        };
        let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
        let ctx_ns = ctx
            .scope
            .frames()
            .last()
            .map(|f| f.file_ns)
            .unwrap_or(&self.file_ns);
        self.resolve_segments_in(&segments, ctx_ns)
            .ok_or_else(|| EvalError::unresolved_reference(segments.join("."), span))
    }

    /// Rebuild a [`Block`] view for the frame at index `i` of `scope`'s
    /// frame chain. The new block's own scope is the slice of frames
    /// strictly *before* `i`, which is what every scope-walking caller
    /// needs (looking up a name from frame `i` should see ancestors but
    /// not siblings).
    fn frame_as_block<'a>(&'a self, scope: &Scope<'a>, i: usize) -> Block<'a> {
        let frames = scope.frames();
        Block {
            ast: frames[i].ast,
            cells: frames[i].cells,
            doc: self,
            file_ns: frames[i].file_ns,
            kind_override: frames[i].kind_override,
            scope: Scope::from_frames(&frames[..i]),
        }
    }

    /// Resolve a single name against the scope chain (innermost
    /// frame first) and fall through to the document root.
    ///
    /// At each frame a `let` binding is tried before the frame's
    /// fields/blocks, so an inner `let` shadows a same-named field and
    /// inner scopes win over outer ones. Returns `None` when the name
    /// is unresolved; `Some(Err(..))` when a matched `let`'s value
    /// fails to evaluate (e.g. a cycle), so callers surface the real
    /// error instead of "unresolved reference".
    ///
    /// A let/field match that is **mid-evaluation** is the very binding
    /// whose RHS is being resolved (evaluation is single-threaded), so
    /// it is skipped and the walk continues outward — `port = port`
    /// under a repeater binding `port` means the repeater's value, not
    /// a self-reference. The first skipped match is remembered: when
    /// nothing outward resolves, returning it reproduces the
    /// genuine-cycle diagnostic (`a = a` with no outer `a`). The
    /// skipped candidate is **not** evaluated eagerly — forcing a
    /// mid-evaluation cell would poison it with a cycle error even when
    /// an outer binding goes on to resolve the name.
    pub(crate) fn scope_lookup<'a>(
        &'a self,
        scope: &Scope<'a>,
        name: &str,
    ) -> Option<Result<DataRef<'a>, EvalError>> {
        enum Skipped<'a> {
            Let(crate::doc::views::LetView<'a>),
            Field(DataRef<'a>),
        }
        let mut skipped: Option<Skipped<'a>> = None;
        for i in (0..scope.frames().len()).rev() {
            // Host-injected bindings (a `@contextual` block's parameter
            // or loop variable) resolve first at this frame,
            // shadowing the frame's own fields/blocks like an inner `let`.
            if let Some(bindings) = &scope.frames()[i].bindings
                && let Some((_, v)) = bindings.iter().find(|(n, _)| n == name)
            {
                return Some(Ok(DataRef::from_variant_value(v.clone())));
            }
            let block = self.frame_as_block(scope, i);
            // Skip the frame's per-item scans outright when its
            // bindable-name set (built once per cell) can't match —
            // the common case for a root let / named fn resolved from
            // a deeply nested call site.
            if block.can_bind_name(name) {
                let inside = Scope::from_frames(&scope.frames()[..=i]);
                if let Some(letv) = block.find_let(name, &inside) {
                    if letv.mid_evaluation() {
                        skipped.get_or_insert(Skipped::Let(letv));
                    } else {
                        return Some(letv.value().map(DataRef::from_variant_value));
                    }
                }
                if let Some(child) = DataRef::from_block(block).child(name) {
                    let mid = matches!(
                        child.inner(),
                        DataKind::Field(f) if f.mid_evaluation()
                    );
                    if mid {
                        skipped.get_or_insert(Skipped::Field(child));
                    } else {
                        return Some(Ok(child));
                    }
                }
            }
            // The name is not bound here, but an in-block import of this
            // frame that failed to load might have bound it. Resolving
            // outward past it could pick a binding the import shadows,
            // so the lookup fails with the import's error instead.
            if scope.frames()[i].cells.has_block_imports()
                && let Some(failure) = self.frame_as_block(scope, i).import_failure()
            {
                return Some(Err(failure));
            }
        }
        if let Some(letv) = self.root_let(name) {
            if letv.mid_evaluation() {
                skipped.get_or_insert(Skipped::Let(letv));
            } else {
                return Some(letv.value().map(DataRef::from_variant_value));
            }
        }
        // Root fallthrough resolves declarations relative to the
        // evaluation site's namespace (the innermost frame's file), so a
        // bare type reference written inside a namespaced file finds its
        // sibling declarations.
        let ctx_ns = scope
            .frames()
            .last()
            .map(|f| f.file_ns)
            .unwrap_or(&self.file_ns);
        if let Some(dr) = self.resolve_root_in(name, ctx_ns) {
            return Some(Ok(dr));
        }
        match skipped {
            Some(Skipped::Let(letv)) => Some(letv.value().map(DataRef::from_variant_value)),
            Some(Skipped::Field(dr)) => Some(Ok(dr)),
            None => None,
        }
    }

    /// What `self` resolves to in this scope.
    fn self_dataref<'a>(&'a self, scope: &Scope<'a>) -> DataRef<'a> {
        match scope.frames().len().checked_sub(1) {
            Some(last_idx) => DataRef::from_block(self.frame_as_block(scope, last_idx)),
            None => DataRef::from_document(self),
        }
    }

    /// What `parent` resolves to, or `None` at the top level.
    fn parent_dataref<'a>(&'a self, scope: &Scope<'a>) -> Option<DataRef<'a>> {
        match scope.frames().len() {
            0 => None,
            1 => Some(DataRef::from_document(self)),
            n => Some(DataRef::from_block(self.frame_as_block(scope, n - 2))),
        }
    }
}

/// Recover the resolvable path behind member access on a local binding that
/// carries a reflective `DataPath`. The ordinary syntax path (`d.text`) is
/// not resolvable once `d` came from an enumerated declaration reference;
/// this preserves its bound FQN (`SvcNote.text`) instead.
fn bound_data_path_segments(expr: &ast::Expr, ctx: &EvalCtx<'_>) -> Option<Vec<String>> {
    match expr {
        ast::Expr::Identifier(name, _) => match ctx.lookup(name) {
            Some(Value::DataPath { segments, .. }) => Some(segments.clone()),
            _ => None,
        },
        ast::Expr::Member { recv, name, .. } => {
            let mut segments = bound_data_path_segments(recv, ctx)?;
            segments.push(name.clone());
            Some(segments)
        }
        ast::Expr::Paren { inner, .. } => bound_data_path_segments(inner, ctx),
        _ => None,
    }
}

/// The help for `2e-3` or `1E+5`: an integer, then `e`/`E`, a sign and
/// digits, written with no space between them. WCL reads an exponent
/// only after a decimal point, so that text lexes as the unit literal
/// `2e`, an operator, and the integer `3` — and fails as arithmetic on a
/// unit literal. `None` for any other operation.
fn exponent_split(op: ast::BinOp, lhs: &ast::Expr, rhs: &ast::Expr, span: Span) -> Option<String> {
    let sign = match op {
        ast::BinOp::Add => '+',
        ast::BinOp::Sub => '-',
        _ => return None,
    };
    let ast::Expr::UnitLiteral {
        value,
        unit,
        span: literal,
    } = lhs
    else {
        return None;
    };
    if unit != "e" && unit != "E" {
        return None;
    }
    let digits = match rhs {
        ast::Expr::I64(v) if *v >= 0 => v.to_string(),
        _ => return None,
    };
    // The sign and the digits follow the literal directly: `2e - 3` is
    // spaced like the subtraction it is.
    if span.end != literal.end + 1 + digits.len() {
        return None;
    }
    let magnitude = match_pat::number_lit_to_value(value);
    crate::diagnostics::scientific_notation_help(&magnitude, &format!("{unit}{sign}{digits}"))
}
