//! The pages of a PDF file, and their turns and marks written to it as an incremental update.
//!
//! An update appends each changed object and a cross-reference section that points back to the file's last one. The
//! bytes before the update stay as they were, so a signature over them stays valid. A file whose last section is a
//! cross-reference stream gets a stream, and any other file gets a table.

mod annotation;
mod object;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;

use object::{Dict, Object, Reader, get, rfind, set};
use ui::sketch::Mark;

/// The deepest that the page tree of a file that is not broken nests.
const DEEPEST_PAGES: usize = 64;

/// The place of an object of the file.
#[derive(Clone, Copy, Debug)]
enum Entry {
    Free,
    /// At a byte of the file.
    At(usize),
    /// In the object stream that the first number names. The second number is the object's index in the stream.
    InStream(u32, usize),
}

/// A PDF file read as far as its pages.
pub(crate) struct Pdf<'a> {
    bytes: &'a [u8],
    entries: HashMap<u32, Entry>,
    trailer: Dict,
    /// The byte that the file's `startxref` names.
    last: usize,
    /// Whether the file's last cross-reference section is a stream.
    streamed: bool,
    pages: Vec<Page>,
}

struct Page {
    number: u32,
    generation: u16,
    dict: Dict,
    /// The degrees that the file turns the page clockwise.
    ///
    /// A page without a `/Rotate` of its own takes the `/Rotate` of the nearest node above the page.
    rotate: i64,
}

impl<'a> Pdf<'a> {
    /// Reads the cross-reference sections and the page tree of `bytes`, and refuses an encrypted file.
    pub(crate) fn read(bytes: &'a [u8]) -> Result<Pdf<'a>, String> {
        let tail = bytes.len().saturating_sub(4096);
        let at = rfind(&bytes[tail..], b"startxref").ok_or("it has no `startxref`")?;
        let mut reader = Reader::new(bytes, tail + at + b"startxref".len());
        let last = reader.unsigned().ok_or("its `startxref` does not name a byte")?;
        let last = usize::try_from(last).map_err(|_| "its `startxref` is past its end")?;
        let mut pdf = Pdf {
            bytes,
            entries: HashMap::new(),
            trailer: Dict::new(),
            last,
            streamed: false,
            pages: Vec::new(),
        };
        pdf.sections()?;
        if get(&pdf.trailer, b"Encrypt").is_some() {
            return Err("it is encrypted".into());
        }
        pdf.pages = pdf.page_tree()?;
        Ok(pdf)
    }

    /// Reads every cross-reference section from the last back. A newer entry stands over an older one.
    fn sections(&mut self) -> Result<(), String> {
        let mut next = vec![self.last];
        let mut seen = HashSet::new();
        let mut first = true;
        while let Some(at) = next.pop() {
            if !seen.insert(at) {
                continue;
            }
            let mut reader = Reader::new(self.bytes, at);
            let trailer = match reader.keyword(b"xref") {
                true => self.table(&mut reader)?,
                false => self.stream_section(at)?,
            };
            if first {
                self.streamed = get(&trailer, b"Type").is_some_and(|t| t.is_name(b"XRef"));
                self.trailer =
                    trailer.iter().filter(|(key, _)| trailer_key(key)).cloned().collect();
                first = false;
            }
            // A table's `/XRefStm` lists the objects of streams for readers that know them, so it comes before `/Prev`.
            let offset = |key: &[u8]| {
                let value = get(&trailer, key).and_then(Object::integer)?;
                usize::try_from(value).ok()
            };
            next.extend(offset(b"Prev"));
            next.extend(offset(b"XRefStm"));
        }
        if get(&self.trailer, b"Root").is_none() {
            return Err("its trailer has no `/Root`".into());
        }
        Ok(())
    }

    /// Reads a cross-reference table after its `xref`, and returns its trailer.
    fn table(&mut self, reader: &mut Reader) -> Result<Dict, String> {
        loop {
            if reader.keyword(b"trailer") {
                return match reader.object()? {
                    Object::Dict(dict) => Ok(dict),
                    _ => Err("its trailer is not a dictionary".into()),
                };
            }
            let (Some(start), Some(count)) = (reader.unsigned(), reader.unsigned()) else {
                return Err("a cross-reference table is broken".into());
            };
            for number in start..start.saturating_add(count) {
                let (Some(offset), Some(_)) = (reader.unsigned(), reader.unsigned()) else {
                    return Err("a cross-reference table is broken".into());
                };
                let entry = match (reader.keyword(b"n"), reader.keyword(b"f")) {
                    (true, _) => Entry::At(offset as usize),
                    (_, true) => Entry::Free,
                    _ => return Err("a cross-reference table is broken".into()),
                };
                if let Ok(number) = u32::try_from(number) {
                    self.entries.entry(number).or_insert(entry);
                }
            }
        }
    }

    /// Reads the cross-reference stream at `at`, and returns its dictionary as the trailer.
    fn stream_section(&mut self, at: usize) -> Result<Dict, String> {
        let (_, _, object) = Reader::new(self.bytes, at).indirect()?;
        let Object::Stream(dict, range) = object else {
            return Err("its `startxref` names neither a table nor a stream".into());
        };
        let data = decoded(&dict, &self.bytes[range])?;
        let widths: Vec<usize> = match get(&dict, b"W") {
            Some(Object::Array(widths)) => widths
                .iter()
                .map(|w| w.integer().and_then(|w| usize::try_from(w).ok()).filter(|w| *w <= 8))
                .collect::<Option<_>>()
                .ok_or("a cross-reference stream's `/W` is broken")?,
            _ => return Err("a cross-reference stream has no `/W`".into()),
        };
        let [type_width, first_width, second_width] = widths[..] else {
            return Err("a cross-reference stream's `/W` is broken".into());
        };
        let size = get(&dict, b"Size").and_then(Object::integer).unwrap_or(0);
        let index: Vec<i64> = match get(&dict, b"Index") {
            Some(Object::Array(index)) => index.iter().filter_map(Object::integer).collect(),
            _ => vec![0, size],
        };
        let row = type_width + first_width + second_width;
        let mut rows = data.chunks_exact(row.max(1));
        for &[first, count] in index.as_chunks::<2>().0 {
            for number in first..first.saturating_add(count) {
                let Some(row) = rows.next() else { break };
                let field = |range: std::ops::Range<usize>| {
                    row[range].iter().fold(0u64, |value, byte| value << 8 | u64::from(*byte))
                };
                let kind = if type_width == 0 { 1 } else { field(0..type_width) };
                let first = field(type_width..type_width + first_width);
                let second = field(type_width + first_width..row.len());
                let entry = match kind {
                    0 => Entry::Free,
                    1 => Entry::At(first as usize),
                    2 => Entry::InStream(first as u32, second as usize),
                    _ => continue,
                };
                if let Ok(number) = u32::try_from(number) {
                    self.entries.entry(number).or_insert(entry);
                }
            }
        }
        Ok(dict)
    }

    /// Reads the object `number`.
    fn object(&self, number: u32) -> Result<Object, String> {
        match self.entries.get(&number) {
            Some(Entry::At(at)) => {
                let (indirect_number, _, object) = Reader::new(self.bytes, *at).indirect()?;
                match indirect_number == number {
                    true => Ok(object),
                    false => Err(format!("object {number} is not where its entry says")),
                }
            }
            Some(Entry::InStream(stream, index)) => self.streamed_object(*stream, *index),
            Some(Entry::Free) | None => Ok(Object::Null),
        }
    }

    /// Reads the object at `index` of the object stream `stream`.
    fn streamed_object(&self, stream: u32, index: usize) -> Result<Object, String> {
        let Some(Entry::At(at)) = self.entries.get(&stream) else {
            return Err(format!("object stream {stream} is missing"));
        };
        let (_, _, object) = Reader::new(self.bytes, *at).indirect()?;
        let Object::Stream(dict, range) = object else {
            return Err(format!("object {stream} is not a stream"));
        };
        let data = decoded(&dict, &self.bytes[range])?;
        let first = get(&dict, b"First").and_then(Object::integer);
        let first = first
            .and_then(|f| usize::try_from(f).ok())
            .ok_or("an object stream has no `/First`")?;
        let mut header = Reader::new(&data, 0);
        let mut offset = None;
        for _ in 0..=index {
            let (Some(_), Some(at)) = (header.unsigned(), header.unsigned()) else {
                return Err(format!("object stream {stream} is broken"));
            };
            offset = Some(at as usize);
        }
        let at = first.saturating_add(offset.unwrap_or(0));
        Reader::new(&data, at).object()
    }

    /// Follows `object` where it is a reference.
    fn resolved(&self, object: &Object) -> Result<Object, String> {
        match object {
            Object::Ref(number, _) => self.object(*number),
            _ => Ok(object.clone()),
        }
    }

    /// Lists the pages in the order that a reader shows them.
    fn page_tree(&self) -> Result<Vec<Page>, String> {
        let root = get(&self.trailer, b"Root").ok_or("its trailer has no `/Root`")?;
        let catalog = self.resolved(root)?;
        let pages =
            catalog.dict().and_then(|d| get(d, b"Pages")).ok_or("its catalog has no `/Pages`")?;
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        self.node(pages, 0, 0, &mut seen, &mut found)?;
        Ok(found)
    }

    /// Adds the pages under the node `node`. A page without its own `/Rotate` takes `rotate`.
    fn node(
        &self,
        node: &Object,
        rotate: i64,
        depth: usize,
        seen: &mut HashSet<u32>,
        found: &mut Vec<Page>,
    ) -> Result<(), String> {
        let Object::Ref(number, generation) = *node else {
            return Err("a page is not an indirect object".into());
        };
        if depth > DEEPEST_PAGES || !seen.insert(number) {
            return Err("its page tree loops".into());
        }
        let Object::Dict(dict) = self.object(number)? else {
            return Err(format!("page object {number} is not a dictionary"));
        };
        let rotate = match get(&dict, b"Rotate") {
            Some(value) => self.resolved(value)?.real().map_or(rotate, |r| r as i64),
            None => rotate,
        };
        match get(&dict, b"Kids") {
            Some(kids) => {
                let Object::Array(kids) = self.resolved(kids)? else {
                    return Err(format!("the `/Kids` of {number} is not an array"));
                };
                for kid in &kids {
                    self.node(kid, rotate, depth + 1, seen, found)?;
                }
            }
            None => found.push(Page { number, generation, dict, rotate }),
        }
        Ok(())
    }

    /// Appends `turns` and `marks` to a copy of the file as an update.
    ///
    /// Each turn is the quarter turns clockwise of a page by its index from 0. Each mark is drawn on a page by its
    /// index, in the page's default user space, and becomes an annotation.
    pub(crate) fn updated(
        &self,
        turns: &BTreeMap<u32, u8>,
        marks: &[(u32, Mark)],
    ) -> Result<Vec<u8>, String> {
        let page = |index: u32| {
            self.pages.get(index as usize).ok_or(format!("it has no page {}", index + 1))
        };
        let mut pages: BTreeMap<u32, (u16, Dict)> = BTreeMap::new();
        for (&index, &quarters) in turns {
            let page = page(index)?;
            let rotate = (page.rotate.rem_euclid(360) / 90 + i64::from(quarters)) % 4 * 90;
            let (_, dict) =
                pages.entry(page.number).or_insert((page.generation, page.dict.clone()));
            set(dict, b"Rotate", Object::Number(rotate.to_string().into_bytes()));
        }
        let mut objects: Vec<(u32, u16, Vec<u8>)> = Vec::new();
        let mut arrays: BTreeMap<u32, (u16, Vec<Object>)> = BTreeMap::new();
        let mut next = self.size();
        for (index, mark) in marks {
            let page = page(*index)?;
            let (number, look) = (next, next + 1);
            next += 2;
            objects.push((look, 0, annotation::appearance(mark)));
            objects.push((
                number,
                0,
                written(&annotation::dict(mark, look, (page.number, page.generation))),
            ));
            let reference = Object::Ref(number, 0);
            match get(&page.dict, b"Annots") {
                Some(Object::Ref(array, generation)) => {
                    let (_, items) = match arrays.entry(*array) {
                        std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
                        std::collections::btree_map::Entry::Vacant(empty) => {
                            let items = match self.object(*array)? {
                                Object::Array(items) => items,
                                _ => Vec::new(),
                            };
                            empty.insert((*generation, items))
                        }
                    };
                    items.push(reference);
                }
                _ => {
                    let (_, dict) =
                        pages.entry(page.number).or_insert((page.generation, page.dict.clone()));
                    match get(dict, b"Annots") {
                        Some(Object::Array(items)) => {
                            let mut items = items.clone();
                            items.push(reference);
                            set(dict, b"Annots", Object::Array(items));
                        }
                        _ => set(dict, b"Annots", Object::Array(vec![reference])),
                    }
                }
            }
        }
        let pages = pages
            .into_iter()
            .map(|(number, (generation, dict))| (number, generation, written(&Object::Dict(dict))));
        let arrays = arrays.into_iter().map(|(number, (generation, items))| {
            (number, generation, written(&Object::Array(items)))
        });
        let mut out = self.bytes.to_vec();
        if !matches!(out.last(), Some(b'\n' | b'\r')) {
            out.push(b'\n');
        }
        let mut offsets = Vec::new();
        for (number, generation, body) in pages.chain(arrays).chain(objects) {
            offsets.push((number, out.len(), generation));
            out.extend_from_slice(format!("{number} {generation} obj\n").as_bytes());
            out.extend_from_slice(&body);
            out.extend_from_slice(b"\nendobj\n");
        }
        match self.streamed {
            true => self.stream_update(&mut out, offsets, next),
            false => self.table_update(&mut out, &offsets, next),
        }
        Ok(out)
    }

    /// Copies the trailer for an update and sets its `/Size` and `/Prev`.
    fn update_trailer(&self, size: u32) -> Dict {
        let mut trailer = self.trailer.clone();
        set(&mut trailer, b"Size", Object::Number(size.to_string().into_bytes()));
        set(&mut trailer, b"Prev", Object::Number(self.last.to_string().into_bytes()));
        trailer
    }

    /// Counts the objects that the file numbers. A free object counts too.
    fn size(&self) -> u32 {
        let size = get(&self.trailer, b"Size").and_then(Object::integer).unwrap_or(0);
        let highest = self.entries.keys().max().map_or(0, |n| n + 1);
        u32::try_from(size).unwrap_or(0).max(highest)
    }

    /// Appends a cross-reference table of `offsets` and its trailer. The update has objects below `size`.
    fn table_update(&self, out: &mut Vec<u8>, offsets: &[(u32, usize, u16)], size: u32) {
        let start = out.len();
        out.extend_from_slice(b"xref\n");
        for (number, at, generation) in offsets {
            out.extend_from_slice(format!("{number} 1\n{at:010} {generation:05} n \n").as_bytes());
        }
        out.extend_from_slice(b"trailer\n");
        object::write_dict(&self.update_trailer(size), out);
        out.extend_from_slice(format!("\nstartxref\n{start}\n%%EOF\n").as_bytes());
    }

    /// Appends a cross-reference stream of `offsets` as the new object `stream_number`.
    ///
    /// The stream lists its own object too.
    fn stream_update(
        &self,
        out: &mut Vec<u8>,
        mut offsets: Vec<(u32, usize, u16)>,
        stream_number: u32,
    ) {
        let start = out.len();
        offsets.push((stream_number, start, 0));
        let width = if start > u32::MAX as usize { 8 } else { 4 };
        let mut data = Vec::new();
        let mut index = Vec::new();
        for (number, at, generation) in &offsets {
            data.push(1);
            data.extend_from_slice(&(*at as u64).to_be_bytes()[8 - width..]);
            data.extend_from_slice(&generation.to_be_bytes());
            index.push(Object::Number(number.to_string().into_bytes()));
            index.push(Object::Number(b"1".to_vec()));
        }
        let number = |n: usize| Object::Number(n.to_string().into_bytes());
        let mut dict = self.update_trailer(stream_number + 1);
        set(&mut dict, b"Type", Object::Name(b"XRef".to_vec()));
        set(&mut dict, b"Index", Object::Array(index));
        set(&mut dict, b"W", Object::Array(vec![number(1), number(width), number(2)]));
        set(&mut dict, b"Length", number(data.len()));
        out.extend_from_slice(format!("{stream_number} 0 obj\n").as_bytes());
        object::write_dict(&dict, out);
        out.extend_from_slice(b"\nstream\n");
        out.extend_from_slice(&data);
        out.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes(),
        );
    }
}

/// Writes `object` in the syntax of a PDF file.
fn written(object: &Object) -> Vec<u8> {
    let mut out = Vec::new();
    object.write(&mut out);
    out
}

/// Whether a trailer's `key` belongs in an update's trailer too.
fn trailer_key(key: &[u8]) -> bool {
    matches!(key, b"Size" | b"Root" | b"Info" | b"ID" | b"Encrypt")
}

/// Decodes the data of a stream. Only Flate and its PNG predictors are read.
fn decoded(dict: &Dict, data: &[u8]) -> Result<Vec<u8>, String> {
    let filters = match get(dict, b"Filter") {
        None => Vec::new(),
        Some(Object::Name(name)) => vec![name.clone()],
        Some(Object::Array(names)) => names
            .iter()
            .map(|name| match name {
                Object::Name(name) => Ok(name.clone()),
                _ => Err("a stream's filter is not a name".to_string()),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("a stream's filter is not a name".into()),
    };
    let mut data = data.to_vec();
    for filter in &filters {
        if filter != b"FlateDecode" {
            return Err(format!("its streams use `{}`", String::from_utf8_lossy(filter)));
        }
        let mut inflated = Vec::new();
        flate2::read::ZlibDecoder::new(&data[..])
            .read_to_end(&mut inflated)
            .map_err(|why| format!("a stream does not inflate: {why}"))?;
        data = inflated;
    }
    let parameters = match get(dict, b"DecodeParms") {
        Some(Object::Array(all)) => all.first().and_then(Object::dict),
        Some(other) => other.dict(),
        None => None,
    };
    let predictor = parameters.and_then(|p| get(p, b"Predictor")).and_then(Object::integer);
    match predictor.unwrap_or(1) {
        1 => Ok(data),
        10.. => {
            let columns = parameters.and_then(|p| get(p, b"Columns")).and_then(Object::integer);
            unpredicted(&data, usize::try_from(columns.unwrap_or(1)).unwrap_or(1).max(1))
        }
        other => Err(format!("its streams use predictor {other}")),
    }
}

/// Undoes the PNG predictors of rows of `columns` bytes.
///
/// A byte that names the predictor comes before each row.
fn unpredicted(data: &[u8], columns: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    // No row is longer than the data, and a broken file can name more columns than memory holds.
    let columns = columns.min(data.len());
    let mut above = vec![0u8; columns];
    for row in data.chunks(columns + 1) {
        let (kind, row) = (row[0], &row[1..]);
        let mut current = vec![0u8; columns];
        for (at, &byte) in row.iter().enumerate() {
            let left = if at > 0 { current[at - 1] } else { 0 };
            let (up, corner) = (above[at], if at > 0 { above[at - 1] } else { 0 });
            current[at] = byte.wrapping_add(match kind {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return Err(format!("a row uses PNG predictor {kind}")),
            });
        }
        out.extend_from_slice(&current[..row.len()]);
        above = current;
    }
    Ok(out)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(up) - i16::from(corner);
    let (a, b, c) = (
        (estimate - i16::from(left)).abs(),
        (estimate - i16::from(up)).abs(),
        (estimate - i16::from(corner)).abs(),
    );
    if a <= b && a <= c {
        left
    } else if b <= c {
        up
    } else {
        corner
    }
}
