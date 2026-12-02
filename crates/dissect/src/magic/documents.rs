use super::{Magic, Order, bytes, text};

/// The databases and data files that only their magic names.
pub(super) const MAGIC: [Magic; 3] =
    [(0, b"SQLite format 3\0", "SQLite 3"), (0, b"PAR1", "Parquet"), (0, b"ARROW1", "Arrow IPC")];

pub(super) fn pdf(head: &[u8], _len: u64) -> Option<String> {
    let rest = head.strip_prefix(b"%PDF-")?;
    let version_len =
        rest.iter().take(4).take_while(|byte| byte.is_ascii_digit() || **byte == b'.').count();
    Some(match text(rest, 0, version_len) {
        Some(version) if !version.is_empty() => format!("PDF v{version}"),
        _ => "PDF".into(),
    })
}

/// Reads a font whose magic is four letters.
pub(super) fn font(head: &[u8], _len: u64) -> Option<String> {
    let name = match bytes(head, 0, 4)? {
        b"OTTO" => "OpenType font",
        b"wOFF" => "WOFF font",
        b"wOF2" => "WOFF2 font",
        b"ttcf" => "TrueType collection",
        _ => return None,
    };
    Some(name.into())
}

/// Reads a TrueType font.
pub(super) fn truetype(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"\0\x01\0\0") && !head.starts_with(b"true") {
        return None;
    }
    // The count of tables keeps other data with these first bytes from matching.
    Order::Big.u16(head, 4).filter(|count| (1..=256).contains(count))?;
    Some("TrueType font".into())
}
