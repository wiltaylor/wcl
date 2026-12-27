//! [`Value`] to Python. `docs/reference/pages/language/lang_python.wcl` has
//! the same table for the reader.

use std::collections::BTreeMap;

use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyString, PyTuple, PyType};
use wcl_lang::{FnValue, Value, VariantPayload};

use crate::errors;

/// How deep lists and records may nest. A `fn` can build a value of any
/// depth, and the conversion recurses.
const MAX_DEPTH: usize = 500;

/// A class of `wcl._values`, imported once.
macro_rules! class {
    ($py:expr, $name:literal) => {{
        static CLASS: PyOnceLock<Py<PyType>> = PyOnceLock::new();
        CLASS.import($py, "wcl._values", $name)
    }};
}

/// Convert one value.
pub(crate) fn to_python<'py>(py: Python<'py>, value: &Value) -> PyResult<Bound<'py, PyAny>> {
    convert(py, value, 0)
}

/// Convert each value of a slice into a list.
pub(crate) fn list<'py>(py: Python<'py>, values: &[Value]) -> PyResult<Bound<'py, PyList>> {
    list_at(py, values, 0)
}

/// [`list()`] at a depth.
fn list_at<'py>(py: Python<'py>, values: &[Value], depth: usize) -> PyResult<Bound<'py, PyList>> {
    let out = PyList::empty(py);
    for value in values {
        out.append(convert(py, value, depth)?)?;
    }
    Ok(out)
}

/// A record's fields as a `dict`.
fn dict_at<'py>(
    py: Python<'py>,
    fields: &BTreeMap<String, Value>,
    depth: usize,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    for (name, value) in fields {
        out.set_item(name, convert(py, value, depth)?)?;
    }
    Ok(out)
}

/// Convert one value that `depth` lists and records enclose.
fn convert<'py>(py: Python<'py>, value: &Value, depth: usize) -> PyResult<Bound<'py, PyAny>> {
    if depth > MAX_DEPTH {
        let message = format!("the value nests more than {MAX_DEPTH} levels deep");
        return Err(errors::conversion(py, message));
    }
    let inner = depth + 1;
    Ok(match value {
        Value::Bool(v) => v.into_pyobject(py)?.to_owned().into_any(),
        Value::I8(v) => v.into_pyobject(py)?.into_any(),
        Value::I16(v) => v.into_pyobject(py)?.into_any(),
        Value::I32(v) => v.into_pyobject(py)?.into_any(),
        Value::I64(v) => v.into_pyobject(py)?.into_any(),
        Value::I128(v) => v.into_pyobject(py)?.into_any(),
        Value::Isize(v) => v.into_pyobject(py)?.into_any(),
        Value::U8(v) => v.into_pyobject(py)?.into_any(),
        Value::U16(v) => v.into_pyobject(py)?.into_any(),
        Value::U32(v) => v.into_pyobject(py)?.into_any(),
        Value::U64(v) => v.into_pyobject(py)?.into_any(),
        Value::U128(v) => v.into_pyobject(py)?.into_any(),
        Value::Usize(v) => v.into_pyobject(py)?.into_any(),
        Value::F32(v) => v.into_pyobject(py)?.into_any(),
        Value::F64(v) => v.into_pyobject(py)?.into_any(),
        Value::Utf8(v) | Value::Ascii(v) => PyString::new(py, v).into_any(),
        Value::Utf16(units) => {
            let text = String::from_utf16(units).map_err(|_| {
                errors::conversion(py, "a utf16 string has an unpaired surrogate".to_string())
            })?;
            PyString::new(py, &text).into_any()
        }
        Value::Utf32(chars) => PyString::new(py, &chars.iter().collect::<String>()).into_any(),
        Value::Identifier(v) => class!(py, "Identifier")?.call1((v,))?,
        Value::Symbol(v) => class!(py, "Symbol")?.call1((v,))?,
        Value::None => py.None().into_bound(py),
        Value::Function(v) => function(py, v)?,
        Value::List(items) => list_at(py, items, inner)?.into_any(),
        Value::Tensor { shape, data } => {
            class!(py, "Tensor")?.call1((PyTuple::new(py, shape)?, list_at(py, data, inner)?))?
        }
        Value::Variant {
            union,
            variant,
            payload,
        } => {
            let (shape, value) = match payload {
                VariantPayload::Unit => ("unit", py.None().into_bound(py)),
                VariantPayload::Positional(v) => ("positional", convert(py, v, inner)?),
                VariantPayload::Record(fields) => {
                    ("record", dict_at(py, fields, inner)?.into_any())
                }
            };
            class!(py, "Variant")?.call1((union.join("."), variant, shape, value))?
        }
        Value::Record { fields, .. } => dict_at(py, fields, inner)?.into_any(),
        Value::DataPath { kind, segments } => {
            class!(py, "Reference")?.call1((kind, segments.join(".")))?
        }
        Value::PendingUnit { unit, .. } => {
            let message = format!("the unit literal '{unit}' has no declared type");
            return Err(errors::conversion(py, message));
        }
        // `Value` is `#[non_exhaustive]`: a kind that a later `wcl_lang` adds.
        other => {
            let message = format!("a '{}' value has no Python form", other.type_name());
            return Err(errors::conversion(py, message));
        }
    })
}

/// A function value: what it is, but not a way to call it.
fn function<'py>(py: Python<'py>, value: &FnValue) -> PyResult<Bound<'py, PyAny>> {
    class!(py, "Function")?.call1((value.name(), value.type_text(), value.to_source()))
}
