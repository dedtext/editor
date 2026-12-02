//! AppArmor's policy.

use crate::filetype::sniff::suggested;
use crate::workspace::paths::{below, name};

/// Whether the file at `path` is an AppArmor profile or an include.
///
/// Every file below an `apparmor.d` folder is one, such as `usr.bin.firefox` or `abstractions/base`, except these:
///
///   - a document, as [`document`] tells it;
///   - a file in a `cache` folder, where the parser keeps compiled policy.
pub(crate) fn policy(path: &str) -> bool {
    let mut cache = false;
    for folder in path.rsplit('/').skip(1) {
        if folder == "apparmor.d" {
            return !cache && !document(name(path));
        }
        cache |= folder == "cache";
    }
    false
}

/// Whether `line` opens an AppArmor profile.
pub(crate) fn opens(line: &str) -> bool {
    let prefixes = ["abi <abi/", "include <tunables/", "include <abstractions/"];
    // `#include` is an older form of `include`, which AppArmor still reads.
    let line = line.strip_prefix("#include").map_or(line, |_| &line[1..]);
    prefixes.iter().any(|prefix| line.starts_with(prefix))
}

/// Whether a file of no other kind at `path` is AppArmor's by its folder.
///
/// It is below an `apparmor` folder at any depth, is not a document, and starts with a [`statement`].
pub(crate) fn fallback(path: &str, start: &str) -> bool {
    below(path, "apparmor") && !document(name(path)) && suggested(start, statement)
}

/// Whether `line` reads as a statement of AppArmor's.
///
/// It is an `abi`, an include, a variable's assignment, or a rule or the head of a block, which ends with `,` or `{`.
fn statement(line: &str) -> bool {
    let line = line.split_once(" #").map_or(line, |(statement, _)| statement).trim_end();
    let include = line.strip_prefix('#').unwrap_or(line).starts_with("include");
    include || line.starts_with("abi ") || line.starts_with("@{") || line.ends_with([',', '{'])
}

/// Whether the file named `name` documents policy rather than being policy.
fn document(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.starts_with("readme")
        || name.ends_with(".md")
        || name.ends_with(".txt")
}
