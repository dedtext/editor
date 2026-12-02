//! JavaScript, TypeScript, JSX and TSX

mod jsx;

use crate::look::{Bracket, Look};
use crate::{Carried, FIELDS, Lexer, Token, conventional, name_byte};

/// The state that a line of JavaScript, TypeScript and their JSX carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A block comment, closed by `*/`.
    Block,
    /// A template literal, inside `depth` braces of a `${` substitution.
    ///
    /// A substitution that spans lines is colored as part of the template, while one that closes on its line is code.
    Template { depth: u32 },
    /// JSX, in the frames that are open.
    Jsx(jsx::Frames),
}

impl Lexer<'_> {
    pub(crate) fn javascript(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::JavaScript(State::Block) if !self.closes(0, b"*/", Token::Comment) => {
                return carried;
            }
            Carried::JavaScript(State::Template { depth }) => {
                if let Some(depth) = self.js_template(0, depth) {
                    return Carried::JavaScript(State::Template { depth });
                }
            }
            Carried::JavaScript(State::Jsx(frames)) => {
                if let Some(frames) = self.jsx_resume(frames.as_slice()) {
                    return Carried::JavaScript(State::Jsx(frames));
                }
            }
            _ => {}
        }
        let value = matches!(carried, Carried::JavaScript(State::Template { .. } | State::Jsx(_)));
        self.javascript_code(value, false, 0).0
    }

    /// Lexes TypeScript, where a `<` never opens JSX.
    pub(crate) fn typescript(&mut self, carried: Carried) -> Carried {
        self.jsx = false;
        let carried = self.javascript(carried);
        self.jsx = true;
        carried
    }

    /// Lexes code to the end of the line or to its closing `}`.
    ///
    /// The code starts `braces` deep, and as a value where `value` is true. The result is the state carried to the next
    /// line. Where the code is nested, the result also has the braces still open if the line ends first, and otherwise
    /// the cursor stops on the closing `}`.
    fn javascript_code(
        &mut self,
        mut value: bool,
        nested: bool,
        mut braces: u32,
    ) -> (Carried, Option<u32>) {
        // Whether the token before is one after which a primitive type's name is a kind, such as `:` or `|`.
        let mut typed = Typed::No;
        // Whether the token before is a `.`, after which a name is a property and never a keyword.
        let mut dot = false;
        // Whether the word before is `new`, after which a capitalized name is a type though it is called.
        let mut new = false;
        // Whether the word before is `type`, after which a name assigned a function's type is a type.
        let mut alias = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            if matches!(b, b' ' | b'\t' | b'\r') {
                self.at += 1;
                continue;
            }
            let after_typed = std::mem::replace(&mut typed, Typed::No);
            let after_dot = std::mem::replace(&mut dot, false);
            let after_new = std::mem::replace(&mut new, false);
            let after_alias = std::mem::replace(&mut alias, false);
            match b {
                b'}' if nested && braces == 0 => return (Carried::Code, None),
                b'/' if self.peek(1) == Some(b'/') => {
                    self.color_rest(from, Token::Comment);
                }
                b'/' if self.peek(1) == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        return (Carried::JavaScript(State::Block), Some(braces));
                    }
                    (typed, dot, new, alias) = (after_typed, after_dot, after_new, after_alias);
                }
                b'\'' | b'"' => {
                    self.at += 1;
                    quoted(self, b);
                    self.push(from, Token::String);
                    value = true;
                }
                b'`' => {
                    self.at += 1;
                    if let Some(depth) = self.js_template(from, 0) {
                        return (Carried::JavaScript(State::Template { depth }), Some(braces));
                    }
                    value = true;
                }
                b'0'..=b'9' => {
                    self.number(&[]);
                    self.push(from, Token::Number);
                    value = true;
                }
                b'.' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                    self.number(&[]);
                    self.push(from, Token::Number);
                    value = true;
                }
                b'/' if !value && regex(self) => {
                    self.push(from, Token::String);
                    value = true;
                }
                b if word_byte(b) => {
                    while self.peek(0).is_some_and(word_byte) {
                        self.at += 1;
                    }
                    let text = self.text;
                    let word = text.get(from..self.at).unwrap_or_default();
                    let rest = text.get(self.at..).unwrap_or_default();
                    let called = called(rest, &mut self.look)
                        || (!after_alias && assigned_function(rest, &mut self.look));
                    value = true;
                    let token = if after_dot {
                        called.then_some(Token::Function)
                    } else if matches!(word, b"NaN" | b"Infinity") {
                        Some(Token::Number)
                    } else if constant(word) {
                        Some(Token::Keyword)
                    } else if kind(word) && after_typed.admits(rest) {
                        Some(Token::Type)
                    } else if matches!(word, b"this" | b"super") || builtin(word) {
                        Some(Token::Builtin)
                    } else if keyword(word) {
                        (value, new, alias) = (false, word == b"new", word == b"type");
                        typed = if word == b"as" { Typed::Any } else { Typed::No };
                        Some(Token::Keyword)
                    } else {
                        // A constant is one though it is called, and a capitalized call is a function but after `new`.
                        match conventional(word) {
                            Some(Token::Number) => Some(Token::Number),
                            Some(Token::Type) if after_new || !called => Some(Token::Type),
                            _ => called.then_some(Token::Function),
                        }
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                }
                b')' | b']' => {
                    self.at += 1;
                    value = true;
                }
                b'<' if !value && self.jsx && self.jsx_starts() => match self.jsx_element() {
                    None => value = true,
                    Some(frames) => return (Carried::JavaScript(State::Jsx(frames)), Some(braces)),
                },
                b'.' if self.peek(1) == Some(b'.') && self.peek(2) == Some(b'.') => {
                    self.at += 3;
                    value = false;
                }
                b'?' if self.peek(1) == Some(b'.') => {
                    self.at += 2;
                    value = false;
                    dot = true;
                }
                b if OPERATORS.contains(&b) => {
                    // A `/` after another operator starts a regex, as in `!/x/`, so the run stops before it.
                    self.at += 1;
                    while self.peek(0).is_some_and(|b| OPERATORS.contains(&b) && b != b'/') {
                        self.at += 1;
                    }
                    self.push(from, Token::Operator);
                    value = false;
                    typed = match &self.text[from..self.at] {
                        b"|" | b"&" | b"<" | b"=>" => Typed::Before,
                        _ => Typed::No,
                    };
                }
                _ => {
                    self.step();
                    value = false;
                    match b {
                        b':' => typed = Typed::Any,
                        b',' => typed = Typed::Before,
                        b'.' => dot = true,
                        b'{' => braces += 1,
                        b'}' => braces = braces.saturating_sub(1),
                        _ => {}
                    }
                }
            }
        }
        (Carried::Code, nested.then_some(braces))
    }

    /// Colors a template from `from` to its closing backtick or the line's end.
    ///
    /// The cursor starts past the backtick, or at the line's start `depth` braces deep in a substitution left open.
    /// A substitution that closes on its line is colored as code, wrapped in the builtin color of its `${` and `}`.
    /// One left open at the end of the line returns the depth of its braces, and is colored as part of the template.
    fn js_template(&mut self, mut from: usize, mut depth: u32) -> Option<u32> {
        while let Some(&b) = self.text.get(self.at) {
            self.at += 1;
            match b {
                b'\\' if self.at < self.text.len() => self.step(),
                b'`' if depth == 0 => {
                    self.push(from, Token::String);
                    return None;
                }
                b'$' if depth == 0 && self.peek(0) == Some(b'{') && self.fields < FIELDS => {
                    self.at -= 1;
                    let pushed = self.tokens.len();
                    self.push(from, Token::String);
                    let start = self.at;
                    self.at += 2;
                    match self.substitution(start) {
                        None => from = self.at,
                        Some(open) => {
                            self.tokens.truncate(pushed);
                            self.color_rest(from, Token::String);
                            return Some(open + 1);
                        }
                    }
                }
                b'{' if depth > 0 => depth += 1,
                b'}' if depth > 0 => depth -= 1,
                _ => {}
            }
        }
        self.push(from, Token::String);
        Some(depth)
    }

    /// Colors a substitution at `start` and gives braces left open at the line's end.
    ///
    /// The code inside keeps its own colors, and the substitution's other bytes take the builtin color.
    fn substitution(&mut self, start: usize) -> Option<u32> {
        let before = self.tokens.len();
        self.fields += 1;
        let (carried, open) = self.javascript_code(false, true, 0);
        self.fields -= 1;
        if carried != Carried::Code || open.is_some() {
            self.tokens.truncate(before);
            return Some(open.unwrap_or(0));
        }
        self.at += 1;
        let inner = self.tokens.split_off(before);
        let mut cursor = start;
        for (range, token) in inner {
            if cursor < range.start {
                self.tokens.push((cursor..range.start, Token::Builtin));
            }
            cursor = range.end;
            self.tokens.push((range, token));
        }
        self.tokens.push((cursor..self.at, Token::Builtin));
        None
    }
}

/// The bytes of JavaScript's operators.
const OPERATORS: &[u8] = b"=+-*/%<>!~^&|?";

/// The place after a token where a primitive type's name may be a kind rather than a variable.
#[derive(Clone, Copy)]
enum Typed {
    No,
    /// Any name after a `:` or `as` is a kind.
    Any,
    /// The name after a token such as `<`, `|` or `,` is a kind if a token of a type follows it.
    Before,
}

impl Typed {
    /// Whether a primitive type's name followed by `rest` is a kind.
    fn admits(self, rest: &[u8]) -> bool {
        match self {
            Typed::No => false,
            Typed::Any => true,
            Typed::Before => {
                rest.trim_ascii_start().first().is_none_or(|b| b">,|&[;=)".contains(b))
            }
        }
    }
}

/// Reads past a string closed by `quote` or the end of the line.
fn quoted(lexer: &mut Lexer, quote: u8) {
    while let Some(&b) = lexer.text.get(lexer.at) {
        lexer.at += 1;
        if b == quote {
            return;
        }
        if b == b'\\' && lexer.at < lexer.text.len() {
            lexer.step();
        }
    }
}

/// Reads a regex literal at the cursor that closes on this line.
///
/// The cursor stays put when it does not, as a `/` after `<` or before `>` closes a JSX tag instead.
fn regex(lexer: &mut Lexer) -> bool {
    let before = lexer.at.checked_sub(1).and_then(|at| lexer.text.get(at));
    if before == Some(&b'<') || matches!(lexer.peek(1), None | Some(b'>')) {
        return false;
    }
    // Once one regex of the line did not close, a later one closes only before its first class. A scan that reaches the
    // end of a class goes on as the one that failed did.
    if lexer.look.as_ref().is_some_and(|look| look.open_regex) {
        let text = lexer.text;
        let end =
            lexer.look.get_or_insert_default().end_regex.find(&text[lexer.at + 1..], |rest| {
                let before = &text[..text.len() - rest.len()];
                let escapes = || before.iter().rev().take_while(|b| **b == b'\\').count();
                matches!(rest[0], b'/' | b'[') && escapes().is_multiple_of(2)
            });
        if end.is_none_or(|end| text[lexer.at + 1 + end] == b'[') {
            return false;
        }
    }
    let (mut at, mut class) = (lexer.at + 1, false);
    while let Some(&b) = lexer.text.get(at) {
        at += 1;
        match b {
            b'\\' => at += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                while lexer.text.get(at).is_some_and(|b| word_byte(*b)) {
                    at += 1;
                }
                lexer.at = at;
                return true;
            }
            _ => {}
        }
    }
    lexer.look.get_or_insert_default().open_regex = true;
    false
}

/// Whether `b` is a byte of a name.
fn word_byte(b: u8) -> bool {
    name_byte(b) || b == b'$'
}

/// Whether `word` is a literal constant, such as `true` or `null`.
fn constant(word: &[u8]) -> bool {
    matches!(word, b"true" | b"false" | b"null" | b"undefined")
}

/// Whether `word` is a global that is colored as a builtin.
fn builtin(word: &[u8]) -> bool {
    matches!(word, b"arguments" | b"module" | b"console" | b"window" | b"document")
}

/// Whether `rest` assigns the name before it a function.
///
/// The function is one of these, after `=` or `:` and an optional `async`:
///
///   - a `function` expression;
///   - an arrow with its parameters in parentheses, with optional type arguments before them and an optional return
///     type before its `=>`;
///   - an arrow with one parameter, as in `x => x`.
fn assigned_function(rest: &[u8], look: &mut Option<Box<Look>>) -> bool {
    let rest = rest.trim_ascii_start();
    let rest = match rest {
        [b'=', b'=' | b'>', ..] => return false,
        [b'=' | b':', rest @ ..] => rest.trim_ascii_start(),
        _ => return false,
    };
    fn word<'r>(rest: &'r [u8], word: &[u8]) -> Option<&'r [u8]> {
        rest.strip_prefix(word).filter(|after| !after.first().is_some_and(|b| word_byte(*b)))
    }
    let rest = word(rest, b"async").map_or(rest, <[u8]>::trim_ascii_start);
    if word(rest, b"function").is_some() {
        return true;
    }
    let rest = match rest.first() {
        Some(b'<') => match look.get_or_insert_default().angle.byte(rest, b'>') {
            Some(close) => rest[close + 1..].trim_ascii_start(),
            None => return false,
        },
        _ => rest,
    };
    let after = if rest.first() == Some(&b'(') {
        let end = look.get_or_insert_default().parens.close(rest, |b| match b {
            b'(' => Bracket::Open,
            b')' => Bracket::Close,
            _ => Bracket::Other,
        });
        let Some(end) = end else {
            return false;
        };
        let after = rest[end + 1..].trim_ascii_start();
        match after.strip_prefix(b":") {
            Some(typed) => {
                let end = look
                    .get_or_insert_default()
                    .end
                    .find(typed, |rest| matches!(rest[0], b';' | b'='));
                return end.is_some_and(|end| typed[end..].starts_with(b"=>"));
            }
            None => after,
        }
    } else {
        let name = rest.iter().take_while(|b| word_byte(**b)).count();
        if name == 0 {
            return false;
        }
        rest[name..].trim_ascii_start()
    };
    after.starts_with(b"=>")
}

/// Whether `word` names a TypeScript primitive type.
fn kind(word: &[u8]) -> bool {
    words! {word; b"string" b"number" b"boolean" b"any" b"unknown" b"never" b"void" b"object" b"bigint" b"symbol"}
}

/// Whether `word` is a JavaScript or TypeScript keyword, counting the contextual ones wherever they appear.
fn keyword(word: &[u8]) -> bool {
    words! {word;
        b"var" b"let" b"const" b"function" b"return" b"if" b"else" b"for" b"while" b"do" b"switch" b"case" b"default"
        b"break" b"continue" b"new" b"delete" b"typeof" b"instanceof" b"in" b"of" b"class" b"extends" b"import"
        b"export" b"from" b"as" b"async" b"await" b"yield" b"try" b"catch" b"finally" b"throw" b"void" b"with" b"static"
        b"get" b"set" b"interface" b"type" b"enum" b"implements" b"declare" b"namespace" b"module" b"readonly" b"public"
        b"private" b"protected" b"abstract" b"override" b"keyof" b"infer" b"is" b"satisfies"
    }
}

/// Whether `rest` calls the name before it.
///
/// `rest` calls the name where `rest` starts with any of these:
///
///   - `(`, `?.(` or TypeScript's non-null `!(`;
///   - TypeScript's type arguments, as in `<T>(`, which have only names, spaces and the bytes `,.[]|&<>` inside;
///   - a template, which tags it.
fn called(rest: &[u8], look: &mut Option<Box<Look>>) -> bool {
    let rest = rest.strip_prefix(b"?.").or_else(|| rest.strip_prefix(b"!")).unwrap_or(rest);
    match rest.first() {
        Some(b'(' | b'`') => true,
        Some(b'<') => {
            let end = look.get_or_insert_default().angles.close(rest, |b| match b {
                b'<' => Bracket::Open,
                b'>' => Bracket::Close,
                b',' | b'.' | b'[' | b']' | b'|' | b'&' | b' ' => Bracket::Other,
                b if word_byte(b) => Bracket::Other,
                _ => Bracket::Stop,
            });
            end.is_some_and(|end| rest.get(end + 1) == Some(&b'('))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use super::jsx::frames;
    use crate::tests::cases;
    use crate::{Carried, Lang, Token, line};

    fn runs(text: &str) -> Vec<(&str, Token)> {
        let (tokens, carried) = line(Lang::JavaScript, Carried::Code, text);
        assert_eq!(carried, Carried::Code);
        tokens.into_iter().map(|(range, token)| (&text[range], token)).collect()
    }

    #[test]
    fn elements_nested_past_the_limit_are_lexed_without_overflowing() {
        for opener in ["{<a>", "<a b={", "<a>{", "${<a>", "`${<a>{"] {
            let (tokens, _) = line(Lang::JavaScript, Carried::Code, &opener.repeat(50_000));
            assert!(!tokens.is_empty(), "{opener}");
        }
    }

    #[test]
    fn numbers_take_every_base_separator_exponent_and_bigint_suffix() {
        let numbers =
            ["0xFF_FF", "0o17", "0b1010", "1_000_000", "1.5e-10", "2E+3", ".5", "10n", "3.14"];
        for number in numbers {
            assert_eq!(runs(number), [(number, Token::Number)]);
        }
        assert_eq!(
            runs("NaN + Infinity"),
            [("NaN", Token::Number), ("+", Token::Operator), ("Infinity", Token::Number)]
        );
    }

    #[test]
    fn a_long_minified_line_colors_every_statement() {
        let statement = "function f(a){return a/2>1?\"big\":/x/.test(a)}var b=0x1f;";
        let text = statement.repeat(5000);
        let (tokens, carried) = line(Lang::JavaScript, Carried::Code, &text);
        assert_eq!(carried, Carried::Code);
        assert_eq!(tokens.len(), 5000 * 14);
        assert!(tokens.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start));
    }

    #[test]
    fn an_empty_line_has_no_runs_and_keeps_its_state() {
        assert_eq!(line(Lang::JavaScript, Carried::Code, ""), (Vec::new(), Carried::Code));
        let template = Carried::JavaScript(State::Template { depth: 1 });
        assert_eq!(line(Lang::JavaScript, template, ""), (Vec::new(), template));
    }

    cases! {
        #![lang(JavaScript)]

        fn keywords_strings_numbers_comments_and_calls_are_colored() {
            r#"const name = greet('a\'b', "c", 42); // done"# => [
                Keyword("const"), Operator("="), Function("greet"), String(r"'a\'b'"), String(r#""c""#), Number("42"),
                Comment("// done"),
            ],
            "if (x === null || y !== undefined) return true;" => [
                Keyword("if"), Operator("==="), Keyword("null"), Operator("||"), Operator("!=="),
                Keyword("undefined"), Keyword("return"), Keyword("true"),
            ],
        }

        fn a_property_is_never_a_keyword_and_a_called_one_is_a_function() {
            "promise.catch(fail).default" => [Function("catch")],
            "item?.delete()" => [Function("delete")],
        }

        fn typescript_keywords_and_primitive_kinds_after_a_colon_are_colored() {
            "export interface Shape { readonly size: number; label?: string }" => [
                Keyword("export"), Keyword("interface"), Type("Shape"), Keyword("readonly"), Type("number"),
                Operator("?"), Type("string"),
            ],
            "type Key = keyof typeof table satisfies object" => [
                Keyword("type"), Type("Key"), Operator("="), Keyword("keyof"), Keyword("typeof"),
                Keyword("satisfies"),
            ],
            "let number = 1" => [Keyword("let"), Operator("="), Number("1")],
        }

        fn a_slash_after_a_value_divides_and_elsewhere_starts_a_regex() {
            "a / b / c" => [Operator("/"), Operator("/")],
            "f(x) / 2 / y[0]" => [Function("f"), Operator("/"), Number("2"), Operator("/"), Number("0")],
            "x = /ab+c/g" => [Operator("="), String("/ab+c/g")],
            r"s.replace(/[/\]]+/gu, '')" => [Function("replace"), String(r"/[/\]]+/gu"), String("''")],
            r"return /\d+/.test(s)" => [Keyword("return"), String(r"/\d+/"), Function("test")],
            "this / 2" => [Builtin("this"), Operator("/"), Number("2")],
        }

        fn an_element_colors_its_tags_attributes_and_code_and_leaves_its_text_plain() {
            r#"return <a href="/x" on={go(1)}>Don't {n} go</a>;"# => [
                Keyword("return"), Operator("<"), Keyword("a"), Decorator("href"), Operator("="), String(r#""/x""#),
                Decorator("on"), Operator("="), Function("go"), Number("1"), Operator(">"), Operator("</"),
                Keyword("a"), Operator(">"),
            ],
            "x = <Box.Item size={2} />, y = a < b" => [
                Operator("="), Operator("<"), Type("Box"), Decorator("size"), Operator("="), Number("2"),
                Operator("/>"), Operator("="), Operator("<"),
            ],
            "f(<><b>1</b></>)" => [
                Function("f"), Operator("<"), Operator(">"), Operator("<"), Keyword("b"), Operator(">"),
                Operator("</"), Keyword("b"), Operator(">"), Operator("</"), Operator(">"),
            ],
        }

        fn type_arguments_after_a_value_or_before_a_call_are_not_an_element() {
            "const f = <T,>(x: T) => x; g = <T extends A>(x: T) => x" => [
                Keyword("const"), Function("f"), Operator("="), Operator("<"), Type("T"), Operator(">"), Type("T"),
                Operator("=>"), Function("g"), Operator("="), Operator("<"), Type("T"), Keyword("extends"), Type("A"),
                Operator(">"), Type("T"), Operator("=>"),
            ],
            "h = <T>(x: T) => x" => [
                Function("h"), Operator("="), Operator("<"), Type("T"), Operator(">"), Type("T"), Operator("=>"),
            ],
        }

        fn an_element_is_carried_across_lines_with_its_tags_text_and_code() {
            "return (" => [Keyword("return")],
            "  <div" => ([Operator("<"), Keyword("div")], JavaScript(State::Jsx(frames(&[0x40])))),
            "    className={x ? 'a' : 'b'}>" => (
                [Decorator("className"), Operator("="), Operator("?"), String("'a'"), String("'b'"), Operator(">")],
                JavaScript(State::Jsx(frames(&[0x81]))),
            ),
            "    It's {items.map((i) => (" => (
                [Function("map"), Operator("=>")],
                JavaScript(State::Jsx(frames(&[0x81, 0x00]))),
            ),
            "      <li key={i}>{i}</li>" => (
                [
                    Operator("<"), Keyword("li"), Decorator("key"), Operator("="), Operator(">"), Operator("</"),
                    Keyword("li"), Operator(">"),
                ],
                JavaScript(State::Jsx(frames(&[0x81, 0x00]))),
            ),
            "    ))}" => ([], JavaScript(State::Jsx(frames(&[0x81])))),
            "  </div>" => [Operator("</"), Keyword("div"), Operator(">")],
            ");" => [],
        }

        #[lang(TypeScript)]
        fn typescript_reads_a_cast_and_never_an_element() {
            "const w = <any>window;" => [
                Keyword("const"), Operator("="), Operator("<"), Type("any"), Operator(">"), Builtin("window"),
            ],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "let a /* open" => ([Keyword("let"), Comment("/* open")], JavaScript(State::Block)),
            "" => ([], JavaScript(State::Block)),
            "still" => ([Comment("still")], JavaScript(State::Block)),
            "end */ new" => [Comment("end */"), Keyword("new")],
            "a /* b */ / c" => [Comment("/* b */"), Operator("/")],
        }

        fn a_template_is_carried_across_lines_with_its_substitutions_until_it_closes() {
            "const s = `a ${b ? `x` : {" => (
                [Keyword("const"), Operator("="), String("`a ${b ? `x` : {")],
                JavaScript(State::Template { depth: 2 }),
            ),
            "}} line" => ([String("}} line")], JavaScript(State::Template { depth: 0 })),
            r"\` end` / 2" => [String(r"\` end`"), Operator("/"), Number("2")],
        }

        fn unterminated_strings_and_regexes_end_with_the_line() {
            "'open" => [String("'open")],
            r#""escaped at end\"# => [String(r#""escaped at end\"#)],
            "x = /never closed" => [Operator("="), Operator("/")],
            "/" => [Operator("/")],
            "1e" => [Number("1e")],
        }

        fn non_ascii_names_strings_and_comments_keep_whole_chars() {
            "const 名前 = '東京' + café(ü) // ✓" => [
                Keyword("const"), Operator("="), String("'東京'"), Operator("+"), Function("café"), Comment("// ✓"),
            ],
            "x = /é[ü/]/u" => [Operator("="), String("/é[ü/]/u")],
        }

        fn a_substitution_that_closes_on_its_line_is_code_in_the_builtin_color() {
            "`a ${f(x) + 1} b`" => [
                String("`a "), Builtin("${"), Function("f"), Builtin("(x) "), Operator("+"), Builtin(" "), Number("1"),
                Builtin("}"), String(" b`"),
            ],
            "`${`in ${n}`}`" => [
                String("`"), Builtin("${"), String("`in "), Builtin("${n}"), String("`"), Builtin("}"), String("`"),
            ],
            "`${{ a: 1 }.a}`" => [
                String("`"), Builtin("${{ a: "), Number("1"), Builtin(" }.a}"), String("`"),
            ],
        }

        fn a_name_assigned_a_function_is_a_function() {
            "const settle = () => {" => [Keyword("const"), Function("settle"), Operator("="), Operator("=>")],
            "const f = async x => x" => [Keyword("const"), Function("f"), Operator("="), Keyword("async"), Operator("=>")],
            "const fileOf = (t: string): string | undefined => t" => [
                Keyword("const"), Function("fileOf"), Operator("="), Type("string"), Type("string"), Operator("|"),
                Keyword("undefined"), Operator("=>"),
            ],
            "  answer: function (job) {" => [Function("answer"), Keyword("function")],
            "this.done = () => 1" => [Builtin("this"), Function("done"), Operator("="), Operator("=>"), Number("1")],
            "const Button = (props) => null" => [
                Keyword("const"), Function("Button"), Operator("="), Operator("=>"), Keyword("null"),
            ],
            "const n = (a) + 1; x == (y) => z" => [
                Keyword("const"), Operator("="), Operator("+"), Number("1"), Operator("=="), Operator("=>"),
            ],
        }

        fn a_browser_global_is_a_builtin_but_not_as_a_property() {
            "console.log(window.document)" => [Builtin("console"), Function("log"), Builtin("window")],
        }

        fn a_primitive_kind_is_a_type_where_a_type_is_written() {
            "let m: Map<string, number[]> = new Map()" => [
                Keyword("let"), Type("Map"), Operator("<"), Type("string"), Type("number"), Operator(">"),
                Operator("="), Keyword("new"), Type("Map"),
            ],
            "type F = (a: unknown) => void | never" => [
                Keyword("type"), Type("F"), Operator("="), Type("unknown"), Operator("=>"), Type("void"),
                Operator("|"), Type("never"),
            ],
            "f(x as string, i < number + 1)" => [
                Function("f"), Keyword("as"), Type("string"), Operator("<"), Operator("+"), Number("1"),
            ],
        }

        fn a_constant_is_a_number_and_a_capitalized_name_a_type_unless_it_is_called_without_new() {
            "const MAX_ID = Point.of(LIMIT(), new Map(), Make(), x.FIELD)" => [
                Keyword("const"), Number("MAX_ID"), Operator("="), Type("Point"), Function("of"), Number("LIMIT"),
                Keyword("new"), Type("Map"), Function("Make"),
            ],
        }
    }
}
