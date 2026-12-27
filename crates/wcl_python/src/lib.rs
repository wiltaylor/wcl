//! The extension module behind the Python package `wcl` (`wcl._wcl`).
//!
//! All parsing and evaluation is [`wcl_lang`]'s. This crate converts, and
//! keeps three promises:
//!
//! - **A Python object outlives its document's variable.** The views of
//!   `wcl_lang` borrow from the [`Document`](wcl_lang::Document) and hold an
//!   `Rc`, so they can neither be stored in a Python object nor change
//!   thread. A Python object holds the shared document and the *address* of
//!   its node instead, and finds the view again on each call ([`node`]).
//! - **Rust runs without the Python lock.** [`run`] releases it.
//! - **A panic stays an exception.** [`run`] catches it and raises
//!   `WclInternalError`.
//!
//! The Python half (`python/wcl/`) holds the exceptions and the classes for
//! values that no Python type fits.

use std::panic::{AssertUnwindSafe, catch_unwind};

use pyo3::prelude::*;

mod edit;
mod errors;
mod node;
mod tree;
mod value;
mod views;

/// Run `work` without the Python lock, and turn a panic in it into a
/// `WclInternalError`.
fn run<T, F>(py: Python<'_>, work: F) -> PyResult<T>
where
    T: Send,
    F: FnOnce() -> T + Send,
{
    py.detach(|| {
        catch_unwind(AssertUnwindSafe(work)).map_err(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(ToString::to_string))
                .unwrap_or_else(|| "unknown panic".to_string())
        })
    })
    .map_err(|message| errors::internal(py, &message))
}

/// Panic on purpose, so that a test can see what a panic becomes.
#[pyfunction]
fn _panic(py: Python<'_>) -> PyResult<()> {
    run(py, || panic!("a panic on purpose"))
}

/// The Rust half of the `wcl` package. Import `wcl`, not this module.
#[pymodule]
fn _wcl(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<views::Document>()?;
    module.add_class::<views::Block>()?;
    module.add_class::<views::Field>()?;
    module.add_function(wrap_pyfunction!(edit::format_source, module)?)?;
    module.add_function(wrap_pyfunction!(edit::set_field, module)?)?;
    module.add_function(wrap_pyfunction!(_panic, module)?)?;
    Ok(())
}
