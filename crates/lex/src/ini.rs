//! INI and the files that share its form, such as systemd units, desktop entries, Git's config and `.editorconfig`.

use crate::look::Next;
use crate::{Carried, Lexer, Token, quantity, variable};

/// The state that a line carries into the next when a `\` at its end continues its value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State;

/// The words that a value may be whole.
fn constant(word: &str) -> bool {
    words! {word.to_ascii_lowercase().as_str(); "true" "false" "yes" "no" "on" "off" "none" "null"}
}

impl Lexer<'_> {
    pub(crate) fn ini(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let end = self.trim();
        let Some(&first) = text.get(self.at).filter(|_| self.at < end) else {
            return Carried::Code;
        };
        if matches!(first, b'#' | b';') {
            // systemd ignores a comment between continued lines, so the value still goes on after it.
            self.run_to(end, Token::Comment);
            return carried;
        }
        if carried == Carried::Ini(State) {
            return self.ini_value(end);
        }
        if first == b'[' {
            self.ini_section(end);
            return Carried::Code;
        }
        let separator = text[self.at..end].iter().position(|b| matches!(b, b'=' | b':'));
        let Some(separator) = separator.map(|offset| self.at + offset) else {
            // A bare key sets a flag, as `bare` does in Git's config and `skip-networking` does in MySQL's.
            // A line of words is left plain, since a `.conf` file of another form, such as tmux's, writes commands.
            if !text[self.at..end].iter().any(u8::is_ascii_whitespace) {
                self.run_to(end, Token::Key);
            }
            return Carried::Code;
        };
        let key = separator
            - text[..separator].iter().rev().take_while(|b| b.is_ascii_whitespace()).count();
        self.run_to(key, Token::Key);
        self.at = separator;
        self.run_to(separator + 1, Token::Comment);
        self.at += text[self.at..end].iter().take_while(|b| b.is_ascii_whitespace()).count();
        self.ini_value(end)
    }

    /// Colors a `[section]` header ending at `end`.
    fn ini_section(&mut self, end: usize) {
        let text = self.text;
        let from = self.at;
        while self.at < end {
            match text[self.at] {
                b'"' => {
                    self.push(from, Token::Keyword);
                    let quote = self.at;
                    self.at += 1;
                    self.string(b"\"", true);
                    self.push(quote, Token::String);
                    return self.ini_section(end);
                }
                b']' => {
                    self.at += 1;
                    break;
                }
                _ => self.step(),
            }
        }
        self.push(from, Token::Keyword);
    }

    /// Colors a value up to `end` and carries [`State`] where a `\` ends it.
    ///
    /// A value that is a number or a literal constant is colored whole as one. Any other value is plain, because INI has
    /// no other kind of value for it to stand apart from. These parts of it are colored:
    ///
    ///   - a quoted run, such as `"PORT=8080"`, is a string;
    ///   - a word that is a quantity, such as `:80` or `10.0.0.0/8`, is a number, as in nginx and Caddy;
    ///   - a specifier such as `%i` and a variable such as `${HOME}` are defined, as nginx's `$host` and Caddy's
    ///     `{host}` are.
    fn ini_value(&mut self, end: usize) -> Carried {
        let text = self.text;
        let continued = text[..end].ends_with(b"\\");
        let value = &text[self.at..end];
        let number =
            value.first().is_some_and(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.'))
                && value.iter().any(u8::is_ascii_digit)
                && value
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'));
        if number {
            self.run_to(end, Token::Number);
            return Carried::Code;
        }
        if std::str::from_utf8(value).is_ok_and(constant) {
            self.run_to(end, Token::Keyword);
            return Carried::Code;
        }
        let (mut at, mut plain) = (self.at, self.at);
        while at < end {
            let start = at + text[at..end].iter().take_while(|b| b.is_ascii_whitespace()).count();
            at = start + text[start..end].iter().take_while(|b| !b.is_ascii_whitespace()).count();
            if start < at && std::str::from_utf8(&text[start..at]).is_ok_and(quantity) {
                self.ini_string(plain, start);
                self.tokens.push((start..at, Token::Number));
                plain = at;
            }
        }
        self.ini_string(plain, end);
        if continued { Carried::Ini(State) } else { Carried::Code }
    }

    /// Colors the part of a value from `from` up to `end`.
    fn ini_string(&mut self, from: usize, end: usize) {
        let text = self.text;
        let mut at = from;
        while at < end {
            let quote =
                text[at..end].iter().position(|b| *b == b'"').map_or(end, |offset| at + offset);
            self.ini_run(at, quote, None);
            if quote == end {
                break;
            }
            let close = ini_closing(&text[..end], quote + 1);
            self.ini_run(quote, close, Some(Token::String));
            at = close;
        }
        self.at = end;
    }

    /// Colors the substitutions from `from` up to `end`, and the text between them as `gap`.
    fn ini_run(&mut self, from: usize, end: usize, gap: Option<Token>) {
        self.at = end;
        let mut braces = Next::default();
        self.substitutions(from, gap, Token::Defined, None, |rest| match rest {
            [b'%', b, ..] if b.is_ascii_alphabetic() || *b == b'%' => 2,
            _ => variable(
                rest,
                |b| b.is_ascii_alphabetic() || b == b'_',
                |b| b.is_ascii_alphanumeric() || b == b'_',
                &mut braces,
            ),
        });
    }
}

/// Skips to just past the quote that closes a run opened before `at`.
fn ini_closing(text: &[u8], mut at: usize) -> usize {
    while at < text.len() {
        match text[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Ini)]

        fn a_section_header_is_a_keyword_with_its_quoted_subsection_a_string() {
            "[Unit]" => [Keyword("[Unit]")],
            "  [Desktop Entry]  " => [Keyword("[Desktop Entry]")],
            r#"[remote "origin"]"# => [Keyword("[remote "), String(r#""origin""#), Keyword("]")],
        }

        fn a_comment_starts_a_line_with_a_hash_or_a_semicolon() {
            "# note" => [Comment("# note")],
            "  ; note" => [Comment("; note")],
        }

        fn a_hash_after_a_value_is_part_of_the_value() {
            "Exec=a # b" => [Key("Exec"), Comment("=")],
            "Exec=a #1" => [Key("Exec"), Comment("=")],
        }

        fn a_setting_colors_its_key_and_mutes_its_separator_and_leaves_a_bare_value_plain() {
            "Description=Web server" => [Key("Description"), Comment("=")],
            "\turl = x:y" => [Key("url"), Comment("=")],
            "key: value" => [Key("key"), Comment(":")],
            "Name[de]=Netz" => [Key("Name[de]"), Comment("=")],
            "Empty=" => [Key("Empty"), Comment("=")],
        }

        fn a_quoted_run_inside_a_value_is_a_string() {
            r#"Environment="PORT=8080" HOME=/srv/%i"# => [
                Key("Environment"), Comment("="), String(r#""PORT=8080""#), Defined("%i"),
            ],
            r#"a = "x\"y" z "open"# => [Key("a"), Comment("="), String(r#""x\"y""#), String("\"open")],
            r#"a = "${HOME}/x""# => [Key("a"), Comment("="), String("\""), Defined("${HOME}"), String("/x\"")],
        }

        fn a_key_alone_is_a_key() {
            "\tbare" => [Key("bare")],
            "set -g mouse on" => [],
        }

        fn a_value_that_is_a_number_or_a_literal_constant_is_colored_whole() {
            "RestartSec=5s" => [Key("RestartSec"), Comment("="), Number("5s")],
            "Nice=-5" => [Key("Nice"), Comment("="), Number("-5")],
            "Private=Yes" => [Key("Private"), Comment("="), Keyword("Yes")],
            "a=1 2" => [Key("a"), Comment("="), Number("1"), Number("2")],
            "a=-x" => [Key("a"), Comment("=")],
        }

        fn a_specifier_or_a_variable_inside_a_value_is_defined() {
            "Exec=run %i ${HOME}/x $USER_1." => [
                Key("Exec"), Comment("="), Defined("%i"), Defined("${HOME}"), Defined("$USER_1"),
            ],
            "a=100%% ${open" => [Key("a"), Comment("="), Defined("%%")],
        }

        fn a_backslash_at_the_end_continues_the_value_past_a_comment() {
            r"ExecStart=/bin/a \" => ([Key("ExecStart"), Comment("=")], Ini(State)),
            "  # note" => ([Comment("# note")], Ini(State)),
            r#"  --flag="x""# => [String(r#""x""#)],
        }

        fn a_blank_line_ends_a_continued_value() {
            r"ExecStart=/bin/a \" => ([Key("ExecStart"), Comment("=")], Ini(State)),
            "   " => [],
        }

        fn a_quantity_inside_a_value_is_a_number_as_in_nginx() {
            "ListenStream=:80" => [Key("ListenStream"), Comment("="), Number(":80")],
            "IPAddressAllow=10.0.0.0/8 localhost ${NET}" => [
                Key("IPAddressAllow"), Comment("="), Number("10.0.0.0/8"), Defined("${NET}"),
            ],
        }
    }
}
