//! The files a site carries beside its pages: fonts, icons, scripts and the
//! author's own assets.

use std::fs;
use std::path::{Path, PathBuf};

use super::check::BuildError;

/// The bundled client-side search widget (see `assets/wdoc-search.js`).
pub(super) const WDOC_SEARCH_JS: &str = include_str!("../../assets/wdoc-search.js");

/// Recursively copy `src` below `out_dir` at `relative`, validating each
/// destination before creating directories or copying files.
pub(super) fn copy_dir_all(src: &Path, out_dir: &Path, relative: &Path) -> std::io::Result<()> {
    let dest = asset_destination(out_dir, relative)?;
    fs::create_dir_all(&dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let child = relative.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&from, out_dir, &child)?;
        } else {
            let to = asset_destination(out_dir, &child)?;
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Resolve an asset destination below the output root without following symlinks.
pub(crate) fn asset_destination(out_dir: &Path, relative: &Path) -> std::io::Result<PathBuf> {
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "asset destination must stay inside the output directory: {}",
                relative.display()
            ),
        )
    };
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(invalid());
    }
    let mut dest = out_dir.to_path_buf();
    for part in relative.components() {
        dest.push(part);
        match fs::symlink_metadata(&dest) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Err(invalid()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(dest)
}

/// Create the folder `path` sits in.
pub(crate) fn create_parent(path: &Path) -> Result<(), BuildError> {
    let Some(dir) = path.parent() else {
        return Ok(());
    };
    fs::create_dir_all(dir)
        .map_err(|e| BuildError::Io(e, format!("create_dir_all {}", dir.display())))
}

/// Write one bundled asset `bytes` to `<out>/_wdoc/<name>`, creating the
/// `_wdoc/` directory if needed. The single create-dir + write + error-map
/// path every bundled-asset writer shares (players, fonts, favicon, sprite).
pub(super) fn write_asset(
    out_dir: &Path,
    name: &str,
    bytes: impl AsRef<[u8]>,
) -> Result<(), BuildError> {
    let relative = Path::new(crate::blocks::terminal::ASSET_DIR).join(name);
    let path = asset_destination(out_dir, &relative)
        .map_err(|e| BuildError::Io(e, format!("asset destination {}", relative.display())))?;
    let dir = path.parent().expect("asset has a parent directory");
    fs::create_dir_all(dir)
        .map_err(|e| BuildError::Io(e, format!("create_dir_all {}", dir.display())))?;
    fs::write(&path, bytes).map_err(|e| BuildError::Io(e, format!("write {}", path.display())))?;
    Ok(())
}

/// Write the bundled terminal assets (the JetBrains Mono Nerd Font
/// faces + the replay player JS) into `<out>/_wdoc/`. Pages reference
/// them by relative URL, so the dev server and any static host resolve
/// them the same way.
pub(super) fn write_terminal_assets(out_dir: &Path) -> Result<(), BuildError> {
    for (name, bytes) in crate::blocks::terminal::FONT_FILES {
        write_asset(out_dir, name, bytes)?;
    }
    write_asset(
        out_dir,
        "terminal-player.js",
        crate::blocks::terminal::PLAYER_JS,
    )
}

/// Embedded book typography faces — Source Serif 4 (body), IBM Plex Sans
/// (headings), and JetBrains Mono (prose code) — written into `<out>/_wdoc/`
/// so the `wdoc-fonts` `@font-face` rules resolve. Distinct from the terminal
/// grid's `'JetBrainsMono Nerd Font'`; this is the plain `'JetBrains Mono'`
/// family. `(filename, bytes)`.
pub(super) const BOOK_FONT_FILES: &[(&str, &[u8])] = &[
    (
        "SourceSerif4-Regular.woff2",
        include_bytes!("../../assets/fonts/SourceSerif4-Regular.woff2"),
    ),
    (
        "SourceSerif4-Medium.woff2",
        include_bytes!("../../assets/fonts/SourceSerif4-Medium.woff2"),
    ),
    (
        "SourceSerif4-SemiBold.woff2",
        include_bytes!("../../assets/fonts/SourceSerif4-SemiBold.woff2"),
    ),
    (
        "SourceSerif4-Bold.woff2",
        include_bytes!("../../assets/fonts/SourceSerif4-Bold.woff2"),
    ),
    (
        "SourceSerif4-Italic.woff2",
        include_bytes!("../../assets/fonts/SourceSerif4-Italic.woff2"),
    ),
    (
        "SourceSerif4-MediumItalic.woff2",
        include_bytes!("../../assets/fonts/SourceSerif4-MediumItalic.woff2"),
    ),
    (
        "IBMPlexSans-Regular.woff2",
        include_bytes!("../../assets/fonts/IBMPlexSans-Regular.woff2"),
    ),
    (
        "IBMPlexSans-Medium.woff2",
        include_bytes!("../../assets/fonts/IBMPlexSans-Medium.woff2"),
    ),
    (
        "IBMPlexSans-SemiBold.woff2",
        include_bytes!("../../assets/fonts/IBMPlexSans-SemiBold.woff2"),
    ),
    (
        "IBMPlexSans-Bold.woff2",
        include_bytes!("../../assets/fonts/IBMPlexSans-Bold.woff2"),
    ),
    (
        "JetBrainsMono-Regular.woff2",
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.woff2"),
    ),
    (
        "JetBrainsMono-Medium.woff2",
        include_bytes!("../../assets/fonts/JetBrainsMono-Medium.woff2"),
    ),
    (
        "JetBrainsMono-SemiBold.woff2",
        include_bytes!("../../assets/fonts/JetBrainsMono-SemiBold.woff2"),
    ),
];

/// Write the bundled book typography faces into `<out>/_wdoc/`. The
/// `wdoc-fonts` stylesheet references them by relative URL, so the dev
/// server and any static host resolve them the same way.
pub(super) fn write_book_font_assets(out_dir: &Path) -> Result<(), BuildError> {
    for (name, bytes) in BOOK_FONT_FILES {
        write_asset(out_dir, name, bytes)?;
    }
    Ok(())
}

/// The default favicon, shipped when a `site` sets no `icon`.
pub(super) const DEFAULT_FAVICON: &str = include_str!("../../assets/favicon.svg");

/// Write the default favicon into `<out>/_wdoc/favicon.svg`. Pages
/// reference it by relative URL, so the dev server and any static host
/// resolve it the same way. Idempotent (rewrites the same bytes).
pub(super) fn write_default_favicon(out_dir: &Path) -> Result<(), BuildError> {
    write_asset(out_dir, "favicon.svg", DEFAULT_FAVICON)
}

/// Write the shared icon sprite into `<out>/_wdoc/icons.svg`. Pages
/// reference its `<symbol>`s by relative URL (`_wdoc/icons.svg#id`), so
/// the dev server and any static host resolve them the same way.
pub(super) fn write_icon_sprite(out_dir: &Path, sprite: &str) -> Result<(), BuildError> {
    write_asset(out_dir, crate::blocks::icons::SPRITE_FILE, sprite)
}
