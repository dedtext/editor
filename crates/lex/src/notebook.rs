//! The cell markers and banners of a notebook in Jupytext's percent format.
//!
//! A marker is a comment line that starts with `# %%` or `#%%`. A banner directly above or below a marker decorates the
//! marker, so a banner belongs to neither the cell before the marker nor the text of the next cell.

use std::ops::Range;
use std::str::SplitWhitespace;

/// The kind of cell to run, render or only show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Code,
    Markdown,
    Raw,
}

impl CellKind {
    /// The kind that a word of a marker names, such as `[markdown]`.
    pub fn from_word(word: &str) -> Option<CellKind> {
        match word {
            "[markdown]" | "[md]" => Some(CellKind::Markdown),
            "[raw]" => Some(CellKind::Raw),
            _ => None,
        }
    }
}

/// Splits the marker `line` into its words before its metadata, and the metadata, such as `tags=["a"]`.
pub fn marker(line: &str) -> Option<(SplitWhitespace<'_>, &str)> {
    let rest = line.strip_prefix('#')?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest).strip_prefix("%%")?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    let metadata = rest.split_whitespace().find(|word| starts_metadata(word.as_bytes()));
    let at = metadata.map_or(rest.len(), |word| word.as_ptr() as usize - rest.as_ptr() as usize);
    Some((rest[..at].split_whitespace(), rest[at..].trim()))
}

/// Whether a word of a marker starts its metadata.
fn starts_metadata(word: &[u8]) -> bool {
    let key = &word[..word.iter().position(|&b| b == b'=').unwrap_or(0)];
    key.first().is_some_and(|b| b.is_ascii_alphabetic() || b"_.".contains(b))
        && key.iter().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(b))
}

/// Reads the title and kind of the cell that the marker `line` starts.
pub(crate) fn heading(line: &str) -> Option<(String, CellKind)> {
    let (mut title, mut kind) = (String::new(), CellKind::Code);
    for word in marker(line)?.0 {
        match CellKind::from_word(word) {
            Some(word_kind) => kind = word_kind,
            None => title.extend([if title.is_empty() { "" } else { " " }, word]),
        }
    }
    Some((title, kind))
}

/// Whether `line` is a banner, `#` and then a run of only one sigil.
fn banner(line: &str) -> bool {
    let rest = line.strip_prefix('#').map_or("", str::trim);
    !rest.is_empty() && run(rest.bytes()) == rest.len()
}

/// Measures the run of one sigil of `=-*#~_+` that `bytes` start with.
fn run(mut bytes: impl Iterator<Item = u8>) -> usize {
    let Some(sigil) = bytes.next().filter(|b| b"=-*#~_+".contains(b)) else { return 0 };
    let length = 1 + bytes.take_while(|&b| b == sigil).count();
    if length >= 4 { length } else { 0 }
}

/// Returns the marker head at byte `at` in `text`.
///
/// A banner below counts only under a marker with a title. A banner above counts only from byte `from`, where the head
/// of the marker before it ends. A line ends at `\n`, `\r\n` or a lone `\r`, as in Python. The head ends after the end
/// of its last line, or at the end of `text`.
fn head(text: &str, from: usize, at: usize) -> Range<usize> {
    let crlf = |lo: usize| (text.as_bytes().get(lo..lo + 2) == Some(b"\r\n")) as usize;
    let end =
        |lo: usize| text[lo..].find(['\n', '\r']).map_or(text.len(), |n| lo + n + 1 + crlf(lo + n));
    let mut head = at..end(at);
    if at > from {
        let above = &text[from..at - 1 - crlf(at.saturating_sub(2))];
        let start = above.rfind(['\n', '\r']).map_or(from, |n| from + n + 1);
        head.start = if banner(&text[start..from + above.len()]) { start } else { at };
    }
    let line = text[at..head.end].trim_end_matches(['\n', '\r']);
    let titled = heading(line).is_some_and(|(title, _)| !title.is_empty());
    if titled && banner(&text[head.end..end(head.end)]) {
        head.end = end(head.end);
    }
    head
}

/// Splits the Python notebook `text` into cells.
///
/// A head is a marker line with its banners, which `head` finds. Whether a line is a marker depends on that
/// line alone, so an edit within a cell never moves another cell. The lines before the first head are a code cell
/// with no marker unless they are blank, and a text with no marker has no cells.
pub fn cells(text: &str) -> Vec<(Option<usize>, Range<usize>, CellKind, String)> {
    let (mut cells, mut from, mut lo) = (Vec::new(), 0, 0);
    for (at, whole) in text.split('\n').enumerate() {
        // A line is read without the `\r` that ends it in a file written with CRLF.
        let row = whole.strip_suffix('\r').unwrap_or(whole);
        if let Some((title, kind)) = heading(row) {
            let head = head(text, from, lo);
            if cells.is_empty() && !text[..head.start].trim().is_empty() {
                cells.push((None, 0..0, CellKind::Code, String::new()));
            }
            let lines = at - usize::from(head.start < lo)
                ..at + 1 + usize::from(head.end > lo + whole.len() + 1);
            cells.push((Some(at), lines, kind, title));
            from = head.end;
        }
        lo += whole.len() + 1;
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_may_leave_out_the_space_after_its_hash() {
        assert_eq!(heading("#%% Setup [md]"), Some(("Setup".into(), CellKind::Markdown)));
        assert_eq!(heading("# %%x"), None);
        let (words, metadata) = marker("# %% A b tags=[\"p\"]").expect("a marker");
        assert_eq!((words.collect::<Vec<_>>(), metadata), (vec!["A", "b"], "tags=[\"p\"]"));
    }

    #[test]
    fn a_banner_is_one_sigil_repeated_at_least_four_times() {
        for line in ["# ====", "#----------", "##########", "# ~~~~ ", "# ++++\r"] {
            assert!(banner(line), "{line}");
        }
        for line in ["# -", "# ---", "# --x-", "####", "# =-=-", "  # ====", "# == =="] {
            assert!(!banner(line), "{line}");
        }
    }

    #[test]
    fn a_head_takes_the_banners_directly_around_its_marker() {
        let text = "x = 1\n# ====\n# %% A\n# ----\ny = 2\n";
        assert_eq!(head(text, 0, 13), 6..27);
        assert_eq!(head(text, 13, 13), 13..27);
        assert_eq!(head("# ====\n\n# %%\n# c\n", 0, 8), 8..13);
        assert_eq!(head("# %%", 0, 0), 0..4);
    }

    // A banner after a blank line ended by a lone `\r` stayed in the cell above, though Python and the editor read the
    // banner as a line of its own.
    #[test]
    fn a_banner_after_a_lone_carriage_return_is_directly_above_its_marker() {
        assert_eq!(head("x = 1\n\r# ====\n# %%\n", 0, 14), 7..19);
        assert_eq!(head("x = 1\r\n# ====\r\n# %%\r\n", 0, 15), 7..21);
        assert_eq!(head("x = 1\r# ====\r# %% A\r# ----\ry", 0, 13), 6..27);
        assert_eq!(head("é\n# %%", 0, 3), 3..7);
    }

    #[test]
    fn a_banner_below_an_untitled_marker_stays_in_its_cell() {
        let text = "# %%\n# ====\n# 1. Yield curve\n# ====\n";
        assert_eq!(head(text, 0, 0), 0..5);
        assert_eq!(head("# ====\n# %% A [md]\n# ----\n", 0, 7), 0..26);
    }
}
