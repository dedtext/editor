//! The WebAssembly text format, WAT, and the scripts of its test suite, WAST.

use crate::{After, Carried, Lexer, Token};

impl Lexer<'_> {
    pub(crate) fn wat(&mut self, carried: Carried) -> Carried {
        if let Carried::Block { depth, .. } = carried {
            let depth = self.nested(0, b"(;", b";)", depth, Token::Comment);
            if depth > 0 {
                return Carried::Block { depth, doc: false };
            }
        }
        let mut after = After::Nothing;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' => {
                    self.at += 1;
                    continue;
                }
                b';' if self.peek(1) == Some(b';') => {
                    self.color_rest(from, Token::Comment);
                }
                b'(' if self.peek(1) == Some(b';') => {
                    self.at += 2;
                    let depth = self.nested(from, b"(;", b";)", 1, Token::Comment);
                    if depth > 0 {
                        return Carried::Block { depth, doc: false };
                    }
                }
                // A string never spans lines, so one left open is colored to the end and carries nothing.
                b'"' => {
                    self.at += 1;
                    self.string(b"\"", true);
                    self.push(from, Token::String);
                }
                // A name may be quoted, as in `$"a b"`.
                b'$' => {
                    self.at += 1;
                    if self.peek(0) == Some(b'"') {
                        self.at += 1;
                        self.string(b"\"", true);
                    } else {
                        self.wat_word();
                    }
                    match after {
                        After::Function => self.push(from, Token::Function),
                        After::Type => self.push(from, Token::Type),
                        _ => {}
                    }
                }
                b if idchar(b) => {
                    let word = self.wat_word();
                    after = match word {
                        "func" | "call" | "return_call" | "ref.func" => After::Function,
                        "type" => After::Type,
                        _ => After::Nothing,
                    };
                    if number(word) {
                        self.push(from, Token::Number);
                    } else if word.starts_with('@') {
                        self.push(from, Token::Decorator);
                    } else if let Some(eq) = word.find('=') {
                        // The value of a memory argument such as `offset=8` is a number, and its key is plain.
                        self.tokens.push((from + eq + 1..self.at, Token::Number));
                    } else {
                        let token = token(word).unwrap_or(Token::Builtin);
                        self.push(from, token);
                    }
                    continue;
                }
                _ => self.step(),
            }
            after = After::Nothing;
        }
        Carried::Code
    }

    /// Reads a run of the chars that WAT allows in a keyword, a name or a number.
    fn wat_word(&mut self) -> &str {
        let from = self.at;
        while self.peek(0).is_some_and(idchar) {
            self.at += 1;
        }
        std::str::from_utf8(&self.text[from..self.at]).unwrap_or_default()
    }
}

/// Whether `b` may be part of a keyword, a name or a number.
///
/// It may be any printable ASCII but a space, a quote, a comma, a semicolon or a bracket.
fn idchar(b: u8) -> bool {
    b.is_ascii_graphic()
        && !matches!(b, b'"' | b',' | b';' | b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

/// Whether `word` is a number.
fn number(word: &str) -> bool {
    let unsigned = word.strip_prefix(['+', '-']).unwrap_or(word);
    unsigned.starts_with(|c: char| c.is_ascii_digit())
        || unsigned == "inf"
        || unsigned == "nan"
        || unsigned.starts_with("nan:")
}

/// Classifies a word of the text format.
fn token(word: &str) -> Option<Token> {
    words! {word;
        // The fields of a module and the words inside them.
        Keyword: "module" "func" "param" "result" "local" "global" "table" "memory" "type" "import" "export" "start"
            "elem" "data" "offset" "item" "declare" "mut" "ref" "null" "rec" "sub" "final" "field" "struct" "array"
            "tag" "shared" "pagesize" "definition" "instance"
            // Control instructions.
            "block" "loop" "if" "then" "else" "end" "br" "br_if" "br_table" "br_on_null" "br_on_non_null" "br_on_cast"
            "br_on_cast_fail" "return" "unreachable" "try" "try_table" "catch" "catch_ref" "catch_all" "catch_all_ref"
            "delegate" "throw" "throw_ref" "rethrow"
            // The commands of a WAST script.
            "binary" "quote" "register" "invoke" "get" "assert_return" "assert_trap" "assert_invalid" "assert_malformed"
            "assert_unlinkable" "assert_exhaustion" "assert_exception" "either";
        Type: "i32" "i64" "f32" "f64" "v128" "i8" "i16" "funcref" "externref" "anyref" "eqref" "i31ref" "structref"
            "arrayref" "exnref" "nullref" "nullfuncref" "nullexternref" "nullexnref" "any" "eq" "i31" "extern" "exn"
            "none" "nofunc" "noextern" "noexn" "i8x16" "i16x8" "i32x4" "i64x2" "f32x4" "f64x2";
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Wat)]

        fn keywords_types_and_instructions_are_colored_apart() {
            "(func $add (param $a i32) (result i32) local.get $a i32.const 1 i32.add)" => [
                Keyword("func"), Function("$add"), Keyword("param"), Type("i32"), Keyword("result"), Type("i32"),
                Builtin("local.get"), Builtin("i32.const"), Number("1"), Builtin("i32.add"),
            ],
            "(block $out (br_if $out (local.get 0)) drop)" => [
                Keyword("block"), Keyword("br_if"), Builtin("local.get"), Number("0"), Builtin("drop"),
            ],
        }

        fn a_name_is_colored_after_a_word_that_says_what_it_names() {
            "call $f" => [Builtin("call"), Function("$f")],
            "(type $t (func))" => [Keyword("type"), Type("$t"), Keyword("func")],
            "(local $x i64)" => [Keyword("local"), Type("i64")],
            r#"(func $"a b")"# => [Keyword("func"), Function(r#"$"a b""#)],
        }

        fn numbers_include_signs_floats_nans_and_the_values_of_memory_arguments() {
            "-1 0x1F 1_000 1.5e+10 -inf nan:0x7f 0x1p-3" => [
                Number("-1"), Number("0x1F"), Number("1_000"), Number("1.5e+10"), Number("-inf"), Number("nan:0x7f"),
                Number("0x1p-3"),
            ],
            "i32.load offset=8 align=4" => [Builtin("i32.load"), Number("8"), Number("4")],
        }

        fn strings_and_annotations_are_colored() {
            r#"(export "a \"b\"" (func 0))"# => [
                Keyword("export"), String(r#""a \"b\"""#), Keyword("func"), Number("0"),
            ],
            r#"(data "(; not a comment")"# => [Keyword("data"), String(r#""(; not a comment""#)],
            r#"(@custom "name")"# => [Decorator("@custom"), String(r#""name""#)],
        }

        fn a_line_comment_runs_to_the_end_of_the_line() {
            "nop ;; (func" => [Builtin("nop"), Comment(";; (func")],
        }

        fn a_block_comment_nests_and_carries_its_depth_across_lines() {
            "nop (; a (; b ;) c" => ([Builtin("nop"), Comment("(; a (; b ;) c")], Block { depth: 1, doc: false }),
            "d ;) drop" => [Comment("d ;)"), Builtin("drop")],
        }
    }
}
