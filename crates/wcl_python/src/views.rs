//! The classes `Document`, `Block` and `Field`.

use std::path::PathBuf;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use wcl_lang::{DataKind, DataRef, DeclName, EvalError, Value};

use crate::node::Node;
use crate::tree::{Tree, complete};
use crate::{errors, run, value};

/// An open document. It does not change: to see an edit, open it again.
#[pyclass(frozen, module = "wcl")]
pub(crate) struct Document {
    /// The document root.
    node: Node,
}

/// One block of a document.
#[pyclass(frozen, module = "wcl")]
pub(crate) struct Block {
    /// The block.
    node: Node,
    /// Its kind, read when the object was made.
    kind: String,
}

/// One field of a document or a block.
#[pyclass(frozen, module = "wcl")]
pub(crate) struct Field {
    /// The field.
    node: Node,
    /// Its name, read when the object was made.
    name: String,
}

/// What a dotted path led to.
enum Found {
    /// A value.
    Value(Value),
    /// A block of this kind.
    Block(String),
    /// A list of blocks, by their kinds.
    Blocks(Vec<String>),
    /// A declaration: what it is, its name and its source.
    Declaration(&'static str, String, String),
    /// A kind of node that this crate does not know.
    Unknown(&'static str),
}

impl Found {
    /// Read the node a path led to.
    fn read(node: &DataRef<'_>) -> Result<Self, EvalError> {
        let name = match node.inner() {
            DataKind::Field(_)
            | DataKind::VariantValue(_)
            | DataKind::VariantValueList(_)
            | DataKind::Error(_) => return node.value().map(Self::Value),
            DataKind::Block(block) => return Ok(Self::Block(block.kind().to_string())),
            DataKind::BlockList(blocks) | DataKind::Table(blocks) => {
                let kinds = blocks.iter().map(|b| b.kind().to_string()).collect();
                return Ok(Self::Blocks(kinds));
            }
            DataKind::Type(d) => d.full_name(),
            DataKind::Interface(d) => d.full_name(),
            DataKind::Union(d) => d.full_name(),
            DataKind::Symbols(d) => d.full_name(),
            DataKind::TypeField(d) => d.name().to_string(),
            DataKind::Variant(d) => d.name().to_string(),
            DataKind::Symbol(d) => d.name().to_string(),
            _ => return Ok(Self::Unknown(node.kind())),
        };
        let source = node.to_source().unwrap_or_default();
        Ok(Self::Declaration(node.kind(), name, source))
    }
}

/// Look `path` up below `node`. An empty path names nothing.
fn get<'py>(
    py: Python<'py>,
    node: &Node,
    path: &str,
    default: Option<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let target = node.at(path);
    let found = if path.split('.').all(str::is_empty) {
        None
    } else {
        target.read(py, |node| Found::read(&node))?
    };
    Ok(match found {
        None => default.unwrap_or_else(|| py.None().into_bound(py)),
        Some(Found::Value(v)) => value::to_python(py, &v)?,
        Some(Found::Block(kind)) => Bound::new(py, Block { node: target, kind })?.into_any(),
        Some(Found::Blocks(kinds)) => {
            let blocks = kinds.into_iter().enumerate().map(|(i, kind)| Block {
                node: target.item(i),
                kind,
            });
            blocks.collect::<Vec<_>>().into_pyobject(py)?
        }
        Some(Found::Declaration(kind, name, source)) => py
            .import("wcl._values")?
            .getattr("Declaration")?
            .call1((kind, name, source))?,
        Some(Found::Unknown(kind)) => {
            let message = format!("a '{kind}' has no Python form");
            return Err(errors::conversion(py, message));
        }
    })
}

/// The fields that the body at `node` declares.
fn fields(py: Python<'_>, node: &Node) -> PyResult<Vec<Field>> {
    let names = node.read(py, |node| match node.inner() {
        DataKind::Document(doc) => Ok(doc.fields().map(|f| f.name().to_string()).collect()),
        DataKind::Block(block) => {
            complete(block)?;
            Ok(block.fields().map(|f| f.name().to_string()).collect())
        }
        _ => Ok(Vec::new()),
    })?;
    let names = names.unwrap_or_default().into_iter().enumerate();
    Ok(names
        .map(|(i, name)| Field {
            node: node.field(i),
            name,
        })
        .collect())
}

/// The blocks that the body at `node` declares.
fn blocks(py: Python<'_>, node: &Node) -> PyResult<Vec<Block>> {
    let kinds = node.read(py, |node| match node.inner() {
        DataKind::Document(doc) => Ok(doc.blocks().map(|b| b.kind().to_string()).collect()),
        DataKind::Block(block) => {
            complete(block)?;
            Ok(block.blocks().map(|b| b.kind().to_string()).collect())
        }
        _ => Ok(Vec::new()),
    })?;
    let kinds = kinds.unwrap_or_default().into_iter().enumerate();
    Ok(kinds
        .map(|(i, kind)| Block {
            node: node.block(i),
            kind,
        })
        .collect())
}

/// The body at `node` as `dict` and `list`.
fn to_dict<'py>(py: Python<'py>, node: &Node) -> PyResult<Bound<'py, PyDict>> {
    match node.read(py, |node| Tree::read(&node))?.flatten() {
        Some(tree) => tree.to_python(py),
        None => Ok(PyDict::new(py)),
    }
}

#[pymethods]
impl Document {
    /// Open a file. Its imports resolve against the directory it is in.
    #[staticmethod]
    fn from_file(py: Python<'_>, path: PathBuf) -> PyResult<Self> {
        let doc = run(py, || wcl_lang::Document::from_file(&path))?
            .map_err(|error| errors::parse(py, &error, Some(&path)))?;
        Ok(Self {
            node: Node::root(doc),
        })
    }

    /// Open source text. `name` is the file name that errors give, and
    /// `base_dir` the directory that relative imports resolve against.
    #[staticmethod]
    #[pyo3(signature = (source, *, name = "<string>", base_dir = None))]
    fn from_string(
        py: Python<'_>,
        source: &str,
        name: &str,
        base_dir: Option<PathBuf>,
    ) -> PyResult<Self> {
        let env = wcl_lang::Environment::new();
        let doc = run(py, || {
            wcl_lang::Document::open_at(source, name, base_dir, &env)
        })?
        .map_err(|error| errors::parse(py, &error, None))?;
        Ok(Self {
            node: Node::root(doc),
        })
    }

    /// The path of the file, or the name that the source was opened under.
    #[getter]
    fn name(&self) -> &str {
        self.node.doc().source().name()
    }

    /// The namespace that the file declares, or an empty string.
    #[getter]
    fn namespace(&self) -> String {
        self.node.doc().namespace().join(".")
    }

    /// What a dotted path names, with schema defaults filled in: a value, a
    /// `Block`, a list of `Block`, or a `Declaration`. `default` when the
    /// path names nothing.
    #[pyo3(signature = (path, default = None))]
    fn get<'py>(
        &self,
        py: Python<'py>,
        path: &str,
        default: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        get(py, &self.node, path, default)
    }

    /// The top-level fields as written, imports included.
    fn fields(&self, py: Python<'_>) -> PyResult<Vec<Field>> {
        fields(py, &self.node)
    }

    /// The top-level blocks as written, imports included.
    fn blocks(&self, py: Python<'_>) -> PyResult<Vec<Block>> {
        blocks(py, &self.node)
    }

    /// The whole document as `dict` and `list`, evaluated.
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        to_dict(py, &self.node)
    }

    /// Every schema error in the document and its imports, as exceptions
    /// that are returned and not raised. An empty list when it is valid.
    fn validate<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let found = self.node.read(py, |node| match node.inner() {
            DataKind::Document(doc) => Ok(doc.schema_diagnostics()),
            _ => Ok(Vec::new()),
        })?;
        let out = PyList::empty(py);
        for (error, source) in found.unwrap_or_default() {
            out.append(errors::eval_object(py, &error, source.as_ref())?)?;
        }
        Ok(out)
    }

    /// `Document('site.wcl')`.
    fn __repr__(&self) -> String {
        format!("Document({:?})", self.name())
    }
}

#[pymethods]
impl Block {
    /// The kind: `server` for `server web { … }`.
    #[getter]
    fn kind(&self) -> &str {
        &self.kind
    }

    /// The labels, evaluated.
    #[getter]
    fn labels<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let labels = self.node.read(py, |node| match node.inner() {
            DataKind::Block(block) => block.labels(),
            _ => Ok(Vec::new()),
        })?;
        value::list(py, &labels.unwrap_or_default())
    }

    /// `Document.get`, from this block.
    #[pyo3(signature = (path, default = None))]
    fn get<'py>(
        &self,
        py: Python<'py>,
        path: &str,
        default: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        get(py, &self.node, path, default)
    }

    /// The fields that the body declares, as written.
    fn fields(&self, py: Python<'_>) -> PyResult<Vec<Field>> {
        fields(py, &self.node)
    }

    /// The blocks that the body declares, as written.
    fn blocks(&self, py: Python<'_>) -> PyResult<Vec<Block>> {
        blocks(py, &self.node)
    }

    /// The block and everything in it as `dict` and `list`, evaluated.
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        to_dict(py, &self.node)
    }

    /// `<Block server>`.
    fn __repr__(&self) -> String {
        format!("<Block {}>", self.kind)
    }
}

#[pymethods]
impl Field {
    /// The name.
    #[getter]
    fn name(&self) -> &str {
        &self.name
    }

    /// The value. The first read evaluates it.
    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self.node.read(py, |node| node.value())? {
            Some(v) => value::to_python(py, &v),
            None => Ok(py.None().into_bound(py)),
        }
    }

    /// `<Field port>`.
    fn __repr__(&self) -> String {
        format!("<Field {}>", self.name)
    }
}
