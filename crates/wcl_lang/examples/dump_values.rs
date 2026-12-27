//! Prints every evaluated value of some documents as tagged JSON, for the
//! tests of the Python library, which compare it with what Python reads.
//!
//!     cargo run -p wcl_lang --example dump_values -- examples/*.wcl
//!
//! The output is one object, from each path to the document's tree, or to
//! `{"error": …}` for a file that does not open or evaluate. A value is
//! `[<variant of Value>, <content>]`, and a number is written as text, so
//! that no JSON reader rounds it. Deliberately not `Value`'s own `Serialize`,
//! which drops what tells an identifier from a string.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value as Json, json};
use wcl_lang::{Block, Document, EvalError, Field, Value, VariantPayload};

fn main() {
    let mut out = serde_json::Map::new();
    for path in std::env::args().skip(1) {
        let tree = match Document::from_file(Path::new(&path)) {
            Ok(doc) => document(&doc).unwrap_or_else(|e| json!({ "error": e.to_string() })),
            Err(e) => json!({ "error": e.to_string() }),
        };
        out.insert(path, tree);
    }
    println!("{}", Json::Object(out));
}

/// A document's fields and blocks.
fn document(doc: &Document) -> Result<Json, EvalError> {
    let fields = fields(doc.fields())?;
    let blocks: Result<Vec<_>, _> = doc.blocks().map(|b| block(&b)).collect();
    Ok(json!({ "fields": fields, "blocks": blocks? }))
}

/// A block's kind, labels, fields, blocks and table rows.
fn block(b: &Block<'_>) -> Result<Json, EvalError> {
    let labels = values(&b.labels()?);
    let fields = fields(b.fields())?;
    let blocks: Result<Vec<_>, _> = b
        .blocks()
        .filter(|child| !b.is_template_child(child))
        .map(|child| block(&child))
        .collect();
    let blocks = blocks?;
    let mut tables = Vec::new();
    for table in b.tables().filter(|_| !b.is_contextual()) {
        let rows: Result<Vec<_>, _> = table.rows().map(|r| Ok(values(&r.values()?))).collect();
        tables.push(json!({ "name": table.field_name(), "rows": rows? }));
    }
    Ok(json!({
        "kind": b.kind(),
        "labels": labels,
        "fields": fields,
        "blocks": blocks,
        "tables": tables,
    }))
}

/// Fields as `[name, value]` pairs.
fn fields<'a>(fields: impl Iterator<Item = Field<'a>>) -> Result<Json, EvalError> {
    fields
        .map(|f| match f.value() {
            Ok(v) => Ok(json!([f.name(), value(v)])),
            Err(e) => Err(e.clone()),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Json::Array)
}

/// Each value of a slice.
fn values(items: &[Value]) -> Json {
    items.iter().map(value).collect()
}

/// A record's fields.
fn record(fields: &BTreeMap<String, Value>) -> Json {
    fields.iter().map(|(k, v)| (k.clone(), value(v))).collect()
}

/// One value, tagged with its variant.
fn value(v: &Value) -> Json {
    match v {
        Value::Bool(b) => json!(["Bool", b]),
        Value::I8(n) => json!(["int", n.to_string()]),
        Value::I16(n) => json!(["int", n.to_string()]),
        Value::I32(n) => json!(["int", n.to_string()]),
        Value::I64(n) => json!(["int", n.to_string()]),
        Value::I128(n) => json!(["int", n.to_string()]),
        Value::Isize(n) => json!(["int", n.to_string()]),
        Value::U8(n) => json!(["int", n.to_string()]),
        Value::U16(n) => json!(["int", n.to_string()]),
        Value::U32(n) => json!(["int", n.to_string()]),
        Value::U64(n) => json!(["int", n.to_string()]),
        Value::U128(n) => json!(["int", n.to_string()]),
        Value::Usize(n) => json!(["int", n.to_string()]),
        // The bits, so that the comparison is exact.
        Value::F32(n) => json!(["float", format!("{:016x}", f64::from(*n).to_bits())]),
        Value::F64(n) => json!(["float", format!("{:016x}", n.to_bits())]),
        Value::Utf8(s) | Value::Ascii(s) => json!(["str", s]),
        Value::Utf16(units) => json!(["str", String::from_utf16_lossy(units)]),
        Value::Utf32(chars) => json!(["str", chars.iter().collect::<String>()]),
        Value::Identifier(s) => json!(["Identifier", s]),
        Value::Symbol(s) => json!(["Symbol", s]),
        Value::None => json!(["None", null]),
        Value::Function(f) => json!(["Function", [f.name(), f.type_text(), f.to_source()]]),
        Value::List(items) => json!(["list", values(items)]),
        Value::Tensor { shape, data } => json!(["Tensor", [shape, values(data)]]),
        Value::Variant {
            union,
            variant,
            payload,
        } => {
            let (shape, inner) = match payload {
                VariantPayload::Unit => ("unit", json!(["None", null])),
                VariantPayload::Positional(v) => ("positional", value(v)),
                VariantPayload::Record(fields) => ("record", json!(["dict", record(fields)])),
            };
            json!(["Variant", [union.join("."), variant, shape, inner]])
        }
        Value::Record { fields, .. } => json!(["dict", record(fields)]),
        Value::DataPath { kind, segments } => json!(["Reference", [kind, segments.join(".")]]),
        other => json!(["unknown", other.type_name()]),
    }
}
