//! The images that views show, their sizes, their codecs, and the typesetting of math.

pub(crate) mod clips;
pub(crate) mod codecs;
#[cfg(feature = "webview")]
pub(crate) mod frame;
pub(crate) mod images;
pub(crate) mod math;
#[cfg(feature = "webview")]
pub(crate) mod pdf;
pub(crate) mod raster;

pub(crate) use math::Equation;
pub(crate) use raster::is_image;

/// Replaces the file at `path` by one of `bytes` that is written next to it first.
pub(crate) fn replace(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    let temporary = path.with_file_name(format!(".{name}.saving"));
    let written =
        std::fs::write(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path));
    written.map_err(|why| {
        let _ = std::fs::remove_file(&temporary);
        why.to_string()
    })
}
