//! The text of a file that is not open.
//!
//! The text that is edited comes after the file's byte order mark and through its codec, such as a notebook's.

use std::path::Path;

use crate::document::BOM;
use crate::document::doc::NOT_TEXT;
use crate::filetype::Kind;
use crate::workspace::paths::{self, name};

/// The text that is edited of the file at `path`, or why it cannot be read as text.
pub(crate) fn read_text(path: &str) -> Result<String, String> {
    decode(Path::new(path), path).map(|(text, _)| text)
}

/// Writes `text` as the file at `path`.
///
/// The file keeps its byte order mark. A file that a codec writes keeps what the codec keeps from the file on disk,
/// such as a notebook's outputs.
pub(crate) fn write_text(path: &str, text: &str) -> Result<(), String> {
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let bom = old.starts_with(BOM);
    let contents = match Kind::codec(path) {
        Some(codec) => (codec.encode)(text, old.strip_prefix(BOM).unwrap_or(&old), None),
        None if bom => format!("{BOM}{text}"),
        None => text.to_string(),
    };
    std::fs::write(path, contents).map_err(|e| format!("`{}`: {e}", paths::name(path)))
}

/// Reads the text that is edited of `file` at `path`.
pub(crate) fn decode(file: &Path, path: &str) -> Result<(String, bool), String> {
    decode_bytes(std::fs::read(file).map_err(|e| e.to_string())?, path)
}

/// Reads the text that is edited of `bytes`.
pub(crate) fn decode_bytes(bytes: Vec<u8>, path: &str) -> Result<(String, bool), String> {
    let name = name(path);
    let mut text = String::from_utf8(bytes).map_err(|_| format!("`{name}` {NOT_TEXT}"))?;
    let bom = text.starts_with(BOM);
    text.replace_range(..if bom { BOM.len_utf8() } else { 0 }, "");
    let Some(codec) = Kind::codec(path) else { return Ok((text, bom)) };
    let text = (codec.decode)(&text).map_err(|why| format!("`{name}` {why}"))?;
    Ok((text, false))
}
