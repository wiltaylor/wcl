//! Rust errors to the exceptions of `python/wcl/_errors.py`.

use std::path::Path;
use std::sync::Arc;

use miette::{Diagnostic, NamedSource};
use pyo3::exceptions::PyOSError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple, PyType};
use wcl_lang::edit::EditError;
use wcl_lang::{EvalError, ParseError, SyntaxError};

/// A file's name and text, as `wcl_lang` attaches it to an error.
type Source = NamedSource<Arc<str>>;

/// The arguments of `WclError.__init__`.
#[derive(Default)]
struct Details {
    /// What went wrong.
    message: String,
    /// The file, or the name that the source was opened under.
    file: Option<String>,
    /// The line and the column, both counted from 1.
    position: Option<(usize, usize)>,
    /// The diagnostic code.
    code: Option<String>,
    /// How to repair it.
    help: Option<String>,
}

impl Details {
    /// Read a diagnostic, and place it in `source` when that is known.
    fn of(error: &dyn Diagnostic, source: Option<&Source>) -> Self {
        let offset = error
            .labels()
            .and_then(|mut labels| labels.next())
            .map(|label| label.offset());
        Self {
            message: error.to_string(),
            file: source.map(|s| s.name().to_string()),
            position: source
                .zip(offset)
                .map(|(s, offset)| position(s.inner(), offset)),
            code: error.code().map(|c| c.to_string()),
            help: error.help().map(|h| h.to_string()),
        }
    }

    /// Build the exception of class `name` in `wcl._errors`.
    fn build<'py>(self, py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        let class = py.import("wcl._errors")?.getattr(name)?;
        let class = class.cast_into::<PyType>()?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("file", self.file)?;
        kwargs.set_item("line", self.position.map(|p| p.0))?;
        kwargs.set_item("column", self.position.map(|p| p.1))?;
        kwargs.set_item("code", self.code)?;
        kwargs.set_item("help", self.help)?;
        class.call((self.message,), Some(&kwargs))
    }

    /// [`build`](Self::build) as an error to return.
    fn raise(self, py: Python<'_>, name: &str) -> PyErr {
        raised(self.build(py, name))
    }
}

/// The exception, or the error that building it met.
fn raised(built: PyResult<Bound<'_, PyAny>>) -> PyErr {
    match built {
        Ok(exception) => PyErr::from_value(exception),
        Err(error) => error,
    }
}

/// The line and the column (in characters) of a byte offset, from 1. An
/// offset past the end, or inside a character, counts as the place before it.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let end = (0..=offset.min(text.len()))
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    let before = &text[..end];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (
        before.matches('\n').count() + 1,
        before[line_start..].chars().count() + 1,
    )
}

/// A panic that [`run`](crate::run) caught.
pub(crate) fn internal(py: Python<'_>, message: &str) -> PyErr {
    let message = format!("WCL panicked, which is a bug in WCL: {message}");
    Details {
        message,
        ..Details::default()
    }
    .raise(py, "WclInternalError")
}

/// A value that has no Python form.
pub(crate) fn conversion(py: Python<'_>, message: String) -> PyErr {
    Details {
        message,
        ..Details::default()
    }
    .raise(py, "WclConversionError")
}

/// A failure to open or parse. `path` is the file that was asked for.
pub(crate) fn parse(py: Python<'_>, error: &ParseError, path: Option<&Path>) -> PyErr {
    match error {
        ParseError::Syntax(first) => raised(syntax(py, first)),
        ParseError::Io(io) => match io.raw_os_error() {
            Some(code) => {
                let path = path.map(|p| p.as_os_str().to_os_string());
                // Rust ends the text with the number, which Python adds too.
                let text = io.to_string();
                let text = text.split(" (os error").next().unwrap_or_default();
                let text = text.to_string();
                // Python makes the subclass (`FileNotFoundError`, …) from the
                // number: `errno`, or the fourth argument on Windows.
                if cfg!(windows) {
                    PyOSError::new_err((0, text, path, code))
                } else {
                    PyOSError::new_err((code, text, path))
                }
            }
            // The file was read, but its bytes are not UTF-8.
            None => Details {
                message: io.to_string(),
                file: path.map(|p| p.display().to_string()),
                ..Details::default()
            }
            .raise(py, "WclSyntaxError"),
        },
        other => Details::of(other, None).raise(py, "WclSyntaxError"),
    }
}

/// One syntax error, with the ones after it as `others`.
fn syntax<'py>(py: Python<'py>, error: &SyntaxError) -> PyResult<Bound<'py, PyAny>> {
    let exception = Details::of(error, Some(&error.src)).build(py, "WclSyntaxError")?;
    let others = error
        .others
        .iter()
        .map(|e| syntax(py, e))
        .collect::<PyResult<Vec<_>>>()?;
    exception.setattr("others", PyTuple::new(py, others)?)?;
    Ok(exception)
}

/// An evaluation error or a schema violation, as an exception object.
/// `source` places an error that does not name its own file.
pub(crate) fn eval_object<'py>(
    py: Python<'py>,
    error: &EvalError,
    source: Option<&Source>,
) -> PyResult<Bound<'py, PyAny>> {
    let origin = error.origin();
    let details = Details::of(error, origin.as_ref().or(source));
    if let EvalError::SchemaViolation { kind, .. } = error {
        let exception = details.build(py, "WclSchemaError")?;
        exception.setattr("kind", format!("{kind:?}"))?;
        return Ok(exception);
    }
    details.build(py, "WclEvalError")
}

/// [`eval_object`] as an error to return.
pub(crate) fn eval(py: Python<'_>, error: &EvalError) -> PyErr {
    raised(eval_object(py, error, None))
}

/// A field that cannot be changed.
pub(crate) fn edit(py: Python<'_>, error: &EditError) -> PyErr {
    let mut details = Details::of(error, None);
    match error {
        EditError::InvalidValue(e) | EditError::InvalidSource(e) => return parse(py, e, None),
        EditError::NoSuchPath { suggestion, .. } => {
            details.help = suggestion
                .as_ref()
                .map(|name| format!("did you mean `{name}`?"));
        }
        EditError::Imported { file, .. } => details.file = Some(file.display().to_string()),
        _ => {}
    }
    details.raise(py, "WclEditError")
}
