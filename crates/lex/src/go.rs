use crate::clike::{Byte, CLike, Syntax};
use crate::{Carried, Lexer, Token};

pub(crate) struct Go;

impl CLike<'_> for Go {
    const SYNTAX: Syntax<'static> =
        Syntax { quotes: b"\"'`", hex_float: true, extra: b"/:=+-*%<>!~^&|", ..Syntax::C };

    /// Colors an operator, such as `:=` or `<-`, apart from the `/` that opens a comment and a bare `:`.
    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            b'/' if matches!(lexer.peek(1), Some(b'/' | b'*')) => return Byte::Shared,
            b':' if lexer.peek(1) != Some(b'=') => {
                lexer.at += 1;
                return Byte::Read;
            }
            _ => {}
        }
        while lexer.peek(0).is_some_and(|b| OPERATORS.contains(&b))
            && !lexer.at(b"//")
            && !lexer.at(b"/*")
        {
            lexer.at += 1;
        }
        lexer.push(from, Token::Operator);
        Byte::Read
    }

    /// A raw string in backquotes may span lines, while a string or rune left open ends with its line.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        if quote != b'`' {
            lexer.line_string(from, quote);
            return None;
        }
        (!lexer.closes(from, b"`", Token::String)).then_some(Carried::Quoted { quote })
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let token = match lexer.word_bytes() {
            word if let Some(token) = token(word) => token,
            _ if lexer.peek(0) == Some(b'(') => Token::Function,
            _ => return None,
        };
        lexer.push(from, token);
        None
    }
}

/// The bytes of an operator.
const OPERATORS: &[u8] = b"/:=+-*%<>!~^&|";

/// Classifies a keyword, a predeclared constant or a predeclared type.
fn token(word: &[u8]) -> Option<Token> {
    words! {word;
        Keyword: b"break" b"case" b"chan" b"const" b"continue" b"default" b"defer" b"else" b"fallthrough" b"for" b"func"
            b"go" b"goto" b"if" b"import" b"interface" b"map" b"package" b"range" b"return" b"select" b"struct"
            b"switch" b"type" b"var" b"true" b"false" b"nil" b"iota";
        Type: b"int" b"int8" b"int16" b"int32" b"int64" b"uint" b"uint8" b"uint16" b"uint32" b"uint64" b"uintptr"
            b"float32" b"float64" b"complex64" b"complex128" b"string" b"bool" b"byte" b"rune" b"error" b"any";
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Go)]

        fn keywords_kinds_constants_and_called_names_are_colored() {
            "func (s *Store) Get(id int64) (string, error) { return fmt.Sprint(nil, true, iota) }" => [
                Keyword("func"), Operator("*"), Function("Get"), Type("int64"), Type("string"), Type("error"),
                Keyword("return"), Function("Sprint"), Keyword("nil"), Keyword("true"), Keyword("iota"),
            ],
            "x := y + z.w" => [Operator(":="), Operator("+")],
            "var m map[string]chan any" => [
                Keyword("var"), Keyword("map"), Type("string"), Keyword("chan"), Type("any"),
            ],
        }

        fn numbers_of_every_base_with_separators_exponents_and_imaginary_parts_are_whole() {
            "1_000 0x1F 0o17 0b1010 3.14 .5 7. 1e-9 6.02E+23 0x1p-4 2.5i 0x_ffi" => [
                Number("1_000"), Number("0x1F"), Number("0o17"), Number("0b1010"), Number("3.14"), Number(".5"),
                Number("7."), Number("1e-9"), Number("6.02E+23"), Number("0x1p-4"), Number("2.5i"), Number("0x_ffi"),
            ],
            "0x1e-2" => [Number("0x1e"), Operator("-"), Number("2")],
        }

        fn strings_and_runes_keep_their_escapes_inside() {
            r#"s := "a \"quoted\" word" + '\'' + 'x'"# => [
                Operator(":="), String("\"a \\\"quoted\\\" word\""), Operator("+"), String(r"'\''"), Operator("+"),
                String("'x'"),
            ],
        }

        fn comments_run_to_the_end_of_the_line_or_to_their_close() {
            r#"x := 1 // a "note" func"# => [Operator(":="), Number("1"), Comment(r#"// a "note" func"#)],
            "a /* b */ go" => [Comment("/* b */"), Keyword("go")],
        }

        fn struct_tags_are_raw_strings() {
            r#"Name string `json:"name,omitempty" db:"name"`"# => [
                Type("string"), String(r#"`json:"name,omitempty" db:"name"`"#),
            ],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "x /* open" => ([Comment("/* open")], Block { depth: 1, doc: false }),
            "" => ([], Block { depth: 1, doc: false }),
            r#"still "func""# => ([Comment(r#"still "func""#)], Block { depth: 1, doc: false }),
            "end */ return" => [Comment("end */"), Keyword("return")],
        }

        fn a_raw_string_is_carried_across_lines_without_escapes_until_its_backquote() {
            r"t := `first\" => ([Operator(":="), String(r"`first\")], Quoted { quote: b'`' }),
            "/* \"x" => ([String("/* \"x")], Quoted { quote: b'`' }),
            "last` + 1" => [String("last`"), Operator("+"), Number("1")],
        }

        fn an_unterminated_string_or_rune_runs_to_the_end_and_carries_nothing() {
            r#"s := "open \"# => [Operator(":="), String(r#""open \"#)],
            r#"s := "open \"# => [Operator(":="), String(r#""open \"#)],
            "r := 'a" => [Operator(":="), String("'a")],
            "x /" => [Operator("/")],
        }

        fn non_ascii_names_and_text_are_colored_on_char_boundaries() {
            r#"名前 := größe("東京") // ünï"# => [Operator(":="), Function("größe"), String(r#""東京""#), Comment("// ünï")],
        }

        fn an_empty_line_has_no_tokens_and_carries_nothing() {
            "" => [],
        }
    }
}
