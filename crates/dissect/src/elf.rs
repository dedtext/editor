//! The fields of an ELF file's header, tables and sections.

use std::cmp::Reverse;
use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, Order, Record, Source, UNREAD, blob, hex, in_bytes, in_entries,
    record_end, rwx,
};
use crate::Field;
use crate::magic::elf_machine;
use crate::numbers::quantity;

/// The first bytes of every ELF file.
const MAGIC: [u8; 4] = *b"\x7fELF";

/// The type of a section that takes no bytes in the file, such as `.bss`.
const NOBITS: u64 = 8;

/// The section index that sends a reader to the link of section 0 for the index of the section names.
const XINDEX: u64 = 0xFFFF;

/// The count of program headers that sends a reader to the `sh_info` of section 0 for the true count.
const PN_XNUM: u64 = 0xFFFF;

/// The values of the header that locate the tables.
#[derive(Default)]
struct Header {
    kind: u64,
    machine: u64,
    program_at: u64,
    program_size: u64,
    program_count: u64,
    section_at: u64,
    section_size: u64,
    section_count: u64,
    names_index: u64,
}

/// The values of a section header that the reader needs after the table.
#[derive(Clone, Copy, Default)]
struct Section {
    name: u64,
    kind: u64,
    offset: u64,
    size: u64,
    link: u64,
}

/// Reads the fields of an ELF file's header, tables and sections.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, &MAGIC) {
        return None;
    }
    let len = source.len;
    let head = source.head(0, 64);
    let wide = match head.get(4) {
        Some(1) => Some(false),
        Some(2) => Some(true),
        _ => None,
    };
    let order = match head.get(5) {
        Some(1) => Some(Order::Little),
        Some(2) => Some(Order::Big),
        _ => None,
    };
    let (Some(wide), Some(order)) = (wide, order) else {
        let ident = identification(&head);
        let end = record_end(&ident, 0);
        let header = Field::new("ELF header", in_bytes(end), 0..end).with(ident);
        let children = source.finish(vec![header], 0..len, "Trailing bytes");
        return Some(Field::new("ELF file", "", 0..len).with(children));
    };
    let width = if wide { 8 } else { 4 };
    let (header_field, header) = header(&head, order, width);
    let mut taken = vec![header_field.range.clone()];
    let mut children = vec![header_field];

    // Section 0 holds the counts that do not fit the header, in its `sh_size` and `sh_info`.
    let first = match header.section_at {
        0 => Vec::new(),
        at => source.head(at, header.section_size),
    };
    let (size_at, info_at) = if wide { (32, 44) } else { (20, 28) };
    let first_word = |at: usize, width: usize| {
        let bytes = first.get(at..at + width)?;
        let mut record = Record::new(bytes, 0, order);
        record.number("", width, |_| String::new())
    };
    let mut program_count = header.program_count;
    if program_count == PN_XNUM {
        program_count = first_word(info_at, 4).unwrap_or(program_count);
    }
    let segment = |record: &mut Record| segment(record, wide);
    let (at, size) = (header.program_at, header.program_size);
    let mut segments = Vec::new();
    if let Some((field, entries)) =
        table(source, "Program headers", at, program_count, size, order, segment)
    {
        taken.push(field.range.clone());
        children.push(field);
        segments = entries;
    }

    let mut count = header.section_count;
    if count == 0 {
        count = first_word(size_at, width).unwrap_or(0);
    }
    let mut bodies = 0;
    let section = |record: &mut Record| section(record, width);
    let (at, size) = (header.section_at, header.section_size);
    if let Some((mut field, sections)) =
        table(source, "Section headers", at, count, size, order, section)
    {
        let index = match header.names_index {
            XINDEX => sections.first().map_or(0, |section| section.link),
            index => index,
        };
        let table = usize::try_from(index).ok().and_then(|index| sections.get(index));
        let table = table.filter(|names| names.kind != NOBITS).copied();
        let mut names = section_names(source, table, &sections);
        for (index, (entry, section)) in field.children.iter_mut().zip(&sections).enumerate() {
            let name = names.get_mut(index).and_then(Option::take);
            entry.name = name.unwrap_or_else(|| format!("Section {index}"));
            if section.kind != NOBITS && section.kind != 0 && section.size > 0 {
                let range =
                    source.clip(section.offset..section.offset.saturating_add(section.size));
                if !range.is_empty() {
                    children.push(blob(entry.name.clone(), range));
                    bodies += 1;
                }
            }
        }
        children.push(field);
    }
    // A file without sections, such as a core file, shows the bytes of its segments instead.
    if bodies == 0 {
        children.extend(segment_bodies(source, &segments, &taken));
    }

    let mut summary = format!("{}-bit {}", if wide { 64 } else { 32 }, order.label());
    let machine = u16::try_from(header.machine).ok().and_then(elf_machine);
    match machine {
        Some(machine) => summary.push_str(&format!(", {machine}")),
        None if header.machine != 0 => {
            summary.push_str(&format!(", machine {:#x}", header.machine))
        }
        None => {}
    }
    let kind = match file_type(header.kind) {
        Some("relocatable") => "ELF relocatable file".to_string(),
        Some("none") | None => "ELF file".to_string(),
        Some(kind) => format!("ELF {kind}"),
    };
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new(kind, summary, 0..len).with(children))
}

/// Splits the 16 bytes of `e_ident` at the start of `head` into fields.
fn identification(head: &[u8]) -> Vec<Field> {
    let mut record = Record::new(head, 0, Order::Little);
    record.raw(("EI_MAG", "Magic"), 4, "\\x7FELF");
    record.code(("EI_CLASS", "Class"), 1, |n| match n {
        1 => Some("32-bit"),
        2 => Some("64-bit"),
        _ => None,
    });
    record.code(("EI_DATA", "Byte order"), 1, |n| match n {
        1 => Some("little-endian"),
        2 => Some("big-endian"),
        _ => None,
    });
    record.count(("EI_VERSION", "Version"), 1);
    record.code(("EI_OSABI", "OS/ABI"), 1, os_abi);
    record.count(("EI_ABIVERSION", "ABI version"), 1);
    record.raw(("EI_PAD", "Padding"), 7, quantity(7, "byte"));
    record.fields
}

/// Reads the file header at the start of `head` with addresses `width` bytes wide.
fn header(head: &[u8], order: Order, width: usize) -> (Field, Header) {
    let mut fields = identification(head);
    let mut record = Record::new(head.get(16..).unwrap_or_default(), 16, order);
    let mut header = Header {
        kind: record.code(("e_type", "Type"), 2, file_type).unwrap_or(0),
        machine: record
            .code(("e_machine", "Machine"), 2, |n| u16::try_from(n).ok().and_then(elf_machine))
            .unwrap_or(0),
        ..Header::default()
    };
    record.count(("e_version", "Version"), 4);
    record.address(("e_entry", "Entry"), width);
    header.program_at = record.address(("e_phoff", "Segment table"), width).unwrap_or(0);
    header.section_at = record.address(("e_shoff", "Section table"), width).unwrap_or(0);
    record.address(("e_flags", "Flags"), 4);
    record.count(("e_ehsize", "Header size"), 2);
    header.program_size = record.count(("e_phentsize", "Segment entry"), 2).unwrap_or(0);
    header.program_count = record.count(("e_phnum", "Segments"), 2).unwrap_or(0);
    header.section_size = record.count(("e_shentsize", "Section entry"), 2).unwrap_or(0);
    header.section_count = record.count(("e_shnum", "Sections"), 2).unwrap_or(0);
    header.names_index = record.count(("e_shstrndx", "Name table"), 2).unwrap_or(0);
    fields.extend(record.fields);
    let end = record_end(&fields, 0);
    (Field::new("ELF header", in_bytes(end), 0..end).with(fields), header)
}

/// Reads `count` entries of `size` bytes from `at` with `entry`, which gives the name, the value and the data of each.
///
/// The table is none where it is empty or starts past the end of the file. The entries past [`MAX_FIELDS`] or past the
/// budget are one span of unread bytes.
fn table<T>(
    source: &mut Source,
    name: &str,
    at: u64,
    count: u64,
    size: u64,
    order: Order,
    entry: impl Fn(&mut Record) -> (String, String, T),
) -> Option<(Field, Vec<T>)> {
    if at == 0 || count == 0 || size == 0 || at >= source.len {
        return None;
    }
    let range = source.clip(at..at.saturating_add(count.saturating_mul(size)));
    let mut entries = Vec::new();
    let mut values = Vec::new();
    for index in 0..count.min(MAX_FIELDS as u64) {
        if !source.room() {
            break;
        }
        let Some(start) = index.checked_mul(size).and_then(|offset| at.checked_add(offset)) else {
            break;
        };
        let bytes = source.head(start, size);
        if bytes.is_empty() {
            break;
        }
        let mut record = Record::new(&bytes, start, order);
        let (entry_name, value, data) = entry(&mut record);
        let end = start + bytes.len() as u64;
        let fields = source.finish(record.fields, start..end, "Data");
        entries.push(Field::new(entry_name, value, start..end).with(fields));
        values.push(data);
    }
    let value = in_entries(entries.len());
    let entries = source.finish(entries, range.clone(), UNREAD);
    Some((Field::new(name, value, range).with(entries), values))
}

/// The values of a program header that locate the bytes of a segment.
#[derive(Clone, Copy)]
struct Segment {
    kind: Option<u64>,
    offset: u64,
    size: u64,
}

/// Reads a program header and names the entry by the segment's type, such as `LOAD`.
fn segment(record: &mut Record, wide: bool) -> (String, String, Segment) {
    let width = if wide { 8 } else { 4 };
    let flags = |n: u64| format!("{} · {}", hex(n, 4), rwx(n, [4, 2, 1]));
    let kind = record.code(("p_type", "Type"), 4, segment_type);
    let mut permission = if wide { record.number(("p_flags", "Flags"), 4, flags) } else { None };
    let offset = record.address(("p_offset", "Offset"), width).unwrap_or(0);
    record.address(("p_vaddr", "Address"), width);
    record.address(("p_paddr", "Physical"), width);
    let size = record.count(("p_filesz", "File size"), width).unwrap_or(0);
    record.count(("p_memsz", "Memory size"), width);
    if !wide {
        permission = record.number(("p_flags", "Flags"), 4, flags);
    }
    record.count(("p_align", "Alignment"), width);
    let name = match kind {
        Some(kind) => segment_type(kind).map_or_else(|| hex(kind, 4), str::to_string),
        None => "Segment".to_string(),
    };
    let permission = permission.map(|n| rwx(n, [4, 2, 1])).unwrap_or_default();
    (name, permission, Segment { kind, offset, size })
}

/// Lists the bytes of the segments with content inside the segments that contain them.
///
/// A segment starts past the headers in `taken` where it starts among them, as the first `LOAD` does. A segment
/// that still overlaps a header, or that runs across the edge of another segment, has no field.
fn segment_bodies(source: &mut Source, segments: &[Segment], taken: &[Range<u64>]) -> Vec<Field> {
    let mut fields = Vec::new();
    for segment in segments {
        // `LOAD`, `DYNAMIC`, `INTERP`, `NOTE`, `TLS` and `GNU_EH_FRAME`.
        let Some(kind @ (1..=4 | 7 | 0x6474_E550)) = segment.kind else { continue };
        let mut range = source.clip(segment.offset..segment.offset.saturating_add(segment.size));
        for header in taken {
            if header.contains(&range.start) {
                range.start = header.end.min(range.end);
            }
        }
        let overlaps =
            taken.iter().any(|header| header.start < range.end && range.start < header.end);
        if !range.is_empty() && !overlaps {
            let name = segment_type(kind).unwrap_or("Segment");
            fields.push(blob(name, range));
        }
    }
    nest(source, fields)
}

/// The deepest that segments nest.
const MAX_DEPTH: usize = 16;

/// The most bytes of a section's name.
const MAX_NAME: usize = 1024;

/// Puts each of `fields` inside the widest field before it that contains all of its bytes.
///
/// A field that runs across the edge of another is dropped, and so is one inside [`MAX_DEPTH`] others.
fn nest(source: &mut Source, mut fields: Vec<Field>) -> Vec<Field> {
    fields.sort_by_key(|field| (field.range.start, Reverse(field.range.end)));
    let mut open: Vec<Field> = Vec::new();
    let mut nested = Vec::new();
    for field in fields {
        while open.last().is_some_and(|last| last.range.end <= field.range.start) {
            close(source, &mut open, &mut nested);
        }
        let inside = open.last().is_none_or(|last| field.range.end <= last.range.end);
        if inside && open.len() < MAX_DEPTH {
            open.push(field);
        }
    }
    while !open.is_empty() {
        close(source, &mut open, &mut nested);
    }
    nested
}

/// Closes the last of `open` and adds the closed field to the open field below, or to `nested` where none is open.
fn close(source: &mut Source, open: &mut Vec<Field>, nested: &mut Vec<Field>) {
    let Some(mut field) = open.pop() else { return };
    let children = std::mem::take(&mut field.children);
    field.children = source.finish(children, field.range.clone(), "Data");
    for gap in field.children.iter_mut().filter(|child| child.name == super::UNUSED) {
        gap.name = "Data".into();
    }
    match open.last_mut() {
        Some(parent) => parent.children.push(field),
        None => nested.push(field),
    }
}

/// Reads a section header and leaves the entry's name blank for the caller to fill.
fn section(record: &mut Record, width: usize) -> (String, String, Section) {
    let name = record.count(("sh_name", "Name"), 4).unwrap_or(0);
    let kind = record.code(("sh_type", "Type"), 4, section_type);
    record.number(("sh_flags", "Flags"), width, |n| match section_flags(n) {
        letters if letters.is_empty() => hex(n, width),
        letters => format!("{} · {letters}", hex(n, width)),
    });
    record.address(("sh_addr", "Address"), width);
    let offset = record.address(("sh_offset", "Offset"), width).unwrap_or(0);
    let size = record.count(("sh_size", "Size"), width).unwrap_or(0);
    let link = record.count(("sh_link", "Link"), 4).unwrap_or(0);
    record.count(("sh_info", "Info"), 4);
    record.count(("sh_addralign", "Alignment"), width);
    record.count(("sh_entsize", "Entry size"), width);
    let value = match kind {
        Some(kind) => section_type(kind).map_or_else(|| hex(kind, 4), str::to_string),
        None => String::new(),
    };
    let kind = kind.unwrap_or(0);
    (String::new(), value, Section { name, kind, offset, size, link })
}

/// Reads the name of each of `sections` from the section `table` of names.
///
/// The table is read in runs of at most [`super::MAX_READ`] bytes in the order of the names, so a table of any
/// length is read about once. A name that does not end inside the table is none.
fn section_names(
    source: &mut Source,
    table: Option<Section>,
    sections: &[Section],
) -> Vec<Option<String>> {
    let mut names = vec![None; sections.len()];
    let Some(table) = table else { return names };
    let mut order: Vec<usize> = (0..sections.len()).collect();
    order.sort_by_key(|&index| sections[index].name);
    let mut window: (u64, Vec<u8>) = (0, Vec::new());
    for index in order {
        let at = sections[index].name;
        if at >= table.size || !source.room() {
            continue;
        }
        let Some(start) = table.offset.checked_add(at) else { continue };
        let ends_inside = |window: &(u64, Vec<u8>)| {
            let skip = start.checked_sub(window.0).and_then(|skip| usize::try_from(skip).ok());
            skip.and_then(|skip| window.1.get(skip..)).is_some_and(|rest| rest.contains(&0))
        };
        if !ends_inside(&window) {
            window = (start, source.head(start, table.size - at));
        }
        let Some(rest) = window.1.get((start - window.0) as usize..) else { continue };
        if rest.contains(&0) {
            // Sections may share a name, so the cost of each is bounded.
            let (head, more) = match rest.iter().take(MAX_NAME + 1).any(|&b| b == 0) {
                true => (rest, ""),
                false => (&rest[..MAX_NAME], "…"),
            };
            let name = super::zero_ended(head, Encoding::Utf8).0 + more;
            names[index] = Some(name).filter(|name| !name.is_empty());
        }
    }
    names
}

/// Writes the letters of a section's flags as `readelf` does, such as `AX`.
fn section_flags(flags: u64) -> String {
    let letters = [
        (0x1, 'W'),
        (0x2, 'A'),
        (0x4, 'X'),
        (0x10, 'M'),
        (0x20, 'S'),
        (0x40, 'I'),
        (0x80, 'L'),
        (0x100, 'O'),
        (0x200, 'G'),
        (0x400, 'T'),
    ];
    letters.iter().filter(|&&(bit, _)| flags & bit != 0).map(|&(_, letter)| letter).collect()
}

fn file_type(kind: u64) -> Option<&'static str> {
    Some(match kind {
        0 => "none",
        1 => "relocatable",
        2 => "executable",
        3 => "shared object",
        4 => "core file",
        _ => return None,
    })
}

fn os_abi(abi: u64) -> Option<&'static str> {
    Some(match abi {
        0 => "System V",
        1 => "HP-UX",
        2 => "NetBSD",
        3 => "Linux",
        6 => "Solaris",
        7 => "AIX",
        8 => "IRIX",
        9 => "FreeBSD",
        12 => "OpenBSD",
        97 => "ARM",
        255 => "standalone",
        _ => return None,
    })
}

fn segment_type(kind: u64) -> Option<&'static str> {
    Some(match kind {
        0 => "NULL",
        1 => "LOAD",
        2 => "DYNAMIC",
        3 => "INTERP",
        4 => "NOTE",
        5 => "SHLIB",
        6 => "PHDR",
        7 => "TLS",
        0x6474_E550 => "GNU_EH_FRAME",
        0x6474_E551 => "GNU_STACK",
        0x6474_E552 => "GNU_RELRO",
        0x6474_E553 => "GNU_PROPERTY",
        _ => return None,
    })
}

fn section_type(kind: u64) -> Option<&'static str> {
    Some(match kind {
        0 => "NULL",
        1 => "PROGBITS",
        2 => "SYMTAB",
        3 => "STRTAB",
        4 => "RELA",
        5 => "HASH",
        6 => "DYNAMIC",
        7 => "NOTE",
        8 => "NOBITS",
        9 => "REL",
        10 => "SHLIB",
        11 => "DYNSYM",
        14 => "INIT_ARRAY",
        15 => "FINI_ARRAY",
        16 => "PREINIT_ARRAY",
        17 => "GROUP",
        18 => "SYMTAB_SHNDX",
        0x6FFF_FFF6 => "GNU_HASH",
        0x6FFF_FFFD => "VERDEF",
        0x6FFF_FFFE => "VERNEED",
        0x6FFF_FFFF => "VERSYM",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_tiled, child, names, read, read_tiled};
    use super::*;

    /// Writes a 64-bit little-endian executable for x86-64 with one segment and three sections.
    fn elf() -> Vec<u8> {
        let mut bytes = b"\x7fELF\x02\x01\x01\x03\0\0\0\0\0\0\0\0".to_vec();
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(62u16.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        for word in [0x40_1000u64, 64, 160] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(0u32.to_le_bytes());
        for half in [64u16, 56, 1, 64, 4, 3] {
            bytes.extend(half.to_le_bytes());
        }
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(5u32.to_le_bytes());
        for word in [0u64, 0x40_0000, 0x40_0000, 136, 136, 0x1000] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend([0x90; 16]);
        bytes.extend(b"\0.text\0.bss\0.shstrtab\0\0\0");
        let sections =
            [(0, 0, 0, 0, 0), (1, 1, 6, 120, 16), (7, 8, 3, 136, 32), (12, 3, 0, 136, 22)];
        for (name, kind, flags, offset, size) in sections {
            bytes.extend((name as u32).to_le_bytes());
            bytes.extend((kind as u32).to_le_bytes());
            for word in [flags, 0, offset, size] {
                bytes.extend((word as u64).to_le_bytes());
            }
            bytes.extend([0; 24]);
        }
        bytes
    }

    #[test]
    fn an_elf_file_reads_as_its_header_tables_and_the_bytes_of_each_section_by_name() {
        let root = read_tiled(fields, &elf());
        assert_eq!(
            (root.name.as_str(), root.value.as_str()),
            ("ELF executable", "64-bit LSB, x86-64")
        );
        assert_eq!(
            names(&root),
            [
                "ELF header",
                "Program headers",
                ".text",
                ".shstrtab",
                "Unused bytes",
                "Section headers"
            ]
        );
        let header = child(&root, "ELF header");
        assert_eq!(header.range, 0..64);
        assert_eq!(child(header, "EI_OSABI").value, "3 · Linux");
        assert_eq!(child(header, "e_machine").value, "62 · x86-64");
        let entry = child(header, "e_entry");
        assert_eq!((entry.label.as_str(), entry.value.as_str()), ("Entry", "0x0000000000401000"));
        let segment = &child(&root, "Program headers").children[0];
        assert_eq!((segment.name.as_str(), segment.value.as_str()), ("LOAD", "r-x"));
        assert_eq!(segment.range, 64..120);
        let table = child(&root, "Section headers");
        assert_eq!(names(table), ["Section 0", ".text", ".bss", ".shstrtab"]);
        assert_eq!(child(table, ".text").value, "PROGBITS");
        assert_eq!(child(child(table, ".text"), "sh_flags").value, "0x0000000000000006 · AX");
        assert_eq!(child(&root, ".text").range, 120..136);
    }

    #[test]
    fn an_elf_file_cut_short_keeps_the_entries_that_it_has_and_other_files_have_no_fields() {
        let mut bytes = elf();
        bytes.truncate(100);
        let root = read(fields, &bytes).unwrap();
        assert_eq!(names(&root), ["ELF header", "Program headers"]);
        assert_eq!(child(&root, "Program headers").children[0].range, 64..100);
        let root = read(fields, b"\x7fELF\x09").unwrap();
        assert_eq!((root.name.as_str(), names(&root)), ("ELF file", vec!["ELF header"]));
        let mut bytes = elf();
        bytes[60..64].copy_from_slice(&[0xFF; 4]);
        assert!(read(fields, &bytes).is_some());
        assert!(read(fields, b"\0asm\x01\0\0\0").is_none());
        let bytes = elf();
        for cut in 4..bytes.len() {
            assert_tiled(&read(fields, &bytes[..cut]).unwrap());
        }
    }

    #[test]
    fn a_file_without_sections_shows_the_bytes_of_its_segments_past_its_headers() {
        let root = read_tiled(fields, include_bytes!("samples/elf-without-sections"));
        let llvm_readelf_l = [(0x1a0, 0x12), (0x1b4, 0x4)];
        let loads: Vec<_> = root
            .children
            .iter()
            .filter(|field| field.name == "LOAD")
            .map(|field| &field.range)
            .collect();
        assert_eq!(loads.len(), 3);
        assert_eq!(*loads[0], 64 + 5 * 56..0x19c);
        for (range, (offset, size)) in loads[1..].iter().zip(llvm_readelf_l) {
            assert_eq!(**range, offset..offset + size, "llvm-readelf -l");
        }
    }

    #[test]
    fn a_count_of_program_headers_of_pn_xnum_is_read_from_section_0() {
        let mut bytes = elf();
        bytes[56..58].copy_from_slice(&0xFFFF_u16.to_le_bytes());
        bytes[160 + 44..160 + 48].copy_from_slice(&1_u32.to_le_bytes());
        let root = read_tiled(fields, &bytes);
        assert_eq!(child(&root, "Program headers").range, 64..120);
    }

    #[test]
    fn section_names_past_the_first_64_kib_of_the_name_table_are_found() {
        let mut names = vec![0; 0x11000];
        names.extend(b".far\0.shstrtab\0");
        let mut bytes = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(62u16.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        let table = 80 + names.len() as u64;
        for word in [0, 0, table] {
            bytes.extend(u64::to_le_bytes(word));
        }
        bytes.extend(0u32.to_le_bytes());
        for half in [64u16, 0, 0, 64, 3, 2] {
            bytes.extend(half.to_le_bytes());
        }
        bytes.extend([0x90; 16]);
        let sections = [(0, 0, 0, 0), (0x11000, 1, 64, 16), (0x11005, 3, 80, names.len() as u64)];
        bytes.extend(&names);
        for (name, kind, offset, size) in sections {
            bytes.extend((name as u32).to_le_bytes());
            bytes.extend((kind as u32).to_le_bytes());
            for word in [0, 0, offset, size] {
                bytes.extend(u64::to_le_bytes(word));
            }
            bytes.extend([0; 24]);
        }
        let root = read_tiled(fields, &bytes);
        assert_eq!(
            super::super::tests::names(child(&root, "Section headers")),
            ["Section 0", ".far", ".shstrtab"]
        );
        assert_eq!(child(&root, ".far").range, 64..80);
    }

    #[test]
    fn a_file_of_type_none_is_an_elf_file() {
        let mut bytes = elf();
        bytes[16..18].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(read(fields, &bytes).unwrap().name, "ELF file");
    }

    #[test]
    fn segments_that_share_their_bytes_nest_only_as_deep_as_the_limit() {
        fn depth(field: &Field) -> usize {
            1 + field.children.iter().map(depth).max().unwrap_or(0)
        }
        let mut source = Source::open(&std::env::current_exe().unwrap()).unwrap();
        let nested = nest(&mut source, vec![blob("LOAD", 0..64); 50_000]);
        assert_eq!((nested.len(), depth(&nested[0])), (1, MAX_DEPTH));
    }

    #[test]
    fn a_long_section_name_is_cut_short() {
        let mut bytes = elf();
        let at = bytes.len() as u64;
        bytes.extend([b'n'; 5000]);
        bytes.push(0);
        // The offset and the size of `.shstrtab` are 24 bytes into its header, which is the last.
        let header = at as usize - 64;
        bytes[header + 24..header + 40]
            .copy_from_slice(&[at.to_le_bytes(), 5001u64.to_le_bytes()].concat());
        let root = read(fields, &bytes).unwrap();
        let names = names(child(&root, "Section headers"));
        assert_eq!(names[0], format!("{}…", "n".repeat(MAX_NAME)));
    }
}
