//! The fields of a WebAssembly module or component.

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, in_bytes, leb128, record_end, text,
};
use crate::Field;
use crate::numbers::quantity;

/// The first bytes of every WebAssembly binary.
const MAGIC: [u8; 4] = *b"\0asm";

/// Reads the fields of a WebAssembly binary's preamble and sections.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, &MAGIC) {
        return None;
    }
    let len = source.len;
    let head = source.head(0, 8);
    let component = Order::Little.u16(&head, 6) == Some(1);
    let mut record = Record::new(&head, 0, Order::Little);
    record.raw("Magic", 4, "\\0asm");
    let version = match component {
        true => {
            let version = record.count("Version", 2);
            record.count("Layer", 2);
            version
        }
        false => record.count("Version", 4),
    };
    let mut children = record.fields;
    let names = if component { component_section } else { module_section };
    let mut at = record_end(&children, 0);
    let mut sections = 0;
    while at < len && children.len() <= MAX_FIELDS && source.room() {
        let Some(section) = section(source, at, names, !component) else { break };
        at = section.range.end;
        children.push(section);
        sections += 1;
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    let kind = if component { "WebAssembly component" } else { "WebAssembly module" };
    let value = match version {
        Some(version) => format!("version {version}, {}", quantity(sections, "section")),
        None => String::new(),
    };
    Some(Field::new(kind, value, 0..len).with(children))
}

/// Reads the section at `at`, or none where its size does not end.
///
/// A section that runs past the end of the file ends there. The entries of imports and exports are read where
/// `entries` is set.
fn section(
    source: &mut Source,
    at: u64,
    names: fn(u64) -> Option<&'static str>,
    entries: bool,
) -> Option<Field> {
    let head = source.head(at, 6);
    let (size, width) = leb_u32(head.get(1..)?)?;
    let mut record = Record::new(&head, at, Order::Little);
    let id = record.code("ID", 1, names)?;
    record.raw("Size", width, in_bytes(size));
    let start = record.offset();
    let contents = source.clip(start..start.saturating_add(size));
    let bytes = source.head(contents.start, (contents.end - contents.start).min(MAX_READ));
    let mut children = record.fields;
    let header = children.len();
    let mut name = names(id).map_or_else(|| format!("Section {id}"), str::to_string);
    let mut value = in_bytes(size);
    let mut cursor = Cursor { bytes: &bytes, at: 0, start };
    match id {
        0 => {
            if let Some(custom) = cursor.name() {
                children.push(Field::new("Name", format!("“{custom}”"), start..cursor.offset()));
                name = format!("Custom · {custom}");
            }
        }
        2 | 7 if entries && bytes.len() as u64 == size => {
            let (members, count) = list(&mut cursor, id == 2);
            if let Some(count) = count {
                value = quantity(count as usize, if id == 2 { "import" } else { "export" });
            }
            children.extend(members);
        }
        _ => {}
    }
    let rest = if children.len() == header { "Contents" } else { "Rest" };
    let children = source.finish(children, at..contents.end, rest);
    Some(Field::new(name, value, at..contents.end).with(children))
}

/// Reads the count and the entries of an import or export section, up to the first that does not parse.
fn list(cursor: &mut Cursor, imports: bool) -> (Vec<Field>, Option<u64>) {
    let start = cursor.offset();
    let Some(count) = cursor.u32() else { return (Vec::new(), None) };
    let mut fields = vec![Field::new("Count", count.to_string(), start..cursor.offset())];
    for _ in 0..count.min(MAX_FIELDS as u64) {
        let start = cursor.offset();
        let at = cursor.at;
        let entry = if imports { import(cursor) } else { export(cursor) };
        let Some((name, value)) = entry else {
            cursor.at = at;
            break;
        };
        fields.push(Field::new(name, value, start..cursor.offset()));
    }
    (fields, Some(count))
}

/// Reads an import, named `module.name`, and gives its kind of import as its value.
fn import(cursor: &mut Cursor) -> Option<(String, String)> {
    let module = cursor.name()?;
    let name = cursor.name()?;
    let kind = cursor.byte()?;
    match kind {
        0 => drop(cursor.u32()?),
        1 => {
            cursor.value_type()?;
            cursor.limits()?;
        }
        2 => cursor.limits()?,
        3 => {
            cursor.value_type()?;
            cursor.byte()?;
        }
        4 => {
            cursor.byte()?;
            cursor.u32()?;
        }
        _ => return None,
    }
    Some((format!("{module}.{name}"), external_kind(kind)?.to_string()))
}

/// Reads an export and gives its kind and index as its value, such as `function 3`.
fn export(cursor: &mut Cursor) -> Option<(String, String)> {
    let name = cursor.name()?;
    let kind = external_kind(cursor.byte()?)?;
    let index = cursor.u32()?;
    Some((name, format!("{kind} {index}")))
}

/// A reader of the bytes of a section from their start.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    /// The offset in the file of the first of `bytes`.
    start: u64,
}

impl Cursor<'_> {
    fn offset(&self) -> u64 {
        self.start + self.at as u64
    }

    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    /// Reads a LEB128 of a limit or a heap type that may be wider than a `u32`.
    fn leb(&mut self) -> Option<u64> {
        let (value, width) = leb128(self.bytes.get(self.at..)?)?;
        self.at += width;
        Some(value)
    }

    fn u32(&mut self) -> Option<u64> {
        let (value, width) = leb_u32(self.bytes.get(self.at..)?)?;
        self.at += width;
        Some(value)
    }

    /// Reads a name as a length and the UTF-8 bytes that follow.
    ///
    /// A name that runs past the end of the bytes is none and moves the cursor nowhere.
    fn name(&mut self) -> Option<String> {
        let (size, width) = leb_u32(self.bytes.get(self.at..)?)?;
        let start = self.at + width;
        let bytes = self.bytes.get(start..start.checked_add(usize::try_from(size).ok()?)?)?;
        self.at = start + bytes.len();
        Some(text(bytes, Encoding::Utf8))
    }

    /// Passes over a value type and the heap type after a reference type.
    fn value_type(&mut self) -> Option<()> {
        if matches!(self.byte()?, 0x63 | 0x64) {
            self.leb()?;
        }
        Some(())
    }

    /// Passes over the limits of a table or a memory.
    fn limits(&mut self) -> Option<()> {
        let flags = self.byte()?;
        self.leb()?;
        if flags & 0x01 != 0 {
            self.leb()?;
        }
        if flags & 0x08 != 0 {
            self.leb()?;
        }
        Some(())
    }
}

/// Reads the unsigned LEB128 `u32` at the start of `bytes` and gives it with the number of its bytes.
///
/// A `u32` takes at most 5 bytes, and the fifth has only the top 4 bits, so a longer or larger number is none.
fn leb_u32(bytes: &[u8]) -> Option<(u64, usize)> {
    let (value, width) = leb128(bytes.get(..bytes.len().min(5))?)?;
    (width < 5 || bytes.get(4)? & 0x70 == 0).then_some((value, width))
}

fn external_kind(kind: u8) -> Option<&'static str> {
    Some(match kind {
        0 => "function",
        1 => "table",
        2 => "memory",
        3 => "global",
        4 => "tag",
        _ => return None,
    })
}

fn module_section(id: u64) -> Option<&'static str> {
    Some(match id {
        0 => "Custom",
        1 => "Type",
        2 => "Import",
        3 => "Function",
        4 => "Table",
        5 => "Memory",
        6 => "Global",
        7 => "Export",
        8 => "Start",
        9 => "Element",
        10 => "Code",
        11 => "Data",
        12 => "Data count",
        13 => "Tag",
        _ => return None,
    })
}

fn component_section(id: u64) -> Option<&'static str> {
    Some(match id {
        0 => "Custom",
        1 => "Core module",
        2 => "Core instance",
        3 => "Core type",
        4 => "Component",
        5 => "Instance",
        6 => "Alias",
        7 => "Type",
        8 => "Canonical",
        9 => "Start",
        10 => "Import",
        11 => "Export",
        12 => "Value",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_tiled, child, names, read, read_tiled};
    use super::*;

    /// Writes a section of `id` with `contents`.
    fn section(id: u8, contents: &[u8]) -> Vec<u8> {
        let mut bytes = vec![id, contents.len() as u8];
        bytes.extend(contents);
        bytes
    }

    /// Writes a module that imports `env.memory`, exports `main` and has a custom section `name`.
    fn module() -> Vec<u8> {
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        bytes.extend(section(1, &[1, 0x60, 0, 0]));
        bytes.extend(section(2, b"\x01\x03env\x06memory\x02\x00\x01"));
        bytes.extend(section(3, &[1, 0]));
        bytes.extend(section(7, b"\x01\x04main\x00\x00"));
        bytes.extend(section(10, &[1, 2, 0, 0x0B]));
        bytes.extend(section(0, b"\x04name\x00\x01\x00"));
        bytes
    }

    #[test]
    fn a_module_reads_as_its_sections_with_the_entries_of_its_imports_and_exports() {
        let root = read_tiled(fields, &module());
        assert_eq!(
            (root.name.as_str(), root.value.as_str()),
            ("WebAssembly module", "version 1, 6 sections")
        );
        assert_eq!(
            names(&root),
            ["Magic", "Version", "Type", "Import", "Function", "Export", "Code", "Custom · name"]
        );
        let imports = child(&root, "Import");
        assert_eq!(imports.value, "1 import");
        assert_eq!(names(imports), ["ID", "Size", "Count", "env.memory"]);
        assert_eq!(child(imports, "env.memory").value, "memory");
        assert_eq!(child(imports, "env.memory").range.end, imports.range.end);
        assert_eq!(child(child(&root, "Export"), "main").value, "function 0");
        let custom = child(&root, "Custom · name");
        assert_eq!(names(custom), ["ID", "Size", "Name", "Rest"]);
        assert_eq!(child(custom, "Name").value, "“name”");
        assert_eq!(child(&root, "Code").children[2].name, "Contents");
    }

    #[test]
    fn a_module_cut_short_ends_its_last_section_at_the_end_of_the_file() {
        let mut bytes = module();
        bytes.truncate(20);
        let root = read(fields, &bytes).unwrap();
        let last = root.children.last().unwrap();
        assert_eq!((last.name.as_str(), last.range.end), ("Import", 20));
        assert_eq!(names(last), ["ID", "Size", "Contents"]);
        let root = read(fields, b"\0asm\x01\0\0\0\x01\xFF").unwrap();
        assert_eq!(names(&root), ["Magic", "Version", "Trailing bytes"]);
        assert!(read(fields, b"\x7fELF").is_none());
        let bytes = module();
        for cut in 4..bytes.len() {
            assert_tiled(&read(fields, &bytes[..cut]).unwrap());
        }
    }

    #[test]
    fn a_component_reads_its_version_and_layer_and_names_its_sections() {
        let mut bytes = b"\0asm\x0d\0\x01\0".to_vec();
        bytes.extend(section(1, &[0; 4]));
        let root = read(fields, &bytes).unwrap();
        assert_eq!(
            (root.name.as_str(), root.value.as_str()),
            ("WebAssembly component", "version 13, 1 section")
        );
        assert_eq!(names(&root), ["Magic", "Version", "Layer", "Core module"]);
    }

    #[test]
    fn a_section_size_longer_than_5_bytes_or_past_a_u32_ends_the_sections() {
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        bytes.extend(b"\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00");
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root), ["Magic", "Version", "Type"]);
        assert_eq!(child(child(&root, "Type"), "Size").range, 9..14);
        for size in [&b"\x80\x80\x80\x80\x80\x00"[..], b"\x80\x80\x80\x80\x10"] {
            let mut bytes = b"\0asm\x01\0\0\0\x01".to_vec();
            bytes.extend(size);
            let root = read(fields, &bytes).unwrap();
            assert_eq!(names(&root), ["Magic", "Version", "Trailing bytes"]);
        }
    }
}
