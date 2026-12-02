//! The formats of the editor's own files.
//!
//! Each module has the linter of its format and the completions that the format offers. The settings are JSON with
//! comments, which a [`Report`] reads for a linter and [`location_at`] for a completer. Only a linter reports the
//! problems of a file, since the tables leave out a row that they cannot read.

pub(crate) mod language;
pub(crate) mod play;
pub(crate) mod preferences;
pub(crate) mod server;
pub(crate) mod shortcuts;
pub(crate) mod theme;

use std::ops::Range;

use ropey::Rope;
use serde::de::DeserializeOwned;
use ui::code::{Completion, CompletionKind, Explanation, Related, Severity};

use crate::document::diagnostics::Diagnostic;
use crate::system::jsonc::{self, Location, Member, Node, Shape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldType {
    Text,
    List,
    /// Text or a list of texts.
    Texts,
    Object,
    Flag,
    Anything,
}

impl FieldType {
    fn fits(self, value: &Node, text: &str) -> bool {
        match (self, &value.shape) {
            (FieldType::Anything, _)
            | (FieldType::Text | FieldType::Texts, Shape::Text(_))
            | (FieldType::List | FieldType::Texts, Shape::List(_))
            | (FieldType::Object, Shape::Object(_)) => true,
            (FieldType::Flag, Shape::Other) => matches!(text, "true" | "false"),
            _ => false,
        }
    }

    fn name(self) -> &'static str {
        match self {
            FieldType::Text | FieldType::Texts => "text",
            FieldType::List => "a list",
            FieldType::Object => "an object",
            FieldType::Flag => "`true` or `false`",
            FieldType::Anything => "a value",
        }
    }
}

struct Report {
    text: String,
    found: Vec<Diagnostic>,
}

impl Report {
    /// Adds a problem at the bytes `range`, and returns its message so that the caller can add a hint.
    fn mark(
        &mut self,
        range: Range<usize>,
        severity: Severity,
        headline: String,
    ) -> &mut Explanation {
        let (start, end) = (self.position(range.start), self.position(range.end));
        let why = Explanation { headline, chip: true, ..Explanation::default() };
        self.found.push(Diagnostic { start, end, severity, saved: false, why });
        let last = self.found.len() - 1;
        &mut self.found[last].why
    }

    fn error(&mut self, range: Range<usize>, headline: String) -> &mut Explanation {
        self.mark(range, Severity::Error, headline)
    }

    fn warn(&mut self, range: Range<usize>, headline: String) -> &mut Explanation {
        self.mark(range, Severity::Warning, headline)
    }

    fn position(&self, at: usize) -> (usize, usize) {
        let before = &self.text[..at];
        let start = before.rfind('\n').map_or(0, |k| k + 1);
        (before.matches('\n').count(), before[start..].chars().count())
    }

    /// Links a problem to the byte `at` of the same file, such as the first use of a duplicate key.
    fn relate(&self, path: &str, at: usize, message: String) -> Related {
        let at = self.position(at);
        let label = format!("line {}", at.0 + 1);
        Related { message, replacements: Vec::new(), at: Some((label, path.into(), at)) }
    }

    /// Marks `word` as an unknown `what`, and suggests the nearest of `known`.
    fn unknown<'a>(
        &mut self,
        range: Range<usize>,
        (what, word): (&str, &str),
        known: impl IntoIterator<Item = &'a str>,
    ) {
        let help = nearest(word, known).map(|known| format!("Did you mean `{known}`?"));
        self.error(range, format!("Unknown {what} `{word}`")).help = help;
    }

    /// Marks each member of `object` that is not one of `fields` or has a value of the wrong type.
    fn fields(&mut self, object: &Node, fields: &[(&str, FieldType)]) {
        for member in object.members().unwrap_or_default() {
            match fields.iter().find(|(name, _)| *name == member.key) {
                None => {
                    let known = fields.iter().map(|(name, _)| *name);
                    self.unknown(key_range(member), ("field", &member.key), known);
                }
                Some((name, takes)) => _ = self.check_type(&member.value, name, *takes),
            }
        }
    }

    /// Returns whether `value` has the type that the field `name` takes, and marks a value that does not.
    fn check_type(&mut self, value: &Node, name: &str, takes: FieldType) -> bool {
        let range = value.start..value.end;
        let fits = takes.fits(value, &self.text[range.clone()]);
        if !fits {
            self.error(range, format!("Expected {} after `{name}`", takes.name()));
        }
        fits
    }

    /// Lists the texts of the list `value` of the field `name`, and marks each item that is not text.
    fn texts<'n>(&mut self, value: &'n Node, name: &str) -> Vec<(&'n Node, &'n str)> {
        let mut texts = Vec::new();
        for item in value.items().unwrap_or_default() {
            match item.text() {
                Some(text) => texts.push((item, text)),
                None => {
                    let headline = format!("Expected a list of texts after `{name}`");
                    self.error(item.start..item.end, headline);
                }
            }
        }
        texts
    }
}

/// Lints the lines of a file of the settings by `check`.
///
/// Where `check` finds no error in a text that does not read, the reason of the reader is marked instead.
fn lint_json<T: DeserializeOwned>(
    lines: &[&str],
    check: impl FnOnce(&mut Report, &Node),
) -> Vec<Diagnostic> {
    let mut report = Report { text: lines.join("\n"), found: Vec::new() };
    if let Some(tree) = jsonc::tree(&report.text) {
        check(&mut report, &tree);
    }
    if !report.found.iter().any(Diagnostic::error)
        && let Err(why) = jsonc::parse::<T>(&report.text)
    {
        let line = why.line().saturating_sub(1);
        let start: usize = lines.iter().take(line).map(|line| line.len() + 1).sum();
        // The reader counts the columns by bytes from 1, and from 0 before the first char of a line.
        let mut at = (start + why.column().saturating_sub(1)).min(report.text.len());
        while !report.text.is_char_boundary(at) {
            at -= 1;
        }
        let end = report.text[at..].chars().next().filter(|c| *c != '\n');
        let start = if end.is_none() { report.text[..at].char_indices().last() } else { None };
        let start = start.filter(|(_, c)| *c != '\n').map_or(at, |(start, _)| start);
        let end = at + end.map_or(0, char::len_utf8);
        report.error(start..end, jsonc::headline(&why));
    }
    report.found.sort_by_key(|found| found.start);
    report.found
}

/// Locates a key without its quotes.
fn key_range(member: &Member) -> Range<usize> {
    member.key_start + 1..member.key_end - 1
}

/// Locates a text without its quotes.
fn text_range(value: &Node) -> Range<usize> {
    value.start + 1..value.end - 1
}

/// Searches `known` for the word that a misspelled `word` most likely means.
///
/// The limit is one edit for every three chars, so that a short word does not match at random.
fn nearest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let max_distance = (word.chars().count() / 3).max(1);
    let distances = known.into_iter().map(|known| (distance(word, known), known));
    distances.filter(|(d, _)| *d <= max_distance).min_by_key(|(d, _)| *d).map(|(_, known)| known)
}

/// Counts the edits of one char that turn `a` into `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, cb) in b.iter().enumerate() {
            let next = (diagonal + usize::from(ca != *cb)).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

/// Locates `caret` inside a string of `text`.
fn location_at(text: &Rope, caret: usize) -> Option<Location> {
    jsonc::location_at(&String::from(text), text.char_to_byte(caret))
}

/// Builds a completion that shows `detail` at the right of its row and `doc` in its card.
fn completion(kind: CompletionKind, word: &str, detail: String, doc: &str) -> Completion {
    Completion {
        kind: Some(kind),
        label: word.into(),
        filter: word.into(),
        insert: word.into(),
        detail,
        doc: doc.into(),
        ..Completion::default()
    }
}

/// Builds a plain completion for each of `words`, such as the names of servers.
fn value_completions<'a>(words: impl IntoIterator<Item = &'a str>) -> Vec<Completion> {
    let value = |name: &str| completion(CompletionKind::Constant, name, String::new(), "");
    words.into_iter().map(value).collect()
}

fn field_names(fields: &[(&str, FieldType)]) -> Vec<Completion> {
    let field =
        |(name, _): &(&str, FieldType)| completion(CompletionKind::Field, name, String::new(), "");
    fields.iter().map(field).collect()
}

/// Drops the completions that the object or list around the caret already has.
fn without_siblings(mut offered: Vec<Completion>, others: &[String]) -> Vec<Completion> {
    offered.retain(|completion| !others.contains(&completion.insert));
    offered
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists the line, the marked text and the headline of each problem that `found` has in `text`.
    pub(super) fn marked(text: &str, found: &[Diagnostic]) -> Vec<(usize, String, String)> {
        let lines: Vec<Vec<char>> = text.lines().map(|line| line.chars().collect()).collect();
        let part = |d: &Diagnostic| lines[d.start.0][d.start.1..d.end.1].iter().collect();
        found.iter().map(|d| (d.start.0 + 1, part(d), d.why.headline.clone())).collect()
    }

    #[test]
    fn a_text_that_does_not_read_is_marked_where_the_reader_stopped() {
        let marks = |text: &str| {
            let lines: Vec<&str> = text.lines().collect();
            marked(text, &lint_json::<serde_json::Value>(&lines, |_, _| {}))
        };
        assert_eq!(marks("{\"a\": 1}"), []);
        let comma = marks("{\n  \"a\": 1\n  \"b\": 2\n}");
        assert_eq!(comma, [(3, "\"".into(), "Expected `,` or `}`".into())]);
        assert_eq!(marks("{\"a\": ["), [(1, "[".into(), "Unexpected end of the file".into())]);
    }
}
