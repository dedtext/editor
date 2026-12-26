//! Rewrites the marker line of a notebook's cell, and names a cell in a message.

use lex::notebook::{CellKind, marker};

/// The marker `line` retitled as `title`.
pub(super) fn retitled(line: &str, title: &str) -> String {
    let (words, metadata) = marker(line).unwrap_or(("".split_whitespace(), ""));
    let kinds = words.filter(|word| CellKind::from_word(word).is_some());
    let parts = [title.trim()].into_iter().chain(kinds).chain([metadata]);
    let mut fresh = String::from("# %%");
    parts.filter(|part| !part.is_empty()).for_each(|part| fresh.extend([" ", part]));
    fresh
}

/// Rewrites the marker `line` for a cell of `kind`.
pub(super) fn rekinded(line: &str, kind: CellKind) -> String {
    let (words, metadata) = marker(line).unwrap_or(("".split_whitespace(), ""));
    let titles = words.filter(|word| CellKind::from_word(word).is_none());
    let word = match kind {
        CellKind::Code => "",
        CellKind::Markdown => "[markdown]",
        CellKind::Raw => "[raw]",
    };
    let parts = titles.chain([word, metadata]);
    let mut fresh = String::from("# %%");
    parts.filter(|part| !part.is_empty()).for_each(|part| fresh.extend([" ", part]));
    fresh
}

/// The name in a message of the cell titled `title`, without the runs of a banner's sigil around it.
pub(super) fn name(title: &str) -> &str {
    let rest = title[run(title.bytes())..].trim_start();
    rest[..rest.len() - run(rest.bytes().rev())].trim_end()
}

/// Measures the run of at least four of one sigil of `=-*#~_+` that `bytes` start with.
fn run(mut bytes: impl Iterator<Item = u8>) -> usize {
    let Some(sigil) = bytes.next().filter(|b| b"=-*#~_+".contains(b)) else { return 0 };
    let length = 1 + bytes.take_while(|&b| b == sigil).count();
    if length >= 4 { length } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lex::notebook::cells;

    #[test]
    fn a_retitled_marker_keeps_its_kind_and_metadata() {
        let line = "#%% A [markdown] tags=[\"x\"]";
        assert_eq!(retitled(line, "B"), "# %% B [markdown] tags=[\"x\"]");
    }

    #[test]
    fn a_marker_changes_its_kind_and_keeps_its_title_and_metadata() {
        let line = "#%% A [md] tags=[\"x\"]";
        assert_eq!(rekinded(line, CellKind::Code), "# %% A tags=[\"x\"]");
        assert_eq!(rekinded("# %% A", CellKind::Markdown), "# %% A [markdown]");
        assert_eq!(rekinded("# %%", CellKind::Raw), "# %% [raw]");
        assert_eq!(cells(&format!("{}\n", rekinded(line, CellKind::Raw)))[0].2, CellKind::Raw);
    }

    #[test]
    fn a_message_names_a_cell_without_the_banner_around_its_title() {
        assert_eq!(name("======== Data ========"), "Data");
        assert_eq!(name("----Data-- x ~~~~"), "Data-- x");
        assert_eq!(
            (name("========"), name("== Data =="), name("a = b")),
            ("", "== Data ==", "a = b")
        );
    }
}
