use super::{Magic, Order, array, bytes, has, text};

/// The archives and compressed data that only their magic names.
pub(super) const MAGIC: [Magic; 9] = [
    (0, b"\x1f\x8b\x08", "gzip"),
    (0, b"\xfd7zXZ\0", "XZ"),
    (0, b"\x28\xb5\x2f\xfd", "Zstandard"),
    (0, b"Rar!\x1a\x07\x01\x00", "RAR v5"),
    (0, b"Rar!\x1a\x07\x00", "RAR v4"),
    (0, b"\x04\x22\x4d\x18", "LZ4"),
    (0, b"\x02\x21\x4c\x18", "LZ4 legacy"),
    (257, b"ustar\x0000", "POSIX tar"),
    (257, b"ustar  \0", "GNU tar"),
];

pub(super) fn zip(head: &[u8], _len: u64) -> Option<String> {
    match bytes(head, 0, 4)? {
        b"PK\x03\x04" => {}
        b"PK\x05\x06" => return Some("Zip archive, empty".into()),
        b"PK\x07\x08" => return Some("Zip archive, spanned".into()),
        _ => return None,
    }
    let plain = Some(String::from("Zip archive"));
    let (Some(name_len), Some(extra_len)) =
        (Order::Little.u16(head, 26), Order::Little.u16(head, 28))
    else {
        return plain;
    };
    let (name_len, extra_len) = (usize::from(name_len), usize::from(extra_len));
    let Some(first) = bytes(head, 30, name_len) else {
        return plain;
    };
    let data = 30 + name_len + extra_len;
    if first == b"mimetype" && Order::Little.u16(head, 8) == Some(0) {
        let size = Order::Little.u32(head, 18).and_then(|size| usize::try_from(size).ok());
        return match size.and_then(|size| text(head, data, size)) {
            Some("application/epub+zip") => Some("EPUB".into()),
            Some(mime) if mime.starts_with("application/vnd.oasis.opendocument.") => {
                Some("OpenDocument".into())
            }
            _ => plain,
        };
    }
    // A JAR's first entry carries the extra field 0xCAFE, which the `jar` tool writes.
    if first.starts_with(b"META-INF/") && Order::Little.u16(head, 30 + name_len) == Some(0xcafe) {
        return Some("JAR".into());
    }
    match first {
        b"[Content_Types].xml" => Some("Office Open XML".into()),
        b"AndroidManifest.xml" => Some("APK".into()),
        _ => plain,
    }
}

pub(super) fn bzip2(head: &[u8], _len: u64) -> Option<String> {
    let [b'B', b'Z', b'h', b'1'..=b'9'] = array(head, 0)? else {
        return None;
    };
    // A stream goes on with the magic of a block or of the end of the stream, which keeps text from matching.
    if let Some(next) = bytes(head, 4, 6)
        && next != b"1AY&SY"
        && next != b"\x17rE8P\x90"
    {
        return None;
    }
    Some("bzip2".into())
}

pub(super) fn seven_zip(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return None;
    }
    Some(match array(head, 6) {
        Some([major, minor]) => format!("7-Zip v{major}.{minor}"),
        None => "7-Zip".into(),
    })
}

/// Reads Zstandard or LZ4 data that starts with skippable frames.
///
/// Both formats use the same skippable frames, so the frame after them names the format.
pub(super) fn skippable(head: &[u8], _len: u64) -> Option<String> {
    let mut at = 0usize;
    while Order::Little.u32(head, at)? & !0xF == 0x184D_2A50 {
        let size = usize::try_from(Order::Little.u32(head, at + 4)?).ok()?;
        at = at.checked_add(8)?.checked_add(size)?;
    }
    if at == 0 {
        return None;
    }
    match bytes(head, at, 4)? {
        b"\x28\xb5\x2f\xfd" => Some("Zstandard".into()),
        b"\x04\x22\x4d\x18" => Some("LZ4".into()),
        _ => None,
    }
}

/// Reads an `ar` archive.
pub(super) fn ar(head: &[u8], _len: u64) -> Option<String> {
    if head.starts_with(b"!<thin>\n") {
        return Some("thin ar archive".into());
    }
    if !head.starts_with(b"!<arch>\n") {
        return None;
    }
    if has(head, 8, b"debian-binary") {
        return Some("Debian package".into());
    }
    Some("ar archive".into())
}
