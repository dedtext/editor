//! Unpacks a WOFF or WOFF2 font into a TrueType or OpenType file.
//!
//! Every read is checked against the bytes that remain, so a damaged file is an error and never a panic.

use std::borrow::Cow;
use std::io::Read as _;

/// The largest size in bytes that an unpacked font may take, so that a small file cannot unpack into an unbounded one.
pub(crate) const MAX_UNPACKED: usize = 64 << 20;

/// The tags of the tables that a WOFF2 directory names by index, in the order of the format's table.
const TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm",
    b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern",
    b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar",
    b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty",
    b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

type Tag = [u8; 4];

fn early() -> String {
    "truncated".into()
}

fn too_large() -> String {
    format!("unpacks past {} MB", MAX_UNPACKED >> 20)
}

/// A cursor over bytes whose every read fails rather than runs past their end.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn new(data: &'a [u8]) -> Bytes<'a> {
        Bytes { data, at: 0 }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end =
            self.at.checked_add(count).filter(|&end| end <= self.data.len()).ok_or_else(early)?;
        let taken = &self.data[self.at..end];
        self.at = end;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| early())
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn size(&mut self) -> Result<usize, String> {
        usize::try_from(self.u32()?).map_err(|_| too_large())
    }

    /// A WOFF2 `UIntBase128`, seven bits to a byte with the high bit set on each byte but the last.
    fn base128(&mut self) -> Result<usize, String> {
        let mut value: u32 = 0;
        for k in 0..5 {
            let byte = self.u8()?;
            // A leading zero byte and a value past 32 bits are both malformed.
            if (k == 0 && byte == 0x80) || value & 0xFE00_0000 != 0 {
                return Err("malformed table length".into());
            }
            value = (value << 7) | u32::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                return usize::try_from(value).map_err(|_| too_large());
            }
        }
        Err("malformed table length".into())
    }

    /// A WOFF2 `255UInt16`.
    fn u255(&mut self) -> Result<usize, String> {
        Ok(match self.u8()? {
            253 => usize::from(self.u16()?),
            254 => 506 + usize::from(self.u8()?),
            255 => 253 + usize::from(self.u8()?),
            code => usize::from(code),
        })
    }
}

/// The TrueType or OpenType file of `flavor` whose tables are `tables`.
fn sfnt(flavor: u32, tables: &mut [(Tag, Cow<'_, [u8]>)]) -> Result<Vec<u8>, String> {
    tables.sort_by_key(|(tag, _)| *tag);
    if tables.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err("duplicate table".into());
    }
    // The search fields are 16 times a count of tables in 16 bits, so a count past 4095 cannot be written.
    let count = u16::try_from(tables.len()).ok().filter(|&count| count < 4096);
    let count = count.ok_or("too many tables")?;
    let head = 12 + 16 * tables.len();
    let size = tables.iter().fold(head, |size, (_, table)| size + table.len().next_multiple_of(4));
    if size > MAX_UNPACKED {
        return Err(too_large());
    }
    let mut out = Vec::with_capacity(size);
    let selector = count.checked_ilog2().unwrap_or(0) as u16;
    let range = 16u16 << selector;
    out.extend(flavor.to_be_bytes());
    for field in [count, range, selector, count * 16 - range] {
        out.extend(field.to_be_bytes());
    }
    let mut offset = head;
    for (tag, table) in tables.iter() {
        out.extend(tag);
        out.extend(checksum(table).to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((table.len() as u32).to_be_bytes());
        offset += table.len().next_multiple_of(4);
    }
    for (_, table) in tables.iter() {
        out.extend_from_slice(table);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Ok(out)
}

/// Sums `table` read as big-endian words.
fn checksum(table: &[u8]) -> u32 {
    table.chunks(4).fold(0u32, |sum, word| {
        let mut padded = [0; 4];
        padded[..word.len()].copy_from_slice(word);
        sum.wrapping_add(u32::from_be_bytes(padded))
    })
}

/// The font that the WOFF file `data` compresses.
pub(crate) fn woff(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut header = Bytes::new(data);
    header.take(4)?;
    let flavor = header.u32()?;
    header.take(4)?;
    let count = header.u16()?;
    // The reserved field, the size of the unpacked font, its version and where its metadata and private data lie.
    header.take(2 + 4 + 4 + 12 + 8)?;
    let mut total = 0usize;
    let mut tables = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let tag: Tag = header.array()?;
        let (offset, stored, length) = (header.size()?, header.size()?, header.size()?);
        header.u32()?;
        total = total.saturating_add(length);
        if total > MAX_UNPACKED {
            return Err(too_large());
        }
        let body = Bytes { data, at: offset }.take(stored)?;
        let table = match stored.cmp(&length) {
            std::cmp::Ordering::Equal => Cow::Borrowed(body),
            std::cmp::Ordering::Less => {
                Cow::Owned(unpack(flate2::read::ZlibDecoder::new(body), length)?)
            }
            std::cmp::Ordering::Greater => {
                return Err("malformed WOFF table".into());
            }
        };
        tables.push((tag, table));
    }
    sfnt(flavor, &mut tables)
}

/// The `length` bytes that `reader` unpacks, reading at most one more to tell that it gives too many.
fn unpack(reader: impl std::io::Read, length: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(length);
    reader
        .take(length as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("decompression failed: {e}"))?;
    if out.len() != length {
        return Err("table lengths do not match the directory".into());
    }
    Ok(out)
}

/// A table in a WOFF2 directory.
struct Entry {
    tag: Tag,
    /// Its length once rebuilt.
    length: usize,
    /// Its length in the unpacked stream.
    stored_length: usize,
    transformed: bool,
}

/// The font that the WOFF2 file `data` compresses with Brotli, rebuilding the tables that it transforms.
pub(crate) fn woff2(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut header = Bytes::new(data);
    header.take(4)?;
    let flavor = header.u32()?;
    if &flavor.to_be_bytes() == b"ttcf" {
        return Err("WOFF2 collections are not supported".into());
    }
    header.take(4)?;
    let count = header.u16()?;
    header.take(2 + 4)?;
    let packed = header.size()?;
    // The version, and where the metadata and private data lie.
    header.take(4 + 12 + 8)?;
    let mut entries = Vec::with_capacity(usize::from(count));
    let (mut stream_size, mut total) = (0usize, 0usize);
    for _ in 0..count {
        let flags = header.u8()?;
        let tag = match flags & 0x3F {
            63 => header.array()?,
            index => **TAGS.get(usize::from(index)).ok_or("unknown table index")?,
        };
        let length = header.base128()?;
        let transformed = match (&tag, flags >> 6) {
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (b"glyf" | b"loca", 3) => false,
            (b"glyf" | b"loca", _) => {
                return Err("unknown table transform".into());
            }
            (_, 0) => false,
            _ => return Err("unknown table transform".into()),
        };
        let stored = if transformed { header.base128()? } else { length };
        stream_size = stream_size.saturating_add(stored);
        total = total.saturating_add(length);
        if stream_size > MAX_UNPACKED || total > MAX_UNPACKED {
            return Err(too_large());
        }
        entries.push(Entry { tag, length, stored_length: stored, transformed });
    }
    let block = header.take(packed)?;
    let stream = unpack(brotli_decompressor::Decompressor::new(block, 4096), stream_size)?;
    let mut tables: Vec<(Tag, &[u8])> = Vec::with_capacity(entries.len());
    let mut rest = Bytes::new(&stream);
    for entry in &entries {
        tables.push((entry.tag, rest.take(entry.stored_length)?));
    }
    let find = |tag: &Tag| entries.iter().zip(&tables).find(|(entry, _)| &entry.tag == tag);
    let glyphs = match find(b"glyf") {
        Some((entry, (_, body))) if entry.transformed => Some(glyphs(body)?),
        _ => None,
    };
    let mut out: Vec<(Tag, Cow<'_, [u8]>)> = Vec::with_capacity(entries.len());
    for (entry, (tag, body)) in entries.iter().zip(&tables) {
        let table = match (&entry.tag, entry.transformed, &glyphs) {
            (_, false, _) => Cow::Borrowed(*body),
            (b"glyf", true, Some(glyphs)) => Cow::Borrowed(&glyphs.glyf[..]),
            (b"loca", true, Some(glyphs)) if glyphs.loca.len() == entry.length => {
                Cow::Borrowed(&glyphs.loca[..])
            }
            (b"hmtx", true, Some(glyphs)) => {
                let hhea =
                    find(b"hhea").map(|(_, (_, hhea))| *hhea).ok_or("missing `hhea` table")?;
                Cow::Owned(metrics(body, hhea, &glyphs.x_mins)?)
            }
            _ => return Err("inconsistent transformed tables".into()),
        };
        out.push((*tag, table));
    }
    sfnt(flavor, &mut out)
}

/// The `glyf` and `loca` tables that a transformed `glyf` table rebuilds, and the least x of each glyph's box.
struct Glyphs {
    glyf: Vec<u8>,
    loca: Vec<u8>,
    x_mins: Vec<i16>,
}

/// Whether bit `index` of `bits` is set, counting from the high bit of the first byte.
fn bit(bits: &[u8], index: usize) -> bool {
    bits.get(index / 8).is_some_and(|byte| byte & (0x80 >> (index % 8)) != 0)
}

/// The glyphs that the transformed `glyf` table `data` describes in separate streams of contours, points and the rest.
fn glyphs(data: &[u8]) -> Result<Glyphs, String> {
    let mut header = Bytes::new(data);
    header.u16()?;
    let options = header.u16()?;
    let count = usize::from(header.u16()?);
    let long = header.u16()? != 0;
    let mut sizes = [0usize; 7];
    for size in &mut sizes {
        *size = header.size()?;
    }
    let mut streams = sizes.map(|_| Bytes::new(&[]));
    for (stream, size) in streams.iter_mut().zip(sizes) {
        *stream = Bytes::new(header.take(size)?);
    }
    let [
        mut contours,
        mut points,
        mut flags,
        mut glyph_stream,
        mut composites,
        mut boxes,
        mut instructions,
    ] = streams;
    let overlaps = if options & 1 != 0 { header.take(count.div_ceil(8))? } else { &[] };
    let has_box = boxes.take(4 * count.div_ceil(32))?;
    let mut glyphs =
        Glyphs { glyf: Vec::new(), loca: Vec::new(), x_mins: Vec::with_capacity(count) };
    let mut offsets = Vec::with_capacity(count + 1);
    for index in 0..count {
        offsets.push(glyphs.glyf.len());
        let glyf = &mut glyphs.glyf;
        let explicit = bit(has_box, index);
        let x_min = match contours.i16()? {
            0 if explicit => return Err("malformed empty glyph".into()),
            0 => 0,
            -1 => {
                if !explicit {
                    return Err("composite glyph without bounds".into());
                }
                let bounds = boxes.take(8)?;
                let start = composites.at;
                let mut hinted = false;
                loop {
                    let flag = composites.u16()?;
                    let arguments = if flag & 0x0001 != 0 { 4 } else { 2 };
                    let scale = match flag {
                        _ if flag & 0x0008 != 0 => 2,
                        _ if flag & 0x0040 != 0 => 4,
                        _ if flag & 0x0080 != 0 => 8,
                        _ => 0,
                    };
                    composites.take(2 + arguments + scale)?;
                    hinted |= flag & 0x0100 != 0;
                    if flag & 0x0020 == 0 {
                        break;
                    }
                }
                glyf.extend((-1i16).to_be_bytes());
                glyf.extend(bounds);
                glyf.extend(&composites.data[start..composites.at]);
                if hinted {
                    let length = glyph_stream.u255()?;
                    glyf.extend((length as u16).to_be_bytes());
                    glyf.extend(instructions.take(length)?);
                }
                i16::from_be_bytes([bounds[0], bounds[1]])
            }
            count @ 1.. => {
                let mut ends = Vec::with_capacity(count as usize);
                let mut total = 0usize;
                for _ in 0..count {
                    total += points.u255()?;
                    let end = total.checked_sub(1).and_then(|end| u16::try_from(end).ok());
                    ends.push(end.ok_or("malformed point count")?);
                }
                let mut outline = Vec::with_capacity(total);
                let (mut x, mut y) = (0i32, 0i32);
                for _ in 0..total {
                    let flag = flags.u8()?;
                    let (dx, dy) = triplet(flag & 0x7F, &mut glyph_stream)?;
                    (x, y) = (x + dx, y + dy);
                    outline.push((x, y, flag & 0x80 == 0));
                }
                let length = glyph_stream.u255()?;
                let program = instructions.take(length)?;
                let bounds = match explicit {
                    true => boxes.array::<8>()?,
                    false => bounds(&outline),
                };
                glyf.extend(count.to_be_bytes());
                glyf.extend(bounds);
                for end in ends {
                    glyf.extend(end.to_be_bytes());
                }
                glyf.extend((length as u16).to_be_bytes());
                glyf.extend(program);
                simple(glyf, &outline, bit(overlaps, index));
                i16::from_be_bytes([bounds[0], bounds[1]])
            }
            _ => return Err("malformed contour count".into()),
        };
        glyf.resize(glyf.len().next_multiple_of(4), 0);
        glyphs.x_mins.push(x_min);
        if glyf.len() > MAX_UNPACKED {
            return Err(too_large());
        }
    }
    offsets.push(glyphs.glyf.len());
    glyphs.loca = Vec::with_capacity(offsets.len() * if long { 4 } else { 2 });
    for offset in offsets {
        match long {
            true => glyphs.loca.extend((offset as u32).to_be_bytes()),
            false => {
                let half =
                    u16::try_from(offset / 2).map_err(|_| "glyphs overflow a short `loca`")?;
                glyphs.loca.extend(half.to_be_bytes());
            }
        }
    }
    Ok(glyphs)
}

/// The least x and y and the greatest x and y of `outline`.
fn bounds(outline: &[(i32, i32, bool)]) -> [u8; 8] {
    let clamp = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
    let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
    for &(x, y, _) in outline {
        (lo, hi) = ((lo.0.min(x), lo.1.min(y)), (hi.0.max(x), hi.1.max(y)));
    }
    if outline.is_empty() {
        (lo, hi) = ((0, 0), (0, 0));
    }
    let mut out = [0; 8];
    for (k, v) in [lo.0, lo.1, hi.0, hi.1].into_iter().enumerate() {
        out[2 * k..2 * k + 2].copy_from_slice(&clamp(v).to_be_bytes());
    }
    out
}

/// The x and y moves that the WOFF2 triplet of `flag` reads from `stream`.
fn triplet(flag: u8, stream: &mut Bytes<'_>) -> Result<(i32, i32), String> {
    let signed = |flag: u8, base: i32| if flag & 1 != 0 { base } else { -base };
    let flag32 = i32::from(flag);
    Ok(match flag {
        0..10 => (0, signed(flag, ((flag32 & 14) << 7) + i32::from(stream.u8()?))),
        10..20 => (signed(flag, (((flag32 - 10) & 14) << 7) + i32::from(stream.u8()?)), 0),
        20..84 => {
            let (b0, b1) = (flag32 - 20, i32::from(stream.u8()?));
            (
                signed(flag, 1 + (b0 & 0x30) + (b1 >> 4)),
                signed(flag >> 1, 1 + ((b0 & 0x0C) << 2) + (b1 & 0x0F)),
            )
        }
        84..120 => {
            let b0 = flag32 - 84;
            let [x, y] = stream.array::<2>()?.map(i32::from);
            (
                signed(flag, 1 + ((b0 / 12) << 8) + x),
                signed(flag >> 1, 1 + (((b0 % 12) >> 2) << 8) + y),
            )
        }
        120..124 => {
            let [b0, b1, b2] = stream.array::<3>()?.map(i32::from);
            (signed(flag, (b0 << 4) + (b1 >> 4)), signed(flag >> 1, ((b1 & 0x0F) << 8) + b2))
        }
        _ => {
            let [b0, b1, b2, b3] = stream.array::<4>()?.map(i32::from);
            (signed(flag, (b0 << 8) + b1), signed(flag >> 1, (b2 << 8) + b3))
        }
    })
}

/// Writes the flags and coordinates of the points of a simple glyph to `glyf`.
///
/// The first flag bears the overlap bit where the glyph is marked `overlapping`, as the format keeps it.
fn simple(glyf: &mut Vec<u8>, outline: &[(i32, i32, bool)], overlapping: bool) {
    let (mut xs, mut ys) =
        (Vec::with_capacity(outline.len() * 2), Vec::with_capacity(outline.len() * 2));
    let mut previous = (0, 0);
    for (index, &(x, y, on)) in outline.iter().enumerate() {
        let mut flag = u8::from(on);
        if overlapping && index == 0 {
            flag |= 0x40;
        }
        // The short bit is 0x02 for x and 0x04 for y, and the same-or-positive bit is 0x10 and 0x20.
        for (delta, short, same, out) in
            [(x - previous.0, 0x02, 0x10, &mut xs), (y - previous.1, 0x04, 0x20, &mut ys)]
        {
            match delta.unsigned_abs() {
                0 => flag |= same,
                magnitude @ 1..256 => {
                    flag |= short | if delta > 0 { same } else { 0 };
                    out.push(magnitude as u8);
                }
                _ => out.extend((delta as i16).to_be_bytes()),
            }
        }
        glyf.push(flag);
        previous = (x, y);
    }
    glyf.extend(xs);
    glyf.extend(ys);
}

/// The `hmtx` table that a transformed one rebuilds.
fn metrics(data: &[u8], hhea: &[u8], x_mins: &[i16]) -> Result<Vec<u8>, String> {
    let advances = Bytes { data: hhea, at: 34 }.u16().map(usize::from)?;
    let count = x_mins.len();
    if advances == 0 || advances > count {
        return Err("`hhea` does not match the glyphs".into());
    }
    let mut body = Bytes::new(data);
    let flags = body.u8()?;
    let widths = body.take(2 * advances)?;
    let bearings = if flags & 1 == 0 { Some(body.take(2 * advances)?) } else { None };
    let rest = if flags & 2 == 0 { Some(body.take(2 * (count - advances))?) } else { None };
    let bearing = |stored: Option<&[u8]>, k: usize, x_min: i16| match stored {
        Some(stored) => [stored[2 * k], stored[2 * k + 1]],
        None => x_min.to_be_bytes(),
    };
    let mut out = Vec::with_capacity(4 * advances + 2 * (count - advances));
    for (k, &x_min) in x_mins.iter().enumerate() {
        if k < advances {
            out.extend(&widths[2 * k..2 * k + 2]);
            out.extend(bearing(bearings, k, x_min));
        } else {
            out.extend(bearing(rest, k - advances, x_min));
        }
    }
    Ok(out)
}
