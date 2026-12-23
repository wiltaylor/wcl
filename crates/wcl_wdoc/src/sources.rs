//! Which files of the author a build reads: the document, its imports, and
//! every picture, listing and folder the pages name. The dev server watches
//! them, so that a change to any one of them rebuilds the site.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

thread_local! {
    /// The files seen so far, while [`collect`] runs on this thread.
    static SEEN: RefCell<Option<BTreeSet<PathBuf>>> = const { RefCell::new(None) };
}

/// Record that the build reads `path`. Call it before the read, so that a
/// file that is not there yet is known too. A folder stands for all that is
/// in it. Does nothing outside [`collect`].
pub(crate) fn note(path: &Path) {
    SEEN.with_borrow_mut(|seen| {
        if let Some(seen) = seen {
            seen.insert(path.to_path_buf());
        }
    });
}

/// Run a build and return its result with every path it noted, whether it
/// succeeded or not.
#[cfg(feature = "serve")]
pub(crate) fn collect<T>(build: impl FnOnce() -> T) -> (T, BTreeSet<PathBuf>) {
    SEEN.set(Some(BTreeSet::new()));
    let result = build();
    (result, SEEN.take().unwrap_or_default())
}

/// The disk loader, noting each file it is asked for.
pub(crate) fn noting_loader() -> wcl_lang::FileLoader {
    let disk = wcl_lang::disk_loader();
    std::sync::Arc::new(move |path: &Path| {
        note(path);
        disk(path)
    })
}
