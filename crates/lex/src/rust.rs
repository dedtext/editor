use crate::clike::{Byte, CLike, Syntax};
use crate::{Carried, Lexer, Token, conventional, name_byte};

/// The state that a line of Rust carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A string in double quotes, with escapes, whether plain, byte or C.
    Quoted,
    /// A raw string closed by a double quote and `hashes` of `#`.
    Raw { hashes: u32 },
    /// A block comment inside `depth` openings.
    Block { depth: u32 },
}

/// Classifies a name other than `self` by its text, such as a keyword, a boolean or a primitive type.
fn word_token(word: &str) -> Option<Token> {
    words! {word;
        Keyword: "as" "async" "await" "break" "const" "continue" "crate" "dyn" "else" "enum" "extern" "fn" "for" "if"
            "impl" "in" "let" "loop" "match" "mod" "move" "mut" "pub" "ref" "return" "static" "struct" "super" "trait"
            "type" "unsafe" "use" "where" "while" "yield" "true" "false";
        Type: "i8" "i16" "i32" "i64" "i128" "isize" "u8" "u16" "u32" "u64" "u128" "usize" "f32" "f64" "bool" "char"
            "str" "Self";
    }
}

pub(crate) struct Rust;

impl CLike<'_> for Rust {
    const SYNTAX: Syntax<'static> =
        Syntax { nests: true, leading_dot: false, extra: b"#", ..Syntax::C };

    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        let Carried::Rust(state) = carried else { return None };
        lexer.rust_resume(state).map(Carried::Rust)
    }

    fn extra(&mut self, lexer: &mut Lexer<'_>, _b: u8, from: usize) -> Byte {
        if !matches!(lexer.text[from + 1..], [b'[', ..] | [b'!', b'[', ..]) {
            return Byte::Shared;
        }
        lexer.bracketed();
        lexer.push(from, Token::Decorator);
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        lexer.rust_name(from).map(Carried::Rust)
    }

    fn number(&mut self, lexer: &mut Lexer<'_>) {
        lexer.rust_number();
    }

    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        if quote == b'\'' {
            lexer.rust_char(from);
            return None;
        }
        (!lexer.rust_quoted(from)).then_some(Carried::Rust(State::Quoted))
    }

    fn block(depth: u32, _doc: bool) -> Carried {
        Carried::Rust(State::Block { depth })
    }
}

impl Lexer<'_> {
    /// Continues what the line before left open, and returns the state left open at the end of this line.
    fn rust_resume(&mut self, state: State) -> Option<State> {
        let open = match state {
            State::Quoted => (!self.string(b"\"", true)).then_some(state),
            State::Raw { hashes } => (!self.rust_raw(hashes)).then_some(state),
            State::Block { depth } => {
                let depth = self.nested(0, b"/*", b"*/", depth, Token::Comment);
                return (depth > 0).then_some(State::Block { depth });
            }
        };
        self.push(0, Token::String);
        open
    }

    /// Reads to the end of a string whose opening quote the cursor has passed, and returns whether it closed.
    fn rust_quoted(&mut self, from: usize) -> bool {
        let closed = self.string(b"\"", true);
        self.push(from, Token::String);
        closed
    }

    /// Reads to the end of a raw string closed by `"` and `hashes` of `#`, and returns whether it closed.
    pub(crate) fn rust_raw(&mut self, hashes: u32) -> bool {
        while let Some(quote) = self.text[self.at..].iter().position(|b| *b == b'"') {
            self.at += quote + 1;
            let count = self.text[self.at..].iter().take_while(|b| **b == b'#').count();
            if u32::try_from(count).unwrap_or(u32::MAX) >= hashes {
                self.at += hashes as usize;
                return true;
            }
            self.at += count;
        }
        self.at = self.text.len();
        false
    }

    /// Colors a char whose opening quote the cursor has passed.
    fn rust_char(&mut self, from: usize) {
        if self.peek(0) == Some(b'\\') {
            if !self.escaped_char(from) {
                self.at += 1;
            }
            return;
        }
        if self.peek(0).is_none_or(|b| b == b'\'') {
            return;
        }
        let start = self.at;
        self.step();
        if self.peek(0) == Some(b'\'') {
            self.at += 1;
            self.push(from, Token::String);
        } else if self.text.get(start).copied().is_some_and(name_byte) {
            // A lifetime or label such as `'a` or `'static` is read whole.
            while self.peek(0).is_some_and(name_byte) {
                self.step();
            }
            self.push(from, Token::Builtin);
        }
    }

    /// Reads a number, taking a `.` only before a digit so that `1..2` is a range and `t.0.1` two fields.
    pub(crate) fn rust_number(&mut self) {
        let after_dot = self.at > 0 && self.text.get(self.at - 1) == Some(&b'.');
        let radix = matches!(self.text[self.at..], [b'0', b'x' | b'X' | b'o' | b'b', ..]);
        let mut dotted = after_dot || radix;
        while let Some(b) = self.peek(0) {
            let exponent = matches!(b, b'+' | b'-')
                && !radix
                && matches!(self.text.get(self.at - 1), Some(b'e' | b'E'));
            if b.is_ascii_alphanumeric() || b == b'_' || exponent {
                self.at += 1;
            } else if b == b'.' && !dotted && self.peek(1).is_some_and(|b| b.is_ascii_digit()) {
                dotted = true;
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// Reads a name or a prefixed literal from `from`, and returns the state of a string left open at the line's end.
    fn rust_name(&mut self, from: usize) -> Option<State> {
        let prefix = self.peek(0);
        let raw = match prefix {
            Some(b'r') => 1,
            Some(b'b' | b'c') if self.peek(1) == Some(b'r') => 2,
            _ => 0,
        };
        if raw > 0 {
            let hashes = self.text[self.at + raw..].iter().take_while(|b| **b == b'#').count();
            if self.text.get(self.at + raw + hashes) == Some(&b'"') {
                self.at += raw + hashes + 1;
                let hashes = u32::try_from(hashes).unwrap_or(u32::MAX);
                let closed = self.rust_raw(hashes);
                self.push(from, Token::String);
                return (!closed).then_some(State::Raw { hashes });
            }
        }
        if matches!(prefix, Some(b'b' | b'c')) && self.peek(1) == Some(b'"') {
            self.at += 2;
            return (!self.rust_quoted(from)).then_some(State::Quoted);
        }
        if prefix == Some(b'b') && self.peek(1) == Some(b'\'') {
            self.at += 2;
            self.rust_char(from);
            return None;
        }
        if prefix == Some(b'r') && self.peek(1) == Some(b'#') {
            // A raw identifier such as `r#type` is a name, never a keyword.
            self.at += 2;
            self.word();
            return None;
        }
        let token = match self.word() {
            // `self` in a path or a `use` is a keyword, and elsewhere it is a value.
            "self" if self.at(b"::") || use_line(self.text) => Some(Token::Keyword),
            "self" => Some(Token::Builtin),
            // A field after a `.` is plain, though the `..` of a range is not a field's dot.
            word if self.text[..from].ends_with(b".") && !self.text[..from].ends_with(b"..") => {
                word_token(word)
            }
            word => word_token(word).or_else(|| conventional(word.as_bytes())),
        };
        let token = token.or_else(|| match (self.peek(0), self.peek(1)) {
            (Some(b'!'), next) if next != Some(b'=') => {
                self.at += 1;
                Some(Token::Function)
            }
            (Some(b'('), _) => Some(Token::Function),
            _ if self.at(b"::<") => Some(Token::Function),
            _ => after_fn(&self.text[..from]).then_some(Token::Function),
        });
        if let Some(token) = token {
            self.push(from, token);
        }
        None
    }
}

/// Whether `before` ends with the keyword `fn` and whitespace, so that the name after it is a function's.
fn after_fn(before: &[u8]) -> bool {
    let rest = before.trim_ascii_end();
    rest.len() < before.len()
        && rest.strip_suffix(b"fn").is_some_and(|rest| !rest.last().copied().is_some_and(name_byte))
}

/// Whether the line `text` is a `use` declaration.
fn use_line(text: &[u8]) -> bool {
    let mut rest = text.trim_ascii_start();
    if let Some(after) = rest.strip_prefix(b"pub") {
        rest = after.trim_ascii_start();
        if rest.first() == Some(&b'(') {
            let close = rest.iter().position(|&b| b == b')').unwrap_or(rest.len() - 1);
            rest = rest[close + 1..].trim_ascii_start();
        }
    }
    rest.strip_prefix(b"use")
        .is_some_and(|after| after.first().is_some_and(u8::is_ascii_whitespace))
}

#[cfg(test)]
mod tests {
    use super::State;
    use crate::tests::cases;
    use crate::{Carried, Lang, line};

    #[test]
    fn the_sample_leaves_a_block_comment_open_after_its_eleventh_line() {
        let sample = include_str!("../samples/sample.rs");
        let carried = |rows: std::str::Lines| {
            rows.take(11).fold(Carried::Code, |carried, text| line(Lang::Rust, carried, text).1)
        };
        assert_eq!(carried(sample.lines()), Carried::Rust(State::Block { depth: 1 }));
    }

    cases! {
        #![lang(Rust)]

        fn each_kind_of_token_is_colored_as_it_is_spelled() {
            r#"pub fn len(s: &str) -> usize { let n = 0x1F; println!("{n}"); true } // done"# => [
                Keyword("pub"), Keyword("fn"), Function("len"), Type("str"), Type("usize"), Keyword("let"),
                Number("0x1F"), Function("println!"), String(r#""{n}""#), Keyword("true"), Comment("// done"),
            ],
            "impl Self for Vec<u8> {}" => [Keyword("impl"), Type("Self"), Keyword("for"), Type("Vec"), Type("u8")],
            "/// A doc." => [Comment("/// A doc.")],
        }

        fn numbers_take_their_suffixes_exponents_and_one_fraction() {
            "10u8 1.5f32 1_000 0b1010 0o17 2.5e-3 0xFF_u16" => [
                Number("10u8"), Number("1.5f32"), Number("1_000"), Number("0b1010"), Number("0o17"), Number("2.5e-3"),
                Number("0xFF_u16"),
            ],
        }

        fn a_range_is_two_numbers_and_a_tuple_field_after_a_dot_takes_no_fraction() {
            "1..2" => [Number("1"), Number("2")],
            "0..=n" => [Number("0")],
            "t.0.1" => [Number("0"), Number("1")],
        }

        fn a_nested_block_comment_is_carried_until_its_last_close() {
            "x /* a /* b */ c" => ([Comment("/* a /* b */ c")], Rust(State::Block { depth: 1 })),
            "/* d */ still */ fn" => [Comment("/* d */ still */"), Keyword("fn")],
        }

        fn a_raw_string_with_hashes_closes_only_at_as_many_hashes() {
            r##"let s = r##"a "# b"## => ([Keyword("let"), String(r##"r##"a "# b"##)], Rust(State::Raw { hashes: 2 })),
            "c\"## ; if" => [String("c\"##"), Keyword("if")],
            r#"br"\" + c"x""# => [String(r#"br"\""#), String(r#"c"x""#)],
        }

        fn a_string_spans_lines_and_an_escaped_quote_does_not_close_it() {
            "\")] f!()" => ([String("\")] f!()")], Rust(State::Quoted)),
            "three\"; 7" => [String("three\""), Number("7")],
            r#"let s = "one \" two"# => ([Keyword("let"), String(r#""one \" two"#)], Rust(State::Quoted)),
            (Code, r#"b"bytes \"#) => ([String(r#"b"bytes \"#)], Rust(State::Quoted)),
        }

        fn a_char_is_a_string_and_a_lifetime_or_a_label_a_builtin() {
            r"'a' '\n' '\'' '\u{1F600}' b'x' 'é'" => [
                String("'a'"), String(r"'\n'"), String(r"'\''"), String(r"'\u{1F600}'"), String("b'x'"), String("'é'"),
            ],
            "fn f<'a>(x: &'a str) -> &'static str" => [
                Keyword("fn"), Function("f"), Builtin("'a"), Builtin("'a"), Type("str"), Builtin("'static"),
                Type("str"),
            ],
            "'outer: loop { break 'outer; }" => [
                Builtin("'outer"), Keyword("loop"), Keyword("break"), Builtin("'outer"),
            ],
        }

        fn a_declared_name_is_a_function_before_its_generics_or_the_end_of_the_line() {
            "fn merged<'r>(a: &'r Terms)" => [
                Keyword("fn"), Function("merged"), Builtin("'r"), Builtin("'r"), Type("Terms"),
            ],
            "fn  open" => [Keyword("fn"), Function("open")],
            "a_fn b < c" => [],
        }

        fn a_name_before_a_turbofish_is_a_function_but_a_type_or_a_module_is_not() {
            "a.collect::<Vec<_>>()" => [Function("collect"), Type("Vec")],
            "mem::size_of::<u8>()" => [Function("size_of"), Type("u8")],
            "Vec::<u8>::new()" => [Type("Vec"), Type("u8"), Function("new")],
        }

        fn attributes_and_macro_calls_are_colored_but_not_inequality() {
            r#"#[derive(Debug, Clone)] #![allow(dead_code)] #[cfg(feature = "a]")] x"# => [
                Decorator("#[derive(Debug, Clone)]"), Decorator("#![allow(dead_code)]"),
                Decorator(r#"#[cfg(feature = "a]")]"#),
            ],
            "vec![1] a != b" => [Function("vec!"), Number("1")],
            "r#type r#match" => [],
        }

        fn unterminated_constructs_color_to_the_end_of_the_line() {
            r"'\" => [],
            "#[derive(Debug" => [Decorator("#[derive(Debug")],
            "'" => [],
            "r#" => [],
            "1e" => [Number("1e")],
            "/*" => ([Comment("/*")], Rust(State::Block { depth: 1 })),
            (Code, "r#\"") => ([String("r#\"")], Rust(State::Raw { hashes: 1 })),
        }

        fn self_is_a_keyword_in_a_path_or_a_use_and_a_builtin_as_a_value() {
            "fn f(&self) { self.go(); self::g(); super::h(); }" => [
                Keyword("fn"), Function("f"), Builtin("self"), Builtin("self"), Function("go"), Keyword("self"),
                Function("g"), Keyword("super"), Function("h"),
            ],
            "pub(crate) use a::{self, b};" => [Keyword("pub"), Keyword("crate"), Keyword("use"), Keyword("self")],
        }

        fn a_constant_is_a_number_and_a_capitalized_name_a_type_but_a_field_is_plain() {
            "let x = Some(MAX) + p.FIELD + T::new(1..LEN);" => [
                Keyword("let"), Type("Some"), Number("MAX"), Type("T"), Function("new"), Number("1"), Number("LEN"),
            ],
        }

        fn non_ascii_text_and_an_empty_line_lex_cleanly() {
            r#"let 名前 = "東京"; // ✓"# => [Keyword("let"), String(r#""東京""#), Comment("// ✓")],
            "é(" => [Function("é")],
            "" => [],
            "/* /* /*" => ([Comment("/* /* /*")], Rust(State::Block { depth: 3 })),
            "" => ([], Rust(State::Block { depth: 3 })),
        }
    }
}
