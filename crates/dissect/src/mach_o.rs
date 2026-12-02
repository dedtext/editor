//! The fields of a Mach-O file's header, load commands and segments, and of a universal binary's architectures.
//!
//! A segment's field starts after the load commands where its bytes overlap them, as `__TEXT` does.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, UNREAD, blob, coded, hex, in_bytes, rwx,
    zero_ended,
};
use crate::Field;
use crate::magic::executables::{mach_cpu, mach_kind, mach_magic, universal};
use crate::numbers::quantity;

/// Reads the fields of a Mach-O file or of a universal binary.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 8);
    if mach_magic(&head).is_some() {
        return thin(source, 0..source.len);
    }
    let (count, entry_len) = universal(&head, source.len)?;
    Some(fat(source, count, entry_len))
}

/// Reads the universal binary whose header lists `count` architectures in entries of `entry_len` bytes.
///
/// The entries past the first [`MAX_READ`] bytes of the table are unread.
fn fat(source: &mut Source, count: u32, entry_len: u64) -> Field {
    let len = source.len;
    let table_end = source.clip(0..8 + u64::from(count) * entry_len).end;
    let bytes = source.head(0, table_end);
    let mut record = Record::new(&bytes, 0, Order::Big);
    record.address("magic", 4);
    record.count(("nfat_arch", "Architectures"), 4);
    let mut children = vec![Field::new("Fat header", "", 0..record.offset()).with(record.fields)];
    let width = if entry_len == 32 { 8 } else { 4 };
    let mut arches = Vec::new();
    let mut images = Vec::new();
    for index in 0..u64::from(count).min(MAX_FIELDS as u64) {
        if !source.room() {
            break;
        }
        let at = 8 + index * entry_len;
        let Some(entry) = bytes.get(at as usize..(at + entry_len) as usize) else { break };
        let cpu = Order::Big.u32(entry, 0).unwrap_or_default();
        let arch = mach_cpu(cpu, Order::Big.u32(entry, 4));
        let mut record = Record::new(entry, at, Order::Big);
        record.number(("cputype", "CPU"), 4, |n| format!("{} · {arch}", hex(n, 4)));
        record.address(("cpusubtype", "Subtype"), 4);
        let offset = record.address("offset", width).unwrap_or_default();
        let size = record.count("size", width).unwrap_or_default();
        record.number(("align", "Alignment"), 4, |n| format!("2^{n}"));
        if width == 8 {
            record.address("reserved", 4);
        }
        arches.push(Field::new(arch.clone(), "", at..at + entry_len).with(record.fields));
        let bounds = span(&(0..len), offset, size);
        images.push(thin(source, bounds.clone()).unwrap_or_else(|| blob(arch, bounds)));
    }
    let arches = source.finish(arches, 8..table_end, UNREAD);
    children.push(Field::new("Fat arches", "", 8..table_end).with(arches));
    children.extend(images);
    let value = quantity(count as usize, "architecture");
    let children = source.finish(children, 0..len, "Trailing bytes");
    Field::new("Mach-O universal binary", value, 0..len).with(children)
}

/// Reads the Mach-O file in `bounds`. Its offsets count from the start of `bounds`.
fn thin(source: &mut Source, bounds: Range<u64>) -> Option<Field> {
    let base = bounds.start;
    let head = source.head(base, (bounds.end - base).min(32));
    let (bits, order) = mach_magic(&head)?;
    let header_len = if bits == 64 { 32 } else { 28 };
    let cpu = order.u32(&head, 4);
    let arch = cpu.map(|cpu| mach_cpu(cpu, order.u32(&head, 8))).unwrap_or_default();
    let kind = order.u32(&head, 12).and_then(mach_kind).unwrap_or("file");
    let mut record = Record::new(head.get(..header_len).unwrap_or(&head), base, order);
    record.address("magic", 4);
    record.number(("cputype", "CPU"), 4, |n| format!("{} · {arch}", hex(n, 4)));
    record.address(("cpusubtype", "Subtype"), 4);
    record.code(("filetype", "Type"), 4, |n| u32::try_from(n).ok().and_then(mach_kind));
    let command_count = record.count(("ncmds", "Commands"), 4).unwrap_or_default();
    let commands_size = record.count(("sizeofcmds", "Commands size"), 4).unwrap_or_default();
    record.flags("flags", 4, &HEADER_FLAGS);
    if bits == 64 {
        record.address("reserved", 4);
    }
    let commands_start = record.offset();
    let header = Field::new("Mach header", quantity(header_len, "byte"), base..commands_start);
    let mut children = vec![header.with(record.fields)];

    let commands_end = span(&bounds, commands_start - base, commands_size).end;
    let layout = Layout { bits, order, bounds: bounds.clone() };
    let mut commands = Vec::new();
    let mut segments = Vec::new();
    let mut regions = Vec::new();
    let mut at = commands_start;
    for _ in 0..command_count.min(MAX_FIELDS as u64) {
        if !source.room() {
            break;
        }
        let Some(command) = layout.command(source, at, commands_end) else { break };
        at = command.field.range.end;
        commands.push(command.field);
        segments.extend(command.segment);
        regions.extend(command.regions);
    }
    let value = quantity(commands.len(), "command");
    let commands = source.finish(commands, commands_start..commands_end, "Data");
    children.push(Field::new("Load commands", value, commands_start..commands_end).with(commands));

    for segment in &mut segments {
        segment.range.start = segment.range.start.max(commands_end);
        if !source.room() {
            // Segments that overlap each list the regions inside them, so their fields count toward the budget.
            segment.children.clear();
            continue;
        }
        let range = segment.range.clone();
        let mut members: Vec<Field> =
            segment.children.drain(..).filter(|field| inside(field, &range)).collect();
        members.extend(regions.iter().filter(|region| inside(region, &range)).cloned());
        #[cfg(test)]
        tests::CLONES.set(tests::CLONES.get() + members.len());
        segment.children = source.finish(members, range, "Data");
    }
    // A region that runs across the edge of a segment is left to the fields of the load command that gives it.
    let outside: Vec<Field> = regions
        .into_iter()
        .filter(|region| !segments.iter().any(|segment| overlaps(region, &segment.range)))
        .collect();
    children.extend(segments);
    children.extend(outside);
    let name = format!("Mach-O {kind}");
    let value = format!("{bits}-bit {arch}").trim_end().to_string();
    let children = source.finish(children, bounds.clone(), "Trailing bytes");
    Some(Field::new(name, value, bounds).with(children))
}

/// The traits of one Mach-O file that its load commands need.
struct Layout {
    bits: u32,
    order: Order,
    /// The bytes of the file that its offsets count from.
    bounds: Range<u64>,
}

/// A load command's field and the fields of the bytes that it points to.
struct Command {
    field: Field,
    /// The bytes of a segment and its sections.
    segment: Option<Field>,
    /// The tables of the link edit data, such as the symbol table.
    regions: Vec<Field>,
}

impl Layout {
    fn address_width(&self) -> usize {
        if self.bits == 64 { 8 } else { 4 }
    }

    /// Clips the bytes of `size` at `offset` to the file.
    fn span(&self, offset: u64, size: u64) -> Range<u64> {
        span(&self.bounds, offset, size)
    }

    /// Reads the load command at `at`, or none where none fits before `end`.
    fn command(&self, source: &mut Source, at: u64, end: u64) -> Option<Command> {
        let head = source.read(at..at.checked_add(8)?.min(end)).filter(|head| head.len() == 8)?;
        let size = self.order.u32(&head, 4)?;
        if size < 8 {
            return None;
        }
        let range = at..at.saturating_add(u64::from(size)).min(end);
        let bytes = source.read(range.start..range.end.min(at + MAX_READ))?;
        let mut record = Record::new(&bytes, at, self.order);
        let cmd = record.code(("cmd", "Command"), 4, command_name)?;
        record.count(("cmdsize", "Size"), 4);
        let mut command = Command { field: Field::default(), segment: None, regions: Vec::new() };
        let suffix = self.body(&mut record, cmd, at, &bytes, &mut command);
        let children = source.finish(record.fields, range.clone(), "Data");
        let mut name =
            command_name(cmd).map_or_else(|| format!("cmd {}", hex(cmd, 4)), str::to_string);
        if let Some(suffix) = suffix.filter(|suffix| !suffix.is_empty()) {
            name = format!("{name} {suffix}");
        }
        let value = in_bytes(range.end - range.start);
        command.field = Field::new(name, value, range).with(children);
        Some(command)
    }

    /// Reads the fields of a load command of kind `cmd` after its `cmd` and `cmdsize`.
    ///
    /// Returns the words that follow the command's kind in its name, or none for a kind without fields.
    fn body(
        &self,
        record: &mut Record,
        cmd: u64,
        at: u64,
        bytes: &[u8],
        command: &mut Command,
    ) -> Option<String> {
        match cmd {
            0x1 | 0x19 => Some(self.segment(record, at, bytes, command)),
            0x2 => {
                let symbols = record.address(("symoff", "Symbol table"), 4)?;
                let count = record.count(("nsyms", "Symbols"), 4)?;
                let strings = record.address(("stroff", "String table"), 4)?;
                let size = record.count(("strsize", "String size"), 4)?;
                // An `nlist` is 12 bytes and an `nlist_64` is 16.
                let entry = if self.bits == 64 { 16 } else { 12 };
                let symbols = self.span(symbols, count.saturating_mul(entry));
                command.regions.push(blob("Symbol table", symbols));
                command.regions.push(blob("String table", self.span(strings, size)));
                Some(String::new())
            }
            0x3 => {
                let offset = record.address("offset", 4)?;
                let size = record.count("size", 4)?;
                command.regions.push(blob("Symbol segment", self.span(offset, size)));
                Some(String::new())
            }
            0x4 | 0x5 => {
                let end = at + bytes.len() as u64;
                while record.offset() < end && record.fields.len() < MAX_FIELDS {
                    let mark = record.fields.len();
                    let Some(flavor) = record.count("flavor", 4) else { break };
                    let Some(count) = record.count("count", 4) else { break };
                    let width = usize::try_from(count.saturating_mul(4)).unwrap_or(usize::MAX);
                    let state = record.raw("state", width, in_bytes(width as u64));
                    record.group(
                        mark,
                        ("thread_state", "Thread state"),
                        format!("flavor {flavor}"),
                    );
                    if state.is_none() {
                        break;
                    }
                }
                Some(String::new())
            }
            0xb => {
                let values: Vec<u64> =
                    DYSYMTAB.iter().map_while(|&name| record.count(name, 4)).collect();
                // A `dylib_module` is 52 bytes and a `dylib_module_64` is 56.
                let module = if self.bits == 64 { 56 } else { 52 };
                for (index, entry, title) in [
                    (6, 8, "Table of contents"),
                    (8, module, "Module table"),
                    (10, 4, "External references"),
                    (12, 4, "Indirect symbols"),
                    (14, 8, "External relocations"),
                    (16, 8, "Local relocations"),
                ] {
                    if let (Some(&offset), Some(&count)) =
                        (values.get(index), values.get(index + 1))
                    {
                        let range = self.span(offset, count.saturating_mul(entry));
                        command.regions.push(blob(title, range));
                    }
                }
                Some(String::new())
            }
            0xc | 0xd | 0x20 | 0x8000_0018 | 0x8000_001f | 0x8000_0023 => {
                let offset = record.address(("name", "Path offset"), 4)?;
                record.number("timestamp", 4, |n| n.to_string());
                record.number(("current_version", "Version"), 4, version);
                record.number(("compatibility_version", "Compatible"), 4, version);
                let path = string(record, at, bytes, offset, "path")?;
                Some(path.rsplit('/').next().unwrap_or_default().to_string())
            }
            0xe | 0xf | 0x27 | 0x8000_001c => {
                let offset = record.address(("name", "Path offset"), 4)?;
                string(record, at, bytes, offset, "path")
            }
            0x12..=0x15 => {
                let offset = record.address(("name", "Name offset"), 4)?;
                string(record, at, bytes, offset, "name")
            }
            0x39 => {
                let offset = record.address(("triple", "Triple offset"), 4)?;
                string(record, at, bytes, offset, "triple")
            }
            0x8000_0035 => {
                record.address(("vmaddr", "Address"), 8)?;
                record.address(("fileoff", "Offset"), 8)?;
                let offset = record.address(("entry_id", "Name offset"), 4)?;
                record.count("reserved", 4)?;
                string(record, at, bytes, offset, "name")
            }
            0x16 => {
                let offset = record.address("offset", 4)?;
                let count = record.count(("nhints", "Hints"), 4)?;
                // Each `twolevel_hint` is 4 bytes.
                let range = self.span(offset, count.saturating_mul(4));
                command.regions.push(blob("Two-level hints", range));
                Some(String::new())
            }
            0x2d => {
                let count = record.count("count", 4)?;
                for _ in 0..count.min(MAX_FIELDS as u64) {
                    let rest = bytes.get(usize::try_from(record.offset() - at).ok()?..)?;
                    if rest.is_empty() {
                        break;
                    }
                    let (text, len) = zero_ended(rest, Encoding::Utf8);
                    record.raw("option", len, format!("“{text}”"));
                }
                Some(String::new())
            }
            0x31 => {
                let owner = record.text(("data_owner", "Owner"), 16, Encoding::Utf8)?;
                let offset = record.address("offset", 8)?;
                let size = record.count("size", 8)?;
                command.regions.push(blob(format!("Note {owner}"), self.span(offset, size)));
                Some(owner)
            }
            0x1b => {
                let uuid = bytes.get(8..24)?;
                record.raw("uuid", 16, uuid_text(uuid));
                Some(String::new())
            }
            0x1d | 0x1e | 0x26 | 0x29 | 0x2b | 0x2e | 0x36 | 0x37 | 0x38 | 0x3a | 0x8000_0033
            | 0x8000_0034 => {
                let offset = record.address(("dataoff", "Data offset"), 4)?;
                let size = record.count(("datasize", "Data size"), 4)?;
                let name = region_name(cmd)?;
                command.regions.push(blob(name, self.span(offset, size)));
                Some(String::new())
            }
            0x22 | 0x8000_0022 => {
                for (name, title) in DYLD_INFO {
                    let offset = record.address((format!("{name}_off").as_str(), "Offset"), 4)?;
                    let size = record.count((format!("{name}_size").as_str(), "Size"), 4)?;
                    command.regions.push(blob(title, self.span(offset, size)));
                }
                Some(String::new())
            }
            0x24 | 0x25 | 0x2f | 0x30 => {
                record.number("version", 4, version);
                record.number("sdk", 4, version);
                Some(String::new())
            }
            0x32 => {
                let platform = record.code("platform", 4, platform_name)?;
                record.number(("minos", "Minimum OS"), 4, version);
                record.number("sdk", 4, version);
                let tools = record.count(("ntools", "Tools"), 4).unwrap_or_default();
                for _ in 0..tools.min(MAX_FIELDS as u64) {
                    let mark = record.fields.len();
                    let Some(tool) = record.code("tool", 4, tool_name) else { break };
                    let Some(_) = record.number("version", 4, version) else { break };
                    let name = tool_name(tool).map_or_else(|| tool.to_string(), str::to_string);
                    record.group(mark, ("build_tool_version", "Tool"), name);
                }
                Some(platform_name(platform).unwrap_or_default().to_string())
            }
            0x2a => {
                record.number("version", 8, source_version);
                Some(String::new())
            }
            0x8000_0028 => {
                record.address(("entryoff", "Entry"), 8);
                record.count(("stacksize", "Stack size"), 8);
                Some(String::new())
            }
            // The encrypted bytes lie across the sections of `__TEXT`, so they have no field of their own.
            0x21 | 0x2c => {
                record.address(("cryptoff", "Offset"), 4)?;
                record.count(("cryptsize", "Size"), 4)?;
                record.count(("cryptid", "Encryption"), 4)?;
                if cmd == 0x2c {
                    record.count("pad", 4);
                }
                Some(String::new())
            }
            _ => None,
        }
    }

    /// Reads a segment command and its sections, and returns the segment's name.
    fn segment(&self, record: &mut Record, at: u64, bytes: &[u8], command: &mut Command) -> String {
        let word = self.address_width();
        let name = record.text(("segname", "Name"), 16, Encoding::Utf8).unwrap_or_default();
        record.address(("vmaddr", "Address"), word);
        record.address(("vmsize", "Memory size"), word);
        let offset = record.address(("fileoff", "Offset"), word);
        let size = record.count(("filesize", "File size"), word);
        record.number(("maxprot", "Maximum"), 4, protection);
        record.number(("initprot", "Initial"), 4, protection);
        let count = record.count(("nsects", "Sections"), 4).unwrap_or_default();
        record.address("flags", 4);
        let (Some(offset), Some(size)) = (offset, size) else { return name };
        let header_len = 8 + 16 + 4 * word + 16;
        // A `section` is 68 bytes and a `section_64` is 80, for `section_64` adds `reserved3`.
        let section_len = 32 + 2 * word + 4 * 7 + if self.bits == 64 { 4 } else { 0 };
        let mut sections = Vec::new();
        for index in 0..(count as usize).min(MAX_FIELDS) {
            let offset = header_len + index * section_len;
            let Some(entry) = bytes.get(offset..offset + section_len) else { break };
            let (header, data, relocations) = self.section(entry, at + offset as u64);
            record.fields.push(header);
            sections.extend(data);
            command.regions.extend(relocations);
        }
        let title = if name.is_empty() { "Segment" } else { name.as_str() };
        let range = self.span(offset, size);
        let value = in_bytes(range.end - range.start);
        command.segment = Some(Field::new(title, value, range).with(sections));
        name
    }

    /// Reads the section header `entry` at `at`, and returns the fields of the header, the bytes and the relocations.
    fn section(&self, entry: &[u8], at: u64) -> (Field, Option<Field>, Option<Field>) {
        let word = self.address_width();
        let mut record = Record::new(entry, at, self.order);
        let name = record.text(("sectname", "Name"), 16, Encoding::Utf8).unwrap_or_default();
        record.text(("segname", "Segment"), 16, Encoding::Utf8);
        record.address(("addr", "Address"), word);
        let size = record.count("size", word).unwrap_or_default();
        let offset = record.address("offset", 4).unwrap_or_default();
        record.number(("align", "Alignment"), 4, |n| format!("2^{n}"));
        let relocations = record.address(("reloff", "Reloc offset"), 4).unwrap_or_default();
        let relocation_count = record.count(("nreloc", "Relocs"), 4).unwrap_or_default();
        let flags = record.address("flags", 4).unwrap_or_default();
        record.count("reserved1", 4);
        record.count("reserved2", 4);
        if self.bits == 64 {
            record.count("reserved3", 4);
        }
        let value = in_bytes(size);
        let header = Field::new(name.clone(), value, at..at + entry.len() as u64);
        // Sections of zero fill, such as `__bss`, have no bytes in the file.
        let zero_fill = matches!(flags & 0xff, 0x1 | 0xc | 0x12);
        let data = (!zero_fill && offset != 0).then(|| blob(name.clone(), self.span(offset, size)));
        // Each `relocation_info` is 8 bytes.
        let span = self.span(relocations, relocation_count.saturating_mul(8));
        let relocations = (relocations != 0).then(|| blob(format!("Relocations of {name}"), span));
        (header.with(record.fields), data, relocations)
    }
}

/// Clips the bytes of `size` at `offset` from the start of `bounds` to `bounds`.
fn span(bounds: &Range<u64>, offset: u64, size: u64) -> Range<u64> {
    let start = bounds.start.saturating_add(offset).min(bounds.end);
    start..start.saturating_add(size).min(bounds.end)
}

/// Adds the string at `offset` in the bytes of the load command at `at` as a field of `name`, and returns the string.
///
/// The string must start past the fields that `record` has read.
fn string(record: &mut Record, at: u64, bytes: &[u8], offset: u64, name: &str) -> Option<String> {
    let read = (record.offset() - at) as usize;
    let offset = usize::try_from(offset).ok().filter(|&offset| offset >= read)?;
    let tail = bytes.get(offset..)?;
    let (text, len) = zero_ended(tail, Encoding::Utf8);
    record.skip(offset - read);
    record.raw(name, len, format!("“{text}”"));
    Some(text)
}

/// Whether the bytes of `field` are all in `range`.
fn inside(field: &Field, range: &Range<u64>) -> bool {
    field.range.start >= range.start && field.range.end <= range.end
}

/// Whether `field` and `range` share a byte.
fn overlaps(field: &Field, range: &Range<u64>) -> bool {
    field.range.start < range.end && range.start < field.range.end
}

/// Writes a version packed as `xxxx.yy.zz`, such as `1351.0.0`.
fn version(n: u64) -> String {
    format!("{}.{}.{}", n >> 16, (n >> 8) & 0xff, n & 0xff)
}

/// Writes a source version packed as `a24.b10.c10.d10.e10`.
fn source_version(n: u64) -> String {
    let parts = [n >> 40, (n >> 30) & 0x3ff, (n >> 20) & 0x3ff, (n >> 10) & 0x3ff, n & 0x3ff];
    parts.map(|part| part.to_string()).join(".")
}

/// Writes memory protections as their number and letters, such as `5 · r-x`.
fn protection(n: u64) -> String {
    coded(n, Some(&rwx(n, [1, 2, 4])))
}

/// Writes 16 bytes as a UUID, such as `0A1B2C3D-…`.
fn uuid_text(bytes: &[u8]) -> String {
    let digits: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    let groups = [0..8, 8..12, 12..16, 16..20, 20..32];
    groups.map(|range| digits.get(range).unwrap_or_default()).join("-")
}

/// The bits of a Mach header's `flags` and the names that `otool` gives them.
const HEADER_FLAGS: [(u64, &str); 30] = [
    (0x1, "NOUNDEFS"),
    (0x2, "INCRLINK"),
    (0x4, "DYLDLINK"),
    (0x8, "BINDATLOAD"),
    (0x10, "PREBOUND"),
    (0x20, "SPLIT_SEGS"),
    (0x40, "LAZY_INIT"),
    (0x80, "TWOLEVEL"),
    (0x100, "FORCE_FLAT"),
    (0x200, "NOMULTIDEFS"),
    (0x400, "NOFIXPREBINDING"),
    (0x800, "PREBINDABLE"),
    (0x1000, "ALLMODSBOUND"),
    (0x2000, "SUBSECTIONS_VIA_SYMBOLS"),
    (0x4000, "CANONICAL"),
    (0x8000, "WEAK_DEFINES"),
    (0x10000, "BINDS_TO_WEAK"),
    (0x20000, "ALLOW_STACK_EXECUTION"),
    (0x40000, "ROOT_SAFE"),
    (0x80000, "SETUID_SAFE"),
    (0x100000, "NO_REEXPORTED_DYLIBS"),
    (0x200000, "PIE"),
    (0x400000, "DEAD_STRIPPABLE_DYLIB"),
    (0x800000, "HAS_TLV_DESCRIPTORS"),
    (0x1000000, "NO_HEAP_EXECUTION"),
    (0x2000000, "APP_EXTENSION_SAFE"),
    (0x4000000, "NLIST_OUTOFSYNC_WITH_DYLDINFO"),
    (0x8000000, "SIM_SUPPORT"),
    (0x10000000, "IMPLICIT_PAGEZERO"),
    (0x80000000, "DYLIB_IN_CACHE"),
];

/// The fields of `LC_DYSYMTAB` after its `cmd` and `cmdsize`.
const DYSYMTAB: [(&str, &str); 18] = [
    ("ilocalsym", "First local"),
    ("nlocalsym", "Locals"),
    ("iextdefsym", "First defined"),
    ("nextdefsym", "Defined"),
    ("iundefsym", "First undefined"),
    ("nundefsym", "Undefined"),
    ("tocoff", "TOC offset"),
    ("ntoc", "TOC entries"),
    ("modtaboff", "Modules offset"),
    ("nmodtab", "Modules"),
    ("extrefsymoff", "References offset"),
    ("nextrefsyms", "References"),
    ("indirectsymoff", "Indirect offset"),
    ("nindirectsyms", "Indirect symbols"),
    ("extreloff", "Extern relocs"),
    ("nextrel", "Extern count"),
    ("locreloff", "Local relocs"),
    ("nlocrel", "Local count"),
];

/// The prefixes of the fields of `LC_DYLD_INFO` and the titles of their tables.
const DYLD_INFO: [(&str, &str); 5] = [
    ("rebase", "Rebase info"),
    ("bind", "Binding info"),
    ("weak_bind", "Weak binding info"),
    ("lazy_bind", "Lazy binding info"),
    ("export", "Export info"),
];

/// Titles the table of link edit data that a load command of kind `cmd` points to.
fn region_name(cmd: u64) -> Option<&'static str> {
    Some(match cmd {
        0x1d => "Code signature",
        0x1e => "Segment split info",
        0x26 => "Function starts",
        0x29 => "Data in code",
        0x2b => "Code signing requirements",
        0x2e => "Linker optimization hints",
        0x36 => "Atom info",
        0x37 => "Function variants",
        0x38 => "Function variant fixups",
        0x3a => "Lazy load dylib info",
        0x8000_0033 => "Exports trie",
        0x8000_0034 => "Chained fixups",
        _ => return None,
    })
}

/// Names a tool of `LC_BUILD_VERSION`.
fn tool_name(tool: u64) -> Option<&'static str> {
    Some(match tool {
        1 => "clang",
        2 => "swift",
        3 => "ld",
        4 => "lld",
        1024 => "metal",
        1025 => "airlld",
        1026 => "airnt",
        1027 => "airnt-plugin",
        1028 => "airpack",
        1031 => "gpuarchiver",
        1032 => "metal-framework",
        _ => return None,
    })
}

/// Names a platform of `LC_BUILD_VERSION`.
fn platform_name(platform: u64) -> Option<&'static str> {
    Some(match platform {
        1 => "macOS",
        2 => "iOS",
        3 => "tvOS",
        4 => "watchOS",
        5 => "bridgeOS",
        6 => "Mac Catalyst",
        7 => "iOS Simulator",
        8 => "tvOS Simulator",
        9 => "watchOS Simulator",
        10 => "DriverKit",
        11 => "visionOS",
        12 => "visionOS Simulator",
        _ => return None,
    })
}

/// Names a kind of load command.
fn command_name(cmd: u64) -> Option<&'static str> {
    Some(match cmd {
        0x1 => "LC_SEGMENT",
        0x2 => "LC_SYMTAB",
        0x3 => "LC_SYMSEG",
        0x4 => "LC_THREAD",
        0x5 => "LC_UNIXTHREAD",
        0x6 => "LC_LOADFVMLIB",
        0x7 => "LC_IDFVMLIB",
        0x8 => "LC_IDENT",
        0x9 => "LC_FVMFILE",
        0xa => "LC_PREPAGE",
        0xb => "LC_DYSYMTAB",
        0xc => "LC_LOAD_DYLIB",
        0xd => "LC_ID_DYLIB",
        0xe => "LC_LOAD_DYLINKER",
        0xf => "LC_ID_DYLINKER",
        0x10 => "LC_PREBOUND_DYLIB",
        0x11 => "LC_ROUTINES",
        0x12 => "LC_SUB_FRAMEWORK",
        0x13 => "LC_SUB_UMBRELLA",
        0x14 => "LC_SUB_CLIENT",
        0x15 => "LC_SUB_LIBRARY",
        0x16 => "LC_TWOLEVEL_HINTS",
        0x17 => "LC_PREBIND_CKSUM",
        0x19 => "LC_SEGMENT_64",
        0x1a => "LC_ROUTINES_64",
        0x1b => "LC_UUID",
        0x1d => "LC_CODE_SIGNATURE",
        0x1e => "LC_SEGMENT_SPLIT_INFO",
        0x20 => "LC_LAZY_LOAD_DYLIB",
        0x21 => "LC_ENCRYPTION_INFO",
        0x22 => "LC_DYLD_INFO",
        0x24 => "LC_VERSION_MIN_MACOSX",
        0x25 => "LC_VERSION_MIN_IPHONEOS",
        0x26 => "LC_FUNCTION_STARTS",
        0x27 => "LC_DYLD_ENVIRONMENT",
        0x29 => "LC_DATA_IN_CODE",
        0x2a => "LC_SOURCE_VERSION",
        0x2b => "LC_DYLIB_CODE_SIGN_DRS",
        0x2c => "LC_ENCRYPTION_INFO_64",
        0x2d => "LC_LINKER_OPTION",
        0x2e => "LC_LINKER_OPTIMIZATION_HINT",
        0x2f => "LC_VERSION_MIN_TVOS",
        0x30 => "LC_VERSION_MIN_WATCHOS",
        0x31 => "LC_NOTE",
        0x32 => "LC_BUILD_VERSION",
        0x36 => "LC_ATOM_INFO",
        0x37 => "LC_FUNCTION_VARIANTS",
        0x38 => "LC_FUNCTION_VARIANT_FIXUPS",
        0x39 => "LC_TARGET_TRIPLE",
        0x3a => "LC_LAZY_LOAD_DYLIB_INFO",
        0x8000_0018 => "LC_LOAD_WEAK_DYLIB",
        0x8000_001c => "LC_RPATH",
        0x8000_001f => "LC_REEXPORT_DYLIB",
        0x8000_0022 => "LC_DYLD_INFO_ONLY",
        0x8000_0023 => "LC_LOAD_UPWARD_DYLIB",
        0x8000_0028 => "LC_MAIN",
        0x8000_0033 => "LC_DYLD_EXPORTS_TRIE",
        0x8000_0034 => "LC_DYLD_CHAINED_FIXUPS",
        0x8000_0035 => "LC_FILESET_ENTRY",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_tiled, child, names, read, read_any, read_tiled};
    use super::*;

    thread_local! {
        /// The regions that segments list before those that overlap are dropped.
        pub(super) static CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn put(bytes: &mut Vec<u8>, words: &[u32]) {
        bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    }

    fn name16(bytes: &mut Vec<u8>, name: &str) {
        let mut field = [0; 16];
        field[..name.len()].copy_from_slice(name.as_bytes());
        bytes.extend(field);
    }

    fn segment(name: &str, fileoff: u64, filesize: u64, sections: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        put(&mut bytes, &[0x19, 72 + 80 * sections.len() as u32]);
        name16(&mut bytes, name);
        for word in [0x1_0000_0000, filesize, fileoff, filesize] {
            bytes.extend(u64::to_le_bytes(word));
        }
        put(&mut bytes, &[5, 5, sections.len() as u32, 0]);
        for (section, offset, size) in sections {
            name16(&mut bytes, section);
            name16(&mut bytes, name);
            bytes.extend(u64::to_le_bytes(0x1_0000_0000 + u64::from(*offset)));
            bytes.extend(u64::to_le_bytes(u64::from(*size)));
            put(&mut bytes, &[*offset, 2, 0, 0, 0x8000_0400, 0, 0, 0]);
        }
        bytes
    }

    fn executable() -> Vec<u8> {
        executable_with(&[], 0, 0x1100)
    }

    /// Writes an executable whose load commands end with the `count` commands of `extra`, in a file of `len` bytes.
    fn executable_with(extra: &[u8], count: u32, len: usize) -> Vec<u8> {
        let mut commands = segment("__PAGEZERO", 0, 0, &[]);
        commands.extend(segment("__TEXT", 0, 0x1000, &[("__text", 0x400, 0x100)]));
        commands.extend(segment("__LINKEDIT", 0x1000, 0x100, &[]));
        put(&mut commands, &[0x2, 24, 0x1000, 2, 0x1020, 0x20]);
        put(&mut commands, &[0xc, 56, 24, 2, 0x0547_0000, 0x0001_0000]);
        commands.extend(b"/usr/lib/libSystem.B.dylib\0\0\0\0\0\0");
        put(&mut commands, &[0x8000_0028, 24, 0x400, 0, 0, 0]);
        commands.extend(extra);
        let mut bytes = Vec::new();
        let header =
            [0xfeed_facf, 0x0100_000c, 0, 2, 6 + count, commands.len() as u32, 0x20_0085, 0];
        put(&mut bytes, &header);
        bytes.extend(commands);
        bytes.resize(len, 0);
        bytes
    }

    #[test]
    fn a_mach_o_executable_reads_as_its_header_load_commands_and_segments_with_their_sections() {
        let root = read_tiled(fields, &executable());
        assert_eq!(
            (root.name.as_str(), root.value.as_str()),
            ("Mach-O executable", "64-bit arm64")
        );
        assert_eq!(names(&root), ["Mach header", "Load commands", "__TEXT", "__LINKEDIT"]);
        let header = child(&root, "Mach header");
        assert_eq!(child(header, "cputype").value, "0x0100000C · arm64");
        assert_eq!(child(header, "flags").value, "0x00200085 · NOUNDEFS, DYLDLINK, TWOLEVEL, PIE");
        let commands = child(&root, "Load commands");
        assert_eq!(
            names(commands),
            [
                "LC_SEGMENT_64 __PAGEZERO",
                "LC_SEGMENT_64 __TEXT",
                "LC_SEGMENT_64 __LINKEDIT",
                "LC_SYMTAB",
                "LC_LOAD_DYLIB libSystem.B.dylib",
                "LC_MAIN"
            ]
        );
        let dylib = child(commands, "LC_LOAD_DYLIB libSystem.B.dylib");
        assert_eq!(child(dylib, "current_version").value, "1351.0.0");
        assert_eq!(child(dylib, "path").value, "“/usr/lib/libSystem.B.dylib”");
        let text = child(commands, "LC_SEGMENT_64 __TEXT");
        assert_eq!(child(text, "initprot").value, "5 · r-x");
        assert_eq!(child(child(text, "__text"), "offset").value, "0x00000400");
        let segment = child(&root, "__TEXT");
        assert_eq!(segment.range, commands.range.end..0x1000);
        assert_eq!(names(segment), ["Unused bytes", "__text", "Data"]);
        assert_eq!(child(segment, "__text").range, 0x400..0x500);
        let linkedit = child(&root, "__LINKEDIT");
        assert_eq!(names(linkedit), ["Symbol table", "String table", "Data"]);
    }

    #[test]
    fn a_universal_binary_reads_each_architecture_as_a_mach_o_file_at_its_offset() {
        let mut bytes = Vec::new();
        bytes.extend([0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2]);
        for (cpu, offset) in [(0x0100_0007_u32, 0x2000_u32), (0x0100_000c, 0x4000)] {
            for word in [cpu, 0, offset, 0x1100, 12] {
                bytes.extend(word.to_be_bytes());
            }
        }
        bytes.resize(0x2000, 0);
        let mut thin = executable();
        thin[4..8].copy_from_slice(&0x0100_0007_u32.to_le_bytes());
        bytes.extend(&thin);
        bytes.resize(0x4000, 0);
        bytes.extend(executable());
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "2 architectures");
        assert_eq!(
            names(&root),
            [
                "Fat header",
                "Fat arches",
                "Unused bytes",
                "Mach-O executable",
                "Unused bytes",
                "Mach-O executable"
            ]
        );
        assert_eq!(names(child(&root, "Fat arches")), ["x86_64", "arm64"]);
        let arm = &root.children[5];
        assert_eq!((arm.value.as_str(), arm.range.clone()), ("64-bit arm64", 0x4000..0x5100));
        assert_eq!(child(child(arm, "__TEXT"), "__text").range, 0x4400..0x4500);
    }

    #[test]
    fn a_big_endian_32_bit_object_reads_its_header_in_its_order() {
        let mut bytes = Vec::new();
        for word in [0xfeed_face_u32, 18, 0, 1, 0, 0, 0] {
            bytes.extend(word.to_be_bytes());
        }
        let root = read(fields, &bytes).unwrap();
        assert_eq!((root.name.as_str(), root.value.as_str()), ("Mach-O object", "32-bit ppc"));
        assert_eq!(names(&root), ["Mach header"]);
        assert_eq!(root.children[0].range, 0..28);
    }

    #[test]
    fn a_mach_o_cut_short_or_with_false_sizes_reads_without_panic_and_class_files_have_no_fields() {
        let mut bytes = executable();
        bytes.truncate(0x90);
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root)[..2], ["Mach header", "Load commands"]);
        let mut bytes = executable();
        bytes[16..24].copy_from_slice(&[0xff; 8]);
        bytes[0x48..0x50].copy_from_slice(&[0xff; 8]);
        assert_tiled(&read_any(fields, &bytes).unwrap());
        let mut garbage = vec![0xcf, 0xfa, 0xed, 0xfe];
        garbage.extend((0..4000_u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8));
        assert_tiled(&read_any(fields, &garbage).unwrap());
        assert!(read(fields, &[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 0x34]).is_none());
        let bytes = executable();
        for cut in (4..bytes.len()).step_by(3) {
            assert_tiled(&read(fields, &bytes[..cut]).unwrap());
        }
    }

    #[test]
    fn each_section_header_of_a_64_bit_object_is_80_bytes_and_its_relocations_have_fields() {
        let root = read_tiled(fields, include_bytes!("samples/macho-two-sections.o"));
        let command = child(child(&root, "Load commands"), "LC_SEGMENT_64");
        let header = child(command, "__compact_unwind");
        assert_eq!(header.range, 344..424);
        assert_eq!(names(header).last(), Some(&"reserved3"));
        let otool_l = [("__text", 568, 0x44), ("__data", 636, 4), ("__cstring", 640, 4)];
        let segment = child(&root, "Segment");
        for (name, offset, size) in otool_l.into_iter().chain([("__compact_unwind", 648, 0x40)]) {
            assert_eq!(child(segment, name).range, offset..offset + size, "otool -l: {name}");
        }
        let otool_r_and_l = [
            ("Relocations of __text", 712, 7 * 8),
            ("Relocations of __compact_unwind", 768, 2 * 8),
            ("Linker optimization hints", 784, 16),
            ("Symbol table", 800, 9 * 16),
            ("String table", 944, 56),
        ];
        for (name, offset, size) in otool_r_and_l {
            assert_eq!(child(&root, name).range, offset..offset + size, "otool -r and -l: {name}");
        }
    }

    #[test]
    fn a_universal_binary_names_each_architecture_as_lipo_does_and_reads_32_bit_sections() {
        let bytes = include_bytes!("samples/macho-universal-objects.o");
        let root = read_tiled(fields, bytes);
        let lipo_archs = "i386 armv7 armv7s armv7k x86_64h arm64 arm64e arm64_32";
        assert_eq!(names(child(&root, "Fat arches")).join(" "), lipo_archs);
        let lipo_detailed_info = [
            ("i386", 168, 1000),
            ("armv7", 1168, 756),
            ("armv7s", 1928, 756),
            ("armv7k", 2688, 1004),
            ("x86_64h", 3696, 944),
            ("arm64", 4640, 1136),
            ("arm64e", 5776, 1144),
            ("arm64_32", 6920, 972),
        ];
        let slices: Vec<&Field> =
            root.children.iter().filter(|field| field.name == "Mach-O object").collect();
        for (slice, (arch, offset, size)) in slices.iter().zip(lipo_detailed_info) {
            assert!(slice.value.ends_with(&format!(" {arch}")), "lipo: {}", slice.value);
            assert_eq!(slice.range, offset..offset + size, "lipo -detailed_info: {arch}");
        }
        assert_eq!(slices.len(), 8);
        let i386 = child(slices[0], "Segment");
        let otool_arch_i386_l = (756, 0x50);
        assert_eq!(child(i386, "__eh_frame").range, 168 + 756..168 + 756 + otool_arch_i386_l.1);
        let name = crate::magic::name(bytes, bytes.len() as u64).unwrap();
        assert_eq!(name, "Mach-O universal");
    }

    #[test]
    fn a_unix_thread_command_reads_as_its_flavor_count_and_state() {
        let root = read_tiled(fields, include_bytes!("samples/macho-unixthread"));
        let thread = child(child(&root, "Load commands"), "LC_UNIXTHREAD");
        let state = child(thread, "thread_state");
        let otool_l = ["4", "42"];
        assert_eq!(
            [child(state, "flavor").value.as_str(), child(state, "count").value.as_str()],
            otool_l
        );
        assert_eq!(child(state, "state").range.end, thread.range.end);
        assert_eq!(child(&root, "__TEXT").range, 640..4096);
        assert_eq!(child(&root, "__LINKEDIT").range, 4096..4160);
    }

    #[test]
    fn encrypted_bytes_notes_and_tables_that_cross_a_segment_keep_the_fields_from_overlapping() {
        let mut extra = Vec::new();
        put(&mut extra, &[0x2c, 24, 0x400, 0xc00, 1, 0]);
        put(&mut extra, &[0x31, 40]);
        name16(&mut extra, "addrable bits");
        extra.extend(0x1110_u64.to_le_bytes());
        extra.extend(0x10_u64.to_le_bytes());
        put(&mut extra, &[0xb, 80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1040, 2]);
        put(&mut extra, &[0x1d, 16, 0x10f8, 0x10]);
        let root = read_tiled(fields, &executable_with(&extra, 4, 0x1120));
        let commands = child(&root, "Load commands");
        let encryption = child(commands, "LC_ENCRYPTION_INFO_64");
        assert_eq!(names(encryption)[2..], ["cryptoff", "cryptsize", "cryptid", "pad"]);
        assert_eq!(names(child(&root, "__TEXT")), ["Unused bytes", "__text", "Data"]);
        let linkedit = child(&root, "__LINKEDIT");
        assert_eq!(names(linkedit), ["Symbol table", "String table", "Local relocations", "Data"]);
        assert_eq!(child(linkedit, "Local relocations").range, 0x1040..0x1050);
        assert_eq!(child(&root, "Note addrable bits").range, 0x1110..0x1120);
        assert_eq!(child(commands, "LC_NOTE addrable bits").children.len(), 5);
    }

    #[test]
    fn segments_that_overlap_list_no_more_regions_than_the_budget() {
        let le = |words: &[u32]| words.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        let (segment_count, region_count) = (400, 5000);
        let size = segment_count * 72 + region_count * 16;
        let end = 32 + size;
        let mut bytes = le(&[0xFEED_FACF, 0x0100_000C, 0, 2]);
        bytes.extend(le(&[segment_count + region_count, size, 0, 0]));
        for _ in 0..segment_count {
            bytes.extend(le(&[0x19, 72]));
            bytes.extend([0; 32]);
            bytes.extend(le(&[0, 0, end + region_count, 0]));
            bytes.extend([0; 16]);
        }
        for n in 0..region_count {
            bytes.extend(le(&[0x1D, 16, end + n, 1]));
        }
        bytes.extend(vec![0; region_count as usize]);
        let clones = CLONES.take();
        assert_eq!(clones, 0);
        assert_tiled(&read_any(fields, &bytes).unwrap());
        // Without the limit, each segment would list every region.
        assert!(CLONES.take() < segment_count as usize * region_count as usize / 2);
    }
}
