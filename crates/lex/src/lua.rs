use crate::{Carried, Fraction, Lexer, Token, name_byte};

/// The state that a line of Lua carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A long string or a long comment opened by `[`, `level` equal signs and `[`, which `]`, as many and `]` close.
    Long { level: u32, comment: bool },
    /// A string closed by `quote`.
    Quoted { quote: u8 },
}

/// Whether `word` is a keyword of Lua or one of its literal constants.
pub(crate) fn keyword(word: &str) -> bool {
    words! {word;
        "and" "break" "do" "else" "elseif" "end" "false" "for" "function" "goto" "if" "in" "local" "nil" "not" "or"
        "repeat" "return" "then" "true" "until" "while"
    }
}

/// Whether `word` is a function or a library of Lua's standard library, or a name that the language gives a value.
fn builtin(word: &str) -> bool {
    words! {word;
        // Functions.
        "assert" "collectgarbage" "dofile" "error" "getmetatable" "ipairs" "load" "loadfile" "next" "pairs" "pcall"
        "print" "rawequal" "rawget" "rawlen" "rawset" "require" "select" "setmetatable" "tonumber" "tostring" "type"
        "unpack" "xpcall"
        // Libraries.
        "coroutine" "debug" "io" "math" "os" "package" "string" "table" "utf8"
        // Names.
        "self" "_G" "_ENV" "_VERSION"
    }
}

impl Lexer<'_> {
    pub(crate) fn lua(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::Lua(State::Long { level, comment }) => {
                let token = if comment { Token::Comment } else { Token::String };
                if !self.lua_long_closes(0, level, token) {
                    return carried;
                }
            }
            Carried::Lua(State::Quoted { quote }) => {
                if let Some(open) = self.lua_string(0, quote) {
                    return Carried::Lua(open);
                }
            }
            _ => {}
        }
        // A byte that is not a blank, so a name after a `.` or a `:` is a field rather than a global.
        let mut before = 0u8;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' => {
                    self.at += 1;
                    continue;
                }
                b'#' if from == 0 && self.peek(1) == Some(b'!') => {
                    self.color_rest(from, Token::Comment)
                }
                b'-' if self.peek(1) == Some(b'-') => {
                    self.at += 2;
                    if let Some(level) = self.lua_long_opens() {
                        if !self.lua_long_closes(from, level, Token::Comment) {
                            return Carried::Lua(State::Long { level, comment: true });
                        }
                    } else {
                        // A comment of three dashes holds the annotations of the Lua language server.
                        let doc = self.at(b"-") && self.peek(1) != Some(b'-');
                        self.color_rest(from, if doc { Token::Docstring } else { Token::Comment });
                    }
                }
                b'[' if let Some(level) = self.lua_long_opens() => {
                    if !self.lua_long_closes(from, level, Token::String) {
                        return Carried::Lua(State::Long { level, comment: false });
                    }
                }
                b'"' | b'\'' => {
                    self.at += 1;
                    if let Some(open) = self.lua_string(from, b) {
                        return Carried::Lua(open);
                    }
                }
                b'0'..=b'9' => {
                    self.number_with(b"", Fraction::BeforeDigit, true);
                    self.push(from, Token::Number);
                }
                b'.' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) && before != b'.' => {
                    self.number_with(b"", Fraction::BeforeDigit, true);
                    self.push(from, Token::Number);
                }
                b'<' if self.at(b"<const>") || self.at(b"<close>") => {
                    self.at += b"<const>".len();
                    self.push(from, Token::Keyword);
                }
                b if name_byte(b) => self.lua_name(from, before),
                _ => self.step(),
            }
            before = self.text[self.at - 1];
        }
        Carried::Code
    }

    /// Colors the name at `from`.
    fn lua_name(&mut self, from: usize, before: u8) {
        let word = self.word();
        let field = matches!(before, b'.' | b':');
        let token = if keyword(word) && !field {
            Token::Keyword
        } else if self.lua_called() {
            Token::Function
        } else if builtin(word) && !field {
            Token::Builtin
        } else {
            return;
        };
        self.push(from, token);
        if token == Token::Keyword && word == "function" {
            self.lua_function();
        }
    }

    /// Colors the name of the function that the keyword `function` before the cursor defines.
    ///
    /// The name is the last part of a path such as `M.util:get`, and an anonymous function does not have one.
    fn lua_function(&mut self) {
        self.skip_blanks();
        let mut name = None;
        while self.peek(0).is_some_and(name_byte) {
            let from = self.at;
            self.word();
            name = Some(from..self.at);
            if !matches!(self.peek(0), Some(b'.' | b':')) {
                break;
            }
            self.at += 1;
        }
        if let Some(name) = name {
            self.tokens.push((name, Token::Function));
        }
    }

    /// Whether the name before the cursor is called, which a `(`, a string or a table after it does.
    fn lua_called(&self) -> bool {
        let rest = &self.text[self.at..];
        let next = rest.iter().position(|b| !matches!(b, b' ' | b'\t'));
        match next.map(|at| &rest[at..]) {
            Some([b'(' | b'"' | b'\'' | b'{', ..]) => true,
            Some([b'[', ..]) => {
                let after = rest.iter().skip(next.unwrap_or_default() + 1).find(|b| **b != b'=');
                after == Some(&b'[')
            }
            _ => false,
        }
    }

    /// Steps past the opening of a long bracket at the cursor and returns its level, or stays where none opens.
    fn lua_long_opens(&mut self) -> Option<u32> {
        if self.peek(0) != Some(b'[') {
            return None;
        }
        let level = self.text[self.at + 1..].iter().take_while(|b| **b == b'=').count();
        if self.peek(1 + level) != Some(b'[') {
            return None;
        }
        self.at += level + 2;
        Some(u32::try_from(level).unwrap_or(u32::MAX))
    }

    /// Reads past the long bracket that closes `level` and returns whether it closed on this line.
    fn lua_long_closes(&mut self, from: usize, level: u32, token: Token) -> bool {
        let level = usize::try_from(level).unwrap_or(usize::MAX);
        while let Some(next) = self.text[self.at..].iter().position(|b| *b == b']') {
            self.at += next + 1;
            let equals = self.text[self.at..].iter().take_while(|b| **b == b'=').count();
            if equals == level && self.peek(equals) == Some(b']') {
                self.at += equals + 1;
                self.push(from, token);
                return true;
            }
        }
        self.color_rest(from, token);
        false
    }

    /// Reads a string closed by `quote` and gives the state left open.
    ///
    /// A string stays open at the end of the line only where a backslash escapes the line break, or a `\z` skips it.
    fn lua_string(&mut self, from: usize, quote: u8) -> Option<State> {
        let mut continues = false;
        while let Some(b) = self.peek(0) {
            if b == b'\\' {
                let z = self.peek(1) == Some(b'z');
                self.skip_escape();
                continues = self.at == self.text.len()
                    || (z && self.text[self.at..].iter().all(u8::is_ascii_whitespace));
                if continues {
                    break;
                }
            } else if b == quote {
                self.at += 1;
                self.push(from, Token::String);
                return None;
            } else {
                self.step();
            }
        }
        self.color_rest(from, Token::String);
        continues.then_some(State::Quoted { quote })
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use crate::tests::cases;

    cases! {
        #![lang(Lua)]

        fn keywords_constants_and_calls_are_colored() {
            "local x = nil" => [Keyword("local"), Keyword("nil")],
            "if a and not b then return true end" => [
                Keyword("if"), Keyword("and"), Keyword("not"), Keyword("then"), Keyword("return"), Keyword("true"),
                Keyword("end"),
            ],
            "for i, v in ipairs(t) do f(v) end" => [
                Keyword("for"), Keyword("in"), Function("ipairs"), Keyword("do"), Function("f"), Keyword("end"),
            ],
            "x = y + z.w" => [],
        }

        fn a_name_called_with_a_string_or_a_table_is_a_function() {
            r#"local json = require "json""# => [Keyword("local"), Function("require"), String(r#""json""#)],
            "setup { a = 1 }" => [Function("setup"), Number("1")],
            "f [[s]]" => [Function("f"), String("[[s]]")],
            "t [1]" => [Number("1")],
        }

        fn a_defined_function_is_named_by_the_last_part_of_its_path() {
            "local function add(a, b)" => [Keyword("local"), Keyword("function"), Function("add")],
            "function M.util:get(key)" => [Keyword("function"), Function("get")],
            "local f = function(x) return x end" => [
                Keyword("local"), Keyword("function"), Keyword("return"), Keyword("end"),
            ],
        }

        fn builtins_are_colored_except_as_fields() {
            "print(string.format('%d', #t))" => [
                Function("print"), Builtin("string"), Function("format"), String("'%d'"),
            ],
            "self.type = t.string" => [Builtin("self")],
        }

        fn numbers_take_hex_floats_and_exponents_and_leave_the_concatenation_apart() {
            "0xFF 0x1p4 3.14 1e-9 .5 10" => [
                Number("0xFF"), Number("0x1p4"), Number("3.14"), Number("1e-9"), Number(".5"), Number("10"),
            ],
            "s = 1 .. 2 ..3" => [Number("1"), Number("2"), Number("3")],
        }

        fn a_variables_attribute_is_a_keyword() {
            "local x <const> = 5" => [Keyword("local"), Keyword("<const>"), Number("5")],
            "local f <close> = io.open(p)" => [
                Keyword("local"), Keyword("<close>"), Builtin("io"), Function("open"),
            ],
            "if a <b then" => [Keyword("if"), Keyword("then")],
        }

        fn strings_keep_their_escapes_inside() {
            r#"s = "a \"b\" c" .. 'd\'e'"# => [String(r#""a \"b\" c""#), String(r"'d\'e'")],
            "\"open to the end" => [String("\"open to the end")],
        }

        fn a_backslash_or_a_z_escape_carries_a_string_to_the_next_line() {
            r#"s = "a\"# => ([String(r#""a\"#)], Lua(State::Quoted { quote: b'"' })),
            r#"b" .. x"# => [String(r#"b""#)],
            r"s = 'a\z  " => ([String(r"'a\z  ")], Lua(State::Quoted { quote: b'\'' })),
            "   b'" => [String("   b'")],
        }

        fn a_long_string_spans_lines_to_the_bracket_of_its_level() {
            "s = [==[a ]] b" => ([String("[==[a ]] b")], Lua(State::Long { level: 2, comment: false })),
            "]=] c ]==] .. x" => [String("]=] c ]==]")],
            "s = [[]]" => [String("[[]]")],
            "t[i]" => [],
        }

        fn comments_run_to_the_end_of_the_line_or_to_their_long_bracket() {
            "x = 1 -- note" => [Number("1"), Comment("-- note")],
            "--[[ a" => ([Comment("--[[ a")], Lua(State::Long { level: 0, comment: true })),
            "b ]] x = 1" => [Comment("b ]]"), Number("1")],
            "--[=[ a ]=] end" => [Comment("--[=[ a ]=]"), Keyword("end")],
            "-- [[ a" => [Comment("-- [[ a")],
        }

        fn a_comment_of_three_dashes_is_documentation() {
            "---@param x number" => [Docstring("---@param x number")],
            "---------" => [Comment("---------")],
        }

        fn a_shebang_is_a_comment() {
            "#!/usr/bin/env lua" => [Comment("#!/usr/bin/env lua")],
            "n = #t" => [],
        }
    }
}
