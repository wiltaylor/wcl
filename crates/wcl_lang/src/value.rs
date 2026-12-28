use serde::ser::SerializeMap;

use crate::ast::TypeRef;
use crate::stack::with_room;

/// Runtime values produced by evaluating WCL expressions.
///
/// **Serialization is one-way.** `Value` implements [`serde::Serialize`]
/// with a custom impl that emits idiomatic JSON (scalars as primitives,
/// lists as arrays, records as objects). It deliberately does **not**
/// implement [`serde::Deserialize`] — round-tripping arbitrary JSON
/// back into a `Value` loses the original numeric variant (i32 vs i64
/// vs u32 ...), which downstream evaluator paths assume is preserved.
/// Hosts that need a round-trippable representation should serialize
/// the [`TypeRef`] / declaration shape instead.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Value {
    /// A boolean.
    Bool(bool),

    /// Signed 8-bit integer.
    I8(i8),
    /// Signed 16-bit integer.
    I16(i16),
    /// Signed 32-bit integer.
    I32(i32),
    /// Signed 64-bit integer.
    I64(i64),
    /// Signed 128-bit integer.
    I128(i128),
    /// Pointer-sized signed integer.
    Isize(isize),

    /// Unsigned 8-bit integer.
    U8(u8),
    /// Unsigned 16-bit integer.
    U16(u16),
    /// Unsigned 32-bit integer.
    U32(u32),
    /// Unsigned 64-bit integer.
    U64(u64),
    /// Unsigned 128-bit integer.
    U128(u128),
    /// Pointer-sized unsigned integer.
    Usize(usize),

    /// 32-bit float.
    F32(f32),
    /// 64-bit float.
    F64(f64),

    /// A UTF-8 string.
    Utf8(String),
    /// An ASCII string.
    Ascii(String),
    /// A UTF-16 string, as code units.
    Utf16(Vec<u16>),
    /// A UTF-32 string, as scalar values.
    Utf32(Vec<char>),

    /// An identifier value — a name used as data, as block ids are.
    Identifier(String),
    /// A symbol, drawn from some `symbol_set`.
    Symbol(String),
    /// The absent value.
    None,

    /// Function values carry an opaque AST body. They serialize as
    /// JSON `null` so containing structures survive — the function
    /// itself doesn't round-trip.
    Function(FnValue),
    /// Lists share their storage (`Arc`): WCL values are immutable, so
    /// a reference to a cached list (a memoised document-level `let`,
    /// a field value, a builtin argument) is a pointer copy, not a
    /// deep clone. Before this, every reference deep-cloned — book-sized
    /// documents spent ~all of their build inside those clones
    /// (PERF-wdoc-let-memoisation.md). Use [`Value::list`] to build
    /// one and [`std::sync::Arc::unwrap_or_clone`] to mutate.
    List(std::sync::Arc<Vec<Value>>),
    /// A dense multi-dimensional array. Storage is shared like
    /// [`Value::List`]'s, for the same reason.
    Tensor {
        /// Extent along each dimension, outermost first.
        shape: Vec<u64>,
        /// Elements in row-major order.
        data: std::sync::Arc<Vec<Value>>,
    },
    /// One variant of a union, tagged with the union that declares it so
    /// two structurally identical variants of different unions stay
    /// distinguishable.
    Variant {
        /// FQN of the declaring union, e.g. `["company", "Shape"]`.
        union: Vec<String>,
        /// The variant's name within that union.
        variant: String,
        /// The variant's payload.
        payload: VariantPayload,
    },
    /// Anonymous-shape record value produced by built-in deconstruction
    /// (e.g. connection statements projected through `@connections`).
    /// `ty` carries the FQN of the declaration that produced the
    /// record so consumers can dispatch by type; `fields` holds the
    /// named slots in deterministic order.
    Record {
        /// FQN of the declaration that produced this record.
        ty: Vec<String>,
        /// The named slots, ordered by key so iteration is
        /// deterministic.
        fields: std::sync::Arc<std::collections::BTreeMap<String, Value>>,
    },
    /// First-class handle into the document tree that survived
    /// evaluation without auto-dereffing to a leaf value. Produced
    /// whenever an identifier or member chain resolves to a non-leaf
    /// `DataRef` (type, union, variant, type field, block, etc.).
    /// `kind` is the underlying `DataKind` tag for diagnostics;
    /// `segments` is the dotted FQN that re-resolves the same target
    /// from document root via `Caller::resolve`.
    DataPath {
        /// The underlying `DataKind` tag, for diagnostics.
        kind: String,
        /// Dotted FQN that re-resolves the same target from the
        /// document root.
        segments: Vec<String>,
    },
    /// Transient value for a literal unit (`5MiB`) that has been
    /// evaluated but not yet resolved against a declared type. It carries
    /// the raw `magnitude` and the `unit` name; type-directed coercion
    /// (`coerce_value_to_type`) multiplies by the type's `@unit` factor
    /// and replaces it with a concrete number. A `PendingUnit` that
    /// reaches any other sink (serialization, arithmetic) is a
    /// "unit literal without a type" error.
    PendingUnit {
        /// The raw number, before the unit factor is applied.
        magnitude: Box<Value>,
        /// The unit suffix as written.
        unit: String,
    },
}

/// Structural equality: the same variant, holding equal values. Numbers
/// of two types are never equal here (WCL's own `==` compares those by
/// magnitude).
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::I8(a), Value::I8(b)) => a == b,
            (Value::I16(a), Value::I16(b)) => a == b,
            (Value::I32(a), Value::I32(b)) => a == b,
            (Value::I64(a), Value::I64(b)) => a == b,
            (Value::I128(a), Value::I128(b)) => a == b,
            (Value::Isize(a), Value::Isize(b)) => a == b,
            (Value::U8(a), Value::U8(b)) => a == b,
            (Value::U16(a), Value::U16(b)) => a == b,
            (Value::U32(a), Value::U32(b)) => a == b,
            (Value::U64(a), Value::U64(b)) => a == b,
            (Value::U128(a), Value::U128(b)) => a == b,
            (Value::Usize(a), Value::Usize(b)) => a == b,
            (Value::F32(a), Value::F32(b)) => a == b,
            (Value::F64(a), Value::F64(b)) => a == b,
            (Value::Utf8(a), Value::Utf8(b)) => a == b,
            (Value::Ascii(a), Value::Ascii(b)) => a == b,
            (Value::Utf16(a), Value::Utf16(b)) => a == b,
            (Value::Utf32(a), Value::Utf32(b)) => a == b,
            (Value::Identifier(a), Value::Identifier(b)) => a == b,
            (Value::Symbol(a), Value::Symbol(b)) => a == b,
            (Value::None, Value::None) => true,
            // The ones that hold other values recurse.
            (Value::Function(a), Value::Function(b)) => with_room(|| a == b),
            (Value::List(a), Value::List(b)) => with_room(|| a == b),
            (
                Value::Tensor { shape, data },
                Value::Tensor {
                    shape: other_shape,
                    data: other_data,
                },
            ) => with_room(|| shape == other_shape && data == other_data),
            (
                Value::Variant {
                    union,
                    variant,
                    payload,
                },
                Value::Variant {
                    union: other_union,
                    variant: other_variant,
                    payload: other_payload,
                },
            ) => with_room(|| {
                union == other_union && variant == other_variant && payload == other_payload
            }),
            (
                Value::Record { ty, fields },
                Value::Record {
                    ty: other_ty,
                    fields: other_fields,
                },
            ) => with_room(|| ty == other_ty && fields == other_fields),
            (
                Value::DataPath { kind, segments },
                Value::DataPath {
                    kind: other_kind,
                    segments: other_segments,
                },
            ) => kind == other_kind && segments == other_segments,
            (
                Value::PendingUnit { magnitude, unit },
                Value::PendingUnit {
                    magnitude: other_magnitude,
                    unit: other_unit,
                },
            ) => magnitude == other_magnitude && unit == other_unit,
            _ => false,
        }
    }
}

impl serde::Serialize for Value {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::Bool(b) => s.serialize_bool(*b),
            Value::I8(n) => s.serialize_i8(*n),
            Value::I16(n) => s.serialize_i16(*n),
            Value::I32(n) => s.serialize_i32(*n),
            Value::I64(n) => s.serialize_i64(*n),
            Value::I128(n) => s.serialize_i128(*n),
            Value::Isize(n) => s.serialize_i64(*n as i64),
            Value::U8(n) => s.serialize_u8(*n),
            Value::U16(n) => s.serialize_u16(*n),
            Value::U32(n) => s.serialize_u32(*n),
            Value::U64(n) => s.serialize_u64(*n),
            Value::U128(n) => s.serialize_u128(*n),
            Value::Usize(n) => s.serialize_u64(*n as u64),
            Value::F32(n) => s.serialize_f32(*n),
            Value::F64(n) => s.serialize_f64(*n),
            Value::Utf8(t) | Value::Ascii(t) => s.serialize_str(t),
            Value::Utf16(units) => s.serialize_str(&String::from_utf16_lossy(units)),
            Value::Utf32(chars) => s.serialize_str(&chars.iter().collect::<String>()),
            Value::Identifier(n) | Value::Symbol(n) => s.serialize_str(n),
            Value::None | Value::Function(_) => s.serialize_unit(),
            Value::DataPath { kind, segments } => {
                let mut map = s.serialize_map(Some(2))?;
                map.serialize_entry("kind", kind)?;
                map.serialize_entry("path", segments)?;
                map.end()
            }
            Value::PendingUnit { unit, .. } => Err(serde::ser::Error::custom(format!(
                "unit literal '{unit}' has no declared type to resolve against"
            ))),
            Value::List(_)
            | Value::Tensor { .. }
            | Value::Variant { .. }
            | Value::Record { .. } => with_room(|| self.serialize_nested(s)),
        }
    }
}

impl Value {
    /// [`serialize`](serde::Serialize::serialize) for the values that
    /// hold others.
    fn serialize_nested<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        match self {
            Value::List(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for v in items.iter() {
                    seq.serialize_element(v)?;
                }
                seq.end()
            }
            Value::Tensor { shape, data } => {
                let mut map = s.serialize_map(Some(2))?;
                map.serialize_entry("shape", shape)?;
                map.serialize_entry("data", data)?;
                map.end()
            }
            Value::Variant {
                variant, payload, ..
            } => match payload {
                VariantPayload::Unit => s.serialize_str(variant),
                VariantPayload::Positional(v) => {
                    let mut map = s.serialize_map(Some(1))?;
                    map.serialize_entry(variant, v.as_ref())?;
                    map.end()
                }
                VariantPayload::Record(fields) => {
                    let mut map = s.serialize_map(Some(1))?;
                    map.serialize_entry(variant, fields)?;
                    map.end()
                }
            },
            Value::Record { fields, .. } => {
                let mut map = s.serialize_map(Some(fields.len()))?;
                for (k, v) in fields.iter() {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
            scalar => serde::Serialize::serialize(scalar, s),
        }
    }

    /// Build a list value (Arc-wrapping the storage — see the variant
    /// doc on [`Value::List`]).
    pub fn list(items: Vec<Value>) -> Value {
        Value::List(std::sync::Arc::new(items))
    }

    /// Build an anonymous-shape record value.
    pub fn record(ty: Vec<String>, fields: std::collections::BTreeMap<String, Value>) -> Value {
        Value::Record {
            ty,
            fields: std::sync::Arc::new(fields),
        }
    }
}

/// Runtime payload of a [`Value::Variant`], matching the shape of the
/// variant body declared on its [`UnionDecl`](crate::ast::UnionDecl).
/// Inherits `Value`'s one-way serialization story — emits idiomatic
/// JSON but doesn't deserialize.
#[derive(Debug, PartialEq, serde::Serialize)]
pub enum VariantPayload {
    /// `Empty none` — variant with no payload.
    Unit,
    /// `Polygon P` — single positional value typed as the variant's
    /// declared TypeRef.
    Positional(Box<Value>),
    /// `Circle { center: P, radius: f64 }` — named fields. Stored in a
    /// `BTreeMap` so `PartialEq` and `Debug` order deterministically;
    /// `Arc`-shared like [`Value::Record`] so payload clones are cheap.
    Record(std::sync::Arc<std::collections::BTreeMap<String, Value>>),
}

/// Copying a positional payload copies the value in it, level by level;
/// the other payloads share theirs.
impl Clone for VariantPayload {
    fn clone(&self) -> Self {
        match self {
            VariantPayload::Unit => VariantPayload::Unit,
            VariantPayload::Positional(value) => {
                with_room(|| VariantPayload::Positional(value.clone()))
            }
            VariantPayload::Record(fields) => VariantPayload::Record(fields.clone()),
        }
    }
}

/// A function value: a parameter list, a return type, and an opaque body.
///
/// The body is preserved as an AST expression internally so equality of
/// function values takes the body into account, but it is not part of the
/// public surface (no evaluator yet — there is nothing the consumer can do
/// with it).
///
/// Equality compares the signature, the body and the captures; the
/// [`name`](Self::name) a binding gave the value is not part of it.
#[derive(Debug, Clone)]
pub struct FnValue {
    /// Declared parameters, in order.
    params: Vec<FnParam>,
    /// The declared return type, without any `?`.
    return_ty: TypeRef,
    /// `true` when the return type was written `T?`: the body may also
    /// produce `none`.
    return_optional: bool,
    /// The function body. Shared rather than owned so cloning an
    /// `FnValue` per call does not deep-clone the AST.
    pub(crate) body: std::sync::Arc<crate::ast::Expr>,
    /// Snapshot of the evaluator's local bindings at the moment this
    /// function literal was constructed. On invocation, captured pairs
    /// are pushed onto the call's locals stack *before* the parameter
    /// binds — so captures participate in identifier lookup but are
    /// shadowed by parameters that reuse the same name.
    ///
    /// Document-scope identifiers (fields, blocks, types, unions)
    /// are *not* captured: the document is immutable after open, so
    /// they resolve correctly via scope walks at call time.
    ///
    /// Shared like the body: a closure may capture closures, and copying
    /// the function would otherwise copy every one of them.
    pub(crate) captured: std::sync::Arc<Vec<(String, Value)>>,
    /// The name of the first `let` or `fn` item that bound this value,
    /// for error messages about a call that reaches it with no name of
    /// its own (a callback handed to `map`). `None` for a literal no
    /// binding has named.
    name: Option<std::sync::Arc<str>>,
    /// Where the literal was written, in the file its body lives in. A
    /// signature error with no better place to point — a literal body
    /// carries no span of its own — points here. Not part of equality.
    pub(crate) span: crate::ast::Span,
}

impl PartialEq for FnValue {
    fn eq(&self, other: &Self) -> bool {
        self.params == other.params
            && self.return_ty == other.return_ty
            && self.return_optional == other.return_optional
            && self.body == other.body
            && self.captured == other.captured
    }
}

impl FnValue {
    /// Build a function value with no captured bindings.
    pub(crate) fn new(
        params: Vec<FnParam>,
        return_ty: TypeRef,
        return_optional: bool,
        body: std::sync::Arc<crate::ast::Expr>,
    ) -> Self {
        Self {
            params,
            return_ty,
            return_optional,
            body,
            captured: std::sync::Arc::default(),
            name: None,
            span: crate::ast::Span::new(0, 0),
        }
    }

    /// Record where the literal was written.
    pub(crate) fn with_span(mut self, span: crate::ast::Span) -> Self {
        self.span = span;
        self
    }

    /// Name this value after the binding that holds it, unless an
    /// earlier binding already did.
    pub(crate) fn named(mut self, name: &str) -> Self {
        if self.name.is_none() {
            self.name = Some(std::sync::Arc::from(name));
        }
        self
    }

    /// The name of the `let` or `fn` item that bound this value, if any.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Attach the evaluator locals this literal closed over.
    pub(crate) fn with_captures(mut self, captured: Vec<(String, Value)>) -> Self {
        self.captured = std::sync::Arc::new(captured);
        self
    }

    /// The declared parameters, in order.
    pub fn params(&self) -> &[FnParam] {
        &self.params
    }

    /// The declared return type, without any `?`.
    pub fn return_ty(&self) -> &TypeRef {
        &self.return_ty
    }

    /// `true` when the return type was written `T?`, so the function may
    /// also return `none`.
    pub fn return_optional(&self) -> bool {
        self.return_optional
    }

    /// The return type as written, `?` included (`utf8?`).
    pub fn return_ty_text(&self) -> String {
        optional_type_text(&self.return_ty, self.return_optional)
    }

    /// The signature as a `fn(…)` type would spell it, `?` marks
    /// included: `fn(utf8?, i64) -> utf8?`.
    pub fn type_text(&self) -> String {
        let params: Vec<String> = self.params.iter().map(FnParam::ty_text).collect();
        format!("fn({}) -> {}", params.join(", "), self.return_ty_text())
    }

    /// Pretty-print this function value back to its `fn(params) -> ret body`
    /// source form. Reconstructs an [`ast::FunctionLit`](crate::ast::FunctionLit) from the stored
    /// params / return type / body (spans are irrelevant to the printer) and
    /// renders it via the formatter. Used by the `ast_string` builtin.
    pub fn to_source(&self) -> String {
        use crate::ast;
        let zero = ast::Span::new(0, 0);
        let params = self
            .params
            .iter()
            .map(|p| ast::Parameter {
                name: p.name().to_string(),
                ty: p.ty().clone(),
                ty_span: zero,
                optional: p.optional(),
                span: zero,
                leading_trivia: Vec::new(),
                trailing_comment: None,
            })
            .collect();
        let lit = ast::FunctionLit {
            params,
            return_ty: self.return_ty.clone(),
            return_ty_span: zero,
            return_optional: self.return_optional,
            body: self.body.clone(),
            span: zero,
            trailing_trivia: Vec::new(),
        };
        crate::format::to_source_expr(&ast::Expr::Function(Box::new(lit)))
    }
}

/// One declared parameter of an [`FnValue`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FnParam {
    /// The parameter name, bound in the body.
    name: String,
    /// The declared type, without any `?`.
    ty: TypeRef,
    /// `true` for a parameter written `T?`, which also accepts `none`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    optional: bool,
}

/// `ty`, followed by `?` when `optional` — a signature type as written.
pub(crate) fn optional_type_text(ty: &TypeRef, optional: bool) -> String {
    if optional {
        format!("{ty}?")
    } else {
        ty.to_string()
    }
}

impl FnParam {
    /// Build a parameter from its name, declared type, and whether it
    /// was written `T?`.
    pub(crate) fn new(name: String, ty: TypeRef, optional: bool) -> Self {
        Self { name, ty, optional }
    }

    /// The parameter name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The declared type, without any `?`.
    pub fn ty(&self) -> &TypeRef {
        &self.ty
    }

    /// `true` for a parameter written `T?`, which also accepts `none`.
    pub fn optional(&self) -> bool {
        self.optional
    }

    /// The parameter's type as written, `?` included (`utf8?`).
    pub fn ty_text(&self) -> String {
        optional_type_text(&self.ty, self.optional)
    }
}

impl Value {
    /// This value as bound to `name` by a `let` or `fn` item: a function
    /// takes the name, for errors about calls that reach it unnamed.
    /// Every other value is unchanged.
    pub(crate) fn bound_as(self, name: &str) -> Self {
        match self {
            Value::Function(f) => Value::Function(f.named(name)),
            other => other,
        }
    }

    /// Convert a numeric `Value` to `u64` for use as a decorator count or
    /// slot index. Returns `None` for non-numeric values, negative signed
    /// values, or magnitudes that don't fit in `u64`.
    pub fn as_u64(&self) -> Option<u64> {
        crate::numeric::numeric_as_u64!(self, Value)
    }

    /// The bare, addressable string a label of this value contributes to a
    /// dotted document path — the basis for `@by_ref` reference threading and
    /// `BlockList` label matching. A string-like value (`utf8` / `ascii` /
    /// `identifier` / `symbol`) is its own text (no quotes, no leading `:`);
    /// an **integer** is its suffix-free decimal (`U32(1)` → `"1"`); anything
    /// else (float, bool, none, list, …) is `None` (unaddressable). Reify and
    /// resolve both route through this, so a label they emit and match agree.
    pub fn as_path_segment(&self) -> Option<String> {
        match self {
            Value::Utf8(s) | Value::Ascii(s) | Value::Identifier(s) | Value::Symbol(s) => {
                Some(s.clone())
            }
            other => crate::numeric::numeric_as_path_segment!(other, Value),
        }
    }

    /// Lossily widen any numeric `Value` to `f64`. Returns `None` for
    /// non-numeric values. Used by the implicit-coercion path in
    /// arithmetic and comparison.
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::I8(n) => Some(n as f64),
            Value::I16(n) => Some(n as f64),
            Value::I32(n) => Some(n as f64),
            Value::I64(n) => Some(n as f64),
            Value::I128(n) => Some(n as f64),
            Value::Isize(n) => Some(n as f64),
            Value::U8(n) => Some(n as f64),
            Value::U16(n) => Some(n as f64),
            Value::U32(n) => Some(n as f64),
            Value::U64(n) => Some(n as f64),
            Value::U128(n) => Some(n as f64),
            Value::Usize(n) => Some(n as f64),
            Value::F32(n) => Some(n as f64),
            Value::F64(n) => Some(n),
            _ => None,
        }
    }

    /// Widen any *integer* `Value` to `i128`. Returns `None` for
    /// floats and non-numeric values. `u128` is excluded — its top
    /// half doesn't fit in `i128`.
    pub fn as_i128(&self) -> Option<i128> {
        match *self {
            Value::I8(n) => Some(n as i128),
            Value::I16(n) => Some(n as i128),
            Value::I32(n) => Some(n as i128),
            Value::I64(n) => Some(n as i128),
            Value::I128(n) => Some(n),
            Value::Isize(n) => Some(n as i128),
            Value::U8(n) => Some(n as i128),
            Value::U16(n) => Some(n as i128),
            Value::U32(n) => Some(n as i128),
            Value::U64(n) => Some(n as i128),
            Value::U128(n) => i128::try_from(n).ok(),
            Value::Usize(n) => Some(n as i128),
            _ => None,
        }
    }

    /// `true` for any numeric variant (signed / unsigned / float).
    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Value::I8(_)
                | Value::I16(_)
                | Value::I32(_)
                | Value::I64(_)
                | Value::I128(_)
                | Value::Isize(_)
                | Value::U8(_)
                | Value::U16(_)
                | Value::U32(_)
                | Value::U64(_)
                | Value::U128(_)
                | Value::Usize(_)
                | Value::F32(_)
                | Value::F64(_)
        )
    }

    /// The value's type as WCL spells it — the wording every
    /// diagnostic uses when it has to name a type.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Bool(_) => "bool",
            Value::I8(_) => "i8",
            Value::I16(_) => "i16",
            Value::I32(_) => "i32",
            Value::I64(_) => "i64",
            Value::I128(_) => "i128",
            Value::Isize(_) => "isize",
            Value::U8(_) => "u8",
            Value::U16(_) => "u16",
            Value::U32(_) => "u32",
            Value::U64(_) => "u64",
            Value::U128(_) => "u128",
            Value::Usize(_) => "usize",
            Value::F32(_) => "f32",
            Value::F64(_) => "f64",
            Value::Utf8(_) => "utf8",
            Value::Ascii(_) => "ascii",
            Value::Utf16(_) => "utf16",
            Value::Utf32(_) => "utf32",
            Value::Identifier(_) => "identifier",
            Value::Symbol(_) => "symbol",
            Value::None => "none",
            Value::Function(_) => "fn",
            Value::List(_) => "list",
            Value::Tensor { .. } => "tensor",
            Value::Variant { .. } => "variant",
            Value::Record { .. } => "record",
            Value::DataPath { .. } => "data_path",
            Value::PendingUnit { .. } => "pending_unit",
        }
    }
}

/// Round-trippable rendering of a [`Value`]: integers / floats carry their
/// Rust-style suffix, strings are quoted, lists / tensors / variants /
/// records mirror their source syntax. This is the "primary" display
/// form — emitted by the CLI's `parse` and `eval` commands.
///
/// For the compact, interpolation-friendly form used by the `format(...)`
/// builtin (unsuffixed numbers, unquoted strings), see
/// `crate::functions::format_value`.
impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Bool(b) => write!(f, "{b}"),

            // Default-typed integers and floats render without a suffix;
            // every other numeric form keeps its suffix so the dump
            // round-trips through the parser.
            Value::I64(n) => write!(f, "{n}"),
            Value::F64(n) => f.write_str(&format_float_lit(n, "")),

            Value::I8(n) => write!(f, "{n}i8"),
            Value::I16(n) => write!(f, "{n}i16"),
            Value::I32(n) => write!(f, "{n}i32"),
            Value::I128(n) => write!(f, "{n}i128"),
            Value::Isize(n) => write!(f, "{n}isize"),

            Value::U8(n) => write!(f, "{n}u8"),
            Value::U16(n) => write!(f, "{n}u16"),
            Value::U32(n) => write!(f, "{n}u32"),
            Value::U64(n) => write!(f, "{n}u64"),
            Value::U128(n) => write!(f, "{n}u128"),
            Value::Usize(n) => write!(f, "{n}usize"),

            Value::F32(n) => f.write_str(&format_float_lit(n, "f32")),

            Value::Utf8(s) => write!(f, "\"{}\"", EscapeString(s)),
            Value::Ascii(s) => write!(f, "ascii\"{}\"", EscapeString(s)),
            Value::Utf16(units) => {
                let s = String::from_utf16_lossy(units);
                write!(f, "utf16\"{}\"", EscapeString(&s))
            }
            Value::Utf32(chars) => {
                let s: String = chars.iter().collect();
                write!(f, "utf32\"{}\"", EscapeString(&s))
            }

            Value::Identifier(s) => f.write_str(s),
            Value::Symbol(s) => write!(f, ":{s}"),
            Value::None => f.write_str("none"),
            Value::Function(fv) => {
                f.write_str("fn(")?;
                for (i, p) in fv.params().iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}: {}", p.name(), p.ty_text())?;
                }
                write!(f, ") -> {} {{ ... }}", fv.return_ty_text())
            }
            Value::DataPath { kind, segments } => {
                write!(f, "&{}<{kind}>", segments.join("."))
            }
            Value::PendingUnit { magnitude, unit } => write!(f, "{magnitude}{unit}"),
            Value::List(_)
            | Value::Tensor { .. }
            | Value::Variant { .. }
            | Value::Record { .. } => with_room(|| self.fmt_nested(f)),
        }
    }
}

impl Value {
    /// `Display` for the values that hold others.
    fn fmt_nested(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::List(items) => {
                f.write_str("[")?;
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{v}")?;
                }
                f.write_str("]")
            }
            Value::Tensor { shape, data } => {
                let dims: Vec<String> = shape.iter().map(u64::to_string).collect();
                f.write_str("tensor[")?;
                f.write_str(&dims.join("x"))?;
                f.write_str("](")?;
                for (i, v) in data.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{v}")?;
                }
                f.write_str(")")
            }
            Value::Variant {
                union,
                variant,
                payload,
            } => {
                write!(f, "{}::{variant}", union.join("."))?;
                match payload {
                    VariantPayload::Unit => Ok(()),
                    VariantPayload::Positional(v) => write!(f, "({v})"),
                    VariantPayload::Record(map) => {
                        f.write_str(" { ")?;
                        for (i, (k, v)) in map.iter().enumerate() {
                            if i > 0 {
                                f.write_str(", ")?;
                            }
                            write!(f, "{k}: {v}")?;
                        }
                        f.write_str(" }")
                    }
                }
            }
            Value::Record { ty, fields } => {
                write!(f, "{} {{ ", ty.join("."))?;
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                f.write_str(" }")
            }
            scalar => std::fmt::Display::fmt(scalar, f),
        }
    }
}

/// Render a float so it re-parses as the same float.
///
/// - An integral value still prints a `.0` (`3.0`), which bare `Display`
///   would drop — `3` would re-parse as an integer.
/// - A magnitude of `1e16` or more, or below `1e-5`, prints in exponent
///   form with a fraction in the mantissa (`1.0e300`, `2.5e-7`): the lexer
///   only reads an exponent after a fraction, and plain `Display` would
///   spell `1e300` out as 301 digits.
/// - WCL has no literal for NaN or the infinities, so they print as the
///   division that produces them — `(0.0 / 0.0)`, `(1.0 / 0.0)`,
///   `(-1.0 / 0.0)` — an expression that evaluates back to the same
///   value wherever a dump is re-read. `suffix` (`""` or `"f32"`) is
///   applied to both operands so the result keeps its width.
///
/// Every finite value uses Rust's shortest round-trip digits for the
/// type it was stored as (`f32` values are not widened first, which would
/// print `0.1f32` as `0.10000000149011612f32`).
fn format_float_lit(digits: &dyn FloatDigits, suffix: &str) -> String {
    let n = digits.as_f64();
    if n.is_nan() {
        return format!("(0.0{suffix} / 0.0{suffix})");
    }
    if n.is_infinite() {
        let sign = if n < 0.0 { "-" } else { "" };
        return format!("({sign}1.0{suffix} / 0.0{suffix})");
    }
    let magnitude = n.abs();
    let body = if magnitude != 0.0 && !(1e-5..1e16).contains(&magnitude) {
        let exp = digits.exponent_form();
        match exp.split_once('e') {
            Some((mantissa, exponent)) if !mantissa.contains('.') => {
                format!("{mantissa}.0e{exponent}")
            }
            _ => exp,
        }
    } else {
        let plain = digits.plain_form();
        if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        }
    };
    format!("{body}{suffix}")
}

/// The two float widths, seen through the shortest-digit renderings
/// [`format_float_lit`] chooses between.
trait FloatDigits {
    /// The value widened to `f64`, for classification only.
    fn as_f64(&self) -> f64;
    /// Shortest round-trip digits in positional form (`Display`).
    fn plain_form(&self) -> String;
    /// Shortest round-trip digits in exponent form (`LowerExp`).
    fn exponent_form(&self) -> String;
}

impl FloatDigits for f64 {
    fn as_f64(&self) -> f64 {
        *self
    }
    fn plain_form(&self) -> String {
        format!("{self}")
    }
    fn exponent_form(&self) -> String {
        format!("{self:e}")
    }
}

impl FloatDigits for f32 {
    fn as_f64(&self) -> f64 {
        f64::from(*self)
    }
    fn plain_form(&self) -> String {
        format!("{self}")
    }
    fn exponent_form(&self) -> String {
        format!("{self:e}")
    }
}

/// Wraps a string so `Display` writes it with WCL inline-string escapes
/// (`\`, `"`, `\n`, `\t`, `\r`). Shared by this module's `Value` `Display`
/// and the formatter's string-literal printing.
pub(crate) struct EscapeString<'a>(pub(crate) &'a str);

impl std::fmt::Display for EscapeString<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for c in self.0.chars() {
            match c {
                '"' => f.write_str("\\\"")?,
                '\\' => f.write_str("\\\\")?,
                '\n' => f.write_str("\\n")?,
                '\t' => f.write_str("\\t")?,
                '\r' => f.write_str("\\r")?,
                other => f.write_str(other.encode_utf8(&mut [0u8; 4]))?,
            }
        }
        Ok(())
    }
}
