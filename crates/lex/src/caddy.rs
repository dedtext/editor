use crate::look::Next;
use crate::{Carried, Lexer, Token, WHITESPACE, quantity, terminator_hash};

/// The state that a line of a Caddyfile carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct State {
    /// The blocks open, which saturates rather than overflows.
    depth: u16,
    /// The string or heredoc left open at the end of the line.
    open: Open,
}

/// The construct that a Caddyfile line leaves open, other than its blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Open {
    Nothing,
    /// A string quoted by `"`, in which a backslash escapes.
    Quoted,
    /// A string quoted by backticks.
    Backtick,
    /// A heredoc whose marker has the hash `terminator`.
    Heredoc {
        terminator: u64,
    },
}

impl State {
    fn carried(self) -> Carried {
        match self {
            State { depth: 0, open: Open::Nothing } => Carried::Code,
            state => Carried::Caddy(state),
        }
    }
}

impl Lexer<'_> {
    pub(crate) fn caddy(&mut self, carried: Carried) -> Carried {
        let mut state = match carried {
            Carried::Caddy(state) => state,
            _ => State { depth: 0, open: Open::Nothing },
        };
        // How the line's first word read, which colors the words after it.
        let mut first = None;
        // How many arguments follow the first word, before the current one.
        let mut nth = 0;
        match state.open {
            Open::Nothing => {}
            // The string that a line continues is an argument, so its words after it are arguments too.
            Open::Quoted | Open::Backtick => {
                if !self.caddy_string(0, state.open == Open::Quoted) {
                    return state.carried();
                }
                state.open = Open::Nothing;
                (first, nth) = (Some(Line::Directive), 1);
            }
            Open::Heredoc { terminator } => {
                if self.heredoc_closes(terminator, WHITESPACE) {
                    state.open = Open::Nothing;
                }
                return state.carried();
            }
        }
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' => {
                    self.at += 1;
                    continue;
                }
                // A `#` here starts a word, which is where a comment may start.
                b'#' => {
                    self.color_rest(from, Token::Comment);
                    break;
                }
                b'"' | b'`' => {
                    self.at += 1;
                    if !self.caddy_string(from, b == b'"') {
                        state.open = if b == b'"' { Open::Quoted } else { Open::Backtick };
                        return state.carried();
                    }
                    if first.replace(first.unwrap_or(Line::Directive)).is_some() {
                        nth += 1;
                    }
                }
                _ => {
                    while self.peek(0).is_some_and(|b| !matches!(b, b' ' | b'\t' | b'\r')) {
                        self.step();
                    }
                    let word = &self.text[from..self.at];
                    match word {
                        b"{" => state.depth = state.depth.saturating_add(1),
                        b"}" => state.depth = state.depth.saturating_sub(1),
                        [b'<', b'<', marker @ ..] if !marker.is_empty() => {
                            self.push(from, Token::String);
                            state.open = Open::Heredoc { terminator: terminator_hash(marker) };
                        }
                        _ => {
                            let token = match first {
                                None => {
                                    let line = Line::new(word, state.depth);
                                    first = Some(line);
                                    line.token()
                                }
                                Some(line) => {
                                    nth += 1;
                                    argument(word, line, nth - 1)
                                }
                            };
                            self.caddy_placeholders(from, token);
                        }
                    }
                }
            }
        }
        state.carried()
    }

    /// Reads a string to its closing quote and returns whether the string closed.
    ///
    /// A string quoted by `"` has escapes and a string quoted by backticks does not. Its placeholders are colored
    /// apart from the string around them.
    fn caddy_string(&mut self, from: usize, quoted: bool) -> bool {
        let closed = if quoted { self.string(b"\"", true) } else { self.string(b"`", false) };
        self.caddy_placeholders(from, Some(Token::String));
        closed
    }

    /// Colors the placeholders from `from` to the cursor and the text between them.
    ///
    /// A placeholder is a `{` closed by a `}` before any space, which a backslash before the `{` escapes.
    fn caddy_placeholders(&mut self, from: usize, token: Option<Token>) {
        let mut ends = Next::default();
        self.substitutions(from, token, Token::Defined, Some(b'\\'), |rest| {
            let [b'{', name @ ..] = rest else { return 0 };
            match ends.find(name, |rest| matches!(rest[0], b'}' | b' ' | b'\t')) {
                Some(close) if close > 0 && name[close] == b'}' => close + 2,
                _ => 0,
            }
        });
    }
}

/// The kind of line that its first word starts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Line {
    /// A line of a site's addresses, outside every block.
    Addresses,
    /// A snippet's definition, as in `(common)`, or a named route's, as in `&(api)`.
    Snippet,
    /// An `import` of a snippet or of a file.
    Import,
    /// A named matcher's definition, as in `@api path /api/*`.
    Matcher,
    /// A directive or a global option.
    Directive,
}

impl Line {
    fn new(word: &[u8], depth: u16) -> Line {
        match word {
            b"import" => Line::Import,
            [b'@', ..] => Line::Matcher,
            [b'(', .., b')'] | [b'&', b'(', .., b')'] => Line::Snippet,
            // A file of one site may leave out its braces, so its directives are outside every block too.
            _ if depth == 0 && address(word) => Line::Addresses,
            _ => Line::Directive,
        }
    }

    /// Chooses the color of the line's first word.
    fn token(self) -> Option<Token> {
        match self {
            Line::Addresses => Some(Token::Module),
            Line::Snippet => Some(Token::Function),
            Line::Import | Line::Directive => Some(Token::Keyword),
            Line::Matcher => Some(Token::Decorator),
        }
    }
}

/// Classifies `word` as the argument after `nth` others on a line of the kind `line`.
fn argument(word: &[u8], line: Line, nth: usize) -> Option<Token> {
    match word {
        _ if line == Line::Addresses => Some(Token::Module),
        _ if line == Line::Import && nth == 0 => Some(Token::Function),
        [b'@', ..] => Some(Token::Decorator),
        // The first argument of a directive may be a path matcher.
        [b'/', ..] | b"*" if nth == 0 && line == Line::Directive => Some(Token::String),
        // A matcher's first argument names what it matches on, such as `path` or `header`.
        _ if nth == 0 && line == Line::Matcher => Some(Token::Keyword),
        b"on" | b"off" | b"true" | b"false" => Some(Token::Keyword),
        _ if std::str::from_utf8(word).is_ok_and(quantity) => Some(Token::Number),
        _ => None,
    }
}

/// Whether `word` looks like a site's address, which has a scheme, a dot, a port, a wildcard or a placeholder.
fn address(word: &[u8]) -> bool {
    word == b"localhost"
        || word.starts_with(b"{")
        || word.contains(&b'.')
        || word.contains(&b':')
        || word.contains(&b'*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;
    use crate::tests::colored_from;
    use crate::{Carried, Lang};

    /// Colors `text` inside one block, such as a site's.
    fn inside(text: &str) -> String {
        colored_from(Lang::Caddy, block(1), text).0
    }

    fn block(depth: u16) -> Carried {
        Carried::Caddy(State { depth, open: Open::Nothing })
    }

    #[test]
    fn placeholders_are_colored_in_words_and_in_strings_inside_a_block() {
        assert_eq!(inside("root * /srv/{host}"), r#""root" Keyword, "*" String, "{host}" Defined"#);
        assert_eq!(
            inside(r#"respond "Hi, {http.request.host}!" 200"#),
            concat!(
                r#""respond" Keyword, "\"Hi, " String, "{http.request.host}" Defined, "!\"" String, "#,
                r#""200" Number"#
            )
        );
        assert_eq!(inside(r#"respond "\{no}""#), r#""respond" Keyword, "\"\\{no}\"" String"#);
    }

    #[test]
    fn matchers_are_decorators_and_a_path_matcher_is_a_string() {
        assert_eq!(inside("@api path /api/*"), r#""@api" Decorator, "path" Keyword"#);
        assert_eq!(
            inside("handle_path /static/* {"),
            r#""handle_path" Keyword, "/static/*" String"#
        );
        assert_eq!(
            inside("reverse_proxy @ws 127.0.0.1:9001"),
            r#""reverse_proxy" Keyword, "@ws" Decorator, "127.0.0.1:9001" Number"#
        );
    }

    #[test]
    fn snippets_and_imports_are_named_as_functions_inside_a_block() {
        assert_eq!(inside("import common"), r#""import" Keyword, "common" Function"#);
    }

    #[test]
    fn options_quantities_and_comments_are_colored() {
        assert_eq!(
            inside("admin off # no API"),
            r##""admin" Keyword, "off" Keyword, "# no API" Comment"##
        );
        assert_eq!(inside("health_interval 10s"), r#""health_interval" Keyword, "10s" Number"#);
        assert_eq!(inside("header X a#b"), r#""header" Keyword"#);
    }

    cases! {
        #![lang(Caddy)]

        fn a_sites_addresses_open_a_block_whose_lines_start_with_directives() {
            "example.com, :8080 {" => (
                [Module("example.com,"), Module(":8080")],
                Caddy(State { depth: 1, open: Open::Nothing }),
            ),
            "\treverse_proxy localhost:9000" => (
                [Keyword("reverse_proxy")],
                Caddy(State { depth: 1, open: Open::Nothing }),
            ),
            "}" => [],
        }

        fn a_site_without_braces_colors_its_directives_as_directives() {
            "localhost" => [Module("localhost")],
            "file_server browse" => [Keyword("file_server")],
        }

        fn placeholders_are_colored_in_words_and_in_strings() {
            "{$DOMAIN:localhost} {" => (
                [Defined("{$DOMAIN:localhost}")],
                Caddy(State { depth: 1, open: Open::Nothing }),
            ),
        }

        fn snippets_and_imports_are_named_as_functions() {
            "(common) {" => ([Function("(common)")], Caddy(State { depth: 1, open: Open::Nothing })),
        }

        fn a_heredoc_runs_to_a_line_that_is_only_its_marker() {
            "{" => ([], Caddy(State { depth: 1, open: Open::Nothing })),
            "respond <<HTML" => (
                [Keyword("respond"), String("<<HTML")],
                Caddy(State { depth: 1, open: Open::Heredoc { terminator: terminator_hash(b"HTML") } }),
            ),
            "  <b>{x}</b>" => (
                [String("  <b>{x}</b>")],
                Caddy(State { depth: 1, open: Open::Heredoc { terminator: terminator_hash(b"HTML") } }),
            ),
            "\tHTML" => ([String("\tHTML")], Caddy(State { depth: 1, open: Open::Nothing })),
        }

        fn a_string_carries_its_quote_across_lines() {
            "{" => ([], Caddy(State { depth: 1, open: Open::Nothing })),
            "respond `a" => ([Keyword("respond"), String("`a")], Caddy(State { depth: 1, open: Open::Backtick })),
            r#"\" b` 200"# => ([String(r#"\" b`"#), Number("200")], Caddy(State { depth: 1, open: Open::Nothing })),
        }
    }
}
