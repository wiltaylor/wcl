//! Passes the linker flags a Python extension module needs on macOS, where a
//! library with unresolved symbols does not link by default. Does nothing on
//! the other platforms.

fn main() {
    pyo3_build_config::add_extension_module_link_args();
}
