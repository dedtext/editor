use crate::{Carried, Lexer, Token, name_byte, terminator_hash};

/// The depth of strings in interpolations past which a string is colored whole, so a line cannot overflow the stack.
const NESTING: u32 = 16;

/// The state that a line of HCL or of a Terraform template carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside `/* */`, closed by the first `*/`.
    Block,
    /// Inside a heredoc whose identifier has the hash `terminator`.
    Heredoc { terminator: u64 },
    /// Inside an interpolation or a directive of a template.
    Template { depth: u32 },
}

/// The end of a run of code.
enum End {
    /// At the end of the line, inside `depth` braces of an interpolation.
    Line(u32),
    /// Past the brace that closes an interpolation.
    Brace,
    /// Inside a block comment left open.
    Block,
    /// At the opener of a heredoc whose identifier has the hash inside.
    Heredoc(u64),
}

impl Lexer<'_> {
    pub(crate) fn hcl(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::Hcl(State::Block) if !self.closes(0, b"*/", Token::Comment) => {
                return carried;
            }
            Carried::Hcl(State::Heredoc { terminator }) => {
                let text = self.text;
                let trimmed = text.trim_ascii();
                if terminator_hash(trimmed) == terminator {
                    let from = text.len() - text.trim_ascii_start().len();
                    self.at = from + trimmed.len();
                    self.push(from, Token::String);
                    return Carried::Code;
                }
                self.hcl_text(0, None, Some(Token::String), 1);
                return carried;
            }
            _ => {}
        }
        match self.hcl_code(0, 0) {
            End::Block => Carried::Hcl(State::Block),
            End::Heredoc(terminator) => Carried::Hcl(State::Heredoc { terminator }),
            End::Line(_) | End::Brace => Carried::Code,
        }
    }

    /// Lexes a line of a Terraform template.
    pub(crate) fn hcl_template(&mut self, carried: Carried) -> Carried {
        if let Carried::Hcl(State::Template { depth }) = carried {
            match self.hcl_code(depth, 1) {
                End::Brace => {}
                End::Line(depth) => return Carried::Hcl(State::Template { depth }),
                End::Block | End::Heredoc(_) => return Carried::Code,
            }
        }
        match self.hcl_text(self.at, None, None, 1) {
            0 => Carried::Code,
            depth => Carried::Hcl(State::Template { depth }),
        }
    }

    /// Colors code to the end of the line or past the closing brace.
    fn hcl_code(&mut self, mut depth: u32, nesting: u32) -> End {
        let text = self.text;
        while let Some(&b) = text.get(self.at) {
            let from = self.at;
            let next = text.get(from + 1).copied();
            match b {
                b'#' => {
                    self.at = text.len();
                    self.push(from, Token::Comment);
                }
                b'/' if next == Some(b'/') => {
                    self.at = text.len();
                    self.push(from, Token::Comment);
                }
                b'/' if next == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        return End::Block;
                    }
                }
                b'"' => {
                    self.at += 1;
                    self.hcl_text(from, Some(b'"'), Some(Token::String), nesting + 1);
                }
                b'<' if next == Some(b'<') => {
                    self.at += 2;
                    if self.peek(0) == Some(b'-') {
                        self.at += 1;
                    }
                    let start = self.at;
                    while self.peek(0).is_some_and(|b| name_byte(b) || b == b'-') {
                        self.at += 1;
                    }
                    let identifier = &text[start..self.at];
                    if !identifier.is_empty() && text[self.at..].trim_ascii().is_empty() {
                        self.push(from, Token::String);
                        self.at = text.len();
                        return End::Heredoc(terminator_hash(identifier));
                    }
                    self.at = from + 2;
                }
                b'{' => {
                    depth += u32::from(depth > 0);
                    self.at += 1;
                }
                b'}' => {
                    self.at += 1;
                    if depth == 1 {
                        return End::Brace;
                    }
                    depth = depth.saturating_sub(1);
                }
                b'0'..=b'9' => {
                    self.hcl_number();
                    self.push(from, Token::Number);
                }
                b if name_byte(b) => {
                    // An identifier may hold a `-`, so `a-1` is one name.
                    while self.peek(0).is_some_and(|b| name_byte(b) || b == b'-') {
                        self.at += 1;
                    }
                    let first = text[..from].iter().all(|&b| b == b' ' || b == b'\t');
                    let after = text[self.at..].trim_ascii_start();
                    let token = match &text[from..self.at] {
                        b"for" | b"in" | b"if" | b"else" | b"endif" | b"endfor" => {
                            Some(Token::Keyword)
                        }
                        b"true" | b"false" | b"null" => Some(Token::Keyword),
                        _ if self.peek(0) == Some(b'(') => Some(Token::Function),
                        _ if first => match after {
                            [b'=', b'=' | b'>', ..] => None,
                            [b'=', ..] => Some(Token::Key),
                            [b'"' | b'{', ..] => Some(Token::Keyword),
                            [b, ..] if name_byte(*b) && !b.is_ascii_digit() => Some(Token::Keyword),
                            _ => None,
                        },
                        // A key of an object written on one line, as in `{ a = 1, b = 2 }`.
                        _ if matches!(text[..from].trim_ascii_end().last(), Some(b'{' | b',')) => {
                            match after {
                                [b'=', b'=' | b'>', ..] => None,
                                [b'=' | b':', ..] => Some(Token::Key),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                }
                _ => self.at += 1,
            }
        }
        End::Line(depth)
    }

    /// Colors text as `token` from `from` to past `close` or the line's end.
    ///
    /// It returns the braces of an interpolation or a directive that is left open at the end of the line.
    ///
    /// A backslash escapes the char after it only in a quoted string, which is where `close` is some.
    fn hcl_text(
        &mut self,
        mut from: usize,
        close: Option<u8>,
        token: Option<Token>,
        nesting: u32,
    ) -> u32 {
        let push = |lexer: &mut Self, from: usize| {
            if let Some(token) = token {
                lexer.push(from, token);
            }
        };
        while let Some(b) = self.peek(0) {
            match b {
                b'\\' if close.is_some() => self.skip_escape(),
                _ if Some(b) == close => {
                    self.at += 1;
                    break;
                }
                // A doubled `$` or `%` escapes the `{` after it.
                b'$' | b'%' if self.peek(1) == Some(b) && self.peek(2) == Some(b'{') => {
                    self.at += 3
                }
                b'$' | b'%' if self.peek(1) == Some(b'{') && nesting <= NESTING => {
                    push(self, from);
                    self.at += 2;
                    match self.hcl_code(1, nesting) {
                        End::Brace => {}
                        End::Line(depth) => return depth,
                        End::Block | End::Heredoc(_) => return 0,
                    }
                    from = self.at;
                }
                _ => self.step(),
            }
        }
        push(self, from);
        0
    }

    /// Reads a number of digits with an optional fraction and exponent.
    fn hcl_number(&mut self) {
        let digits = |lexer: &mut Self| {
            while lexer.peek(0).is_some_and(|b| b.is_ascii_digit()) {
                lexer.at += 1;
            }
        };
        digits(self);
        if self.peek(0) == Some(b'.') && self.peek(1).is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
            digits(self);
        }
        if matches!(self.peek(0), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(self.peek(1), Some(b'+' | b'-')));
            if self.peek(1 + sign).is_some_and(|b| b.is_ascii_digit()) {
                self.at += 1 + sign;
                digits(self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;
    use crate::{Carried, Lang, line};

    #[test]
    fn strings_nested_past_the_limit_are_colored_whole() {
        let text = format!("x = {}{}", "\"${".repeat(100_000), "}\"".repeat(100_000));
        let (tokens, carried) = line(Lang::Hcl, Carried::Code, &text);
        assert!(!tokens.is_empty());
        assert_eq!(carried, Carried::Code);
    }

    cases! {
        #![lang(Hcl)]

        fn a_block_type_is_a_keyword_and_its_labels_are_strings() {
            r#"resource "aws_instance" "web" {"# => [
                Keyword("resource"), String(r#""aws_instance""#), String(r#""web""#),
            ],
            "  lifecycle {" => [Keyword("lifecycle")],
            "locals {}" => [Keyword("locals")],
            "block label {" => [Keyword("block")],
        }

        fn an_attribute_name_is_defined_and_a_comparison_is_not() {
            "  count = 2" => [Key("count"), Number("2")],
            r#"  source  = "x""# => [Key("source"), String(r#""x""#)],
            "  a == b" => [],
            "  k => v" => [],
            "  var.x ? 1 : 2" => [Number("1"), Number("2")],
        }

        fn constants_keywords_and_called_names_are_colored() {
            "x = { for k, v in m : k => upper(v) if v != null }" => [
                Key("x"), Keyword("for"), Keyword("in"), Function("upper"), Keyword("if"), Keyword("null"),
            ],
            "on = true && false" => [Key("on"), Keyword("true"), Keyword("false")],
        }

        fn a_name_holds_its_dashes_and_a_number_stops_before_a_traversal() {
            "x = count-1" => [Key("x")],
            "x = a.0.b" => [Key("x"), Number("0")],
            "x = merge({ a = b.c }, { d: 1, e = f == g })" => [Key("x"), Function("merge"), Key("a"), Key("d"), Number("1"), Key("e")],
            "x = [1, 2.5, 1e3, 6.02E+23, 3e]" => [
                Key("x"), Number("1"), Number("2.5"), Number("1e3"), Number("6.02E+23"), Number("3"),
            ],
        }

        fn an_interpolation_is_code_between_the_runs_of_its_string() {
            r#"name = "web-${var.env}-${max(1, 2)}!""# => [
                Key("name"), String("\"web-"), String("-"), Function("max"), Number("1"), Number("2"), String("!\""),
            ],
            r#"s = "a ${ "in" } b""# => [Key("s"), String("\"a "), String(r#""in""#), String(" b\"")],
            r#"s = "${ {a = 1} }""# => [Key("s"), String("\""), Key("a"), Number("1"), String("\"")],
        }

        fn an_escaped_interpolation_and_an_escaped_quote_stay_in_the_string() {
            r#"s = "$${x} %%{y} \"z\"""# => [Key("s"), String(r#""$${x} %%{y} \"z\"""#)],
        }

        fn comments_run_to_the_end_of_the_line_or_to_their_close() {
            r#"# a "note""# => [Comment(r#"# a "note""#)],
            "x = 1 // trailing" => [Key("x"), Number("1"), Comment("// trailing")],
            "x = /* inline */ 1" => [Key("x"), Comment("/* inline */"), Number("1")],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "x = 1 /* open" => ([Key("x"), Number("1"), Comment("/* open")], Hcl(State::Block)),
            r#"still = "x""# => ([Comment(r#"still = "x""#)], Hcl(State::Block)),
            "end */ y = 2" => [Comment("end */"), Number("2")],
        }

        fn a_shift_that_is_not_a_heredoc_opener_carries_nothing() {
            "x = a << b" => [Key("x")],
        }

        #[lang(HclTemplate)]
        fn a_template_carries_the_braces_of_an_open_interpolation() {
            "${merge({" => ([Function("merge")], Hcl(State::Template { depth: 2 })),
            "  a = {}" => ([Key("a")], Hcl(State::Template { depth: 2 })),
            "})}" => [],
        }

        fn a_heredoc_is_a_string_with_interpolations_until_its_identifier() {
            "  data = <<-EOT" => (
                [Key("data"), String("<<-EOT")],
                Hcl(State::Heredoc { terminator: terminator_hash(b"EOT") }),
            ),
            "    n ${1} = x" => (
                [String("    n "), Number("1"), String(" = x")],
                Hcl(State::Heredoc { terminator: terminator_hash(b"EOT") }),
            ),
            "" => ([], Hcl(State::Heredoc { terminator: terminator_hash(b"EOT") })),
            "  EOTX" => ([String("  EOTX")], Hcl(State::Heredoc { terminator: terminator_hash(b"EOT") })),
            "  EOT" => [String("EOT")],
            "after = 2" => [Key("after"), Number("2")],
        }

        #[lang(HclTemplate)]
        fn a_template_colors_only_its_interpolations_and_directives() {
            r#"Hello, ${name}! "quoted" # not a comment"# => [],
            "%{ for ip in addrs ~}" => [Keyword("for"), Keyword("in")],
            "server ${ip}" => [],
            "%{ endfor ~}" => [Keyword("endfor")],
            "${jsonencode({" => ([Function("jsonencode")], Hcl(State::Template { depth: 2 })),
            r#"  key = "v""# => ([Key("key"), String(r#""v""#)], Hcl(State::Template { depth: 2 })),
            "})} tail" => [],
            "$${literal}" => [],
        }
    }
}
