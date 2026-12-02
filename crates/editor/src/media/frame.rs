//! Reads the size at which a video shows from the headers of its container.
//!
//! A reader stops at the first track that has a picture. It reads only the headers on the way there, so a long
//! file costs no more than a short one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The most box or element headers that a reader reads before it gives up.
const STEPS: usize = 512;

/// The most bytes of a `Video` element of Matroska that a reader reads.
const VIDEO_BYTES: u64 = 256;

/// Reads the width and height in pixels at which the video at `path` shows, or none for a file without a picture.
///
/// A track that a QuickTime matrix turns a quarter has its sides swapped.
pub(crate) fn size(path: &Path) -> Option<[u32; 2]> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let head = read(&mut file, 0, 8)?;
    let mut steps = 0;
    match head.get(..4)? {
        [0x1A, 0x45, 0xDF, 0xA3] => matroska(&mut file, len, &mut steps),
        _ => iso(&mut file, 0..len, &mut steps),
    }
}

/// Reads `count` bytes at `at`, or fewer where the file ends first.
fn read(file: &mut File, at: u64, count: u64) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = Vec::new();
    file.take(count).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn be(bytes: &[u8], at: usize, width: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(width)?)?;
    Some(bytes.iter().fold(0, |sum, &b| sum << 8 | u64::from(b)))
}

/// Walks the boxes in `range` down through `moov` and `trak` to the first `tkhd` that has a size.
fn iso(file: &mut File, range: std::ops::Range<u64>, steps: &mut usize) -> Option<[u32; 2]> {
    let mut at = range.start;
    while at + 8 <= range.end && *steps < STEPS {
        *steps += 1;
        let head = read(file, at, 16)?;
        let (size, header) = match be(&head, 0, 4)? {
            0 => (range.end - at, 8),
            1 => (be(&head, 8, 8)?, 16),
            size => (size, 8),
        };
        if size < header {
            return None;
        }
        let end = at.saturating_add(size).min(range.end);
        let body = at + header..end;
        let found = match head.get(4..8)? {
            b"moov" | b"trak" => iso(file, body, steps),
            b"tkhd" => track_header(&read(file, body.start, 96)?),
            // A file whose first box is not one of ISO's does not have a box tree to walk.
            kind if at == 0
                && !matches!(
                    kind,
                    b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot"
                ) =>
            {
                return None;
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        at = end;
    }
    None
}

/// Reads the size of a `tkhd` box's track.
///
/// The sides swap where the matrix turns the track a quarter.
fn track_header(body: &[u8]) -> Option<[u32; 2]> {
    let matrix = if *body.first()? == 1 { 52 } else { 40 };
    let width = be(body, matrix + 36, 4)? >> 16;
    let height = be(body, matrix + 40, 4)? >> 16;
    if width == 0 || height == 0 {
        return None;
    }
    let (a, b) = (be(body, matrix, 4)? as u32 as i32, be(body, matrix + 4, 4)? as u32 as i32);
    let turned = a == 0 && b != 0;
    let size = [u32::try_from(width).ok()?, u32::try_from(height).ok()?];
    Some(if turned { [size[1], size[0]] } else { size })
}

/// Reads the ID at the start of `bytes` with the marker bits, and the width of the ID.
fn ebml_id(bytes: &[u8]) -> Option<(u64, usize)> {
    let width = bytes.first()?.leading_zeros() as usize + 1;
    (width <= 4).then_some(())?;
    Some((be(bytes, 0, width)?, width))
}

/// Reads the size at the start of `bytes` and the width of the size.
///
/// The size is none where the element does not know it.
fn ebml_size(bytes: &[u8]) -> Option<(Option<u64>, usize)> {
    let first = *bytes.first()?;
    let width = first.leading_zeros() as usize + 1;
    (width <= 8).then_some(())?;
    let value = be(bytes, 0, width)? & (u64::MAX >> (64 - 7 * width as u32));
    let unknown = value == u64::MAX >> (64 - 7 * width as u32);
    Some((if unknown { None } else { Some(value) }, width))
}

/// The end of a walk of Matroska elements.
enum Walk {
    Found([u32; 2]),
    /// The walk met a Cluster or an element of a size that is not known.
    ///
    /// No Tracks are looked for past it.
    Stop,
    Done,
}

/// Walks the EBML header and the Segment down through Tracks to the first TrackEntry with a picture.
fn matroska(file: &mut File, len: u64, steps: &mut usize) -> Option<[u32; 2]> {
    match elements(file, 0..len, steps) {
        Walk::Found(size) => Some(size),
        Walk::Stop | Walk::Done => None,
    }
}

/// Walks the elements in `range`, going into Segment, Tracks and TrackEntry.
fn elements(file: &mut File, range: std::ops::Range<u64>, steps: &mut usize) -> Walk {
    let mut at = range.start;
    while at < range.end && *steps < STEPS {
        *steps += 1;
        let Some(head) = read(file, at, 12) else { return Walk::Stop };
        let Some((id, id_width)) = ebml_id(&head) else { return Walk::Stop };
        let Some((size, size_width)) = head.get(id_width..).and_then(ebml_size) else {
            return Walk::Stop;
        };
        let body = at + (id_width + size_width) as u64;
        let next = size.map_or(range.end, |size| body.saturating_add(size).min(range.end));
        let walk = match id {
            0x1853_8067 | 0x1654_AE6B | 0xAE => elements(file, body..next, steps),
            0xE0 => match read(file, body, (next - body).min(VIDEO_BYTES))
                .as_deref()
                .and_then(video_size)
            {
                Some(size) => Walk::Found(size),
                None => Walk::Done,
            },
            0x1F43_B675 => Walk::Stop,
            _ if size.is_none() => Walk::Stop,
            _ => Walk::Done,
        };
        if !matches!(walk, Walk::Done) {
            return walk;
        }
        at = next;
    }
    Walk::Done
}

/// Reads the size at which a Matroska `Video` element shows its picture.
///
/// A display size in pixels wins over the pixel size. A display size in other units gives only the shape.
fn video_size(video: &[u8]) -> Option<[u32; 2]> {
    let (mut pixels, mut display, mut unit) = ([0u64; 2], [0u64; 2], 0);
    let mut at = 0;
    while at < video.len() {
        let (id, id_width) = ebml_id(&video[at..])?;
        let (size, size_width) = ebml_size(video.get(at + id_width..)?)?;
        let size = usize::try_from(size?).ok()?;
        let start = at + id_width + size_width;
        let value = be(video, start, size.min(8));
        match (id, value) {
            (0xB0, Some(n)) => pixels[0] = n,
            (0xBA, Some(n)) => pixels[1] = n,
            (0x54B0, Some(n)) => display[0] = n,
            (0x54BA, Some(n)) => display[1] = n,
            (0x54B2, Some(n)) => unit = n,
            _ => {}
        }
        at = start + size;
    }
    let size = match display {
        [w, h] if w > 0 && h > 0 && unit == 0 => [w, h],
        [w, h] if w > 0 && h > 0 && pixels[0] > 0 => [pixels[0], pixels[0].checked_mul(h)? / w],
        _ => pixels,
    };
    let size = [u32::try_from(size[0]).ok()?, u32::try_from(size[1]).ok()?];
    (size[0] > 0 && size[1] > 0).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(bytes: &[u8]) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("ded-frame-{}-{count}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("file");
        std::fs::write(&path, bytes).unwrap();
        (root, path)
    }

    fn size_of(bytes: &[u8]) -> Option<[u32; 2]> {
        let (root, path) = write(bytes);
        let size = size(&path);
        std::fs::remove_dir_all(root).unwrap();
        size
    }

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = (8 + body.len() as u32).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(body);
        bytes
    }

    fn tkhd(width: u32, height: u32, turned: bool) -> Vec<u8> {
        let mut body = vec![0; 40];
        let one = 0x1_0000u32.to_be_bytes();
        let minus = (-0x1_0000i32).to_be_bytes();
        let matrix: [[u8; 4]; 9] = match turned {
            true => [[0; 4], one, [0; 4], minus, [0; 4], [0; 4], [0; 4], [0; 4], [0x40, 0, 0, 0]],
            false => [one, [0; 4], [0; 4], [0; 4], one, [0; 4], [0; 4], [0; 4], [0x40, 0, 0, 0]],
        };
        body.extend(matrix.concat());
        body.extend((width << 16).to_be_bytes());
        body.extend((height << 16).to_be_bytes());
        boxed(b"tkhd", &body)
    }

    fn movie(tracks: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = boxed(b"ftyp", b"isom\0\0\0\0");
        bytes.extend(boxed(b"mdat", &[0; 64]));
        let traks: Vec<u8> = tracks.iter().flat_map(|tkhd| boxed(b"trak", tkhd)).collect();
        bytes.extend(boxed(b"moov", &[boxed(b"mvhd", &[0; 100]), traks].concat()));
        bytes
    }

    #[test]
    fn a_movie_shows_at_the_size_of_its_first_track_with_a_picture() {
        let bytes = movie(&[tkhd(0, 0, false), tkhd(1920, 1080, false)]);
        assert_eq!(size_of(&bytes), Some([1920, 1080]));
    }

    #[test]
    fn a_track_turned_a_quarter_swaps_its_sides() {
        assert_eq!(size_of(&movie(&[tkhd(1920, 1080, true)])), Some([1080, 1920]));
    }

    #[test]
    fn a_movie_of_only_sound_has_no_size() {
        assert_eq!(size_of(&movie(&[tkhd(0, 0, false)])), None);
        assert_eq!(size_of(b"RIFF\0\0\0\0WAVEfmt "), None);
    }

    fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend([0x01, 0, 0, 0, 0, 0, 0, body.len() as u8]);
        bytes.extend(body);
        bytes
    }

    fn webm(video: &[u8], cluster_first: bool) -> Vec<u8> {
        let mut bytes = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"webm"));
        let tracks =
            element(&[0x16, 0x54, 0xAE, 0x6B], &element(&[0xAE], &element(&[0xE0], video)));
        let cluster = element(&[0x1F, 0x43, 0xB6, 0x75], &[0; 8]);
        let segment = match cluster_first {
            true => [cluster, tracks].concat(),
            false => [element(&[0x15, 0x49, 0xA9, 0x66], &[0; 4]), tracks, cluster].concat(),
        };
        bytes.extend(&[0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        bytes.extend(segment);
        bytes
    }

    #[test]
    fn a_webm_shows_at_its_pixel_size_or_its_display_size() {
        let pixels = [element(&[0xB0], &[0x02, 0x80]), element(&[0xBA], &[0x01, 0xE0])].concat();
        assert_eq!(size_of(&webm(&pixels, false)), Some([640, 480]));
        let display =
            [element(&[0x54, 0xB0], &[0x03, 0x56]), element(&[0x54, 0xBA], &[0x01, 0xE0])];
        assert_eq!(
            size_of(&webm(&[pixels.clone(), display.concat()].concat(), false)),
            Some([854, 480])
        );
        let ratio = [
            element(&[0x54, 0xB0], &[16]),
            element(&[0x54, 0xBA], &[9]),
            element(&[0x54, 0xB2], &[3]),
        ];
        assert_eq!(size_of(&webm(&[pixels, ratio.concat()].concat(), false)), Some([640, 360]));
    }

    #[test]
    fn a_webm_stops_at_its_first_cluster() {
        let pixels = [element(&[0xB0], &[0x02, 0x80]), element(&[0xBA], &[0x01, 0xE0])].concat();
        assert_eq!(size_of(&webm(&pixels, true)), None);
    }
}
