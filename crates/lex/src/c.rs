use crate::clike::{Byte, CLike, Syntax};
use crate::look::{Bracket, Look};
use crate::objc::Objc;
use crate::{Carried, Lexer, Token, conventional, name_byte, name_start};

/// The longest delimiter of a C++ raw string.
const DELIMITER: usize = 16;

/// The state that a line of C and C++ carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A `/* */` comment that is still open.
    Block,
    /// A `//` comment that a backslash at the end of the line before continues.
    Line,
    /// A string that a backslash at the end of the line before continues.
    Quoted,
    /// A C++ raw string that its delimiter closes.
    Raw { delimiter: [u8; DELIMITER], len: u8 },
}

/// The lexer of a line of C or C++, or of Objective-C where `objc` is some.
pub(crate) struct C {
    pub(crate) objc: Option<Objc>,
}

impl CLike<'_> for C {
    const SYNTAX: Syntax<'static> = Syntax {
        // A line comment may continue on the next line, so [`CLike::extra`] reads it.
        line: b"",
        digits: b"'",
        extra: b"/@=+-*%<>!~^&|?",
        ..Syntax::C
    };

    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        let Carried::C(state) = carried else {
            if carried == Carried::Code {
                lexer.c_directive();
            }
            return None;
        };
        match state {
            State::Block => (!lexer.closes(0, b"*/", Token::Comment)).then_some(carried),
            State::Line => lexer.comment_continues(0).then_some(carried),
            State::Quoted => lexer.c_quoted(0),
            State::Raw { delimiter, len } => lexer.c_raw(0, delimiter, len),
        }
    }

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            b'/' if lexer.peek(1) == Some(b'/') => {
                let open = lexer.comment_continues(from);
                return if open { Byte::Open(Carried::C(State::Line)) } else { Byte::Read };
            }
            b'/' if lexer.peek(1) == Some(b'*') => return Byte::Shared,
            b'@' if self.objc.is_some() => {
                if let Some(left) = lexer.objc_at(from) {
                    return Byte::Open(left);
                }
            }
            b'@' => return Byte::Shared,
            _ => {
                while lexer.peek(0).is_some_and(|b| OPERATORS.contains(&b)) {
                    lexer.at += 1;
                }
                lexer.push(from, Token::Operator);
            }
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        lexer.c_name(from, self.objc)
    }

    /// A string in double quotes may continue on the next line after a backslash, while a char ends with its line.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        if quote == b'"' {
            return lexer.c_quoted(from);
        }
        lexer.line_string(from, quote);
        None
    }

    fn block(_depth: u32, _doc: bool) -> Carried {
        Carried::C(State::Block)
    }
}

impl Lexer<'_> {
    /// Colors the rest of a string after its opening quote from `from`.
    ///
    /// It returns a state only where the string is still open and a backslash ends the line.
    pub(crate) fn c_quoted(&mut self, from: usize) -> Option<Carried> {
        self.quoted_continues(from).then_some(Carried::C(State::Quoted))
    }

    /// Colors from `from` the rest of a raw string.
    fn c_raw(&mut self, from: usize, delimiter: [u8; DELIMITER], len: u8) -> Option<Carried> {
        let mut close = [0; DELIMITER + 2];
        let size = usize::from(len).min(DELIMITER);
        close[0] = b')';
        close[1..=size].copy_from_slice(&delimiter[..size]);
        close[size + 1] = b'"';
        let closed = self.closes(from, &close[..size + 2], Token::String);
        (!closed).then_some(Carried::C(State::Raw { delimiter, len }))
    }

    /// Colors a preprocessor directive as a keyword where the line starts with `#`, and the header of an `#include`.
    pub(crate) fn c_directive(&mut self) {
        let Some(from) = self.directive() else { return };
        let include = matches!(self.word(), "include" | "include_next" | "import");
        self.push(from, Token::Keyword);
        self.skip_blanks();
        if include && self.peek(0) == Some(b'<') {
            let header = self.at;
            self.at += 1;
            self.string(b">", false);
            self.push(header, Token::String);
        }
    }

    /// Reads a name at `from` or a string after its prefix.
    ///
    /// It returns a state where a string after the name is still open at the end of the line.
    fn c_name(&mut self, from: usize, objc: Option<Objc>) -> Option<Carried> {
        let word = self.word();
        let next = self.peek(0);
        let token = match word {
            "L" | "u" | "U" | "u8" if next == Some(b'"') => {
                self.at += 1;
                return self.c_quoted(from);
            }
            "L" | "u" | "U" | "u8" if next == Some(b'\'') => {
                self.at += 1;
                self.string(b"'", true);
                Token::String
            }
            "R" | "LR" | "uR" | "UR" | "u8R" if next == Some(b'"') => {
                self.at += 1;
                return self.c_raw_open(from);
            }
            word if let Some(token) = token(word) => token,
            "true" | "false" | "TRUE" | "FALSE" | "nullptr" | "NULL" => Token::Keyword,
            "this" => Token::Builtin,
            word if let Some(objc) = objc
                && let Some(token) = self.objc_word(from, word, objc) =>
            {
                token
            }
            // A name in capitals is a constant, even a macro that is called, but a lone capital stays plain.
            word if word.starts_with(|c: char| c.is_ascii_uppercase())
                && conventional(word.as_bytes()) == Some(Token::Number) =>
            {
                Token::Number
            }
            _ => {
                let text = self.text;
                let rest = text.get(self.at..).unwrap_or_default();
                let directive = self.text.trim_ascii_start().first() == Some(&b'#');
                if called(rest, &mut self.look) {
                    Token::Function
                } else if objc.is_none()
                    && !directive
                    && declares(&self.text[..from], rest, &mut self.look)
                {
                    Token::Type
                } else if rest.starts_with(b"::")
                    && word.starts_with(|c: char| c.is_ascii_uppercase())
                {
                    // A capitalized name that qualifies another is a class, as in `Type::get`.
                    Token::Type
                } else {
                    return None;
                }
            }
        };
        self.push(from, token);
        None
    }

    /// Reads a raw string after its `R"`.
    fn c_raw_open(&mut self, from: usize) -> Option<Carried> {
        let rest = self.text.get(self.at..).unwrap_or_default();
        // A delimiter is printable ASCII other than a space, a paren, a backslash or a quote.
        let size = rest
            .iter()
            .take(DELIMITER)
            .take_while(|b| b.is_ascii_graphic() && !b"()\\\"".contains(b))
            .count();
        if rest.get(size) != Some(&b'(') {
            return self.c_quoted(from);
        }
        let mut delimiter = [0; DELIMITER];
        delimiter[..size].copy_from_slice(&rest[..size]);
        self.at += size + 1;
        self.c_raw(from, delimiter, size as u8)
    }
}

/// The bytes of C's operators.
const OPERATORS: &[u8] = b"=+-*/%<>!~^&|?";

/// Measures the type arguments at the start of `rest` through their closing `>`.
///
/// Arguments may contain only names, numbers, spaces and the bytes `:,*&<>`, so that a comparison is never read as one.
fn arguments(rest: &[u8], look: &mut Option<Box<Look>>) -> Option<usize> {
    let end = look.get_or_insert_default().angles.close(rest, |b| match b {
        b'<' => Bracket::Open,
        b'>' => Bracket::Close,
        b':' | b',' | b'*' | b'&' | b' ' => Bracket::Other,
        b if name_byte(b) => Bracket::Other,
        _ => Bracket::Stop,
    });
    end.map(|end| end + 1)
}

/// Whether `rest` calls the name before it.
fn called(rest: &[u8], look: &mut Option<Box<Look>>) -> bool {
    let rest = match rest.first() {
        Some(b'<') => arguments(rest, look).map_or(b"".as_slice(), |end| &rest[end..]),
        _ => rest,
    };
    rest.trim_ascii_start().first() == Some(&b'(')
}

/// Whether a name between `before` and `rest` is a type.
///
/// The name is a type after `class`, `struct`, `union`, `enum` or `typename`. Otherwise the name is a type where any
/// of these follows the name and its type arguments:
///
///   - another name, as in `Point p` or `Point const`;
///   - a `*` or `&` that touches only one of the names around it, as in `Point *p`, `Point& p` or the cast `(Point *)`;
///   - the `>` of the arguments that it is alone in, as in `Box<Point>`.
///
/// A `*` that touches both names or neither is read as a product, as in `a * b`.
fn declares(before: &[u8], rest: &[u8], look: &mut Option<Box<Look>>) -> bool {
    let before = before.trim_ascii_end();
    let tag = [b"class".as_slice(), b"struct", b"union", b"enum", b"typename"].iter().any(|tag| {
        before.ends_with(tag)
            && before.len().checked_sub(tag.len() + 1).is_none_or(|at| !name_byte(before[at]))
    });
    if tag {
        return true;
    }
    let rest = match rest.first() {
        Some(b'<') => match arguments(rest, look) {
            Some(end) => &rest[end..],
            None => return false,
        },
        _ => rest,
    };
    let spaced = rest.first().is_some_and(u8::is_ascii_whitespace);
    let next = rest.trim_ascii_start();
    match next.first() {
        Some(&b) if name_start(b) => true,
        Some(b'*' | b'&') => {
            let marks = next.iter().take_while(|b| matches!(b, b'*' | b'&')).count();
            let after = &next[marks..];
            let after_spaced = after.first().is_some_and(u8::is_ascii_whitespace);
            let follows = after.trim_ascii_start().first();
            spaced != after_spaced
                && follows.is_some_and(|&b| name_start(b) || matches!(b, b')' | b',' | b'>'))
        }
        Some(b'>') => before.last() == Some(&b'<'),
        _ => false,
    }
}

/// Classifies a keyword of C or C++, or a primitive kind or a fixed-width kind from `stdint.h` and `stddef.h`.
pub(crate) fn token(word: &str) -> Option<Token> {
    words! {word;
        Keyword: "alignas" "alignof" "asm" "break" "case" "catch" "class" "co_await" "co_return" "co_yield" "concept"
            "const" "const_cast" "consteval" "constexpr" "constinit" "continue" "decltype" "default" "delete" "do"
            "dynamic_cast" "else" "enum" "explicit" "export" "extern" "final" "for" "friend" "goto" "if" "inline"
            "mutable" "namespace" "new" "noexcept" "operator" "override" "private" "protected" "public" "register"
            "reinterpret_cast" "requires" "restrict" "return" "sizeof" "static" "static_assert" "static_cast" "struct"
            "switch" "template" "thread_local" "throw" "try" "typedef" "typeid" "typename" "union" "using" "virtual"
            "volatile" "while" "_Alignas" "_Alignof" "_Atomic" "_Generic" "_Noreturn" "_Static_assert" "_Thread_local"
            "__attribute__" "__inline" "__restrict";
        Type: "auto" "bool" "char" "char8_t" "char16_t" "char32_t" "double" "float" "int" "long" "short" "signed"
            "unsigned" "void" "wchar_t" "_Bool" "_Complex" "size_t" "ssize_t" "ptrdiff_t" "intptr_t" "uintptr_t"
            "intmax_t" "uintmax_t" "int8_t" "int16_t" "int32_t" "int64_t" "uint8_t" "uint16_t" "uint32_t" "uint64_t";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(C)]

        fn a_function_colors_its_kinds_keywords_name_and_numbers() {
            "static unsigned int count(const char *s) { return 0x1Fu + 2.5e-3f; }" => [
                Keyword("static"), Type("unsigned"), Type("int"), Function("count"), Keyword("const"), Type("char"),
                Operator("*"), Keyword("return"), Number("0x1Fu"), Operator("+"), Number("2.5e-3f"),
            ],
        }

        fn numbers_take_their_prefixes_suffixes_and_separators() {
            "a = 0b1010 + 0777 + 1'000'000ull + .5 + 1e10L;" => [
                Operator("="), Number("0b1010"), Operator("+"), Number("0777"), Operator("+"),
                Number("1'000'000ull"), Operator("+"), Number(".5"), Operator("+"), Number("1e10L"),
            ],
        }

        fn literal_constants_are_colored_as_keywords() {
            "p = NULL; q = nullptr; ok = true || false || TRUE;" => [
                Operator("="), Keyword("NULL"), Operator("="), Keyword("nullptr"), Operator("="), Keyword("true"),
                Operator("||"), Keyword("false"), Operator("||"), Keyword("TRUE"),
            ],
        }

        fn strings_and_chars_keep_their_escapes_and_prefixes() {
            r#"puts("a \"b\" c"); c = '\''; w = L"wide"; s = u8"x"; k = U'z';"# => [
                Function("puts"), String("\"a \\\"b\\\" c\""), Operator("="), String(r"'\''"), Operator("="),
                String("L\"wide\""), Operator("="), String("u8\"x\""), Operator("="), String("U'z'"),
            ],
        }

        fn comments_run_to_the_end_of_the_line_or_their_close() {
            r#"x = 1; /* one */ y = 2; // two "quoted""# => [
                Operator("="), Number("1"), Comment("/* one */"), Operator("="), Number("2"),
                Comment("// two \"quoted\""),
            ],
        }

        fn a_directive_and_its_header_are_colored() {
            "#include <stdio.h>" => [Keyword("#include"), String("<stdio.h>")],
            r#"  #  include "local.h""# => [Keyword("#  include"), String(r#""local.h""#)],
            "#define MAX(a, b) ((a) > (b) ? (a) : (b))" => [
                Keyword("#define"), Number("MAX"), Operator(">"), Operator("?"),
            ],
            "#endif // DONE" => [Keyword("#endif"), Comment("// DONE")],
        }

        fn a_hash_after_code_is_not_a_directive() {
            "x # y" => [],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "int x; /* starts" => ([Type("int"), Comment("/* starts")], C(State::Block)),
            r#"  #include "not code""# => ([Comment(r#"  #include "not code""#)], C(State::Block)),
            "ends */ return 1;" => [Comment("ends */"), Keyword("return"), Number("1")],
        }

        fn a_trailing_backslash_continues_a_string_or_a_line_comment() {
            r#"s = "one \"# => ([Operator("="), String("\"one \\")], C(State::Quoted)),
            "two\" + 1" => [String("two\""), Operator("+"), Number("1")],
            r"// one \" => ([Comment(r"// one \")], C(State::Line)),
            "two" => [Comment("two")],
        }

        fn unterminated_strings_and_chars_end_with_the_line() {
            "s = \"open" => [Operator("="), String("\"open")],
            "c = 'x" => [Operator("="), String("'x")],
            "#include <open" => [Keyword("#include"), String("<open")],
        }

        fn a_raw_string_is_carried_until_its_delimiter_closes_it() {
            r#"auto s = R"x(one )" still"# => (
                [Type("auto"), Operator("="), String(r#"R"x(one )" still"#)],
                C(State::Raw { delimiter: [120, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], len: 1 }),
            ),
            "two)x\"; int y;" => [String("two)x\""), Type("int")],
        }

        fn a_raw_string_without_a_delimiter_closes_on_its_line() {
            r#"R"(a\b)" + 1"# => [String("R\"(a\\b)\""), Operator("+"), Number("1")],
        }

        fn cpp_keywords_are_colored() {
            "template <typename T> class Box : public Base { virtual void f() override; };" => [
                Keyword("template"), Operator("<"), Keyword("typename"), Type("T"), Operator(">"), Keyword("class"),
                Type("Box"), Keyword("public"), Keyword("virtual"), Type("void"), Function("f"), Keyword("override"),
            ],
            "namespace io { using std::size_t; }" => [Keyword("namespace"), Keyword("using"), Type("size_t")],
        }

        fn non_ascii_text_is_stepped_over_whole() {
            r#"名前 = "東京"; // ü"# => [Operator("="), String(r#""東京""#), Comment("// ü")],
            "café(1)" => [Function("café"), Number("1")],
        }

        fn an_empty_line_has_no_runs_and_keeps_its_state() {
            "" => [],
            "/*" => ([Comment("/*")], C(State::Block)),
            "" => ([], C(State::Block)),
        }

        fn a_name_shaped_as_the_type_of_a_declaration_is_a_type() {
            "static std::string mangle(StringRef name, Mangler &m);" => [
                Keyword("static"), Type("string"), Function("mangle"), Type("StringRef"), Type("Mangler"),
                Operator("&"),
            ],
            "const DataLayout* dl = (Layout *)p;" => [
                Keyword("const"), Type("DataLayout"), Operator("*"), Operator("="), Type("Layout"), Operator("*"),
            ],
            "std::vector<Point> points; Box<int> *b;" => [
                Type("vector"), Operator("<"), Type("Point"), Operator(">"), Type("Box"), Operator("<"), Type("int"),
                Operator(">"), Operator("*"),
            ],
            "struct node; class A {}; enum class Mode : int {};" => [
                Keyword("struct"), Type("node"), Keyword("class"), Type("A"), Keyword("enum"), Keyword("class"),
                Type("Mode"), Type("int"),
            ],
            "GlobalValue::LinkageTypes l = Type::get(llvm::x);" => [
                Type("GlobalValue"), Type("LinkageTypes"), Operator("="), Type("Type"), Function("get"),
            ],
            "auto f = dyn_cast<Function>(g);" => [
                Type("auto"), Operator("="), Function("dyn_cast"), Operator("<"), Type("Function"), Operator(">"),
            ],
        }

        fn a_product_a_comparison_or_a_directive_has_no_type() {
            "x = a * b + c*d; f(a & b); if (i < n && n > m) {}" => [
                Operator("="), Operator("*"), Operator("+"), Operator("*"), Function("f"), Operator("&"),
                Keyword("if"), Operator("<"), Operator("&&"), Operator(">"),
            ],
            "#pragma clang diagnostic push" => [Keyword("#pragma")],
        }

        fn a_name_in_capitals_is_a_constant_though_it_is_called_but_a_lone_capital_is_plain() {
            "int n = MAX_LEN + MIN(a, b) + N + Point;" => [
                Type("int"), Operator("="), Number("MAX_LEN"), Operator("+"), Number("MIN"), Operator("+"),
                Operator("+"),
            ],
        }
    }
}
