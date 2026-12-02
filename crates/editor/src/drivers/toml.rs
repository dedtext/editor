//! The completions of a TOML file.

use std::collections::HashSet;

use lex::{Carried, Lang, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use crate::filetype::Completer;
use crate::filetype::complete::{Candidate, Line, is_word, lex_lines};

pub(crate) static COMPLETER: Completer = Completer { name_chars: NAME_CHARS, strings: true, offer };

/// The chars of a dotted key and of a table's name besides those of a name, such as in `workspace.dependencies`.
const NAME_CHARS: &str = "-.";

/// The role of a word in the file.
#[derive(PartialEq)]
enum Role {
    /// The name of a table, between the brackets of its header.
    Table,
    /// A key at the start of a line in the table whose header is on the line `table`.
    Key { table: usize },
    /// A key of an inline table.
    InlineKey,
    /// A word inside a string.
    Value { key: Option<String> },
    /// A value outside a string, such as `true`.
    Bare,
}

/// A name of the file and the place where it was found.
struct Found {
    at: usize,
    name: String,
    role: Role,
    /// The name of the table where it was found.
    table: Option<String>,
}

fn offer(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(Some(Lang::Toml), text, caret, NAME_CHARS);
    let mut found = Vec::new();
    let (mut table, mut key): (Option<(usize, String)>, Option<String>) = (None, None);
    let mut at_caret = None;
    for (index, line) in lines.iter().enumerate() {
        if index == word.line {
            at_caret = caret_role(line, word.start, &table, &key);
        }
        scan(line, index, &mut table, &mut key, &mut found);
    }
    let Some((caret_role, caret_table)) = at_caret else { return Vec::new() };
    // A key that the caret's own table has already would repeat it.
    let taken: HashSet<&str> = found
        .iter()
        .filter(|f| matches!(&caret_role, Role::Key { .. }) && f.role == caret_role)
        .map(|f| f.name.as_str())
        .collect();
    let rank = |found: &Found| -> Option<u8> {
        match (&caret_role, &found.role) {
            (Role::Table, Role::Table) => Some(0),
            (Role::Key { .. }, Role::Key { .. }) if taken.contains(found.name.as_str()) => None,
            (Role::Key { .. }, Role::Key { .. }) => {
                Some(if found.table == caret_table { 0 } else { 1 })
            }
            (Role::Key { .. }, Role::InlineKey) | (Role::InlineKey, Role::Key { .. }) => Some(2),
            (Role::InlineKey, Role::InlineKey) => Some(0),
            (Role::Value { key }, Role::Value { key: other }) => {
                Some(if key == other { 0 } else { 1 })
            }
            _ => None,
        }
    };
    let kind = match caret_role {
        Role::Table => CompletionKind::Module,
        Role::Key { .. } | Role::InlineKey => CompletionKind::Field,
        Role::Value { .. } | Role::Bare => CompletionKind::Word,
    };
    let mut candidates: Vec<Candidate> = found
        .iter()
        .filter_map(|f| {
            Some(Candidate { rank: rank(f)?, at: Some(f.at), name: f.name.clone(), kind })
        })
        .collect();
    if caret_role == Role::Bare {
        candidates.extend(
            ["true", "false"].map(|name| Candidate::builtin(0, name, CompletionKind::Keyword)),
        );
    }
    word.offer(candidates)
}

/// Works out the role of the word at `start` and the name of its table.
///
/// It is none in a comment and after a string, where no name goes.
fn caret_role(
    line: &Line,
    start: usize,
    table: &Option<(usize, String)>,
    key: &Option<String>,
) -> Option<(Role, Option<String>)> {
    let caret_table = table.as_ref().map(|(_, name)| name.clone());
    let run = line.run_at(start).map(|(_, token)| token);
    if run == Some(Token::Comment) || line.follows_string(start) {
        return None;
    }
    if header(line).is_some_and(|inner| inner.start <= start && start <= inner.end) {
        return Some((Role::Table, None));
    }
    if run == Some(Token::String) {
        let mut keys = keys(line).into_iter().filter(|(range, _)| range.end <= start);
        let key = keys.next_back().map(|(_, name)| name.to_string()).or_else(|| key.clone());
        return Some((Role::Value { key }, caret_table));
    }
    let in_array = matches!(line.starts, Carried::TomlArray { .. });
    let role = match line.before(start).map(|(_, c)| c) {
        None if in_array => Role::Bare,
        None => Role::Key { table: table.as_ref().map_or(usize::MAX, |(line, _)| *line) },
        Some('{') => Role::InlineKey,
        Some(',') if inline(line, start) => Role::InlineKey,
        Some(',' | '=' | '[') => Role::Bare,
        _ => return None,
    };
    Some((role, caret_table))
}

/// Adds the names of `line` to `found`, and follows the table and the last key that the line names.
fn scan(
    line: &Line,
    index: usize,
    table: &mut Option<(usize, String)>,
    key: &mut Option<String>,
    found: &mut Vec<Found>,
) {
    let in_array = matches!(line.starts, Carried::TomlArray { .. } | Carried::TomlLong { .. });
    if !in_array && let Some(inner) = header(line) {
        for (range, name) in line.names(inner, NAME_CHARS) {
            let at = line.char(range.start);
            found.push(Found { at, name: name.to_string(), role: Role::Table, table: None });
        }
        let name = line.names(header(line).unwrap_or_default(), NAME_CHARS);
        *table = name.first().map(|(_, name)| (index, name.to_string()));
        *key = None;
        return;
    }
    let table_name = table.as_ref().map(|(_, name)| name.clone());
    let keys = keys(line);
    for (range, name) in &keys {
        let at = line.char(range.start);
        let role = match line.before(range.start) {
            None if !in_array => {
                Role::Key { table: table.as_ref().map_or(usize::MAX, |(line, _)| *line) }
            }
            _ => Role::InlineKey,
        };
        found.push(Found { at, name: name.to_string(), role, table: table_name.clone() });
    }
    for (range, token) in &line.tokens {
        if *token != Token::String {
            continue;
        }
        let owner = keys.iter().rfind(|(key, _)| key.end <= range.start);
        let owner = owner.map(|(_, name)| name.to_string()).or_else(|| key.clone());
        for (bytes, name) in line.names(range.clone(), NAME_CHARS) {
            if is_word(name) {
                let at = line.char(bytes.start);
                let role = Role::Value { key: owner.clone() };
                found.push(Found { at, name: name.to_string(), role, table: table_name.clone() });
            }
        }
    }
    if let Some((_, name)) = keys.first().filter(|_| !in_array) {
        *key = Some(name.to_string());
    }
}

/// The bytes between the brackets of the line's header, such as `[workspace]` or `[[bin]]`.
fn header(line: &Line) -> Option<std::ops::Range<usize>> {
    let trimmed = line.text.trim_start();
    if !trimmed.starts_with('[') {
        return None;
    }
    let open = line.text.len() - trimmed.len() + trimmed.chars().take_while(|c| *c == '[').count();
    let close = line.text[open..].find(']').map_or(line.text.len(), |k| open + k);
    Some(open..close)
}

/// Lists the keys of the line.
fn keys(line: &Line) -> Vec<(std::ops::Range<usize>, &str)> {
    let outside = |range: &std::ops::Range<usize>| {
        !line.tokens.iter().any(|(run, token)| {
            matches!(token, Token::String | Token::Comment)
                && run.start <= range.start
                && range.end <= run.end
        })
    };
    let names =
        line.names(0..line.text.len(), NAME_CHARS).into_iter().filter(|(range, _)| outside(range));
    names.filter(|(range, _)| line.after(range.end).is_some_and(|(_, c)| c == '=')).collect()
}

/// Whether the byte `at` is inside an inline table.
fn inline(line: &Line, at: usize) -> bool {
    let strings: Vec<_> = line.tokens.iter().filter(|(_, token)| *token == Token::String).collect();
    let mut depth: Vec<char> = Vec::new();
    for (k, c) in line.text[..at].char_indices() {
        if strings.iter().any(|(range, _)| range.contains(&k)) {
            continue;
        }
        match c {
            '{' | '[' => depth.push(c),
            '}' | ']' => _ = depth.pop(),
            _ => {}
        }
    }
    depth.last() == Some(&'{')
}

#[cfg(test)]
mod tests {
    use crate::filetype::complete::offered;

    fn labels(text: &str) -> Vec<String> {
        offered(super::offer, text)
    }

    #[test]
    fn a_header_offers_the_names_of_other_tables() {
        let text = "[workspace]\nmembers = []\n[workspace.dependencies]\nserde = \"1\"\n[w‸]";
        assert_eq!(labels(text), ["workspace.dependencies", "workspace"]);
    }

    #[test]
    fn a_key_offers_keys_of_tables_of_the_same_name_but_not_its_own_tables_keys() {
        let text = "[[bin]]\nname = \"a\"\npath = \"a.rs\"\n[[bin]]\nname = \"b\"\nnote = 1\n‸";
        assert!(labels(&text.replace('‸', "n‸")).is_empty());
        assert_eq!(labels(&text.replace('‸', "p‸")), ["path"]);
    }

    #[test]
    fn a_string_offers_the_values_of_the_same_key_first() {
        let text = "edition = \"2021\"\nname = \"dry\"\n[dependencies]\nserde = { features = [\"derive\"] }\nx = { features = [\"d‸\"] }";
        assert_eq!(labels(text), ["derive", "dry"]);
    }

    #[test]
    fn an_inline_table_offers_the_keys_of_inline_tables() {
        let text = "[dependencies]\nserde = { version = \"1\", default-features = false }\nvery = 1\nx = { version = \"1\", d‸ }";
        assert_eq!(labels(text), ["default-features"]);
        let text = "[dependencies]\nserde = { version = \"1\" }\nvery = 1\nx = { v‸ }";
        assert_eq!(labels(text), ["version", "very"]);
    }

    #[test]
    fn a_bare_value_offers_true_and_false_and_a_comment_or_a_word_after_a_string_offers_nothing() {
        assert_eq!(labels("on = t‸"), ["true"]);
        assert!(labels("depth = 2\nurl = \"2\"d‸").is_empty());
        assert!(labels("depth = 2\n# d‸").is_empty());
    }
}
