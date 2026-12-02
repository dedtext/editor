//! The path that names a file, a folder or a tab.

use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The path of a file, a folder or a tab with `/` between its parts on every platform.
///
/// Windows takes `/` as well as `\`, so the path opens as it is. Two paths of one file are equal byte for byte, so a
/// path is a key of a map and a prefix of the paths inside it.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FilePath(Arc<str>);

impl FilePath {
    /// Reads `text` as a path.
    fn new(text: &str) -> FilePath {
        match cfg!(windows) {
            true => {
                let mut text = text.to_string();
                windows_form(&mut text, 0);
                FilePath(Arc::from(text))
            }
            false => FilePath(Arc::from(text)),
        }
    }

    /// Names the file at `path` by the case of its name on disk.
    ///
    /// Windows finds a file by any case of its name, so two cases of one file would be two keys. There each part of the
    /// path takes the case of its name on disk, and a link stays a link. Elsewhere, and for a file that does not exist,
    /// `path` is kept.
    pub fn canonical(path: &Path) -> FilePath {
        #[cfg(windows)]
        if let Some(cased) = windows_case(path) {
            return FilePath::from(cased);
        }
        FilePath::from(path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_path(&self) -> &Path {
        Path::new(&*self.0)
    }

    /// Moves this path from the folder `from` or below it to the same place in `to`.
    pub fn relocated(&self, from: &str, to: &str) -> Option<FilePath> {
        super::paths::under(self, from)
            .then(|| FilePath::from(format!("{to}{}", &self[from.len()..])))
    }

    /// Joins the path string `inner` onto this folder.
    pub fn join(&self, inner: &str) -> FilePath {
        FilePath::new(&super::paths::within(self, inner))
    }
}

/// Appends the text of `path` to `text` with `/` between its parts.
#[expect(clippy::disallowed_methods, reason = "the one place where a path becomes text")]
pub fn push_path(text: &mut String, path: &Path) {
    let start = text.len();
    text.push_str(&path.to_string_lossy());
    if cfg!(windows) {
        windows_form(text, start);
    }
}

/// Writes each part of `path` in the case of its name on disk, or gives none where a part is not on disk.
///
/// `FindFirstFileW` reads the name of each part from its folder, which leaves a link or a junction unfollowed.
#[cfg(windows)]
fn windows_case(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
    let mut cased = PathBuf::new();
    for part in path.components() {
        cased.push(part);
        let std::path::Component::Normal(_) = part else { continue };
        let wide: Vec<u16> = cased.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a zeroed `WIN32_FIND_DATAW` is a valid value of its plain fields, which the call overwrites.
        let mut found: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
        // SAFETY: `wide` ends in a 0 and lives through the call, which writes only `found`.
        let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut found) };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: `handle` is the open search that `FindFirstFileW` gave.
        unsafe { FindClose(handle) };
        let name = &found.cFileName;
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        cased.set_file_name(std::ffi::OsString::from_wide(&name[..end]));
    }
    Some(cased)
}

/// Writes the path that starts at `start` of `text` in the form of Windows.
///
/// Its parts are separated by `/`. Its drive letter is upper case, because a language server may send `c:` for `C:`.
fn windows_form(text: &mut String, start: usize) {
    if text[start..].contains('\\') {
        let tail = text.split_off(start);
        text.push_str(&tail.replace('\\', "/"));
    }
    if let [drive, b':', ..] = text.as_bytes()[start..]
        && drive.is_ascii_lowercase()
    {
        text[start..start + 1].make_ascii_uppercase();
    }
}

impl Deref for FilePath {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for FilePath {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FilePath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for FilePath {
    fn as_ref(&self) -> &std::ffi::OsStr {
        std::ffi::OsStr::new(&*self.0)
    }
}

impl AsRef<Path> for FilePath {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl From<&str> for FilePath {
    fn from(text: &str) -> FilePath {
        FilePath::new(text)
    }
}

impl From<Arc<str>> for FilePath {
    fn from(text: Arc<str>) -> FilePath {
        match cfg!(windows) {
            true => FilePath::new(&text),
            false => FilePath(text),
        }
    }
}

impl From<FilePath> for Arc<str> {
    fn from(path: FilePath) -> Arc<str> {
        path.0
    }
}

impl From<String> for FilePath {
    fn from(text: String) -> FilePath {
        FilePath::new(&text)
    }
}

impl From<&String> for FilePath {
    fn from(text: &String) -> FilePath {
        FilePath::new(text)
    }
}

impl From<&Path> for FilePath {
    fn from(path: &Path) -> FilePath {
        let mut text = String::new();
        push_path(&mut text, path);
        FilePath(Arc::from(text))
    }
}

impl From<PathBuf> for FilePath {
    fn from(path: PathBuf) -> FilePath {
        FilePath::from(path.as_path())
    }
}

impl From<&PathBuf> for FilePath {
    fn from(path: &PathBuf) -> FilePath {
        FilePath::from(path.as_path())
    }
}

impl From<FilePath> for PathBuf {
    fn from(path: FilePath) -> PathBuf {
        PathBuf::from(&*path.0)
    }
}

impl fmt::Display for FilePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for FilePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl PartialEq<&FilePath> for FilePath {
    fn eq(&self, other: &&FilePath) -> bool {
        self == *other
    }
}

impl PartialEq<FilePath> for &FilePath {
    fn eq(&self, other: &FilePath) -> bool {
        *self == other
    }
}

impl PartialEq<str> for FilePath {
    fn eq(&self, other: &str) -> bool {
        *self.0 == *other
    }
}

impl PartialEq<&str> for FilePath {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<String> for FilePath {
    fn eq(&self, other: &String) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<FilePath> for String {
    fn eq(&self, other: &FilePath) -> bool {
        **self == *other.0
    }
}

impl PartialEq<FilePath> for str {
    fn eq(&self, other: &FilePath) -> bool {
        *self == *other.0
    }
}

impl PartialEq<FilePath> for &str {
    fn eq(&self, other: &FilePath) -> bool {
        **self == *other.0
    }
}

impl serde::Serialize for FilePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for FilePath {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<FilePath, D::Error> {
        String::deserialize(deserializer).map(FilePath::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_from_the_platform_and_its_path_string_are_one_key() {
        let native = PathBuf::from("w").join("src").join("a.py");
        assert_eq!(FilePath::from(native.as_path()), FilePath::new("w/src/a.py"));
        assert_eq!(FilePath::new("w").join("src/a.py"), "w/src/a.py");
    }

    #[cfg(windows)]
    #[test]
    fn a_backslash_on_windows_separates_parts() {
        assert_eq!(FilePath::new(r"C:\w\src/a.py"), "C:/w/src/a.py");
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_letter_on_windows_is_upper_case() {
        assert_eq!(FilePath::new("c:/w/a.py"), "C:/w/a.py");
        assert_eq!(FilePath::from(Path::new(r"d:\w")), "D:/w");
    }

    #[test]
    fn a_file_spelled_in_another_case_is_canonical_only_on_windows() {
        let folder = crate::testing::folder("case", &[("Notes.md", "")]);
        let typed = folder.join("notes.md");
        let expected = if cfg!(windows) { folder.join("Notes.md") } else { typed.clone() };
        let expected = FilePath::from(expected);
        assert_eq!(FilePath::canonical(&typed), expected);
    }

    #[cfg(unix)]
    #[test]
    fn a_backslash_elsewhere_stays_in_its_name() {
        assert_eq!(FilePath::new(r"w/a\b.txt"), r"w/a\b.txt");
    }
}
