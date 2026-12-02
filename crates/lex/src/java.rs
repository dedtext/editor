use crate::clike::{Byte, CLike, Syntax};
use crate::{Carried, Lexer, Token, conventional, name_byte};

pub(crate) struct Java;

impl CLike<'_> for Java {
    const SYNTAX: Syntax<'static> = Syntax { hex_float: true, extra: b"\"@", ..Syntax::C };

    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        match carried {
            Carried::Quoted { .. } => (!lexer.java_text(0)).then_some(carried),
            _ => lexer.resume(self, carried),
        }
    }

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            b'"' if lexer.at(b"\"\"\"") => {
                lexer.at += 3;
                if !lexer.java_text(from) {
                    return Byte::Open(Carried::Quoted { quote: b'"' });
                }
            }
            b'@' if lexer.peek(1).is_some_and(name_byte) => {
                lexer.at += 1;
                let token =
                    if lexer.word() == "interface" { Token::Keyword } else { Token::Decorator };
                lexer.push(from, token);
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        if let Some(token) = lexer.java_name() {
            lexer.push(from, token);
        }
        None
    }
}

impl Lexer<'_> {
    /// Reads past the name at the cursor and classifies it, giving none where the name is drawn plain.
    fn java_name(&mut self) -> Option<Token> {
        let word = self.word();
        let token = match word {
            // `non-sealed` is the one keyword with a hyphen in it.
            "non" if self.at(b"-sealed") => {
                self.at += b"-sealed".len();
                Token::Keyword
            }
            word if let Some(token) = token(word) => token,
            word if let Some(token) = conventional(word.as_bytes()) => token,
            _ if self.peek(0) == Some(b'(') => Token::Function,
            _ => return None,
        };
        Some(token)
    }

    /// Reads a text block to its `"""`, colored from `from`, and returns whether it closed on this line.
    fn java_text(&mut self, from: usize) -> bool {
        let closed = self.string(b"\"\"\"", true);
        self.push(from, Token::String);
        closed
    }
}

/// Classifies a keyword, a literal constant or a primitive type.
///
/// A contextual keyword such as `record`, which is seldom a name outside its context, is a keyword everywhere.
/// The words of a module declaration, such as `to` and `with`, are left out because they are common names elsewhere.
fn token(word: &str) -> Option<Token> {
    words! {word;
        Keyword: "abstract" "assert" "break" "case" "catch" "class" "const" "continue" "default" "do" "else" "enum"
            "extends" "final" "finally" "for" "goto" "if" "implements" "import" "instanceof" "interface" "native" "new"
            "package" "permits" "private" "protected" "public" "record" "return" "sealed" "static" "strictfp" "switch"
            "synchronized" "throw" "throws" "transient" "try" "volatile" "when" "while" "yield" "true" "false" "null";
        Type: "boolean" "byte" "char" "short" "int" "long" "float" "double" "void";
        Builtin: "this" "super";
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Java)]

        fn keywords_types_constants_and_called_names_are_colored() {
            "public static List<String> find(int id) { return this.look(null, true, MAX_ID); }" => [
                Keyword("public"), Keyword("static"), Type("List"), Type("String"), Function("find"), Type("int"),
                Keyword("return"), Builtin("this"), Function("look"), Keyword("null"), Keyword("true"),
                Number("MAX_ID"),
            ],
            "x = y + z.w;" => [],
            "new Foo(A, _1)" => [Keyword("new"), Type("Foo"), Type("A")],
        }

        fn contextual_keywords_are_colored_but_the_words_of_a_module_are_not() {
            "sealed interface S permits A, B {}" => [
                Keyword("sealed"), Keyword("interface"), Type("S"), Keyword("permits"), Type("A"), Type("B"),
            ],
            "non-sealed class C" => [Keyword("non-sealed"), Keyword("class"), Type("C")],
            "non - sealed" => [Keyword("sealed")],
            "to with open" => [],
        }

        fn annotations_are_decorators_and_an_annotation_type_is_declared_by_a_keyword() {
            r#"@Override @SuppressWarnings("x") void f()"# => [
                Decorator("@Override"), Decorator("@SuppressWarnings"), String(r#""x""#), Type("void"), Function("f"),
            ],
            "public @interface Tag {}" => [Keyword("public"), Keyword("@interface"), Type("Tag")],
            "a @ b" => [],
        }

        fn numbers_of_every_base_with_separators_exponents_and_suffixes_are_whole() {
            "1_000L 0x1F 017 0b1010 3.14 .5 7. 1e-9 6.02E+23d 0x1p-4f 2.5F" => [
                Number("1_000L"), Number("0x1F"), Number("017"), Number("0b1010"), Number("3.14"), Number(".5"),
                Number("7."), Number("1e-9"), Number("6.02E+23d"), Number("0x1p-4f"), Number("2.5F"),
            ],
            "0x1e-2" => [Number("0x1e"), Number("2")],
        }

        fn strings_and_chars_keep_their_escapes_inside() {
            r#"s = "a \"quoted\" word" + '\'' + 'x' + "";"# => [
                String(r#""a \"quoted\" word""#), String(r"'\''"), String("'x'"), String(r#""""#),
            ],
        }

        fn comments_run_to_the_end_of_the_line_or_to_their_close() {
            r#"x = 1; // a "note" class"# => [Number("1"), Comment(r#"// a "note" class"#)],
            "a /** b */ new" => [Comment("/** b */"), Keyword("new")],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "x /* open" => ([Comment("/* open")], Block { depth: 1, doc: false }),
            "" => ([], Block { depth: 1, doc: false }),
            r#" * """ class"# => ([Comment(r#" * """ class"#)], Block { depth: 1, doc: false }),
            "end */ return" => [Comment("end */"), Keyword("return")],
        }

        fn a_text_block_is_carried_across_lines_with_escapes_until_its_triple_quote() {
            r#"s = """"# => ([String(r#"""""#)], Quoted { quote: b'"' }),
            r#"  /* "one" \""" class"# => ([String(r#"  /* "one" \""" class"#)], Quoted { quote: b'"' }),
            r#"  """.strip();"# => [String(r#"  """"#), Function("strip")],
        }

        fn an_unterminated_string_or_char_runs_to_the_end_and_carries_nothing() {
            r#"s = "open \"# => [String(r#""open \"#)],
            r#"s = "open \"# => [String(r#""open \"#)],
            "c = 'a" => [String("'a")],
            "x /" => [],
        }

        fn non_ascii_names_and_text_are_colored_on_char_boundaries() {
            r#"名前 = größe("東京"); // ünï"# => [Function("größe"), String(r#""東京""#), Comment("// ünï")],
        }

        fn an_empty_line_has_no_tokens_and_carries_nothing() {
            "" => [],
        }
    }
}
