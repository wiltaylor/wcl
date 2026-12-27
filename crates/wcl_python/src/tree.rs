//! A whole document or block as plain data: what `to_dict` returns.
//!
//! The tree is read in one go without the Python lock, and converted after.

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use wcl_lang::{Block, DataKind, DataRef, EvalError, Field, Value};

use crate::value;

/// The evaluated content of a document or of a block.
pub(crate) struct Tree {
    /// The kind and the labels; `None` for a document.
    head: Option<(String, Vec<Value>)>,
    /// The fields, in source order.
    fields: Vec<(String, Value)>,
    /// The blocks, in source order.
    blocks: Vec<Tree>,
    /// What only one of the two has.
    rest: Rest,
}

/// The part of a [`Tree`] that differs between a document and a block.
enum Rest {
    /// The connection statements of a document: source, destination, kind.
    Connections(Vec<(String, String, Option<String>)>),
    /// The tables of a block: field name and rows.
    Tables(Vec<(String, Vec<Vec<Value>>)>),
}

impl Tree {
    /// Read a document or a block. `None` for any other node.
    pub(crate) fn read(node: &DataRef<'_>) -> Result<Option<Self>, EvalError> {
        match node.inner() {
            DataKind::Document(doc) => Ok(Some(Self {
                head: None,
                fields: fields(doc.fields())?,
                blocks: doc
                    .blocks()
                    .map(|b| Self::block(&b))
                    .collect::<Result<_, _>>()?,
                rest: Rest::Connections(
                    doc.connection_stmts()
                        .map(|c| {
                            (
                                c.source().to_string(),
                                c.destination().to_string(),
                                c.kind().map(str::to_string),
                            )
                        })
                        .collect(),
                ),
            })),
            DataKind::Block(block) => Self::block(block).map(Some),
            _ => Ok(None),
        }
    }

    /// Read one block and everything in it. The body of a template is left
    /// out: it has no value until a host binds its names.
    fn block(block: &Block<'_>) -> Result<Self, EvalError> {
        complete(block)?;
        let head = Some((block.kind().to_string(), block.labels()?));
        let fields = fields(block.fields())?;
        let blocks = block
            .blocks()
            .filter(|child| !block.is_template_child(child))
            .map(|child| Self::block(&child))
            .collect::<Result<_, _>>()?;
        let mut tables = Vec::new();
        if !block.is_contextual() {
            for table in block.tables() {
                let rows = table.rows().map(|r| r.values()).collect::<Result<_, _>>()?;
                tables.push((table.field_name().to_string(), rows));
            }
        }
        Ok(Self {
            head,
            fields,
            blocks,
            rest: Rest::Tables(tables),
        })
    }

    /// The tree as `dict` and `list`.
    pub(crate) fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let out = PyDict::new(py);
        if let Some((kind, labels)) = &self.head {
            out.set_item("kind", kind)?;
            out.set_item("labels", value::list(py, labels)?)?;
        }
        let fields = PyDict::new(py);
        for (name, field) in &self.fields {
            // Two files can declare one name. The first wins, as in `get`.
            if !fields.contains(name)? {
                fields.set_item(name, value::to_python(py, field)?)?;
            }
        }
        out.set_item("fields", fields)?;
        let blocks = PyList::empty(py);
        for block in &self.blocks {
            blocks.append(block.to_python(py)?)?;
        }
        out.set_item("blocks", blocks)?;
        let rest = PyList::empty(py);
        match &self.rest {
            Rest::Connections(connections) => {
                for (source, destination, kind) in connections {
                    let item = PyDict::new(py);
                    item.set_item("source", source)?;
                    item.set_item("destination", destination)?;
                    item.set_item("kind", kind)?;
                    rest.append(item)?;
                }
                out.set_item("connections", rest)?;
            }
            Rest::Tables(tables) => {
                for (name, rows) in tables {
                    let item = PyDict::new(py);
                    item.set_item("name", name)?;
                    let cells = PyList::empty(py);
                    for row in rows {
                        cells.append(value::list(py, row)?)?;
                    }
                    item.set_item("rows", cells)?;
                    rest.append(item)?;
                }
                out.set_item("tables", rest)?;
            }
        }
        Ok(out)
    }
}

/// Evaluate each field.
fn fields<'a>(fields: impl Iterator<Item = Field<'a>>) -> Result<Vec<(String, Value)>, EvalError> {
    fields
        .map(|f| match f.value() {
            Ok(value) => Ok((f.name().to_string(), value.clone())),
            Err(error) => Err(error.clone()),
        })
        .collect()
}

/// Fail when an import inside the block did not load. The iterators of
/// [`Block`] leave its items out without a word.
pub(crate) fn complete(block: &Block<'_>) -> Result<(), EvalError> {
    block.import_errors().into_iter().next().map_or(Ok(()), Err)
}
