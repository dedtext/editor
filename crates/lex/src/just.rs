//! Justfiles, whose recipes `just` runs.

use crate::{Carried, Lexer, Token};

/// The state that a line of a Justfile carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// The body of a recipe.
    Body,
    /// A string outside a body.
    Quoted { quote: u8, triple: bool },
}

/// The recipe that a line of a Justfile heads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recipe<'t> {
    pub name: &'t str,
    /// Whether a parameter has no default, so that just the name does not run the recipe.
    pub requires: bool,
}

/// Reads the recipe that `line` heads, such as `build target="all": test`.
pub fn recipe(line: &str) -> Option<Recipe<'_>> {
    let colon = head(line.as_bytes())?;
    let line = line[..colon].trim_start_matches('@');
    let (name, parameters) = line.split_at(name_length(line.as_bytes()));
    Some(Recipe { name, requires: requires(parameters.as_bytes()) })
}

/// Returns where the `:` that ends the name and the parameters of a recipe is.
fn head(text: &[u8]) -> Option<usize> {
    let start = usize::from(text.first() == Some(&b'@'));
    let length = name_length(&text[start..]);
    let mut at = start + length;
    if length == 0 || !matches!(text.get(at), Some(b' ' | b'\t' | b':')) {
        return None;
    }
    let mut depth = 0u32;
    while let Some(&b) = text.get(at) {
        match b {
            b'\'' | b'"' | b'`' => {
                at = string_end(text, at)?;
                continue;
            }
            b'#' => return None,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => return (text.get(at + 1) != Some(&b'=')).then_some(at),
            _ => {}
        }
        at += 1;
    }
    None
}

/// Whether one of a recipe's `parameters` has no default.
fn requires(parameters: &[u8]) -> bool {
    // Whether the last parameter awaits a default, and whether the next word is a default or a `*` parameter.
    let (mut pending, mut default, mut star) = (false, false, false);
    let (mut at, mut depth) = (0, 0u32);
    while let Some(&b) = parameters.get(at) {
        let length = name_length(&parameters[at..]);
        match b {
            b'\'' | b'"' | b'`' => {
                default = false;
                at = string_end(parameters, at).unwrap_or(parameters.len());
                continue;
            }
            b'(' => (depth, default) = (depth + 1, false),
            b')' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => (pending, default) = (false, true),
            b'*' if depth == 0 => star = true,
            _ if length > 0 => {
                if depth == 0 && !std::mem::take(&mut default) {
                    if pending {
                        return true;
                    }
                    pending = !std::mem::take(&mut star);
                }
                at += length;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    pending
}

/// Measures the name that starts `text`.
fn name_length(text: &[u8]) -> usize {
    if !text.first().is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_') {
        return 0;
    }
    text.iter().take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-').count()
}

/// Whether the string whose opening quote is at the start of `text` is quoted by three of them.
fn triple(text: &[u8]) -> bool {
    text.len() >= 3 && text[1] == text[0] && text[2] == text[0]
}

/// Returns where the string that opens at `at` ends.
fn string_end(text: &[u8], at: usize) -> Option<usize> {
    let quote = text[at];
    let closing = [quote; 3];
    let closing = &closing[..if triple(&text[at..]) { 3 } else { 1 }];
    let mut at = at + closing.len();
    while at < text.len() {
        if text[at..].starts_with(closing) {
            return Some(at + closing.len());
        }
        at += if quote == b'"' && text[at] == b'\\' { 2 } else { 1 };
    }
    None
}

/// The part of a Justfile that a run of code is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    /// The parameters of a recipe, up to the `:` after them.
    Parameters,
    /// The recipes that another runs first, or the one that an alias names.
    Dependencies,
    Expression,
    /// An expression in a body, up to its `}}`.
    Interpolation,
}

impl Lexer<'_> {
    pub(crate) fn just(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let indented = matches!(text.first(), Some(b' ' | b'\t'));
        match carried {
            Carried::Just(State::Body) if indented || text.trim_ascii().is_empty() => {
                self.just_body();
                return carried;
            }
            Carried::Just(State::Quoted { quote, triple }) => {
                if !self.just_string(0, quote, triple) {
                    return carried;
                }
                return self.just_code(Part::Expression);
            }
            _ => {}
        }
        if text.first() == Some(&b'[') {
            return self.just_attributes();
        }
        if head(text).is_some() {
            if self.at(b"@") {
                self.run_to(1, Token::Operator);
            }
            self.run_to(self.at + name_length(&text[self.at..]), Token::Function);
            return match self.just_code(Part::Parameters) {
                Carried::Code => Carried::Just(State::Body),
                open => open,
            };
        }
        let name = name_length(text);
        let after = text[name..].trim_ascii_start();
        if name == 0 {
            return self.just_code(Part::Expression);
        }
        // A setting or a variable may be named like a keyword, as in `export := "x"`.
        if after.starts_with(b":=") {
            self.run_to(name, Token::Builtin);
            return self.just_value(Part::Expression);
        }
        let (token, value) = match &text[..name] {
            b"set" => (Token::Key, Part::Expression),
            b"alias" => (Token::Function, Part::Dependencies),
            b"export" | b"unexport" => (Token::Builtin, Part::Expression),
            b"mod" | b"import" => (Token::Module, Part::Expression),
            _ => return self.just_code(Part::Expression),
        };
        self.run_to(name, Token::Keyword);
        // An optional module or import, as in `mod? extra`.
        self.at += usize::from(self.peek(0) == Some(b'?'));
        self.skip_blanks();
        // The string that an import names may have a prefix, as in `x'~/common.just'`.
        if &text[..name] != b"import" {
            self.run_to(self.at + name_length(&text[self.at..]), token);
        }
        self.just_value(value)
    }

    /// Colors the `:=` of a definition, where it has one, and then its value as `part`.
    fn just_value(&mut self, part: Part) -> Carried {
        self.skip_blanks();
        if self.at(b":=") {
            self.run_to(self.at + 2, Token::Operator);
        }
        self.just_code(part)
    }

    /// Colors a line of attributes, such as `[group('ci'), private]`.
    fn just_attributes(&mut self) -> Carried {
        while let Some(b) = self.peek(0) {
            let name = name_length(&self.text[self.at..]);
            match b {
                b'#' => self.color_rest(self.at, Token::Comment),
                b'\'' | b'"' | b'`' => {
                    if let Some(open) = self.just_opened(self.at) {
                        return Carried::Just(open);
                    }
                }
                _ if name > 0 => self.run_to(self.at + name, Token::Decorator),
                _ => self.step(),
            }
        }
        Carried::Code
    }

    /// Colors a line of a recipe's body.
    ///
    /// A line that starts with `#` is a comment or a shebang. The braces of `{{{{` are text.
    fn just_body(&mut self) {
        self.skip_blanks();
        if self.peek(0) == Some(b'#') {
            return self.color_rest(self.at, Token::Comment);
        }
        while self.at < self.text.len() {
            if self.at(b"{{{{") {
                self.at += 4;
            } else if self.at(b"{{") {
                self.run_to(self.at + 2, Token::Operator);
                self.just_code(Part::Interpolation);
            } else {
                self.step();
            }
        }
    }

    /// Colors code from the cursor to the end of the line, or past the `}}` of an interpolation.
    fn just_code(&mut self, mut part: Part) -> Carried {
        let mut depth = 0u32;
        // Whether the next word is a parameter's default, or the dependency that a `(` gives arguments to.
        let (mut default, mut called) = (false, false);
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let name = name_length(&self.text[from..]);
            match b {
                b'#' if part != Part::Interpolation => self.color_rest(from, Token::Comment),
                b'}' if part == Part::Interpolation && self.at(b"}}") => {
                    self.run_to(from + 2, Token::Operator);
                    return Carried::Code;
                }
                b'\'' | b'"' | b'`' => {
                    default = false;
                    if let Some(open) = self.just_opened(from) {
                        return Carried::Just(open);
                    }
                }
                // A string with a prefix, such as `x'~/bin'`, whose variables the shell's rules expand.
                b'x' | b'f' if name == 1 && matches!(self.peek(1), Some(b'\'' | b'"')) => {
                    default = false;
                    self.at += 1;
                    if let Some(open) = self.just_opened(from) {
                        return Carried::Just(open);
                    }
                }
                b'(' => {
                    self.at += 1;
                    called = part == Part::Dependencies && depth == 0;
                    (depth, default) = (depth + 1, false);
                }
                b')' => {
                    self.at += 1;
                    depth = depth.saturating_sub(1);
                }
                b':' => {
                    self.at += 1;
                    if part == Part::Parameters && depth == 0 {
                        part = Part::Dependencies;
                    }
                }
                _ if name > 0 => {
                    self.at += name;
                    let word = &self.text[from..self.at];
                    // A dependency in a module is a path, such as `docs::build`.
                    let callee = called;
                    called = callee && self.at(b"::");
                    let token = match part {
                        Part::Parameters if depth == 0 && !std::mem::take(&mut default) => {
                            Some(Token::Defined)
                        }
                        Part::Dependencies if depth == 0 || callee => None,
                        _ if matches!(word, b"if" | b"else" | b"true" | b"false") => {
                            Some(Token::Keyword)
                        }
                        _ if self.peek(0) == Some(b'(') => Some(Token::Function),
                        _ => Some(Token::Builtin),
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                }
                _ if operator(b) => {
                    while self.peek(0).is_some_and(operator) {
                        self.at += 1;
                    }
                    default = part == Part::Parameters && depth == 0 && b == b'=';
                    self.push(from, Token::Operator);
                }
                _ => self.step(),
            }
        }
        Carried::Code
    }

    /// Colors the string that opens at the cursor from `from`, and returns the state of a string left open.
    fn just_opened(&mut self, from: usize) -> Option<State> {
        let (quote, triple) = (self.text[self.at], triple(&self.text[self.at..]));
        self.at += if triple { 3 } else { 1 };
        (!self.just_string(from, quote, triple)).then_some(State::Quoted { quote, triple })
    }

    /// Reads a string to its end, colored from `from`, and returns whether it closed on this line.
    fn just_string(&mut self, from: usize, quote: u8, triple: bool) -> bool {
        let closing = [quote; 3];
        let closed = self.string(&closing[..if triple { 3 } else { 1 }], quote == b'"');
        self.push(from, Token::String);
        closed
    }
}

fn operator(b: u8) -> bool {
    b"+*/=!~&|$".contains(&b)
}

#[cfg(test)]
mod tests {
    use super::{Recipe, State, recipe};
    use crate::tests::cases;

    #[test]
    fn a_recipe_is_read_by_its_name_and_whether_it_runs_without_arguments() {
        let read = |line| recipe(line).map(|Recipe { name, requires }| (name, requires));
        for (line, name) in [
            ("build:", "build"),
            ("@_quiet-one: build && (notify \"done\")", "_quiet-one"),
            ("test filter=\"a:b\" *flags: build", "test"),
            ("run $mode=(os() + \":\" + arch()) *$rest='':", "run"),
            ("serve port = '80' dir=justfile_directory(): # a:b", "serve"),
        ] {
            assert_eq!(read(line), Some((name, false)), "{line}");
        }
        for line in ["deploy host:", "deploy +hosts:", "deploy a='1' $b:", "deploy a b='1':"] {
            assert_eq!(read(line), Some(("deploy", true)), "{line}");
        }
        for line in [
            "version := \"1:2\"",
            "set shell := ['sh', '-c']",
            "alias b := build",
            "export A := b",
            "import 'a:b'",
            "mod docs",
            "# build:",
            "[confirm('a:')]",
            "    echo a:",
            "x '''a:",
            "a.b c:",
            "",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
    }

    cases! {
        #![lang(Just)]

        fn a_definition_colors_its_keyword_name_and_value() {
            "version := \"1.0\" # now" => [Builtin("version"), Operator(":="), String("\"1.0\""), Comment("# now")],
            "export DIR := root / 'a' + env('B')" => [
                Keyword("export"), Builtin("DIR"), Operator(":="), Builtin("root"), Operator("/"), String("'a'"),
                Operator("+"), Function("env"), String("'B'"),
            ],
            "os := if a == 'x' { `uname` } else { x'~/b' }" => [
                Builtin("os"), Operator(":="), Keyword("if"), Builtin("a"), Operator("=="), String("'x'"),
                String("`uname`"), Keyword("else"), String("x'~/b'"),
            ],
            "set quiet := true" => [Keyword("set"), Key("quiet"), Operator(":="), Keyword("true")],
            "set dotenv-load" => [Keyword("set"), Key("dotenv-load")],
            "alias b := build" => [Keyword("alias"), Function("b"), Operator(":=")],
            "mod? docs 'a.just'" => [Keyword("mod"), Module("docs"), String("'a.just'")],
            "import x'~/a.just'" => [Keyword("import"), String("x'~/a.just'")],
            "export := 'a'" => [Builtin("export"), Operator(":="), String("'a'")],
        }

        fn a_recipe_colors_its_name_and_parameters_and_leaves_its_dependencies_plain() {
            "@build $a b='c' *d=(e): test (docs::run a 'f') && g # h" => ([
                Operator("@"), Function("build"), Operator("$"), Defined("a"), Defined("b"), Operator("="),
                String("'c'"), Operator("*"), Defined("d"), Operator("="), Builtin("e"), Builtin("a"),
                String("'f'"), Operator("&&"), Comment("# h"),
            ], Just(State::Body)),
        }

        fn a_body_is_plain_apart_from_its_interpolations_and_comments() {
            "build:" => ([Function("build")], Just(State::Body)),
            "    #!/bin/sh" => ([Comment("#!/bin/sh")], Just(State::Body)),
            "" => ([], Just(State::Body)),
            "\techo 'a' {{ b + '}}' }} {{{{c}}" => ([
                Operator("{{"), Builtin("b"), Operator("+"), String("'}}'"), Operator("}}"),
            ], Just(State::Body)),
            "  it's {{ 'open" => ([Operator("{{"), String("'open")], Just(State::Body)),
            "a := b" => [Builtin("a"), Operator(":="), Builtin("b")],
        }

        fn a_string_is_carried_to_its_closing_quotes() {
            "a := '''" => (
                [Builtin("a"), Operator(":="), String("'''")],
                Just(State::Quoted { quote: b'\'', triple: true })
            ),
            "b: it's" => ([String("b: it's")], Just(State::Quoted { quote: b'\'', triple: true })),
            "''' + c" => [String("'''"), Operator("+"), Builtin("c")],
            r#"d := "\""# => (
                [Builtin("d"), Operator(":="), String(r#""\""#)],
                Just(State::Quoted { quote: b'"', triple: false })
            ),
        }

        fn an_attribute_is_a_decorator_and_its_strings_are_strings() {
            "[private, group('ci')]" => [Decorator("private"), Decorator("group"), String("'ci'")],
        }
    }
}
