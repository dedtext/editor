//! Verilog and SystemVerilog.

use crate::clike::{Byte, CLike, Syntax};
use crate::{After, Carried, Lexer, Token, name_byte};

#[derive(Default)]
pub(crate) struct Verilog {
    /// The coloring that the declaration being read gives its names.
    after: After,
}

impl CLike<'_> for Verilog {
    const SYNTAX: Syntax<'static> =
        Syntax { quotes: b"\"", leading_dot: false, extra: b"(;`$'\\", ..Syntax::C };

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            // An attribute such as `(* keep *)`, though `@(*)` is a sensitivity list of every input.
            b'(' if lexer.peek(1) == Some(b'*') && lexer.peek(2) != Some(b')') => {
                lexer.at += 2;
                lexer.closes(from, b"*)", Token::Decorator);
            }
            b';' | b'(' => {
                self.after = After::Nothing;
                lexer.at += 1;
            }
            // A compiler directive such as `` `define `` is a keyword, while a macro such as `` `WIDTH `` is not.
            b'`' => {
                lexer.at += 1;
                lexer.verilog_name();
                let name = lexer.text.get(from + 1..lexer.at).unwrap_or_default();
                let token = if directive(name) { Token::Keyword } else { Token::Decorator };
                lexer.push(from, token);
            }
            b'$' if lexer.peek(1).is_some_and(|b| b.is_ascii_alphabetic()) => {
                lexer.at += 1;
                lexer.verilog_name();
                lexer.push(from, Token::Builtin);
            }
            b'\'' if lexer.verilog_based() => lexer.push(from, Token::Number),
            // An unsized fill such as `'0` or `'z`, but not a cast such as `int'(x)`.
            b'\''
                if matches!(lexer.peek(1), Some(b'0' | b'1' | b'x' | b'X' | b'z' | b'Z'))
                    && !lexer.peek(2).is_some_and(name_byte) =>
            {
                lexer.at += 2;
                lexer.push(from, Token::Number);
            }
            // An escaped name such as `\bus[0]`, which ends at whitespace.
            b'\\' => {
                while lexer.peek(0).is_some_and(|b| !b.is_ascii_whitespace()) {
                    lexer.step();
                }
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        self.after = lexer.verilog_word(from, self.after);
        None
    }

    fn number(&mut self, lexer: &mut Lexer<'_>) {
        lexer.number(b"");
        lexer.verilog_based();
    }

    /// A string may continue on the next line after a backslash.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, _quote: u8) -> Option<Carried> {
        lexer.verilog_quoted(from)
    }
}

impl Lexer<'_> {
    /// Colors the rest of a string after its opening quote from `from`.
    ///
    /// It returns a state only where the string is still open and a backslash ends the line.
    fn verilog_quoted(&mut self, from: usize) -> Option<Carried> {
        self.quoted_continues(from).then_some(Carried::Quoted { quote: b'"' })
    }

    /// Reads a name.
    fn verilog_name(&mut self) {
        while self.peek(0).is_some_and(|b| name_byte(b) || b == b'$') {
            self.step();
        }
    }

    /// Reads a base and its digits where the cursor is at one such as `'h` or `'sb`, and returns whether it was.
    fn verilog_based(&mut self) -> bool {
        let base = |b: &u8| b"bodhBODH".contains(b);
        let rest = self.text.get(self.at..).unwrap_or_default();
        self.at += match rest {
            [b'\'', b's' | b'S', b, ..] if base(b) => 3,
            [b'\'', b, ..] if base(b) => 2,
            _ => return false,
        };
        self.number(b"?");
        true
    }

    /// Reads the word at `from`, colors the word, and returns how the word colors the names that follow.
    fn verilog_word(&mut self, from: usize, after: After) -> After {
        self.verilog_name();
        let word = self.text.get(from..self.at).unwrap_or_default();
        let next = self.text.get(self.at..).unwrap_or_default().trim_ascii_start();
        if let Some(token) = verilog_class(word) {
            self.push(from, token);
            return match word {
                b"module" | b"macromodule" | b"interface" | b"program" | b"package" | b"class"
                | b"primitive" | b"checker" | b"config" | b"covergroup" => After::Type,
                b"function" | b"task" => After::Function,
                // A qualifier such as `automatic` or `static` or a kind of return leaves the name still to come.
                _ => after,
            };
        }
        if next.starts_with(b"::") {
            self.push(from, Token::Module);
            return after;
        }
        match after {
            After::Type => self.push(from, Token::Class),
            // The names before the one that `function` defines are its return kind, as in `function my_t f(`.
            After::Function if matches!(next.first(), Some(b'(' | b';')) => {
                self.push(from, Token::Function);
            }
            After::Function => return after,
            _ => {}
        }
        After::Nothing
    }
}

/// Classifies a word of Verilog or SystemVerilog, giving none for a name.
fn verilog_class(word: &[u8]) -> Option<Token> {
    words! {word;
        Builtin: b"this" b"super";
        Type: b"wire" b"reg" b"logic" b"bit" b"byte" b"shortint" b"int" b"longint" b"integer" b"time" b"real"
            b"realtime" b"shortreal" b"string" b"chandle" b"event" b"void" b"genvar" b"tri" b"tri0" b"tri1" b"triand"
            b"trior" b"trireg" b"wand" b"wor" b"uwire" b"supply0" b"supply1" b"signed" b"unsigned";
        Keyword: b"null" b"module" b"macromodule" b"endmodule" b"input" b"output" b"inout" b"ref" b"parameter"
            b"localparam" b"defparam" b"specparam" b"assign" b"deassign" b"always" b"always_comb" b"always_ff"
            b"always_latch" b"initial" b"final" b"begin" b"end" b"if" b"else" b"case" b"casex" b"casez" b"endcase"
            b"default" b"for" b"foreach" b"forever" b"repeat" b"while" b"do" b"break" b"continue" b"return" b"posedge"
            b"negedge" b"edge" b"or" b"and" b"not" b"nand" b"nor" b"xor" b"xnor" b"buf" b"bufif0" b"bufif1" b"notif0"
            b"notif1" b"function" b"endfunction" b"task" b"endtask" b"automatic" b"static" b"generate" b"endgenerate"
            b"fork" b"join" b"join_any" b"join_none" b"wait" b"wait_order" b"disable" b"force" b"release" b"primitive"
            b"endprimitive" b"table" b"endtable" b"specify" b"endspecify" b"config" b"endconfig" b"design" b"instance"
            b"cell" b"liblist" b"library" b"use" b"include" b"incdir" b"pullup" b"pulldown" b"scalared" b"vectored"
            b"interface" b"endinterface" b"modport" b"package" b"endpackage" b"import" b"export" b"program"
            b"endprogram" b"class" b"endclass" b"extends" b"implements" b"virtual" b"pure" b"extern" b"local"
            b"protected" b"new" b"typedef" b"enum" b"struct" b"union" b"packed" b"tagged" b"type" b"const" b"var"
            b"rand" b"randc" b"constraint" b"solve" b"before" b"dist" b"inside" b"with" b"unique" b"unique0" b"priority"
            b"iff" b"assert" b"assume" b"cover" b"property" b"endproperty" b"sequence" b"endsequence" b"clocking"
            b"endclocking" b"covergroup" b"endgroup" b"coverpoint" b"cross" b"bins" b"binsof" b"illegal_bins"
            b"ignore_bins" b"wildcard" b"checker" b"endchecker" b"bind" b"let" b"alias" b"timeunit" b"timeprecision"
            b"throughout" b"within" b"intersect" b"first_match" b"randcase" b"randsequence" b"context";
    }
}

/// Whether `name` is a compiler directive of Verilog or SystemVerilog.
fn directive(name: &[u8]) -> bool {
    words! {name;
        b"define" b"undef" b"undefineall" b"ifdef" b"ifndef" b"elsif" b"else" b"endif" b"include" b"timescale"
        b"default_nettype" b"resetall" b"celldefine" b"endcelldefine" b"pragma" b"line" b"begin_keywords"
        b"end_keywords" b"unconnected_drive" b"nounconnected_drive" b"default_decay_time" b"default_trireg_strength"
        b"delay_mode_distributed" b"delay_mode_path" b"delay_mode_unit" b"delay_mode_zero"
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Verilog)]

        fn a_module_colors_its_name_keywords_kinds_and_comment() {
            "module counter (input wire clk, output logic [7:0] q); // eight bits" => [
                Keyword("module"), Class("counter"), Keyword("input"), Type("wire"), Keyword("output"), Type("logic"),
                Number("7"), Number("0"), Comment("// eight bits"),
            ],
        }

        fn sized_based_and_fill_numbers_are_whole() {
            "x = 4'b10x1 + 8'shFF + 'h1F + 32'd1_000 + '0 + 1.5e-3;" => [
                Number("4'b10x1"), Number("8'shFF"), Number("'h1F"), Number("32'd1_000"), Number("'0"),
                Number("1.5e-3"),
            ],
            // A cast is not a number.
            "y = int'(x);" => [Type("int")],
        }

        fn directives_system_tasks_and_attributes_are_colored() {
            "`timescale 1ns / 1ps" => [Keyword("`timescale"), Number("1ns"), Number("1ps")],
            "`define WIDTH 8" => [Keyword("`define"), Number("8")],
            r#"$display("x = %0d\n", `WIDTH);"# => [Builtin("$display"), String(r#""x = %0d\n""#), Decorator("`WIDTH")],
            "(* keep *) reg r;" => [Decorator("(* keep *)"), Type("reg")],
        }

        fn a_star_in_a_sensitivity_list_opens_no_attribute() {
            "always @(*) begin" => [Keyword("always"), Keyword("begin")],
        }

        fn a_function_name_comes_after_its_return_kind() {
            "function automatic my_t widen(input x);" => [
                Keyword("function"), Keyword("automatic"), Function("widen"), Keyword("input"),
            ],
            "task drive;" => [Keyword("task"), Function("drive")],
            "function [7:0] f;" => [Keyword("function"), Number("7"), Number("0"), Function("f")],
        }

        fn a_package_before_a_scope_is_a_module() {
            "import mac_pkg::*;" => [Keyword("import"), Module("mac_pkg")],
            "mac_pkg::state_t s;" => [Module("mac_pkg")],
        }

        fn an_escaped_name_is_plain_to_its_space() {
            r"wire \bus+0 ;" => [Type("wire")],
        }

        fn a_block_comment_and_a_continued_string_carry_into_the_next_line() {
            "a = 1; /* open" => ([Number("1"), Comment("/* open")], Block { depth: 1, doc: false }),
            "module */ wire" => [Comment("module */"), Type("wire")],
            r#"$display("one \"# => ([Builtin("$display"), String(r#""one \"#)], Quoted { quote: b'"' }),
            "two\");" => [String("two\"")],
        }
    }
}
