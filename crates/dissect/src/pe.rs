//! The fields of an MS-DOS or PE file's headers and sections.

use std::ops::Range;

use super::{
    Encoding, MAX_READ, Order, Record, Source, blob, finish, hex, in_bytes, in_entries, record_end,
    utc, zero_ended,
};
use crate::Field;
use crate::magic::executables::{pe_machine, pe_subsystem};
use crate::numbers::quantity;

/// The fields of the DOS header between `e_magic` and `e_res`.
const DOS_FIELDS: [(&str, &str); 13] = [
    ("e_cblp", "Last page"),
    ("e_cp", "Pages"),
    ("e_crlc", "Relocations"),
    ("e_cparhdr", "Header size"),
    ("e_minalloc", "Minimum"),
    ("e_maxalloc", "Maximum"),
    ("e_ss", "Stack segment"),
    ("e_sp", "Stack pointer"),
    ("e_csum", "Checksum"),
    ("e_ip", "Entry"),
    ("e_cs", "Code segment"),
    ("e_lfarlc", "Relocation table"),
    ("e_ovno", "Overlay"),
];

/// The entries of the optional header's data directories, in their order.
const DIRECTORIES: [&str; 16] = [
    "Export",
    "Import",
    "Resource",
    "Exception",
    "Certificate",
    "Base relocation",
    "Debug",
    "Architecture",
    "Global pointer",
    "TLS",
    "Load config",
    "Bound import",
    "IAT",
    "Delay import",
    "CLR",
    "Reserved",
];

/// The bits of the COFF header's `Characteristics`.
const CHARACTERISTICS: [(u64, &str); 7] = [
    (0x0001, "relocations stripped"),
    (0x0002, "executable"),
    (0x0020, "large address aware"),
    (0x0100, "32-bit"),
    (0x0200, "debug stripped"),
    (0x1000, "system"),
    (0x2000, "DLL"),
];

/// The bits of the optional header's `DllCharacteristics`.
const DLL_CHARACTERISTICS: [(u64, &str); 8] = [
    (0x0020, "high entropy VA"),
    (0x0040, "dynamic base"),
    (0x0080, "force integrity"),
    (0x0100, "NX compatible"),
    (0x0400, "no SEH"),
    (0x2000, "WDM driver"),
    (0x4000, "control flow guard"),
    (0x8000, "terminal server aware"),
];

/// The bits of a section's `Characteristics`.
const SECTION_CHARACTERISTICS: [(u64, &str); 7] = [
    (0x0000_0020, "code"),
    (0x0000_0040, "initialized data"),
    (0x0000_0080, "uninitialized data"),
    (0x0200_0000, "discardable"),
    (0x2000_0000, "execute"),
    (0x4000_0000, "read"),
    (0x8000_0000, "write"),
];

/// The width of a section header.
const SECTION_LEN: u64 = 40;

/// Reads the fields of an MS-DOS or PE file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, b"MZ") {
        return None;
    }
    let len = source.len;
    let dos = source.head(0, 64);
    let pe_at = Order::Little.u32(&dos, 0x3c).map(u64::from);
    // The PE headers may start inside the 64 bytes of the DOS header, which then ends where they start.
    let Some(pe_at) = pe_at.filter(|&at| at >= 2 && source.has(at, b"PE\0\0")) else {
        return Some(ms_dos(source, &dos));
    };
    let header = dos_header(dos.get(..pe_at.min(64) as usize).unwrap_or(&dos), true);
    let mut children = vec![header];
    if pe_at > 64 {
        children.push(blob("DOS stub", 64..pe_at));
    }
    children.push(Field::new("PE signature", "“PE”", pe_at..pe_at + 4));

    let coff_at = pe_at + 4;
    let coff = source.head(coff_at, 20);
    let mut record = Record::new(&coff, coff_at, Order::Little);
    let machine = record.number("Machine", 2, |n| match pe_machine(n as u16) {
        Some(machine) => format!("{} · {machine}", hex(n, 2)),
        None => hex(n, 2),
    });
    let section_count = record.count(("NumberOfSections", "Sections"), 2).unwrap_or_default();
    record.number(("TimeDateStamp", "Timestamp"), 4, timestamp);
    let symbols_at = record.address(("PointerToSymbolTable", "Symbol table"), 4).unwrap_or(0);
    let symbol_count = record.count(("NumberOfSymbols", "Symbols"), 4).unwrap_or(0);
    let optional_len =
        record.count(("SizeOfOptionalHeader", "Optional size"), 2).unwrap_or_default();
    let flags = record.flags(("Characteristics", "Flags"), 2, &CHARACTERISTICS).unwrap_or_default();
    let optional_at = record.offset();
    let value = quantity(coff.len(), "byte");
    children.push(Field::new("COFF header", value, coff_at..optional_at).with(record.fields));

    let optional = Optional::read(source, optional_at, optional_len);
    let headers_at = optional.field.range.end;
    if optional_len > 0 {
        children.push(optional.field);
    }
    if let Some((offset, size)) = optional.certificate {
        children.push(blob("Certificate table", source.clip(offset..offset + size)));
    }

    // The string table follows the symbol table, whose entries are 18 bytes each.
    let mut strings = None;
    if symbols_at != 0 {
        let symbols_end = symbols_at.saturating_add(symbol_count.saturating_mul(18));
        children.push(blob("COFF symbol table", source.clip(symbols_at..symbols_end)));
        if let Some(table) = string_table(source, symbols_end) {
            strings = Some(table.range.clone());
            children.push(table);
        }
    }

    let count = section_count.min(MAX_READ / SECTION_LEN);
    let headers = source.head(headers_at, count * SECTION_LEN);
    let mut sections = Vec::new();
    for (index, entry) in headers.as_chunks::<{ SECTION_LEN as usize }>().0.iter().enumerate() {
        let at = headers_at + index as u64 * SECTION_LEN;
        let (header, data) = section(source, entry, at, strings.as_ref());
        sections.push(header);
        children.extend(data);
    }
    if !sections.is_empty() {
        let range = headers_at..record_end(&sections, headers_at);
        let value = quantity(sections.len(), "section");
        children.push(Field::new("Section headers", value, range).with(sections));
    }

    let children = source.finish(children, 0..len, "Overlay");
    let kind = match flags {
        flags if flags & 0x2000 != 0 => " DLL",
        flags if flags & 0x0002 != 0 => " executable",
        _ => "",
    };
    let name = format!("{}{kind}", optional.format);
    let machine = machine.and_then(|n| pe_machine(n as u16));
    let value: Vec<&str> = [machine, optional.subsystem].into_iter().flatten().collect();
    Some(Field::new(name, value.join(", "), 0..len).with(children))
}

/// The fields of an optional header and the facts in it that the rest of the file needs.
struct Optional {
    field: Field,
    /// `PE32`, `PE32+` or `PE`.
    format: &'static str,
    subsystem: Option<&'static str>,
    /// The offset and size in the file of the certificate table.
    certificate: Option<(u64, u64)>,
}

impl Optional {
    /// Reads the optional header of `len` bytes at `at`.
    fn read(source: &mut Source, at: u64, len: u64) -> Optional {
        let bytes = source.head(at, len);
        let range = at..at + bytes.len() as u64;
        let mut record = Record::new(&bytes, at, Order::Little);
        let magic = record.code("Magic", 2, |n| match n {
            0x10b => Some("PE32"),
            0x20b => Some("PE32+"),
            0x107 => Some("ROM"),
            _ => None,
        });
        let (format, word) = match magic {
            Some(0x10b) => ("PE32", 4),
            Some(0x20b) => ("PE32+", 8),
            _ => {
                let fields = finish(record.fields, range.clone(), "Data");
                let field = Field::new("Optional header", "", range).with(fields);
                return Optional { field, format: "PE", subsystem: None, certificate: None };
            }
        };
        record.count(("MajorLinkerVersion", "Linker major"), 1);
        record.count(("MinorLinkerVersion", "Linker minor"), 1);
        record.count(("SizeOfCode", "Code size"), 4);
        record.count(("SizeOfInitializedData", "Data size"), 4);
        record.count(("SizeOfUninitializedData", "BSS size"), 4);
        record.address(("AddressOfEntryPoint", "Entry"), 4);
        record.address(("BaseOfCode", "Code base"), 4);
        if word == 4 {
            record.address(("BaseOfData", "Data base"), 4);
        }
        record.address("ImageBase", word);
        record.address("SectionAlignment", 4);
        record.address("FileAlignment", 4);
        for name in [
            ("MajorOperatingSystemVersion", "OS major"),
            ("MinorOperatingSystemVersion", "OS minor"),
            ("MajorImageVersion", "Image major"),
            ("MinorImageVersion", "Image minor"),
            ("MajorSubsystemVersion", "Subsystem major"),
            ("MinorSubsystemVersion", "Subsystem minor"),
        ] {
            record.count(name, 2);
        }
        record.count(("Win32VersionValue", "Reserved"), 4);
        record.count(("SizeOfImage", "Image size"), 4);
        record.count(("SizeOfHeaders", "Headers size"), 4);
        record.address("CheckSum", 4);
        let subsystem =
            record.code("Subsystem", 2, |n| u16::try_from(n).ok().and_then(pe_subsystem));
        record.flags(("DllCharacteristics", "DLL flags"), 2, &DLL_CHARACTERISTICS);
        for name in [
            ("SizeOfStackReserve", "Stack reserve"),
            ("SizeOfStackCommit", "Stack commit"),
            ("SizeOfHeapReserve", "Heap reserve"),
            ("SizeOfHeapCommit", "Heap commit"),
        ] {
            record.count(name, word);
        }
        record.address("LoaderFlags", 4);
        let count = record.count(("NumberOfRvaAndSizes", "Directories"), 4).unwrap_or_default();
        let directories_at = record.offset();
        let mut directories = Vec::new();
        let mut certificate = None;
        for (index, name) in DIRECTORIES.iter().enumerate().take(count as usize) {
            let entry_at = directories_at + index as u64 * 8;
            let Some(entry) = bytes.get((entry_at - at) as usize..(entry_at - at + 8) as usize)
            else {
                break;
            };
            let mut entry_record = Record::new(entry, entry_at, Order::Little);
            let address =
                entry_record.address(("VirtualAddress", "Address"), 4).unwrap_or_default();
            let size = entry_record.count("Size", 4).unwrap_or_default();
            if *name == "Certificate" && size > 0 {
                // The certificate table's address is an offset in the file, not in memory.
                certificate = Some((address, size));
            }
            let value = in_bytes(size);
            directories
                .push(Field::new(*name, value, entry_at..entry_at + 8).with(entry_record.fields));
        }
        let mut children = record.fields;
        if let Some(last) = directories.last() {
            let value = in_entries(directories.len());
            let range = directories_at..last.range.end;
            children.push(Field::new("Data directories", value, range).with(directories));
        }
        let children = finish(children, range.clone(), "Data");
        let field = Field::new("Optional header", format, range).with(children);
        let subsystem = subsystem.and_then(|n| pe_subsystem(n as u16));
        Optional { field, format, subsystem, certificate }
    }
}

/// Reads the section header `entry` at `at`, and returns its field and the field of the section's bytes.
///
/// A name of the form `/4` is looked up at that offset in the COFF string table of the bytes `strings`.
fn section(
    source: &mut Source,
    entry: &[u8],
    at: u64,
    strings: Option<&Range<u64>>,
) -> (Field, Option<Field>) {
    let mut record = Record::new(entry, at, Order::Little);
    let mut name = record.text("Name", 8, Encoding::Utf8).unwrap_or_default();
    if let Some(long) = strings.and_then(|strings| long_name(source, &name, strings)) {
        if let Some(field) = record.fields.last_mut() {
            field.value = format!("“{name}” · “{long}”");
        }
        name = long;
    }
    record.count(("VirtualSize", "Memory size"), 4);
    record.address(("VirtualAddress", "Address"), 4);
    let size = record.count(("SizeOfRawData", "File size"), 4).unwrap_or_default();
    let offset = record.address(("PointerToRawData", "Offset"), 4).unwrap_or_default();
    record.address(("PointerToRelocations", "Relocations"), 4);
    record.address(("PointerToLinenumbers", "Line numbers"), 4);
    record.count(("NumberOfRelocations", "Relocation count"), 2);
    record.count(("NumberOfLinenumbers", "Line count"), 2);
    record.flags(("Characteristics", "Flags"), 4, &SECTION_CHARACTERISTICS);
    let header = Field::new(name.clone(), in_bytes(size), at..at + SECTION_LEN);
    let data = (offset > 0 && size > 0).then(|| blob(name, source.clip(offset..offset + size)));
    (header.with(record.fields), data)
}

/// Looks up a section name of the form `/4` in the COFF string table of the bytes `strings`.
fn long_name(source: &mut Source, name: &str, strings: &Range<u64>) -> Option<String> {
    let offset: u64 = name.strip_prefix('/')?.parse().ok()?;
    let start = strings.start.checked_add(offset).filter(|&start| start < strings.end)?;
    let rest = strings.end - start;
    let bytes = source.head(start, rest.min(1024));
    (bytes.contains(&0) || bytes.len() as u64 == rest).then(|| zero_ended(&bytes, Encoding::Utf8).0)
}

/// Reads the COFF string table at `at`.
///
/// The first 4 bytes give the size of the table, and the size counts them.
fn string_table(source: &mut Source, at: u64) -> Option<Field> {
    let head = source.read(at..at.checked_add(4)?)?;
    let size = u64::from(Order::Little.u32(&head, 0)?).max(4);
    let range = source.clip(at..at.saturating_add(size));
    let mut record = Record::new(&head, at, Order::Little);
    record.count("Size", 4);
    let children = source.finish(record.fields, range.clone(), "Strings");
    Some(Field::new("COFF string table", in_bytes(size), range).with(children))
}

/// Writes a `TimeDateStamp` as a date, or in hex where it is 0 or `0xFFFFFFFF` and so not a time.
fn timestamp(n: u64) -> String {
    match n {
        // A deterministic build of .NET writes a hash with its top bit set.
        0 | 0x8000_0000.. => hex(n, 4),
        n => utc(n as i64),
    }
}

/// Reads the fields of the DOS header in `bytes`, and of its extended part after `e_ovno` where `extended` is set.
fn dos_header(bytes: &[u8], extended: bool) -> Field {
    let mut record = Record::new(bytes, 0, Order::Little);
    record.raw(("e_magic", "Magic"), 2, "“MZ”");
    for name in DOS_FIELDS {
        record.count(name, 2);
    }
    if extended {
        record.raw(("e_res", "Reserved"), 8, quantity(8, "byte"));
        record.address(("e_oemid", "OEM ID"), 2);
        record.address(("e_oeminfo", "OEM info"), 2);
        record.raw(("e_res2", "Reserved"), 20, quantity(20, "byte"));
        record.address(("e_lfanew", "PE offset"), 4);
    }
    let end = record.offset();
    Field::new("DOS header", in_bytes(end), 0..end).with(record.fields)
}

/// Reads an MS-DOS executable whose header starts `dos`.
///
/// The header has the extended fields up to `e_lfanew` only where its relocation table starts at 0x40 or later.
/// The program's bytes end where `e_cp` and `e_cblp` say, and the bytes past them are an overlay.
fn ms_dos(source: &mut Source, dos: &[u8]) -> Field {
    let len = source.len;
    let word = |at: usize| Order::Little.u16(dos, at).map_or(0, u64::from);
    let (last_page, pages, relocations, paragraphs, table) =
        (word(2), word(4), word(6), word(8), word(0x18));
    let header_len = paragraphs * 16;
    let header = dos_header(dos, table >= 0x40 && header_len >= 64);
    let header_end = header.range.end;
    let start = header_len.max(header_end).min(len);
    let end = match last_page {
        0 => pages * 512,
        last => pages.saturating_sub(1) * 512 + last,
    };
    let program = start..end.clamp(start, len);
    let mut children = vec![header];
    // Each relocation is a 2-byte offset and a 2-byte segment.
    let relocation_range = source.clip(table..table + relocations * 4);
    let clear = relocation_range.start >= header_end
        && (relocation_range.end <= program.start || program.is_empty());
    if relocations > 0 && clear {
        let value = in_entries(relocations as usize);
        children.push(Field::new("Relocation table", value, relocation_range));
    }
    children.push(blob("DOS program", program));
    let children = source.finish(children, 0..len, "Overlay");
    Field::new("MS-DOS executable", "", 0..len).with(children)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_tiled, child, names, read, read_tiled};
    use super::*;

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }

    fn executable() -> Vec<u8> {
        let mut bytes = vec![0; 0x610];
        put(&mut bytes, 0, b"MZ");
        put(&mut bytes, 0x3c, &0x80_u32.to_le_bytes());
        put(&mut bytes, 0x80, b"PE\0\0");
        put(&mut bytes, 0x84, &0x8664_u16.to_le_bytes());
        put(&mut bytes, 0x86, &2_u16.to_le_bytes());
        put(&mut bytes, 0x94, &240_u16.to_le_bytes());
        put(&mut bytes, 0x96, &0x22_u16.to_le_bytes());
        let optional = 0x98;
        put(&mut bytes, optional, &0x20b_u16.to_le_bytes());
        put(&mut bytes, optional + 68, &2_u16.to_le_bytes());
        put(&mut bytes, optional + 108, &16_u32.to_le_bytes());
        put(&mut bytes, optional + 112 + 8, &[0x00, 0x20, 0, 0, 0x28, 0, 0, 0]);
        for (index, (name, offset)) in [(b".text", 0x200_u32), (b".data", 0x400)].iter().enumerate()
        {
            let at = optional + 240 + index * 40;
            put(&mut bytes, at, *name);
            put(&mut bytes, at + 16, &0x200_u32.to_le_bytes());
            put(&mut bytes, at + 20, &offset.to_le_bytes());
            put(&mut bytes, at + 36, &0x6000_0020_u32.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn a_pe_file_reads_as_its_headers_and_the_bytes_of_its_sections_and_overlay() {
        let root = read_tiled(fields, &executable());
        assert_eq!((root.name.as_str(), root.value.as_str()), ("PE32+ executable", "x86-64, GUI"));
        assert_eq!(
            names(&root),
            [
                "DOS header",
                "DOS stub",
                "PE signature",
                "COFF header",
                "Optional header",
                "Section headers",
                "Unused bytes",
                ".text",
                ".data",
                "Overlay"
            ]
        );
        assert_eq!(child(&root, "DOS header").children.last().unwrap().value, "0x00000080");
        let coff = child(&root, "COFF header");
        assert_eq!(child(coff, "Machine").value, "0x8664 · x86-64");
        assert_eq!(child(coff, "NumberOfSections").label, "Sections");
        assert_eq!(
            child(coff, "Characteristics").value,
            "0x0022 · executable, large address aware"
        );
        let optional = child(&root, "Optional header");
        assert_eq!(child(optional, "Subsystem").value, "2 · GUI");
        let directories = child(optional, "Data directories");
        assert_eq!(directories.children.len(), 16);
        assert_eq!(child(directories, "Import").value, "40 bytes");
        let text = child(child(&root, "Section headers"), ".text");
        assert_eq!(child(text, "Characteristics").value, "0x60000020 · code, execute, read");
        assert_eq!(child(&root, ".data").range, 0x400..0x600);
        assert_eq!(child(&root, "Overlay").range, 0x600..0x610);
    }

    #[test]
    fn a_pe_cut_short_or_an_ms_dos_program_reads_without_panic_and_other_files_have_no_fields() {
        let mut bytes = executable();
        bytes.truncate(0x120);
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root).last(), Some(&"Optional header"));
        let mut bytes = executable();
        put(&mut bytes, 0x86, &0xffff_u16.to_le_bytes());
        put(&mut bytes, 0x94, &0xffff_u16.to_le_bytes());
        put(&mut bytes, 0x98 + 108, &u32::MAX.to_le_bytes());
        assert_tiled(&read(fields, &bytes).unwrap());
        let mut dos = vec![0; 0x100];
        put(&mut dos, 0, b"MZ");
        let root = read(fields, &dos).unwrap();
        assert_eq!(root.name, "MS-DOS executable");
        assert_eq!(names(&root), ["DOS header", "Overlay"]);
        assert!(read(fields, b"\x7fELF").is_none());
        let bytes = executable();
        for cut in 2..bytes.len() {
            assert_tiled(&read(fields, &bytes[..cut]).unwrap());
        }
    }

    #[test]
    fn a_mingw_symbol_table_string_table_and_long_section_names_read_as_llvm_readobj_reads_them() {
        let root = read_tiled(fields, include_bytes!("samples/pe-mingw-symbols.exe"));
        let llvm_readobj_symbols = (0x1400, 3);
        let (at, count) = llvm_readobj_symbols;
        assert_eq!(child(&root, "COFF symbol table").range, at..at + count * 18);
        let strings = child(&root, "COFF string table");
        assert_eq!(strings.range, 0x1436..0x1436 + 68);
        assert_eq!(names(strings), ["Size", "Strings"]);
        let llvm_readobj_sections = [
            (".text", 0x400),
            (".rdata", 0x600),
            (".buildid", 0x800),
            (".data", 0xA00),
            (".debug_abbrev", 0xC00),
            (".debug_info", 0xE00),
            (".debug_line", 0x1000),
            (".debug_str", 0x1200),
        ];
        let headers = child(&root, "Section headers");
        for (name, offset) in llvm_readobj_sections {
            assert_eq!(child(&root, name).range, offset..offset + 512, "llvm-readobj: {name}");
            assert!(headers.children.iter().any(|header| header.name == name));
        }
        let abbrev = child(child(headers, ".debug_abbrev"), "Name");
        assert_eq!(abbrev.value, "“/4” · “.debug_abbrev”");
        assert_eq!(names(&root).last(), Some(&"Overlay"));
    }

    #[test]
    fn a_pe_header_inside_the_dos_header_ends_the_dos_header_where_it_starts() {
        let mut bytes = vec![0; 0x400];
        put(&mut bytes, 0, b"MZ");
        put(&mut bytes, 0x3c, &0x0c_u32.to_le_bytes());
        put(&mut bytes, 0x0c, b"PE\0\0");
        put(&mut bytes, 0x10, &0x8664_u16.to_le_bytes());
        put(&mut bytes, 0x12, &1_u16.to_le_bytes());
        put(&mut bytes, 0x20, &240_u16.to_le_bytes());
        put(&mut bytes, 0x22, &0x22_u16.to_le_bytes());
        put(&mut bytes, 0x24, &0x20b_u16.to_le_bytes());
        put(&mut bytes, 0x24 + 108, &16_u32.to_le_bytes());
        put(&mut bytes, 0x114, b".text");
        put(&mut bytes, 0x114 + 16, &0x200_u32.to_le_bytes());
        put(&mut bytes, 0x114 + 20, &0x200_u32.to_le_bytes());
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.name, "PE32+ executable");
        let dos = child(&root, "DOS header");
        assert_eq!(dos.range, 0..0x0c);
        assert_eq!(names(dos).last(), Some(&"e_minalloc"));
        assert_eq!(child(&root, "PE signature").range, 0x0c..0x10);
        assert_eq!(child(&root, ".text").range, 0x200..0x400);
    }

    #[test]
    fn an_ms_dos_program_reads_as_its_header_relocations_image_and_overlay() {
        let mut bytes = vec![0; 0x220];
        put(&mut bytes, 0, b"MZ");
        for (at, word) in [(2, 0x10_u16), (4, 2), (6, 2), (8, 4), (0x18, 0x1c)] {
            put(&mut bytes, at, &word.to_le_bytes());
        }
        let root = read_tiled(fields, &bytes);
        let layout: Vec<_> =
            root.children.iter().map(|field| (field.name.as_str(), field.range.clone())).collect();
        assert_eq!(
            layout,
            [
                ("DOS header", 0..28),
                ("Relocation table", 28..36),
                ("Unused bytes", 36..64),
                ("DOS program", 64..528),
                ("Overlay", 528..544)
            ]
        );
        assert_eq!(names(&root.children[0]).last(), Some(&"e_ovno"));
    }

    #[test]
    fn a_timestamp_of_0_or_all_ones_is_not_a_date() {
        let root = read(fields, &executable()).unwrap();
        assert_eq!(child(child(&root, "COFF header"), "TimeDateStamp").value, "0x00000000");
    }
}
