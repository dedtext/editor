//! nginx's configuration.

use crate::look::Next;
use crate::{Carried, Lexer, Token, name_byte, quantity, variable};

/// The state that a line of nginx carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside a directive's arguments, so the next word is not a directive's name.
    Arguments,
    /// Inside an argument quoted by `quote`.
    Quoted { quote: u8 },
    /// Inside the Lua of a block such as `content_by_lua_block`.
    Lua { depth: u32 },
}

impl<'t> Lexer<'t> {
    pub(crate) fn nginx(&mut self, carried: Carried) -> Carried {
        let mut arguments = false;
        match carried {
            Carried::Nginx(State::Quoted { quote }) => {
                if !self.nginx_string(0, quote) {
                    return carried;
                }
                arguments = true;
            }
            Carried::Nginx(State::Lua { depth }) => match self.nginx_lua(depth) {
                0 => {}
                depth => return Carried::Nginx(State::Lua { depth }),
            },
            Carried::Nginx(State::Arguments) => arguments = true,
            _ => {}
        }
        // The directive whose arguments are being read, which is empty where it began on an earlier line.
        let mut directive = "";
        // Whether the last argument was a regex operator, so that the next is a regex.
        let mut regex = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' => self.at += 1,
                // A `#` here starts a word, which is where a comment may start.
                b'#' => {
                    self.color_rest(from, Token::Comment);
                }
                b';' | b'}' => {
                    self.at += 1;
                    arguments = false;
                }
                b'{' => {
                    self.at += 1;
                    arguments = false;
                    if directive.ends_with("_by_lua_block") {
                        match self.nginx_lua(1) {
                            0 => {}
                            depth => return Carried::Nginx(State::Lua { depth }),
                        }
                    }
                }
                b'(' | b')' if directive == "if" => self.at += 1,
                b'"' | b'\'' => {
                    self.at += 1;
                    let closed = if regex {
                        let closed = self.string(&[b], true);
                        self.push(from, Token::String);
                        closed
                    } else {
                        self.nginx_string(from, b)
                    };
                    if !closed {
                        return Carried::Nginx(State::Quoted { quote: b });
                    }
                    arguments = true;
                    regex = false;
                }
                _ => {
                    let word = self.nginx_word(directive == "if");
                    if !arguments {
                        self.push(from, Token::Keyword);
                        directive = word;
                        arguments = true;
                        continue;
                    }
                    let was_regex = std::mem::replace(&mut regex, false);
                    if operator(word) || (directive == "if" && test(word)) {
                        regex = word.contains('~');
                        self.push(from, Token::Operator);
                    } else if was_regex || directive == "location" {
                        self.push(from, Token::String);
                    } else if matches!(word, "on" | "off") {
                        self.push(from, Token::Keyword);
                    } else if quantity(word) {
                        self.push(from, Token::Number);
                    } else {
                        self.nginx_variables(from, None);
                    }
                }
            }
        }
        if arguments { Carried::Nginx(State::Arguments) } else { Carried::Code }
    }

    /// Reads an argument that is not quoted.
    ///
    /// A `{` after a `$` opens the name of a variable, as in `${host}`, and does not end the word.
    fn nginx_word(&mut self, parens: bool) -> &'t str {
        let from = self.at;
        while let Some(b) = self.peek(0) {
            match b {
                b'$' if self.peek(1) == Some(b'{') => {
                    while self.peek(0).is_some_and(|b| b != b'}') {
                        self.at += 1;
                    }
                    if self.peek(0).is_some() {
                        self.at += 1;
                    }
                }
                b' ' | b'\t' | b'\r' | b';' | b'{' | b'}' => break,
                b'(' | b')' if parens => break,
                _ => self.step(),
            }
        }
        let text: &'t [u8] = self.text;
        std::str::from_utf8(&text[from..self.at]).unwrap_or_default()
    }

    /// Reads a string to its closing `quote`.
    fn nginx_string(&mut self, from: usize, quote: u8) -> bool {
        let closed = self.string(&[quote], true);
        self.nginx_variables(from, Some(Token::String));
        closed
    }

    /// Colors the variables from `from` to the cursor as defined names.
    ///
    /// A variable is a `$` before a name or a number, as in `$host` or `$1`, or a name in braces, as in `${host}`.
    fn nginx_variables(&mut self, from: usize, token: Option<Token>) {
        let mut braces = Next::default();
        self.substitutions(from, token, Token::Defined, None, |rest| {
            variable(rest, name_byte, name_byte, &mut braces)
        });
    }

    /// Lexes Lua inside `depth` braces to the brace that closes the last, and returns the depth left open.
    fn nginx_lua(&mut self, mut depth: u32) -> u32 {
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'-' if self.peek(1) == Some(b'-') => {
                    self.color_rest(from, Token::Comment);
                }
                b'"' | b'\'' => {
                    self.at += 1;
                    self.string(&[b], true);
                    self.push(from, Token::String);
                }
                b'{' => {
                    self.at += 1;
                    depth = depth.saturating_add(1);
                }
                b'}' => {
                    self.at += 1;
                    depth -= 1;
                    if depth == 0 {
                        return 0;
                    }
                }
                b if b.is_ascii_digit() => {
                    self.number(b"");
                    self.push(from, Token::Number);
                }
                b if name_byte(b) => {
                    if crate::lua::keyword(self.word()) {
                        self.push(from, Token::Keyword);
                    }
                }
                _ => self.step(),
            }
        }
        depth
    }
}

/// Whether `word` compares or matches.
fn operator(word: &str) -> bool {
    matches!(word, "=" | "!=" | "~" | "~*" | "!~" | "!~*" | "^~")
}

/// Whether `word` tests a file inside an `if`.
fn test(word: &str) -> bool {
    matches!(word.strip_prefix('!').unwrap_or(word), "-f" | "-d" | "-e" | "-x")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Nginx)]

        fn a_directives_name_is_a_keyword_and_its_quantities_are_numbers() {
            "worker_connections 1024; keepalive_timeout 65s;" => [
                Keyword("worker_connections"), Number("1024"), Keyword("keepalive_timeout"), Number("65s"),
            ],
            "server 127.0.0.1:8080 weight=5;" => [Keyword("server"), Number("127.0.0.1:8080")],
            "gzip on;" => [Keyword("gzip"), Keyword("on")],
            "http {" => [Keyword("http")],
        }

        fn variables_are_colored_in_words_and_in_strings() {
            "return 301 https://$host$request_uri;" => [
                Keyword("return"), Number("301"), Defined("$host"), Defined("$request_uri"),
            ],
            r#"add_header X "a ${b}c $1";"# => [
                Keyword("add_header"), String("\"a "), Defined("${b}"), String("c "), Defined("$1"), String("\""),
            ],
            "set $x ${a}b;" => [Keyword("set"), Defined("$x"), Defined("${a}")],
        }

        fn a_locations_modifier_is_an_operator_and_its_route_a_string() {
            r"location ~* \.(png|jpg)$ {" => [Keyword("location"), Operator("~*"), String(r"\.(png|jpg)$")],
            "location /api/ {" => [Keyword("location"), String("/api/")],
        }

        fn an_if_splits_its_parentheses_and_colors_its_tests() {
            "if ($request_method = OPTIONS) {" => [Keyword("if"), Defined("$request_method"), Operator("=")],
            r#"if ($http_user_agent ~ "bot") {"# => [
                Keyword("if"), Defined("$http_user_agent"), Operator("~"), String(r#""bot""#),
            ],
            "if (!-f $file) {" => [Keyword("if"), Operator("!-f"), Defined("$file")],
        }

        fn a_comment_starts_only_at_a_word() {
            "root /a#b; # c" => [Keyword("root"), Comment("# c")],
        }

        fn a_directive_that_runs_onto_the_next_line_carries_its_arguments() {
            "log_format main '$a'" => (
                [Keyword("log_format"), String("'"), Defined("$a"), String("'")],
                Nginx(State::Arguments),
            ),
            "    '$b';" => [String("'"), Defined("$b"), String("'")],
        }

        fn a_quoted_argument_carries_its_quote_across_lines() {
            "return 200 \"a" => (
                [Keyword("return"), Number("200"), String("\"a")],
                Nginx(State::Quoted { quote: b'"' }),
            ),
            "b\"; gzip off;" => [String("b\""), Keyword("gzip"), Keyword("off")],
        }

        fn a_lua_block_is_lexed_as_lua_to_its_closing_brace() {
            "content_by_lua_block {" => ([Keyword("content_by_lua_block")], Nginx(State::Lua { depth: 1 })),
            r#"local t = { "}" } -- x"# => (
                [Keyword("local"), String(r#""}""#), Comment("-- x")],
                Nginx(State::Lua { depth: 1 }),
            ),
            "} gzip on;" => [Keyword("gzip"), Keyword("on")],
        }
    }
}
