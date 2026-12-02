use crate::clike::{Byte, CLike, Pending, Syntax};
use crate::{After, Carried, Fraction, Lexer, Token, name_byte};

/// A lexer of Zig.
#[derive(Default)]
pub(crate) struct Zig {
    pending: Pending,
}

impl CLike<'_> for Zig {
    const SYNTAX: Syntax<'static> = Syntax {
        block: [b"", b""],
        fraction: Fraction::BeforeDigit,
        hex_float: true,
        leading_dot: false,
        extra: b"@\\",
        ..Syntax::C
    };

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            // A multi-line string is a run of lines that each start with `\\`.
            b'\\' if lexer.peek(1) == Some(b'\\') => lexer.color_rest(from, Token::String),
            // A name in `@"..."` is a name even where its text is a keyword or has spaces.
            b'@' if lexer.peek(1) == Some(b'"') => {
                lexer.at += 2;
                lexer.string(b"\"", true);
            }
            b'@' if lexer.peek(1).is_some_and(name_byte) => {
                lexer.at += 1;
                lexer.word();
                lexer.push(from, Token::Builtin);
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let was = self.pending.at(lexer, from);
        let word = lexer.word();
        let token = match word {
            _ if was == After::Function => Some(Token::Function),
            word if let Some(token) = token(word) => Some(token),
            word if integer(word) => Some(Token::Type),
            word if word.starts_with(|c: char| c.is_ascii_uppercase()) => Some(Token::Type),
            _ if lexer.peek(0) == Some(b'(') => Some(Token::Function),
            _ => None,
        };
        let after = if word == "fn" { After::Function } else { After::Nothing };
        self.pending = Pending { after, end: lexer.at };
        if let Some(token) = token {
            lexer.push(from, token);
        }
        None
    }
}

/// Classifies a keyword, a literal constant or a primitive type.
fn token(word: &str) -> Option<Token> {
    words! {word;
        Keyword: "addrspace" "align" "allowzero" "and" "anyframe" "anytype" "asm" "async" "await" "break" "callconv"
            "catch" "comptime" "const" "continue" "defer" "else" "enum" "errdefer" "error" "export" "extern" "fn" "for"
            "if" "inline" "linksection" "noalias" "noinline" "nosuspend" "opaque" "or" "orelse" "packed" "pub" "resume"
            "return" "struct" "suspend" "switch" "test" "threadlocal" "try" "union" "unreachable" "usingnamespace" "var"
            "volatile" "while" "true" "false" "null" "undefined";
        Type: "isize" "usize" "c_char" "c_short" "c_ushort" "c_int" "c_uint" "c_long" "c_ulong" "c_longlong"
            "c_ulonglong" "c_longdouble" "f16" "f32" "f64" "f80" "f128" "bool" "anyopaque" "void" "noreturn" "type"
            "anyerror" "comptime_int" "comptime_float";
    }
}

/// Whether `word` names an integer type of any width, such as `u8`, `i32` or `u7`.
fn integer(word: &str) -> bool {
    let Some(bits) = word.strip_prefix(['i', 'u']) else { return false };
    !bits.is_empty() && bits.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Zig)]

        fn keywords_types_constants_and_called_names_are_colored() {
            "pub fn get(id: u64) !?[]const u8 { return try find(null, true); }" => [
                Keyword("pub"), Keyword("fn"), Function("get"), Type("u64"), Keyword("const"), Type("u8"),
                Keyword("return"), Keyword("try"), Function("find"), Keyword("null"), Keyword("true"),
            ],
            "x = y + z.w" => [],
            "var a: u7 = undefined;" => [Keyword("var"), Type("u7"), Keyword("undefined")],
            "const Point = struct { x: f32 };" => [
                Keyword("const"), Type("Point"), Keyword("struct"), Type("f32"),
            ],
            "uint8 index" => [],
        }

        fn builtins_and_quoted_names_are_colored_apart() {
            r#"const std = @import("std");"# => [Keyword("const"), Builtin("@import"), String(r#""std""#)],
            "@as(u32, @intCast(n))" => [Builtin("@as"), Type("u32"), Builtin("@intCast")],
            r#"const @"while" = 1;"# => [Keyword("const"), Number("1")],
        }

        fn numbers_with_separators_bases_and_exponents_are_whole_and_ranges_stay_apart() {
            "1_000 0xFF_FF 0b1010 0o17 3.14 1e-9 0x1.8p+3" => [
                Number("1_000"), Number("0xFF_FF"), Number("0b1010"), Number("0o17"), Number("3.14"), Number("1e-9"),
                Number("0x1.8p+3"),
            ],
            "for (0..10) |i|" => [Keyword("for"), Number("0"), Number("10")],
            "s.len" => [],
        }

        fn strings_and_chars_keep_their_escapes_inside() {
            r#"s = "a \"quoted\" word" ++ 'x' ++ '\''"# => [
                String(r#""a \"quoted\" word""#), String("'x'"), String(r"'\''"),
            ],
            "\"open to the end" => [String("\"open to the end")],
        }

        fn each_line_of_a_multiline_string_is_one_string() {
            r"    \\ a // b" => [String(r"\\ a // b")],
            r"    \\ while" => [String(r"\\ while")],
            ";" => [],
        }

        fn comments_run_to_the_end_of_the_line_and_carry_nothing() {
            "const x = 1; // note" => [Keyword("const"), Number("1"), Comment("// note")],
            "/// doc" => [Comment("/// doc")],
            "//! top" => [Comment("//! top")],
            "a / b /* c" => [],
        }
    }
}
