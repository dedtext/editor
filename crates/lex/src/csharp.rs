use crate::clike::{Byte, CLike, Pending, Syntax};
use crate::{After, Carried, Fraction, Lexer, Token, name_byte};

/// The state that a line of C# carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside `/* */`, closed by the first `*/`.
    Block,
    /// Inside a verbatim string such as `@"`.
    ///
    /// The holes of an interpolated one are read only within a line, so a hole that spans lines is not carried.
    Verbatim { interpolated: bool },
    /// Inside a raw string that a run of `quotes` quotes closes.
    Raw { quotes: u8 },
}

#[derive(Default)]
pub(crate) struct CSharp {
    pending: Pending,
}

impl CLike<'_> for CSharp {
    const SYNTAX: Syntax<'static> =
        Syntax { quotes: b"'", fraction: Fraction::BeforeDigit, extra: b"\"$@[.", ..Syntax::C };

    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        match carried {
            Carried::CSharp(State::Block) => {
                (!lexer.closes(0, b"*/", Token::Comment)).then_some(carried)
            }
            Carried::CSharp(State::Verbatim { interpolated }) => {
                let closed = lexer.csharp_quoted(true, interpolated);
                lexer.push(0, Token::String);
                (!closed).then_some(carried)
            }
            Carried::CSharp(State::Raw { quotes }) => lexer.csharp_raw(0, quotes),
            Carried::Code => {
                lexer.csharp_directive();
                None
            }
            _ => None,
        }
    }

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            b'"' | b'$' | b'@' => {
                if let Some(left) = lexer.csharp_string(from) {
                    return Byte::Open(left);
                }
            }
            // The second `.` of a range such as `1..5` does not start a number.
            b'.' if lexer.text.get(from.wrapping_sub(1)) == Some(&b'.') => lexer.at += 1,
            b'[' if lexer.text[..from].iter().all(|b| matches!(b, b' ' | b'\t')) => {
                lexer.at += 1;
                lexer.csharp_attribute();
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let was = self.pending.at(lexer, from);
        let word = lexer.word_bytes();
        let class = token(word);
        let token = match word {
            _ if was == After::Type && !matches!(class, Some(Token::Keyword | Token::Builtin)) => {
                Some(Token::Type)
            }
            b"true" | b"false" | b"null" => Some(Token::Keyword),
            _ if class.is_some() => class,
            _ if lexer.peek(0) == Some(b'(') => Some(Token::Function),
            _ => None,
        };
        let after = match word {
            b"class" | b"struct" | b"interface" | b"enum" | b"record" | b"new" => After::Type,
            _ => After::Nothing,
        };
        self.pending = Pending { after, end: lexer.at };
        if let Some(token) = token {
            lexer.push(from, token);
        }
        None
    }

    fn block(_depth: u32, _doc: bool) -> Carried {
        Carried::CSharp(State::Block)
    }
}

impl Lexer<'_> {
    /// Reads a string from its prefix of `$` and `@` at `from`.
    ///
    /// A `@` before a name is a verbatim name such as `@class`, which is plain, and any other prefix is skipped.
    fn csharp_string(&mut self, from: usize) -> Option<Carried> {
        let (mut dollars, mut verbatim) = (0, false);
        while let Some(b) = self.peek(0) {
            match b {
                b'$' => dollars += 1,
                b'@' if !verbatim => verbatim = true,
                _ => break,
            }
            self.at += 1;
        }
        if self.peek(0) != Some(b'"') {
            if verbatim && dollars == 0 {
                self.word_bytes();
            }
            return None;
        }
        let quotes = self.text[self.at..].iter().take_while(|b| **b == b'"').count();
        if quotes >= 3 && !verbatim {
            self.at += quotes;
            return self.csharp_raw(from, u8::try_from(quotes).unwrap_or(u8::MAX));
        }
        self.at += 1;
        let interpolated = dollars > 0;
        let closed = self.csharp_quoted(verbatim, interpolated);
        self.push(from, Token::String);
        // A regular string left open at the end of the line is colored to the end and carries nothing.
        (!closed && verbatim).then_some(Carried::CSharp(State::Verbatim { interpolated }))
    }

    /// Reads the rest of a string and returns whether it closed on this line.
    ///
    /// A string inside a hole of an interpolated string is read whole, so that its quotes do not close the outer one.
    fn csharp_quoted(&mut self, verbatim: bool, interpolated: bool) -> bool {
        let mut depth = 0_u32;
        while let Some(b) = self.peek(0) {
            match b {
                b'{' if interpolated && depth == 0 && self.peek(1) == Some(b'{') => self.at += 2,
                b'{' if interpolated => {
                    depth += 1;
                    self.at += 1;
                }
                b'}' if depth > 0 => {
                    depth -= 1;
                    self.at += 1;
                }
                b'"' | b'\'' if depth > 0 => {
                    self.at += 1;
                    self.string(&[b], true);
                }
                b'\\' if !verbatim => self.skip_escape(),
                b'"' if verbatim && self.peek(1) == Some(b'"') => self.at += 2,
                b'"' => {
                    self.at += 1;
                    return true;
                }
                _ => self.step(),
            }
        }
        false
    }

    /// Reads a raw string from `from` to a run of `quotes` quotes.
    fn csharp_raw(&mut self, from: usize, quotes: u8) -> Option<Carried> {
        let run = usize::from(quotes);
        let rest = self.text.get(self.at..).unwrap_or_default();
        let end = rest.windows(run).position(|window| window.iter().all(|b| *b == b'"'));
        self.at = end.map_or(self.text.len(), |end| self.at + end + run);
        // A run longer than the opening one is still part of the close, as the compiler reports it.
        while end.is_some() && self.peek(0) == Some(b'"') {
            self.at += 1;
        }
        self.push(from, Token::String);
        end.is_none().then_some(Carried::CSharp(State::Raw { quotes }))
    }

    /// Colors a directive where the line starts with `#`.
    fn csharp_directive(&mut self) {
        let Some(from) = self.directive() else { return };
        if self.text.get(from + 1) == Some(&b'!') {
            self.color_rest(from, Token::Comment);
            return;
        }
        let start = self.at;
        while self.peek(0).is_some_and(|b| b.is_ascii_alphabetic()) {
            self.at += 1;
        }
        let word = &self.text[start..self.at];
        self.push(from, Token::Keyword);
        if matches!(word, b"region" | b"endregion" | b"error" | b"warning") {
            let rest = self.at;
            self.color_rest(rest, Token::Comment);
        }
    }

    /// Colors the name of an attribute after the `[` that starts a line.
    fn csharp_attribute(&mut self) {
        loop {
            self.skip_blanks();
            let from = self.at;
            while self.peek(0).is_some_and(|b| name_byte(b) || b == b'.') {
                self.at += 1;
            }
            if from == self.at {
                return;
            }
            if self.peek(0) == Some(b':') && self.peek(1) != Some(b':') {
                self.push(from, Token::Keyword);
                self.at += 1;
                continue;
            }
            self.push(from, Token::Decorator);
            return;
        }
    }
}

/// Classifies a keyword, `this` or `base`, or a predefined type.
fn token(word: &[u8]) -> Option<Token> {
    words! {word;
        Builtin: b"this" b"base";
        Keyword: b"abstract" b"as" b"async" b"await" b"break" b"case" b"catch" b"checked" b"class" b"const" b"continue"
            b"default" b"delegate" b"do" b"else" b"enum" b"event" b"explicit" b"extern" b"finally" b"fixed" b"for"
            b"foreach" b"get" b"goto" b"if" b"implicit" b"in" b"init" b"interface" b"internal" b"is" b"lock"
            b"namespace" b"new" b"operator" b"out" b"override" b"params" b"partial" b"private" b"protected" b"public"
            b"readonly" b"record" b"ref" b"required" b"return" b"sealed" b"set" b"sizeof" b"stackalloc" b"static"
            b"struct" b"switch" b"throw" b"try" b"typeof" b"unchecked" b"unsafe" b"using" b"var" b"virtual" b"volatile"
            b"when" b"where" b"while" b"with" b"yield";
        Type: b"bool" b"byte" b"sbyte" b"char" b"decimal" b"double" b"float" b"int" b"uint" b"nint" b"nuint" b"long"
            b"ulong" b"short" b"ushort" b"object" b"string" b"void" b"dynamic";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(CSharp)]

        fn keywords_kinds_constants_and_called_names_are_colored() {
            "public static async Task<int> Get(string id) { return await Find(null, true); }" => [
                Keyword("public"), Keyword("static"), Keyword("async"), Type("int"), Function("Get"), Type("string"),
                Keyword("return"), Keyword("await"), Function("Find"), Keyword("null"), Keyword("true"),
            ],
            "x = y + z.w;" => [],
            "items.Select(i => i.Name)" => [Function("Select")],
        }

        fn the_name_after_a_declaring_keyword_or_new_is_a_type() {
            "public sealed record class Point : IShape" => [
                Keyword("public"), Keyword("sealed"), Keyword("record"), Keyword("class"), Type("Point"),
            ],
            "var list = new List<int>();" => [Keyword("var"), Keyword("new"), Type("List"), Type("int")],
            "Point p = new(1, 2);" => [Keyword("new"), Number("1"), Number("2")],
        }

        fn numbers_with_separators_suffixes_and_exponents_are_whole() {
            "1_000 0xFF_FF 0b1010 3.14 .5 1e-9 6.02E+23 10UL 2.5f 1.0m" => [
                Number("1_000"), Number("0xFF_FF"), Number("0b1010"), Number("3.14"), Number(".5"), Number("1e-9"),
                Number("6.02E+23"), Number("10UL"), Number("2.5f"), Number("1.0m"),
            ],
            "0x1e-2" => [Number("0x1e"), Number("2")],
            "1.ToString()" => [Number("1"), Function("ToString")],
            "a[1..5]" => [Number("1"), Number("5")],
        }

        fn strings_and_chars_keep_their_escapes_inside() {
            r#"s = "a \"quoted\" word" + '\'' + 'x';"# => [
                String(r#""a \"quoted\" word""#), String(r"'\''"), String("'x'"),
            ],
        }

        fn a_verbatim_string_doubles_its_quotes_and_ignores_backslashes() {
            r#"@"C:\dir\""x""" + y"# => [String(r#"@"C:\dir\""x""""#)],
        }

        fn an_interpolated_string_reads_the_strings_inside_its_holes() {
            r#"$"{{a}} {d["k"]} {x:N2}" + $@"{y}\" if"# => [
                String(r#"$"{{a}} {d["k"]} {x:N2}""#), String(r#"$@"{y}\""#), Keyword("if"),
            ],
        }

        fn a_verbatim_name_is_plain() {
            "var @class = 1;" => [Keyword("var"), Number("1")],
        }

        fn comments_run_to_the_end_of_the_line_or_to_their_close() {
            r#"x = 1; // a "note" if"# => [Number("1"), Comment(r#"// a "note" if"#)],
            "/// <summary>" => [Comment("/// <summary>")],
            "a /* b */ return" => [Comment("/* b */"), Keyword("return")],
        }

        fn a_directive_is_a_keyword_and_a_region_names_itself_in_a_comment() {
            "#if DEBUG && !TRACE" => [Keyword("#if")],
            "  #region Public API" => [Keyword("#region"), Comment(" Public API")],
            "#nullable enable" => [Keyword("#nullable")],
            "#!/usr/bin/env dotnet" => [Comment("#!/usr/bin/env dotnet")],
        }

        fn an_attribute_that_starts_a_line_is_a_decorator() {
            "    [Serializable]" => [Decorator("Serializable")],
            r#"[assembly: InternalsVisibleTo("Tests")]"# => [
                Keyword("assembly"), Decorator("InternalsVisibleTo"), String(r#""Tests""#),
            ],
            "x = a[i];" => [],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "x /* open" => ([Comment("/* open")], CSharp(State::Block)),
            "" => ([], CSharp(State::Block)),
            "end */ return" => [Comment("end */"), Keyword("return")],
        }

        fn a_verbatim_string_is_carried_across_lines_until_a_lone_quote() {
            "s = @\"one" => ([String("@\"one")], CSharp(State::Verbatim { interpolated: false })),
            r#"say ""hi"""# => ([String(r#"say ""hi"""#)], CSharp(State::Verbatim { interpolated: false })),
            "end\"; return" => [String("end\""), Keyword("return")],
        }

        fn a_raw_string_is_carried_until_a_run_of_its_quotes() {
            r#"s = $"""""# => ([String(r#"$"""""#)], CSharp(State::Raw { quotes: 4 })),
            r#"a """ b"# => ([String(r#"a """ b"#)], CSharp(State::Raw { quotes: 4 })),
            r#"""""; if"# => [String(r#""""""#), Keyword("if")],
            r#"x = """a "b" c""";"# => [String(r#""""a "b" c""""#)],
        }

        fn a_regular_string_left_open_carries_nothing() {
            "s = \"open" => [String("\"open")],
        }
    }
}
