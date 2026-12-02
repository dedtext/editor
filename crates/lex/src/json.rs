//! JSON and JSONC

use crate::{Carried, Lexer, Token};

/// The block comment that a line of JSON leaves open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State;

impl Lexer<'_> {
    pub(crate) fn json(&mut self, carried: Carried) -> Carried {
        if carried == Carried::Json(State) && !self.closes(0, b"*/", Token::Comment) {
            return carried;
        }
        let text = self.text;
        while let Some(&b) = text.get(self.at) {
            let from = self.at;
            match b {
                b'"' => {
                    self.at += 1;
                    self.json_string();
                    let key = text.get(self.at..).is_some_and(|rest| {
                        rest.iter().find(|&&b| b != b' ' && b != b'\t') == Some(&b':')
                    });
                    self.push(from, if key { Token::Key } else { Token::String });
                }
                b'-' | b'0'..=b'9' => {
                    self.at += 1;
                    while text.get(self.at).is_some_and(|&b| {
                        b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')
                    }) {
                        self.at += 1;
                    }
                    self.push(from, Token::Number);
                }
                b'a'..=b'z' | b'A'..=b'Z' => {
                    while text.get(self.at).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        self.at += 1;
                    }
                    if matches!(text.get(from..self.at), Some(b"true" | b"false" | b"null")) {
                        self.push(from, Token::Keyword);
                    }
                }
                b'/' if self.peek(1) == Some(b'/') => {
                    self.at = text.len();
                    self.push(from, Token::Comment);
                }
                b'/' if self.peek(1) == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        return Carried::Json(State);
                    }
                }
                // Every other byte is punctuation, space or a byte of a char that is not ASCII, none of which is
                // colored. A token only starts and ends at an ASCII byte, so each stays on a char boundary.
                _ => self.at += 1,
            }
        }
        Carried::Code
    }

    /// Reads a string's text and its closing quote.
    fn json_string(&mut self) {
        let text = self.text;
        while let Some(&b) = text.get(self.at) {
            self.at += 1;
            match b {
                b'"' => return,
                // The escaped byte is skipped whole, and a byte of a char that is not ASCII never ends the string.
                b'\\' => self.at = (self.at + 1).min(text.len()),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Json)]

        fn keys_strings_numbers_and_literals_are_each_colored() {
            r#"{"id": -12.5e+3, "ok": true, "tags": ["a", null, false, 0]}"# => [
                Key(r#""id""#), Number("-12.5e+3"), Key(r#""ok""#), Keyword("true"), Key(r#""tags""#), String(r#""a""#),
                Keyword("null"), Keyword("false"), Number("0"),
            ],
        }

        fn a_string_is_a_key_only_where_a_colon_follows_it_on_the_same_line() {
            r#""key"  :"value""# => [Key(r#""key""#), String(r#""value""#)],
            r#""value""# => [String(r#""value""#)],
            r#""a", "b""# => [String(r#""a""#), String(r#""b""#)],
        }

        fn an_escaped_quote_or_backslash_stays_inside_its_string() {
            r#"["say \"hi\"", "c:\\", 1]"# => [String(r#""say \"hi\"""#), String(r#""c:\\""#), Number("1")],
        }

        fn a_word_other_than_a_literal_is_plain() {
            "[truth, nullable, NaN, null]" => [Keyword("null").at(23)],
        }

        fn line_and_block_comments_are_colored() {
            r#"/* a */ "x": 1 // rest"# => [Comment("/* a */"), Key(r#""x""#), Number("1"), Comment("// rest")],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            r#""a": 1, /* open"# => ([Key(r#""a""#), Number("1"), Comment("/* open")], Json(State)),
            r#"still "x": 2"# => ([Comment(r#"still "x": 2"#)], Json(State)),
            "" => ([], Json(State)),
            r#"done */ "b": 3"# => [Comment("done */"), Key(r#""b""#), Number("3")],
        }

        fn an_unterminated_string_ends_with_its_line() {
            r#"["open \"# => [String(r#""open \"#)],
        }

        fn text_that_is_not_ascii_keeps_its_runs_on_char_boundaries() {
            r#"{"ключ": "値 ☕", "ü": 1} ¶ /* é"# => (
                [Key(r#""ключ""#), String(r#""値 ☕""#), Key(r#""ü""#), Number("1"), Comment("/* é")],
                Json(State),
            ),
        }

        fn an_empty_line_has_no_runs_and_carries_nothing() {
            "" => [],
        }
    }
}
