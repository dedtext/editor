use crate::{After, Carried, Lexer, Token, lowered, name_byte};

/// The longest word that can be a keyword, kind or standard function.
const LONGEST: usize = 24;

impl Lexer<'_> {
    pub(crate) fn vhdl(&mut self, carried: Carried) -> Carried {
        if carried == Carried::BLOCK && !self.closes(0, b"*/", Token::Comment) {
            return carried;
        }
        let mut after = After::Nothing;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' => self.at += 1,
                b'-' if self.peek(1) == Some(b'-') => {
                    self.color_rest(from, Token::Comment);
                }
                b'/' if self.peek(1) == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        return Carried::BLOCK;
                    }
                }
                b'"' => {
                    self.vhdl_string();
                    self.push(from, Token::String);
                }
                b'\'' => self.vhdl_tick(from),
                b'0'..=b'9' => {
                    self.number(b"#");
                    // A bit string with a width, such as `12UX"F0A"`.
                    if self.peek(0) == Some(b'"')
                        && self.text.get(self.at - 1).is_some_and(u8::is_ascii_alphabetic)
                    {
                        self.vhdl_string();
                    }
                    self.push(from, Token::Number);
                }
                b';' => {
                    after = After::Nothing;
                    self.at += 1;
                }
                // An extended name such as `\bus 0\`, which is plain.
                b'\\' => {
                    self.at += 1;
                    self.string(b"\\", false);
                }
                b if b.is_ascii_alphabetic() || b >= 0x80 => after = self.vhdl_word(from, after),
                _ => self.step(),
            }
        }
        Carried::Code
    }

    /// Reads a string from its opening quote.
    fn vhdl_string(&mut self) {
        self.at += 1;
        self.doubled(b'"', false);
    }

    /// Reads a `'`.
    fn vhdl_tick(&mut self, from: usize) {
        let before = from.checked_sub(1).and_then(|at| self.text.get(at));
        self.at += 1;
        if before.is_some_and(|&b| name_byte(b) || b == b')') {
            // The tick of a qualified expression, such as `unsigned'(x)`, is followed by no attribute.
            if self.peek(0).is_some_and(|b| b.is_ascii_alphabetic()) {
                let name = self.at;
                while self.peek(0).is_some_and(name_byte) {
                    self.at += 1;
                }
                self.push(name, Token::Builtin);
            }
        } else if self.peek(1) == Some(b'\'') {
            self.step();
            self.at += 1;
            self.push(from, Token::String);
        }
    }

    /// Reads the word at `from`, colors the word, and returns how the word colors the names that follow.
    fn vhdl_word(&mut self, from: usize, after: After) -> After {
        let mut buffer = [0; LONGEST];
        let lower = lowered(self.word_bytes(), &mut buffer);
        if self.peek(0) == Some(b'"') && BASES.contains(&lower) {
            self.vhdl_string();
            self.push(from, Token::Number);
            return after;
        }
        let rest = self.text.get(self.at..).unwrap_or_default();
        let called = rest.trim_ascii_start().first() == Some(&b'(');
        // A standard function that is not called is a name, such as a signal called `read`.
        if let Some(token) = vhdl_class(lower).filter(|&t| t != Token::Builtin || called) {
            self.push(from, token);
            return match lower {
                b"entity" | b"architecture" | b"component" | b"package" | b"configuration"
                | b"context" => After::Type,
                b"function" | b"procedure" => After::Function,
                b"library" | b"use" => After::Modules,
                // `body` in `package body`, or `all` in `use ieee.numeric_std.all`, leaves what comes next as it was.
                _ => after,
            };
        }
        match after {
            // A name before a `.` is the library of the one that a word such as `entity` defines, as in `work.counter`.
            After::Type if self.peek(0) == Some(b'.') => {
                self.push(from, Token::Module);
                return after;
            }
            After::Type => self.push(from, Token::Class),
            After::Function => self.push(from, Token::Function),
            After::Modules => {
                self.push(from, Token::Module);
                return after;
            }
            _ => {}
        }
        After::Nothing
    }
}

/// The lowercase prefixes of a bit string, such as the `x` of `x"FF"`.
const BASES: &[&[u8]] = &[b"b", b"o", b"x", b"d", b"ub", b"uo", b"ux", b"sb", b"so", b"sx"];

/// Classifies a lowercase word of VHDL, giving none for a name.
///
/// A standard function is [`Token::Builtin`], which colors a function only where the function is called.
fn vhdl_class(word: &[u8]) -> Option<Token> {
    words! {word;
        Type: b"bit" b"bit_vector" b"boolean" b"boolean_vector" b"character" b"integer" b"integer_vector" b"natural"
            b"positive" b"real" b"real_vector" b"string" b"time" b"time_vector" b"delay_length" b"severity_level"
            b"file_open_kind" b"file_open_status" b"std_logic" b"std_ulogic" b"std_logic_vector" b"std_ulogic_vector"
            b"signed" b"unsigned" b"sfixed" b"ufixed" b"float" b"line" b"text";
        Builtin: b"rising_edge" b"falling_edge" b"to_integer" b"to_unsigned" b"to_signed" b"to_stdlogicvector"
            b"to_stdulogicvector" b"to_bitvector" b"to_01" b"resize" b"std_match" b"shift_left" b"shift_right"
            b"rotate_left" b"rotate_right" b"conv_integer" b"conv_std_logic_vector" b"conv_unsigned" b"conv_signed"
            b"to_string" b"to_hstring" b"to_ostring" b"minimum" b"maximum" b"readline" b"writeline" b"read" b"write"
            b"hread" b"hwrite" b"endfile" b"file_open" b"file_close" b"is_x" b"to_x01" b"to_ux01";
        Keyword: b"abs" b"access" b"after" b"alias" b"all" b"and" b"architecture" b"array" b"assert" b"assume"
            b"attribute" b"begin" b"block" b"body" b"buffer" b"bus" b"case" b"component" b"configuration" b"constant"
            b"context" b"cover" b"default" b"disconnect" b"downto" b"else" b"elsif" b"end" b"entity" b"exit" b"fairness"
            b"file" b"for" b"force" b"function" b"generate" b"generic" b"group" b"guarded" b"if" b"impure" b"in"
            b"inertial" b"inout" b"is" b"label" b"library" b"linkage" b"literal" b"loop" b"map" b"mod" b"nand" b"new"
            b"next" b"nor" b"not" b"null" b"of" b"on" b"open" b"or" b"others" b"out" b"package" b"parameter" b"port"
            b"postponed" b"procedure" b"process" b"property" b"protected" b"pure" b"range" b"record" b"register"
            b"reject" b"release" b"rem" b"report" b"restrict" b"return" b"rol" b"ror" b"select" b"sequence" b"severity"
            b"shared" b"signal" b"sla" b"sll" b"sra" b"srl" b"strong" b"subtype" b"then" b"to" b"transport" b"type"
            b"unaffected" b"units" b"until" b"use" b"variable" b"vmode" b"vprop" b"vunit" b"wait" b"when" b"while"
            b"with" b"xnor" b"xor" b"true" b"false";
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Vhdl)]

        fn words_are_colored_whatever_their_case() {
            "ENTITY Counter IS -- the counter" => [
                Keyword("ENTITY"), Class("Counter"), Keyword("IS"), Comment("-- the counter"),
            ],
            "signal q : Std_Logic_Vector(7 DOWNTO 0) := (others => '0');" => [
                Keyword("signal"), Type("Std_Logic_Vector"), Number("7"), Keyword("DOWNTO"), Number("0"),
                Keyword("others"), String("'0'"),
            ],
        }

        fn library_and_use_color_their_libraries_and_packages() {
            "library ieee;" => [Keyword("library"), Module("ieee")],
            "use ieee.numeric_std.all; signal s : bit;" => [
                Keyword("use"), Module("ieee"), Module("numeric_std"), Keyword("all"), Keyword("signal"), Type("bit"),
            ],
        }

        fn declarations_color_the_names_that_they_define() {
            "architecture rtl of uart_tx is" => [Keyword("architecture"), Class("rtl"), Keyword("of"), Keyword("is")],
            "package body uart_pkg is" => [Keyword("package"), Keyword("body"), Class("uart_pkg"), Keyword("is")],
            "impure function parity(d : bit) return bit;" => [
                Keyword("impure"), Keyword("function"), Function("parity"), Type("bit"), Keyword("return"), Type("bit"),
            ],
            "dut : entity work.uart_tx" => [Keyword("entity"), Module("work"), Class("uart_tx")],
        }

        fn a_tick_after_a_name_is_an_attribute_and_otherwise_opens_a_character() {
            "if clk'event and clk = '1' then" => [
                Keyword("if"), Builtin("event"), Keyword("and"), String("'1'"), Keyword("then"),
            ],
            "x := unsigned'(y);" => [Type("unsigned")],
            "for i in d'range loop" => [Keyword("for"), Keyword("in"), Builtin("range"), Keyword("loop")],
        }

        fn bit_strings_and_based_literals_are_numbers() {
            r#"x"FF" & B"1010_0101" & 12UX"F0A" & 16#FF# & 2#1.1#e3 & 50_000"# => [
                Number(r#"x"FF""#), Number(r#"B"1010_0101""#), Number(r#"12UX"F0A""#), Number("16#FF#"),
                Number("2#1.1#e3"), Number("50_000"),
            ],
        }

        fn a_string_doubles_its_quotes() {
            r#"report "say ""hi"" -- twice" severity note;"# => [
                Keyword("report"), String(r#""say ""hi"" -- twice""#), Keyword("severity"),
            ],
        }

        fn a_standard_function_is_colored_only_where_it_is_called() {
            "if rising_edge(clk) then" => [Keyword("if"), Builtin("rising_edge"), Keyword("then")],
            "read <= write;" => [],
        }

        fn a_block_comment_carries_into_the_next_line() {
            "x <= 1; /* open" => ([Number("1"), Comment("/* open")], Block { depth: 1, doc: false }),
            "end */ begin" => [Comment("end */"), Keyword("begin")],
        }
    }
}
