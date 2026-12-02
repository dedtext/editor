//! The completions of a JSON file.

use lex::{Lang, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use crate::filetype::Completer;
use crate::filetype::complete::{Candidate, Line, Word, is_word, lex_lines};

pub(crate) static COMPLETER: Completer = Completer { name_chars: NAME_CHARS, strings: true, offer };

/// The chars of a key or a value besides those of a name, such as in `@types/node` or `editor.fontSize`.
const NAME_CHARS: &str = "-./@";

/// The role of a word in the file.
#[derive(Clone, PartialEq)]
enum Role {
    /// A key of the object `object`.
    Key { object: usize, parent: Option<String> },
    /// A word inside a string.
    Value { key: Option<String> },
    /// A value outside a string, such as `true`.
    Bare,
}

/// An object or an array that is open at a point of the walk.
struct Open {
    bracket: char,
    /// The number of the object.
    number: usize,
    /// The key whose value it is.
    key: Option<String>,
}

/// The state of a walk through the lines near the caret.
#[derive(Default)]
struct Walk {
    open: Vec<Open>,
    objects: usize,
    /// The last key, whose value follows a `:`.
    key: Option<String>,
    /// The last char of the structure, or `v` after a value.
    last: Option<char>,
    found: Vec<(usize, String, Role)>,
    /// The role of the word at the caret.
    ///
    /// It is `None` until the walk reaches the caret, and `Some(None)` where nothing completes at the caret.
    caret_role: Option<Option<Role>>,
}

fn offer(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(Some(Lang::Json), text, caret, NAME_CHARS);
    let mut walk = Walk::default();
    for (index, line) in lines.iter().enumerate() {
        walk.line(line, (index == word.line).then_some(word.start));
    }
    let Some(Some(caret_role)) = walk.caret_role.take() else { return Vec::new() };
    candidates(&word, &walk, &caret_role)
}

fn candidates(word: &Word, walk: &Walk, caret_role: &Role) -> Vec<Completion> {
    // A key that the caret's own object has already would repeat it.
    let taken =
        |name: &str| walk.found.iter().any(|(_, other, role)| other == name && role == caret_role);
    let rank = |role: &Role, name: &str| -> Option<u8> {
        match (caret_role, role) {
            (Role::Key { .. }, Role::Key { .. }) if taken(name) => None,
            (Role::Key { parent, .. }, Role::Key { parent: other, .. }) => {
                Some(u8::from(parent != other))
            }
            (Role::Value { key }, Role::Value { key: other }) => Some(u8::from(key != other)),
            _ => None,
        }
    };
    let kind = match caret_role {
        Role::Key { .. } => CompletionKind::Field,
        _ => CompletionKind::Word,
    };
    let candidates = walk.found.iter().filter_map(|(at, name, role)| {
        Some(Candidate { rank: rank(role, name)?, at: Some(*at), name: name.clone(), kind })
    });
    let mut candidates: Vec<Candidate> = candidates.collect();
    if *caret_role == Role::Bare {
        let keywords = ["true", "false", "null"]
            .map(|name| Candidate::builtin(0, name, CompletionKind::Keyword));
        candidates.extend(keywords);
    }
    word.offer(candidates)
}

impl Walk {
    /// Walks the line, and works out the role of the word that starts at the byte `start` where it is the caret's.
    fn line(&mut self, line: &Line, start: Option<usize>) {
        let mut at = 0;
        let mut runs = line.tokens.iter().peekable();
        while at < line.text.len() {
            if let Some(start) = start.filter(|start| self.caret_role.is_none() && *start <= at) {
                self.caret_role = Some(self.bare_role(line, start));
            }
            if let Some((range, token)) = runs.next_if(|(range, _)| range.start <= at) {
                if start.is_some_and(|start| {
                    self.caret_role.is_none()
                        && line.run_at(start).is_some_and(|(run, _)| run == *range)
                }) {
                    self.caret_role = Some(match token {
                        Token::String | Token::Key => Some(self.string_role(*token)),
                        _ => None,
                    });
                }
                self.run(line, range.clone(), *token);
                at = at.max(range.end);
                continue;
            }
            let c = line.text[at..].chars().next().unwrap_or(' ');
            self.punctuation(c);
            at += c.len_utf8();
        }
        if let Some(start) = start.filter(|_| self.caret_role.is_none()) {
            self.caret_role = Some(self.bare_role(line, start));
        }
    }

    /// Works out the role of a string from the structure before it.
    fn string_role(&self, token: Token) -> Role {
        let top = self.open.last();
        let object = top.filter(|open| open.bracket == '{');
        let key_role = || Role::Key {
            object: object.map_or(usize::MAX, |open| open.number),
            parent: object.and_then(|open| open.key.clone()),
        };
        match (token, self.last, top.map(|open| open.bracket)) {
            (Token::Key, _, _) => key_role(),
            (_, Some(':'), _) => Role::Value { key: self.key.clone() },
            (_, _, Some('[')) => Role::Value { key: top.and_then(|open| open.key.clone()) },
            (_, Some('{' | ','), Some('{')) => key_role(),
            _ => Role::Value { key: None },
        }
    }

    /// Works out the role of a word outside a string.
    fn bare_role(&self, line: &Line, start: usize) -> Option<Role> {
        if line.follows_string(start) {
            return None;
        }
        let in_array = self.open.last().is_some_and(|open| open.bracket == '[');
        match self.last {
            Some(':') => Some(Role::Bare),
            Some(',' | '[') if in_array => Some(Role::Bare),
            _ => None,
        }
    }

    fn run(&mut self, line: &Line, range: std::ops::Range<usize>, token: Token) {
        match token {
            Token::Key | Token::String => {
                let role = self.string_role(token);
                for (bytes, name) in line.names(range, NAME_CHARS) {
                    if is_word(name) || matches!(role, Role::Key { .. }) {
                        self.found.push((line.char(bytes.start), name.to_string(), role.clone()));
                    }
                }
                if token == Token::Key {
                    self.key = self.found.last().map(|(_, name, _)| name.clone());
                }
                self.last = Some('v');
            }
            Token::Comment => {}
            _ => self.last = Some('v'),
        }
    }

    fn punctuation(&mut self, c: char) {
        match c {
            '{' | '[' => {
                let key = match self.last {
                    Some(':') => self.key.clone(),
                    _ => self
                        .open
                        .last()
                        .filter(|open| open.bracket == '[')
                        .and_then(|open| open.key.clone()),
                };
                self.objects += 1;
                self.open.push(Open { bracket: c, number: self.objects, key });
                self.last = Some(c);
            }
            '}' | ']' => {
                self.open.pop();
                self.last = Some('v');
            }
            ':' | ',' => self.last = Some(c),
            _ => {}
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
    fn a_key_offers_the_keys_of_objects_with_the_same_parent_but_not_its_own_objects_keys() {
        let text = "{\"a\": {\"name\": 1, \"note\": 2}, \"b\": {\"next\": 1}, \"nope\": 3, \"a\": {\"name\": 2, \"n‸\"}}";
        assert_eq!(labels(text), ["note", "nope", "next"]);
    }

    #[test]
    fn a_value_offers_the_values_of_the_same_key_first() {
        let text =
            "{\"tags\": [\"draft\", \"done\"], \"desc\": \"dry\", \"more\": {\"tags\": [\"d‸\"]}}";
        assert_eq!(labels(text), ["done", "draft", "dry"]);
    }

    #[test]
    fn a_bare_value_offers_keywords_and_nothing_follows_a_string() {
        assert_eq!(labels("{\"on\": t‸}"), ["true"]);
        assert_eq!(labels("[1, n‸]"), ["null"]);
        assert!(labels("{\"desc\": \"dry\", \"x\": \"2\"d‸}").is_empty());
    }
}
