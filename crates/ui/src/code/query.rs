//! A find query with its toggles.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

/// The text of a find and the toggles that say how it matches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Query {
    pub text: String,
    /// Whether a match must have the case of the text.
    pub case: bool,
    /// Whether a match must be a whole word.
    pub word: bool,
    /// Whether the text is a regular expression, letting a replacement name its groups as `$1`.
    pub regex: bool,
}

impl Query {
    /// Writes the text of a query that finds `selected`.
    ///
    /// One line break at either end is dropped, such as the break that a selection of whole lines takes.
    /// There is none for a selection that is empty or still spans lines after that.
    pub fn seed(selected: &str, regex: bool) -> Option<String> {
        let line = selected
            .strip_prefix("\r\n")
            .or_else(|| selected.strip_prefix('\n'))
            .unwrap_or(selected);
        let line = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(line);
        let one = !line.is_empty() && !line.contains('\n');
        one.then(|| if regex { regex::escape(line) } else { line.to_owned() })
    }

    /// The query as a regular expression if it is a valid one.
    pub fn pattern(&self) -> Option<Regex> {
        let pattern = if self.regex { self.text.clone() } else { regex::escape(&self.text) };
        RegexBuilder::new(&pattern).case_insensitive(!self.case).multi_line(true).build().ok()
    }

    /// Matches `regex` in `text`, yielding the bytes of each nonempty match.
    ///
    /// A whole-word query also leaves out a match with a word char on either side.
    pub fn spans<'a>(
        &self,
        regex: &'a Regex,
        text: &'a str,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let word = self.word;
        let spans = regex.find_iter(text).map(|m| m.range());
        spans.filter(move |m| !m.is_empty() && (!word || whole(text, m.clone())))
    }

    /// Searches `text` from byte `from` on for the spans of [`Query::spans`].
    ///
    /// The search sees the text before `from`, so an anchor or word boundary at `from` reads as in the whole text.
    pub(crate) fn spans_from<'a>(
        &self,
        regex: &'a Regex,
        text: &'a str,
        from: usize,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let word = self.word;
        let mut at = Some(from);
        let spans = std::iter::from_fn(move || {
            let m = regex.find_at(text, at?)?;
            // An empty match is stepped past by a char, so that the next search does not find it again.
            let step = text[m.end()..].chars().next().map_or(1, char::len_utf8);
            at = Some(m.end() + if m.is_empty() { step } else { 0 }).filter(|&n| n <= text.len());
            Some(m.range())
        });
        spans.filter(move |m| !m.is_empty() && (!word || whole(text, m.clone())))
    }

    /// Appends to `out` what replaces the match of `regex` at byte `at` of `text`.
    ///
    /// Where the query is a regular expression, every named group of `replacement`, `$1` or `${name}`, is filled in.
    /// The text is the lines around the match, so that anchors and word boundaries see what the search saw.
    pub fn expand(
        &self,
        regex: &Regex,
        text: &str,
        at: usize,
        replacement: &str,
        out: &mut String,
    ) {
        match regex.captures_at(text, at).filter(|_| self.regex) {
            Some(captures) => captures.expand(replacement, out),
            None => out.push_str(replacement),
        }
    }
}

/// Whether the bytes `span` of `text` have no word char on either side.
pub(super) fn whole(text: &str, span: Range<usize>) -> bool {
    let before = text[..span.start].chars().next_back();
    let after = text[span.end..].chars().next();
    !before.is_some_and(wordy) && !after.is_some_and(wordy)
}

/// Whether `c` is a word char.
fn wordy(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
