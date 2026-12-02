//! The completions of a YAML file.

use std::ops::Range;

use lex::{Lang, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use crate::filetype::Completer;
use crate::filetype::complete::{Candidate, Line, is_word, lex_lines};

pub(crate) static COMPLETER: Completer = Completer { name_chars: NAME_CHARS, strings: true, offer };

/// The chars of a key or a value besides those of a name, such as in `runs-on` or `actions/checkout@v4`.
const NAME_CHARS: &str = "-./@";

/// The role of a word in the file.
#[derive(Clone, PartialEq)]
enum Role {
    /// A key of the mapping that is the value of `parent`.
    Key { parent: Option<String>, item: bool },
    /// A word of a value of `key`.
    Value { key: Option<String> },
    /// An anchor's name.
    Anchor,
}

/// A key that owns the lines indented past its column.
struct Owner {
    column: usize,
    key: String,
}

/// The state of a walk through the lines near the caret.
#[derive(Default)]
struct Walk {
    owners: Vec<Owner>,
    /// The column of the key whose block scalar runs on the lines indented past it.
    block: Option<usize>,
    found: Vec<(usize, String, Role)>,
}

fn offer(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(Some(Lang::Yaml), text, caret, NAME_CHARS);
    let mut walk = Walk::default();
    let mut caret_role = None;
    for (index, line) in lines.iter().enumerate() {
        if index == word.line {
            caret_role = walk.caret_role(line, word.start);
        }
        walk.line(line);
    }
    let Some(caret_role) = caret_role else { return Vec::new() };
    let rank = |role: &Role| -> Option<u8> {
        match (&caret_role, role) {
            (Role::Key { parent, .. }, Role::Key { parent: other, .. }) => {
                Some(if parent == other { 0 } else { 2 })
            }
            (Role::Key { parent, item: true }, Role::Value { key }) if parent == key => Some(1),
            (Role::Value { key }, Role::Value { key: other }) => Some(u8::from(key != other)),
            (Role::Anchor, Role::Anchor) => Some(0),
            _ => None,
        }
    };
    let kind = |role: &Role| match role {
        Role::Key { .. } => CompletionKind::Field,
        Role::Value { .. } => CompletionKind::Word,
        Role::Anchor => CompletionKind::Variable,
    };
    let candidates = walk.found.iter().filter_map(|(at, name, role)| {
        Some(Candidate { rank: rank(role)?, at: Some(*at), name: name.clone(), kind: kind(role) })
    });
    let mut candidates: Vec<Candidate> = candidates.collect();
    if matches!(caret_role, Role::Value { .. }) {
        let keywords = ["true", "false", "null"]
            .map(|name| Candidate::builtin(2, name, CompletionKind::Keyword));
        candidates.extend(keywords);
    }
    word.offer(candidates)
}

/// The column after the line's indent and the `- ` of each list that its items open.
fn item_column(text: &str) -> usize {
    let mut at = text.len() - text.trim_start_matches(' ').len();
    while text[at..].starts_with("- ") || &text[at..] == "-" {
        at += 1;
        at += text[at..].len() - text[at..].trim_start_matches(' ').len();
    }
    at
}

/// Reads a key that starts the line.
fn line_key(line: &Line) -> Option<(Range<usize>, &str)> {
    let column = item_column(&line.text);
    let (range, _) =
        line.tokens.iter().find(|(range, token)| *token == Token::Key && range.start == column)?;
    Some((range.clone(), super::unquoted(&line.text[range.clone()])))
}

impl Walk {
    /// Whether the line is part of a block scalar.
    fn in_block(&mut self, line: &Line) -> bool {
        let indent = line.text.len() - line.text.trim_start_matches(' ').len();
        match self.block {
            Some(column) if line.text.trim().is_empty() || indent > column => true,
            _ => {
                self.block = None;
                false
            }
        }
    }

    /// Looks up the innermost key whose mapping contains the lines indented past `column`.
    fn owner(&self, column: usize) -> Option<String> {
        self.owners.iter().rev().find(|owner| owner.column < column).map(|owner| owner.key.clone())
    }

    /// Works out the role of the word at the caret.
    fn caret_role(&mut self, line: &Line, start: usize) -> Option<Role> {
        let block = self.block;
        let in_block = self.in_block(line);
        self.block = block;
        let run = line.run_at(start).map(|(_, token)| token);
        if in_block || run == Some(Token::Comment) || line.follows_string(start) {
            return None;
        }
        let prefix = &line.text[..start];
        if prefix.ends_with('*') {
            return Some(Role::Anchor);
        }
        if prefix.chars().all(|c| c == ' ' || c == '-')
            && (prefix.is_empty() || prefix.ends_with(' '))
        {
            return Some(Role::Key { parent: self.owner(start), item: prefix.contains('-') });
        }
        let leading_key =
            line_key(line).filter(|(range, _)| range.end <= start).map(|(_, key)| key.to_string());
        match line.before(start).map(|(_, c)| c) {
            Some(',' | '{') => Some(Role::Key { parent: leading_key, item: false }),
            Some('[') => Some(Role::Value { key: leading_key }),
            _ => {
                let key = line
                    .tokens
                    .iter()
                    .rfind(|(range, token)| *token == Token::Key && range.end <= start)
                    .map(|(range, _)| super::unquoted(&line.text[range.clone()]).to_string());
                let colon = key.is_some() && line.text[..start].contains(':');
                colon.then_some(Role::Value { key })
            }
        }
    }

    /// Adds the names of the line to those found, and follows its keys and block scalars.
    fn line(&mut self, line: &Line) {
        if self.in_block(line) {
            return;
        }
        let column = item_column(&line.text);
        let key = line_key(line);
        let owner = match &key {
            Some((_, name)) => {
                while self.owners.last().is_some_and(|owner| owner.column >= column) {
                    self.owners.pop();
                }
                let parent = self.owners.last().map(|owner| owner.key.clone());
                self.owners.push(Owner { column, key: name.to_string() });
                let at = line.char(column);
                self.found.push((at, name.to_string(), Role::Key { parent, item: false }));
                Some(name.to_string())
            }
            None => self.owner(column),
        };
        for (range, token) in &line.tokens {
            let text = &line.text[range.clone()];
            match token {
                Token::Key if range.start != column => {
                    let role = Role::Key { parent: owner.clone(), item: false };
                    self.found.push((
                        line.char(range.start),
                        super::unquoted(text).to_string(),
                        role,
                    ));
                }
                Token::String | Token::Keyword => {
                    for (bytes, name) in line
                        .names(range.clone(), NAME_CHARS)
                        .into_iter()
                        .filter(|(_, n)| is_word(n))
                    {
                        let role = Role::Value { key: owner.clone() };
                        self.found.push((line.char(bytes.start), name.to_string(), role));
                    }
                }
                Token::Builtin if text.starts_with('&') => {
                    self.found.push((
                        line.char(range.start + 1),
                        text[1..].to_string(),
                        Role::Anchor,
                    ));
                }
                _ => {}
            }
        }
        let value = key.map_or("", |(range, _)| line.text[range.end..].trim_start_matches(':'));
        let value = super::uncommented(value);
        if value.starts_with(['|', '>'])
            && value[1..].chars().all(|c| matches!(c, '-' | '+' | '0'..='9'))
        {
            self.block = Some(column);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::filetype::complete::offered;

    fn labels(text: &str) -> Vec<String> {
        offered(super::offer, text)
    }

    #[test]
    fn a_key_offers_the_keys_of_the_same_parent_first() {
        let text = "jobs:\n  build:\n    runs-on: x\n    steps:\n      - uses: a\n      - run: b\nrelease:\n  rename: 1\njobs2:\n  test:\n    r‸";
        assert_eq!(labels(text), ["rename", "release", "run", "runs-on"]);
        let text = "jobs:\n  build:\n    runs-on: x\n    steps:\n      - uses: a\n      - run: b\n  test:\n    steps:\n      - r‸";
        assert_eq!(labels(text), ["run", "runs-on"]);
    }

    #[test]
    fn a_value_offers_the_values_of_the_same_key_first() {
        let text = "a:\n  runs-on: ubuntu-latest\nb:\n  image: ubuntu\nc:\n  runs-on: u‸";
        assert_eq!(labels(text), ["ubuntu-latest", "ubuntu"]);
    }

    #[test]
    fn a_block_scalar_and_a_comment_offer_nothing() {
        assert!(labels("name: dry\nrun: |\n  echo d‸\n").is_empty());
        assert!(labels("name: dry\n# d‸").is_empty());
    }

    #[test]
    fn an_alias_offers_the_names_of_anchors() {
        assert_eq!(labels("base: &defaults\n  a: 1\nother:\n  <<: *d‸"), ["defaults"]);
    }
}
