//! The editor's own completions of a kind of file that no language server completes.
//!
//! A format's [`Completer`] in `drivers/` reads the lines that [`lex_lines`] lexes and works out the role of the word at
//! the caret. It passes the names of the file whose roles fit the caret's to [`Word::offer`]. A kind of file without a
//! completer is offered its [`words`].

use std::collections::HashMap;
use std::ops::Range;

use lex::{Lang, LineState, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind, in_name};

/// The completions of a kind of file from the editor's own reading of its text.
pub struct Completer {
    /// The chars that a name has besides letters, digits and underscores, such as the `-` in `go-to-line`.
    pub name_chars: &'static str,
    /// Whether a name's char typed in a string asks for completions.
    pub strings: bool,
    /// Lists the completions at a char of the text of the file at a path.
    pub offer: fn(&str, &Rope, usize) -> Vec<Completion>,
}

/// The number of lines on each side of the caret whose names a file without a server offers.
const WORD_LINES: usize = 2000;

/// A line near the caret.
pub(crate) struct Line {
    /// The char of the file at which the line starts.
    pub(crate) first: usize,
    /// The text of the line without its end.
    pub(crate) text: String,
    /// The state of the lexer at the line's start, such as inside an array that an earlier line opened.
    pub(crate) starts: LineState,
    pub(crate) tokens: Vec<(Range<usize>, Token)>,
}

impl Line {
    /// Converts the char `at` of the file to a byte of the line.
    pub(crate) fn byte(&self, at: usize) -> usize {
        lex::lines::byte_at(&self.text, at.saturating_sub(self.first))
    }

    /// Converts the byte `byte` of the line to a char of the file.
    pub(crate) fn char(&self, byte: usize) -> usize {
        self.first + self.text[..byte].chars().count()
    }

    /// Finds the run that contains the byte `at`, counting an open string that ends at the byte.
    pub(crate) fn run_at(&self, at: usize) -> Option<(Range<usize>, Token)> {
        let contains = |(range, token): &&(Range<usize>, Token)| {
            range.start < at && (at < range.end || at == range.end && self.open(range, *token))
        };
        self.tokens.iter().find(contains).cloned()
    }

    /// Whether the run `range` of `token` is a quoted string whose closing quote is missing.
    pub(crate) fn open(&self, range: &Range<usize>, token: Token) -> bool {
        let run = &self.text[range.clone()];
        let Some(quote) = run.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) else {
            return false;
        };
        token == Token::String && (run.len() == 1 || !run.ends_with(quote))
    }

    /// Whether the byte `at` follows a closed quoted string at once.
    pub(crate) fn follows_string(&self, at: usize) -> bool {
        self.tokens.iter().any(|(range, token)| {
            *token == Token::String
                && range.end == at
                && range.start < at
                && !self.open(range, *token)
                && self.text[range.clone()].starts_with(['"', '\'', '`'])
        })
    }

    /// Lists the names and their byte ranges within the bytes `within` the line.
    pub(crate) fn names(
        &self,
        within: Range<usize>,
        name_chars: &str,
    ) -> Vec<(Range<usize>, &str)> {
        names(&self.text, within, name_chars)
    }

    /// The last char before the byte `at` that is not a space.
    pub(crate) fn before(&self, at: usize) -> Option<(usize, char)> {
        self.text[..at].char_indices().rev().find(|(_, c)| !c.is_whitespace())
    }

    /// The first char from the byte `at` that is not a space.
    pub(crate) fn after(&self, at: usize) -> Option<(usize, char)> {
        self.text[at..].char_indices().find(|(_, c)| !c.is_whitespace()).map(|(k, c)| (at + k, c))
    }
}

/// Lists the names and their byte ranges within the bytes `within` the text `line`.
fn names<'t>(
    line: &'t str,
    within: Range<usize>,
    name_chars: &str,
) -> Vec<(Range<usize>, &'t str)> {
    let is_name = |c: char| in_name(c) || name_chars.contains(c);
    let mut found = Vec::new();
    let mut from = None;
    let ends = line[within.clone()].char_indices().map(|(k, c)| (within.start + k, c));
    for (at, c) in ends.chain(std::iter::once((within.end, ' '))) {
        match (from, is_name(c)) {
            (None, true) => from = Some(at),
            (Some(start), false) => {
                found.push((start..at, &line[start..at]));
                from = None;
            }
            _ => {}
        }
    }
    found
}

/// A name that may complete the word at the caret.
pub(crate) struct Candidate {
    /// The order of its group, the lowest first.
    pub(crate) rank: u8,
    /// The char of the file where it was found.
    pub(crate) at: Option<usize>,
    pub(crate) name: String,
    pub(crate) kind: CompletionKind,
}

impl Candidate {
    /// Makes a candidate of a name that the format knows but the file does not contain.
    pub(crate) fn builtin(rank: u8, name: &str, kind: CompletionKind) -> Candidate {
        Candidate { rank, at: None, name: name.to_string(), kind }
    }
}

/// The word at the caret.
pub(crate) struct Word {
    /// The chars of the word.
    pub(crate) range: Range<usize>,
    pub(crate) caret: usize,
    /// The part of the word before the caret.
    pub(crate) prefix: String,
    /// The index of the word's line among the lines that [`lex_lines`] gives.
    pub(crate) line: usize,
    /// The byte of the word's line where the word starts.
    pub(crate) start: usize,
}

/// Lexes the lines around the caret and finds the word at it.
///
/// The first line is lexed as if it starts in code, so a block comment open before that line is not seen.
pub(crate) fn lex_lines(
    lang: Option<Lang>,
    text: &Rope,
    caret: usize,
    name_chars: &str,
) -> (Vec<Line>, Word) {
    let caret = caret.min(text.len_chars());
    let is_name = |c: &char| in_name(*c) || name_chars.contains(*c);
    let start = caret - text.chars_at(caret).reversed().take_while(is_name).count();
    let end = caret + text.chars_at(caret).take_while(is_name).count();
    let at = text.char_to_line(caret);
    let first = at.saturating_sub(WORD_LINES);
    let mut state = LineState::default();
    let mut lines = Vec::new();
    for index in first..(at + WORD_LINES + 1).min(text.len_lines()) {
        let line = String::from(text.line(index));
        let line = line.trim_end_matches(['\n', '\r']).to_string();
        let starts = state;
        let tokens = match lang {
            Some(lang) => {
                let (tokens, next) = lex::line(lang, state, &line);
                state = next;
                tokens
            }
            None => Vec::new(),
        };
        lines.push(Line { first: text.line_to_char(index), text: line, starts, tokens });
    }
    let line = &lines[at - first];
    let (start_byte, caret_byte) = (line.byte(start), line.byte(caret));
    let prefix = line.text[start_byte..caret_byte].to_string();
    let word = Word { range: start..end, caret, prefix, line: at - first, start: start_byte };
    (lines, word)
}

impl Word {
    /// Turns the candidates that start with the prefix into ranked completions.
    ///
    /// The case of the prefix does not matter. The word itself is left out, and so is each later copy of a name.
    pub(crate) fn offer(&self, candidates: Vec<Candidate>) -> Vec<Completion> {
        let prefix = self.prefix.to_lowercase();
        let is_typed_word = |c: &Candidate| {
            c.at == Some(self.range.start) && c.name.chars().count() == self.range.len()
        };
        let mut best: HashMap<String, (u8, usize, CompletionKind)> = HashMap::new();
        for candidate in candidates {
            if is_typed_word(&candidate) || !candidate.name.to_lowercase().starts_with(&prefix) {
                continue;
            }
            let distance = candidate.at.map_or(usize::MAX, |at| at.abs_diff(self.caret));
            let order = (candidate.rank, distance, candidate.kind);
            let entry = best.entry(candidate.name).or_insert(order);
            if (order.0, order.1) < (entry.0, entry.1) {
                *entry = order;
            }
        }
        let mut found: Vec<_> = best.into_iter().collect();
        found.sort_by(|a, b| (a.1.0, a.1.1, &a.0).cmp(&(b.1.0, b.1.1, &b.0)));
        let item = |(name, (_, _, kind)): (String, (u8, usize, CompletionKind))| Completion {
            kind: Some(kind),
            label: name.clone(),
            filter: name.clone(),
            insert: name,
            ..Completion::default()
        };
        found.into_iter().map(item).collect()
    }
}

/// Whether `name` is a word worth offering.
pub(crate) fn is_word(name: &str) -> bool {
    name.chars().nth(1).is_some() && !name.starts_with(|c: char| c.is_ascii_digit())
}

/// Whether a run of `token` is text that is not code.
pub(crate) fn is_literal(token: Token) -> bool {
    matches!(token, Token::String | Token::Docstring | Token::Comment | Token::Number)
}

/// Collects the words near the caret that start like the word at it.
///
/// Where `lang` lexes the text as code, a word in a string is offered the words of strings. Any other word is
/// offered the words of the code, without those of its comments, strings and numbers. Nothing is offered for a word
/// that follows a string, such as the `d` in `"2"d`.
pub(crate) fn words(lang: Option<Lang>, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(lang, text, caret, "");
    let here = &lines[word.line];
    if here.follows_string(word.start) {
        return Vec::new();
    }
    let in_string = here.run_at(word.start).is_some_and(|(_, token)| token == Token::String);
    let mut candidates = Vec::new();
    for line in &lines {
        let literals: Vec<_> = line.tokens.iter().filter(|(_, token)| is_literal(*token)).collect();
        for (bytes, name) in line.names(0..line.text.len(), "") {
            let inside = |(range, _): &&(Range<usize>, Token)| {
                range.start <= bytes.start && bytes.end <= range.end
            };
            let run = literals.iter().copied().find(inside).map(|(_, token)| *token);
            let offered = if in_string { run == Some(Token::String) } else { run.is_none() };
            if is_word(name) && offered {
                let at = Some(line.char(bytes.start));
                candidates.push(Candidate {
                    rank: 0,
                    at,
                    name: name.to_string(),
                    kind: CompletionKind::Word,
                });
            }
        }
    }
    word.offer(candidates)
}

/// Lists the labels that `offer` gives for `text`.
#[cfg(test)]
pub(crate) fn offered(offer: fn(&str, &Rope, usize) -> Vec<Completion>, text: &str) -> Vec<String> {
    let caret = text.chars().position(|c| c == '‸').expect("a caret");
    let rope = Rope::from_str(&text.replace('‸', ""));
    offer("", &rope, caret).into_iter().map(|c| c.label).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(lang: Option<Lang>, text: &str, caret: usize) -> Vec<String> {
        words(lang, &Rope::from_str(text), caret).into_iter().map(|c| c.label).collect()
    }

    #[test]
    fn words_start_with_the_typed_part_of_the_word() {
        assert_eq!(labels(None, "read and drop\nd", 15), ["drop"]);
    }

    #[test]
    fn code_offers_no_words_of_its_comments_or_strings() {
        let text = "# reads a draft\nname = \"dry\"\ndepth = 2\nd";
        let caret = text.chars().count();
        assert_eq!(labels(Some(Lang::Toml), text, caret), ["depth"]);
    }

    #[test]
    fn a_word_after_a_string_offers_nothing() {
        let text = "depth = 2\nurl = \"2\"d";
        let caret = text.chars().count();
        assert!(labels(Some(Lang::Toml), text, caret).is_empty());
    }

    #[test]
    fn a_word_in_a_string_offers_the_words_of_strings() {
        let text = "a = \"draft\"\ndepth = 1\nb = \"d";
        let caret = text.chars().count();
        assert_eq!(labels(Some(Lang::Python), text, caret), ["draft"]);
    }

    #[test]
    fn plain_text_offers_the_words_of_every_line() {
        let text = "# reads a draft\nname = \"dry\"\nd";
        let caret = text.chars().count();
        assert_eq!(labels(None, text, caret), ["dry", "draft"]);
    }
}
