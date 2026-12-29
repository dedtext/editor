//! The paths of files and tabs as strings.

use std::path::{Component, Path, PathBuf};

use super::FilePath;

/// Writes `path` in the platform's own form for a person, another program or a native API.
///
/// On Windows each `/` of a path string becomes `\`.
#[expect(clippy::disallowed_methods, reason = "the platform reads its own form of a path")]
pub fn native(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.replace('/', "\\") } else { text.into_owned() }
}

/// Cuts `path` to its last part.
pub fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Lowercases the extension of the name at the end of `path`.
pub fn extension(path: &str) -> Option<String> {
    name(path).rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase())
}

/// Writes `path` for a label or a title, starting with `~` inside `home`.
pub fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(inside) if inside.as_os_str().is_empty() => "~".into(),
        Some(inside) => format!("~/{}", FilePath::from(inside)),
        None => FilePath::from(path).to_string(),
    }
}

/// Decodes the bytes of `text` that an address escapes as `%XX`.
pub fn unescaped(text: &str) -> Vec<u8> {
    let digit = |b: &u8| char::from(*b).to_digit(16);
    let (mut bytes, mut rest) = (Vec::with_capacity(text.len()), text.as_bytes());
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = match after {
            [high, low, ..] if byte == b'%' => digit(high).zip(digit(low)),
            _ => None,
        };
        match escaped {
            Some((high, low)) => (bytes.push((high * 16 + low) as u8), rest = &after[2..]).1,
            None => (bytes.push(byte), rest = after).1,
        }
    }
    bytes
}

/// The folder that contains `path`.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Strips the folder `base` off the start of `path`.
pub fn inside<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    match base.is_empty() {
        true => (!Path::new(path).has_root()).then_some(path),
        // The root of a disk ends in the slash that follows any other folder.
        false => path.strip_prefix(base.strip_suffix('/').unwrap_or(base))?.strip_prefix('/'),
    }
}

/// Strips from `path` the innermost of `folders` that contains it.
pub fn relative<'a>(path: &'a str, folders: &[std::path::PathBuf]) -> &'a str {
    let inside =
        folders.iter().filter_map(|f| self::inside(path, &FilePath::from(f)).map(|r| r.len()));
    inside.min().map_or(path, |len| &path[path.len() - len..])
}

/// Whether `path` is `folder` or inside it.
pub fn under(path: &str, folder: &str) -> bool {
    let rest = path.strip_prefix(folder.strip_suffix('/').unwrap_or(folder));
    folder.is_empty() || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Moves `path` from the folder `from` or below it to the same place in `to`.
pub fn relocated(path: &str, from: &str, to: &str) -> Option<String> {
    under(path, from).then(|| format!("{to}{}", &path[from.len()..]))
}

/// Whether a folder named `folder` contains `path` at any depth.
pub fn below(path: &str, folder: &str) -> bool {
    path.rsplit('/').skip(1).any(|part| part == folder)
}

/// Joins `name` onto `folder`.
pub fn within(folder: &str, name: &str) -> String {
    match folder.is_empty() || folder.ends_with('/') {
        true => format!("{folder}{name}"),
        false => format!("{folder}/{name}"),
    }
}

/// Each folder that contains `path`, outermost first.
pub fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(move |(at, _)| &path[..at])
}

/// The mark that starts the path of an untitled tab.
const UNTITLED: char = '\0';

/// Extracts the title of the untitled tab of `path`.
pub fn untitled(path: &str) -> Option<&str> {
    path.strip_prefix(UNTITLED)
}

/// Returns the path for the untitled tab titled `title`.
pub fn untitled_path(title: &str) -> FilePath {
    FilePath::from(format!("{UNTITLED}{title}"))
}

/// Returns the path for the `n`th untitled tab from 1.
pub fn untitled_nth(n: usize) -> FilePath {
    match n {
        1 => untitled_path("Untitled"),
        n => untitled_path(&format!("Untitled {n}")),
    }
}

/// The scheme of the source of a library class that jdtls serves.
const LIBRARY: &str = "jdt://";

/// Whether `path` is the address of a library class's source that its server serves.
pub fn library(path: &str) -> bool {
    path.starts_with(LIBRARY)
}

/// The scheme of the log of a language server.
const LOG: &str = "log://";

/// Returns a read-only tab path that shows the log of the language server `program`.
pub fn log(program: &str) -> FilePath {
    FilePath::from(format!("{LOG}{program}.log"))
}

/// Whether a tab shows the text at `path` read-only.
pub fn read_only(path: &str) -> bool {
    library(path) || path.starts_with(LOG)
}

/// Whether `path` is the path of a file on disk.
pub fn on_disk(path: &str) -> bool {
    untitled(path).is_none() && !read_only(path)
}

/// Names a tab by the file name in `path`.
///
/// A library class is titled by the name of its class file, such as `String.class`, without the query after it.
pub fn title(path: &str) -> &str {
    if library(path) {
        return name(path.split_once('?').map_or(path, |(address, _)| address));
    }
    untitled(path).unwrap_or_else(|| name(path))
}

/// Resolves the path `file` that a link in the file at `from` names.
///
/// A char may be escaped, as a space is by `%20`, and each `..` steps up a folder, so that the path has none.
pub fn linked(from: &str, file: &str) -> PathBuf {
    let folder = Path::new(from).parent().unwrap_or(Path::new(""));
    let file = String::from_utf8(unescaped(file)).unwrap_or_else(|_| file.to_string());
    let mut path = PathBuf::new();
    for part in folder.join(file).components() {
        match part {
            Component::ParentDir => _ = path.pop(),
            Component::CurDir => {}
            part => path.push(part),
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_at_the_root_of_a_disk_has_one_slash_after_the_root() {
        assert_eq!((within("/", "usr"), within("/usr", "bin")), ("/usr".into(), "/usr/bin".into()));
        assert_eq!(
            (inside("/usr/bin", "/"), inside("/usr/bin", "/usr")),
            (Some("usr/bin"), Some("bin"))
        );
        assert_eq!((inside("C:/a", "C:/"), inside("/usrs", "/usr")), (Some("a"), None));
        assert!(under("/usr", "/") && under("/", "/") && !under("/usrs", "/usr"));
    }

    #[test]
    fn a_link_is_read_with_its_escapes_and_without_its_dots() {
        let linked = |file| linked("/w/docs/a.md", file);
        assert_eq!(linked("../my%20caf%C3%A9.md"), PathBuf::from("/w/my café.md"));
        assert_eq!(linked("a%28b%29.png"), PathBuf::from("/w/docs/a(b).png"));
        assert_eq!(linked("50%.md"), PathBuf::from("/w/docs/50%.md"));
        assert_eq!(linked("a%+5b"), PathBuf::from("/w/docs/a%+5b"));
        assert_eq!(linked("a%FF"), PathBuf::from("/w/docs/a%FF"), "bytes that are not UTF-8");
        assert_eq!(linked("/srv/../a%2Fb"), PathBuf::from("/a/b"));
    }
}
