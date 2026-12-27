//! The address of a node in a shared document.

use std::sync::{Arc, Mutex, PoisonError};

use pyo3::prelude::*;
use wcl_lang::{DataKind, DataRef, Document, EvalError};

use crate::errors;

/// A document that several Python objects, on several threads, read.
struct Shared {
    /// The document.
    doc: Document,
    /// Held while the document evaluates. `Document` is `Sync`, but some of
    /// its caches evaluate inside `OnceLock::get_or_init`: two threads that
    /// each fill one cache and need the other's would wait for ever.
    evaluating: Mutex<()>,
}

/// One step from a node to the next.
#[derive(Clone)]
enum Step {
    /// A dotted path.
    Path(String),
    /// The nth block that the body declares.
    Block(usize),
    /// The nth field that the body declares.
    Field(usize),
    /// The nth block of a gathered list or a table.
    Item(usize),
}

/// A node: the document it is in, and the steps from the root to it. The
/// document is immutable, so the same steps always reach the same node.
#[derive(Clone)]
pub(crate) struct Node {
    /// The document, kept alive by every node in it.
    shared: Arc<Shared>,
    /// The steps from the document root.
    steps: Vec<Step>,
}

impl Node {
    /// The root of a document.
    pub(crate) fn root(doc: Document) -> Self {
        Self {
            shared: Arc::new(Shared {
                doc,
                evaluating: Mutex::new(()),
            }),
            steps: Vec::new(),
        }
    }

    /// The document this node is in.
    pub(crate) fn doc(&self) -> &Document {
        &self.shared.doc
    }

    /// This node's address with one more step.
    fn then(&self, step: Step) -> Self {
        let mut node = self.clone();
        node.steps.push(step);
        node
    }

    /// The node at a dotted path below this one.
    pub(crate) fn at(&self, path: &str) -> Self {
        self.then(Step::Path(path.to_string()))
    }

    /// The nth block in this body.
    pub(crate) fn block(&self, index: usize) -> Self {
        self.then(Step::Block(index))
    }

    /// The nth field in this body.
    pub(crate) fn field(&self, index: usize) -> Self {
        self.then(Step::Field(index))
    }

    /// The nth block of this list.
    pub(crate) fn item(&self, index: usize) -> Self {
        self.then(Step::Item(index))
    }

    /// Walk the steps. `None` when a path names nothing.
    fn resolve(&self) -> Option<DataRef<'_>> {
        let mut current = DataRef::from_document(&self.shared.doc);
        for step in &self.steps {
            current = match (step, current.inner()) {
                (Step::Path(path), DataKind::Document(doc)) => doc.get(path)?,
                (Step::Path(path), _) => current.get(path)?,
                (Step::Block(i), DataKind::Document(doc)) => {
                    DataRef::from_block(doc.blocks().nth(*i)?)
                }
                (Step::Block(i), DataKind::Block(block)) => {
                    DataRef::from_block(block.blocks().nth(*i)?)
                }
                (Step::Field(i), DataKind::Document(doc)) => {
                    DataRef::from_field(doc.fields().nth(*i)?)
                }
                (Step::Field(i), DataKind::Block(block)) => {
                    DataRef::from_field(block.fields().nth(*i)?)
                }
                (Step::Item(i), DataKind::BlockList(blocks) | DataKind::Table(blocks)) => {
                    DataRef::from_block(blocks.get(*i)?.clone())
                }
                _ => return None,
            };
        }
        Some(current)
    }

    /// Resolve this node and read it with `read`, without the Python lock.
    /// `None` when the address names nothing.
    pub(crate) fn read<T, F>(&self, py: Python<'_>, read: F) -> PyResult<Option<T>>
    where
        T: Send,
        F: FnOnce(DataRef<'_>) -> Result<T, EvalError> + Send,
    {
        crate::run(py, || {
            // The lock guards no data, so a panic under it broke nothing.
            let _evaluating = self
                .shared
                .evaluating
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.resolve().map(read).transpose()
        })?
        .map_err(|error| errors::eval(py, &error))
    }
}
