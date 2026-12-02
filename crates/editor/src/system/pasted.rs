//! A path followed by the punctuation of its sentence.
//!
//! Output such as "see `/tmp/BRIEF.md`." is often copied with its full stop, so `ded` opens the file without the
//! stop when the path as typed does not exist. Only the command line at a terminal trims a path, because a script or
//! a picker passes the path that it means.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The most marks that are trimmed from the end of a path, so that a path of words is never taken for another.
const MAX_MARKS: usize = 2;

/// The marks that a sentence or its markup puts after a path.
const MARKS: &[u8] = b".,;:)]}>'\"`";

/// The path that exists once trailing marks are trimmed from `typed`.
///
/// It is none where `typed` exists itself, and the path with fewer marks trimmed comes first.
pub fn trimmed(typed: &Path) -> Option<(PathBuf, String)> {
    let bytes = typed.as_os_str().as_encoded_bytes();
    // Windows drops the dots that end a name, so there `a.md.` exists as `a.md` and its dot is trimmed as a mark.
    if typed.exists() && !(cfg!(windows) && bytes.ends_with(b".")) {
        return None;
    }
    let marks = bytes.iter().rev().take(MAX_MARKS).take_while(|b| MARKS.contains(b)).count();
    (1..=marks).find_map(|count| {
        let (path, end) = bytes.split_at(bytes.len() - count);
        // SAFETY: the bytes end before ASCII marks, which split the encoding at a boundary of its characters.
        let path = PathBuf::from(unsafe { OsStr::from_encoded_bytes_unchecked(path) });
        let end = String::from_utf8_lossy(end).into_owned();
        (!path.as_os_str().is_empty() && path.exists()).then_some((path, end))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    fn trim(folder: &Path, typed: &str) -> Option<(String, String)> {
        let (path, marks) = trimmed(&folder.join(typed))?;
        Some((
            crate::workspace::FilePath::from(path.strip_prefix(folder).unwrap()).to_string(),
            marks,
        ))
    }

    #[test]
    fn a_path_loses_the_marks_of_its_sentence() {
        let folder = folder("pasted-sentence", &[("BRIEF.md", "")]);
        let brief = |marks: &str| Some(("BRIEF.md".to_string(), marks.to_string()));
        assert_eq!(trim(&folder, "BRIEF.md."), brief("."));
        assert_eq!(trim(&folder, "BRIEF.md,"), brief(","));
        assert_eq!(trim(&folder, "BRIEF.md;"), brief(";"));
        assert_eq!(trim(&folder, "BRIEF.md`."), brief("`."));
        assert_eq!(trim(&folder, "BRIEF.md)."), brief(")."));
    }

    #[test]
    #[cfg(unix)]
    fn a_path_that_exists_as_typed_is_not_trimmed() {
        let folder = folder("pasted-exists", &[("notes", ""), ("notes.", "")]);
        assert_eq!(trim(&folder, "notes."), None);
    }

    #[test]
    fn three_marks_are_too_many_to_trim() {
        let folder = folder("pasted-three", &[("BRIEF.md", "")]);
        assert_eq!(trim(&folder, "BRIEF.md`)."), None);
    }

    #[test]
    fn the_fewest_marks_are_trimmed_first() {
        let folder = folder("pasted-fewest", &[("a.md", ""), ("a.md.", "")]);
        assert_eq!(trim(&folder, "a.md.,"), Some(("a.md.".to_string(), ",".to_string())));
    }

    #[test]
    fn a_path_that_does_not_exist_once_trimmed_is_none() {
        let folder = folder("pasted-missing", &[]);
        assert_eq!(trim(&folder, "BRIEF.md."), None);
        assert_eq!(trim(&folder, "BRIEF.md"), None);
    }

    #[test]
    fn a_folder_loses_its_marks_too() {
        let folder = folder("pasted-folder", &[]);
        std::fs::create_dir_all(folder.join("design")).unwrap();
        assert_eq!(trim(&folder, "design."), Some(("design".to_string(), ".".to_string())));
    }
}
