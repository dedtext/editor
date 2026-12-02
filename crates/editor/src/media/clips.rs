//! The sounds and videos that a document or a notebook's output names.
//!
//! A card says what the head of a clip names, such as its codec and length, and never reads more of the clip. A clip
//! whose bytes are in a `data:` address opens from a file of the cache that its bytes are written to on a click.

use std::path::{Path, PathBuf};

use dissect::magic;

use crate::filetype::Kind;

/// Joins the cache's folder to the shelf that keeps the clips that were written from their `data:` addresses.
fn shelf() -> PathBuf {
    crate::system::storage::cache().join("clips")
}

/// Reads the kind of clip at the address `source` from the extension of its path.
pub(crate) fn kind(source: &str) -> Option<ui::Media> {
    let path = source.split(['?', '#']).next().unwrap_or_default();
    match Kind::detect(path, "") {
        Some(Kind::Audio) => Some(ui::Media::Audio),
        Some(Kind::Video) => Some(ui::Media::Video),
        _ => None,
    }
}

/// Names the clip whose `data:` address is `source` from the head of its bytes.
///
/// It decodes only the base64 of the head, and counts the length of the whole from the base64.
pub(crate) fn about_data(source: &str) -> Option<String> {
    use base64::Engine as _;
    let (kind, data) = source.strip_prefix("data:")?.split_once(',')?;
    if !kind.ends_with(";base64") {
        return None;
    }
    let chars = data.bytes().filter(|b| !b.is_ascii_whitespace());
    let head: Vec<u8> = chars.clone().take(magic::HEAD.div_ceil(3) * 4).collect();
    let whole = head.get(..head.len() / 4 * 4)?;
    let head = base64::engine::general_purpose::STANDARD.decode(whole).ok()?;
    let (count, padding) = chars.fold((0u64, 0u64), |(count, padding), b| match b {
        b'=' => (count + 1, padding + 1),
        _ => (count + 1, 0),
    });
    magic::name(&head, (count / 4 * 3).saturating_sub(padding))
}

/// Names the clip in the file at `path` from the head of its bytes.
pub(crate) fn about_file(path: &Path) -> std::io::Result<Option<String>> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = vec![0; magic::HEAD];
    let read = crate::document::doc::read_up_to(&mut file, &mut head)?;
    Ok(magic::name(&head[..read], len))
}

/// Writes the clip whose `data:` address is `source` to a file of the cache and returns the file's path.
///
/// The file is named after the file `from`. The folder of a clip is named by the hash of its address, so a clip that was written before is not written again.
pub(crate) fn write(source: &str, from: &str) -> Result<PathBuf, String> {
    use base64::Engine as _;
    let (kind, data) = source.strip_prefix("data:").and_then(|s| s.split_once(',')).unzip();
    let (Some(kind), Some(data)) = (kind, data) else { return Err("it is not a clip".into()) };
    let mime = kind.strip_suffix(";base64").ok_or("its bytes are not in base64")?;
    let extension = extension(mime).ok_or_else(|| format!("its type {mime} is not one to play"))?;
    let stem = Path::new(from).file_stem().and_then(|stem| stem.to_str()).unwrap_or("clip");
    let shelf = shelf();
    crate::system::caches::shelve(shelf.clone());
    let unit = shelf.join(format!("{:016x}", egui::util::hash(source)));
    let file = unit.join(format!("{stem}.{extension}"));
    if !file.is_file() {
        let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD.decode(data);
        let bytes = bytes.map_err(|why| why.to_string())?;
        std::fs::create_dir_all(&unit).map_err(|why| why.to_string())?;
        std::fs::write(&file, bytes).map_err(|why| why.to_string())?;
    }
    crate::system::caches::mark_used(&unit).map_err(|why| why.to_string())?;
    Ok(file)
}

/// Maps the MIME type `mime` of a clip that the editor plays to the extension of its file.
fn extension(mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    Some(match mime.as_str() {
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "wav",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => "m4a",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/webm" => "weba",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/ogg" => "ogv",
        "video/quicktime" => "mov",
        "video/x-m4v" => "m4v",
        "video/x-matroska" => "mkv",
        _ => return None,
    })
}

#[cfg(test)]
pub(crate) mod testing {
    /// Writes a silent WAVE file of 16-bit mono samples at `rate` that lasts `seconds`.
    pub(crate) fn wav(rate: u32, seconds: u32) -> Vec<u8> {
        let samples = vec![0u8; (rate * 2 * seconds) as usize];
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(&samples);
        wav
    }

    /// Writes the `data:` address of a silent WAVE file that lasts `seconds`.
    pub(crate) fn wav_address(seconds: u32) -> String {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(wav(8000, seconds));
        format!("data:audio/wav;base64,{encoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_known_by_the_extension_of_its_path_before_its_query() {
        assert_eq!(kind("a/b.mp4?raw=1#t=3"), Some(ui::Media::Video));
        assert_eq!(kind("song.MP3"), Some(ui::Media::Audio));
        assert_eq!(kind("picture.png"), None);
        assert_eq!(kind("https://example.com/stream"), None);
    }

    #[test]
    fn a_data_address_is_named_from_its_head_and_timed_from_the_length_of_its_base64() {
        let about = about_data(&testing::wav_address(3)).unwrap();
        assert!(about.contains("0:03"), "{about}");
        assert_eq!(about_data("data:audio/wav,plain"), None);
    }

    #[test]
    fn a_clip_is_written_once_to_the_cache_under_the_name_of_its_notebook() {
        let address = testing::wav_address(1);
        let file = write(&address, "/work/analysis.ipynb").unwrap();
        assert!(file.starts_with(shelf()), "{file:?}");
        assert_eq!(file.file_name().unwrap(), "analysis.wav");
        assert_eq!(std::fs::read(&file).unwrap(), testing::wav(8000, 1));
        assert_eq!(write(&address, "/work/analysis.ipynb").unwrap(), file);
        assert_eq!(about_file(&file).unwrap(), about_data(&address));
    }

    #[test]
    fn a_clip_of_a_type_that_does_not_play_is_not_written() {
        let why = write("data:application/x-thing;base64,AAAA", "a.ipynb").unwrap_err();
        assert!(why.contains("application/x-thing"), "{why}");
        assert_eq!(extension("audio/x-wav"), Some("wav"));
        assert_eq!(extension("Video/MP4; codecs=avc1"), Some("mp4"));
    }
}
