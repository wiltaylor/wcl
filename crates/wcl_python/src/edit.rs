//! The edit path: source text in, source text out.

use std::path::PathBuf;

use pyo3::prelude::*;
use wcl_lang::edit::{self, EditError};
use wcl_lang::{Document, Environment, format, parse_expr, parse_for_edit};

use crate::{errors, run};

/// Print a source in canonical form. Comments and single blank lines stay.
#[pyfunction]
#[pyo3(signature = (source, *, name = "<string>"))]
pub(crate) fn format_source(py: Python<'_>, source: &str, name: &str) -> PyResult<String> {
    run(py, || {
        let ast = parse_for_edit(source, name).map_err(EditError::InvalidSource)?;
        let printed = format::to_source(&ast);
        // As `wcl fmt` does: never hand out text that does not parse.
        parse_for_edit(&printed, "<formatted output>").map_err(EditError::Unprintable)?;
        Ok(printed)
    })?
    .map_err(|error| errors::edit(py, &error))
}

/// Set the field at a dotted `path` to `value`, a WCL expression, and return
/// the whole source in canonical form. `name` and `base_dir` are those of
/// `Document.from_string`.
#[pyfunction]
#[pyo3(signature = (source, path, value, *, name = "<string>", base_dir = None))]
pub(crate) fn set_field(
    py: Python<'_>,
    source: &str,
    path: &str,
    value: &str,
    name: &str,
    base_dir: Option<PathBuf>,
) -> PyResult<String> {
    run(py, || {
        // `edit::set_field` has no base directory, so it cannot open a source
        // with relative imports. These are its steps with one.
        let doc = Document::open_at(source, name, base_dir, &Environment::new())
            .map_err(EditError::InvalidSource)?;
        let target = edit::locate_field(&doc, path)?;
        if let Some(file) = target.source_path {
            return Err(EditError::Imported {
                path: path.to_string(),
                file,
            });
        }
        let value = parse_expr(value, "<set value>").map_err(EditError::InvalidValue)?;
        edit::replace_field(source, name, target.span, value)
    })?
    .map_err(|error| errors::edit(py, &error))
}
