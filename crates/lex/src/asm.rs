//! GNU and NASM assembly.

use crate::{Carried, Lexer, Token, name_byte};

impl Lexer<'_> {
    pub(crate) fn gas(&mut self, carried: Carried) -> Carried {
        if carried == Carried::BLOCK && !self.closes(0, b"*/", Token::Comment) {
            return carried;
        }
        let indent = self.text.iter().take_while(|b| b.is_ascii_whitespace()).count();
        // Whether the next word starts a statement, which a label or a `;` leaves true.
        let mut start = true;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let line_start = from <= indent;
            match b {
                b' ' | b'\t' | b'\r' => self.at += 1,
                b'/' if self.peek(1) == Some(b'/') => self.run_to(self.text.len(), Token::Comment),
                b'/' if self.peek(1) == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        return Carried::BLOCK;
                    }
                }
                b'#' => {
                    let rest = self.text.get(from + 1..).unwrap_or_default();
                    let blanks = rest.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
                    if line_start && cpp(&rest[blanks..]) {
                        // The C preprocessor reads a `.S` file before the assembler, so `#include` is a directive.
                        self.c_directive();
                        start = false;
                    } else if line_start || rest.first().is_none_or(|b| !b.is_ascii_graphic()) {
                        self.run_to(self.text.len(), Token::Comment);
                    } else {
                        // An immediate of ARM, such as `#16` or `#-4`, since a comment after code has a space.
                        self.at += 1 + usize::from(rest.first() == Some(&b'-'));
                        if self.peek(0).is_some_and(|b| b.is_ascii_digit()) {
                            self.number(b"");
                            self.push(from, Token::Number);
                        }
                    }
                }
                // ARM's comment is an `@` before a space, while `@function` names the type of a symbol.
                b'@' if !self.peek(1).is_some_and(name_byte) => {
                    self.run_to(self.text.len(), Token::Comment);
                }
                b'@' | b'%' => {
                    self.at += 1;
                    let word = self.word();
                    let token = match word {
                        "function"
                        | "object"
                        | "progbits"
                        | "nobits"
                        | "note"
                        | "notype"
                        | "gnu_indirect_function"
                        | "tls_object"
                        | "common" => Token::Type,
                        // A register of AT&T's syntax, or an operator of relocation such as `%lo`.
                        _ if b == b'%' && !word.is_empty() => Token::Builtin,
                        _ => continue,
                    };
                    self.push(from, token);
                }
                b'"' => {
                    self.at += 1;
                    self.string(b"\"", true);
                    self.push(from, Token::String);
                }
                // A char such as `'a`, whose closing quote is optional.
                b'\'' if self.peek(1).is_some() => {
                    self.at += 1;
                    match self.peek(0) {
                        Some(b'\\') => self.skip_escape(),
                        _ => self.step(),
                    }
                    if self.peek(0) == Some(b'\'') {
                        self.at += 1;
                    }
                    self.push(from, Token::String);
                }
                // An immediate of AT&T's syntax, such as `$16` or `$-1`, though `$sym` is the address of a name.
                b'$' if matches!(self.peek(1), Some(b'0'..=b'9' | b'-')) => {
                    self.at += 1;
                    self.number(b"-");
                    self.push(from, Token::Number);
                }
                b'0'..=b'9' => {
                    self.number(b"");
                    // A number before `:` is a local label, as in `1:`, referred to as `1f` or `1b`.
                    let label = start && self.peek(0) == Some(b':');
                    let token = if label { Token::Function } else { Token::Number };
                    self.push(from, token);
                }
                b';' => {
                    start = true;
                    self.at += 1;
                }
                b if name_byte(b) || b == b'.' => {
                    while self.peek(0).is_some_and(|b| name_byte(b) || b == b'.' || b == b'$') {
                        self.step();
                    }
                    let word = Lower::new(self.text.get(from..self.at).unwrap_or_default());
                    let word = word.as_slice();
                    let token = if start && self.peek(0) == Some(b':') {
                        Token::Function
                    } else if !start {
                        if !register(word, true) {
                            continue;
                        }
                        Token::Builtin
                    } else if word.first() == Some(&b'.') {
                        start = false;
                        Token::Keyword
                    } else {
                        start = prefix(word);
                        Token::Keyword
                    };
                    self.push(from, token);
                }
                _ => self.step(),
            }
        }
        Carried::Code
    }

    pub(crate) fn nasm(&mut self) -> Carried {
        let mut start = true;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' => self.at += 1,
                b';' => self.run_to(self.text.len(), Token::Comment),
                b'"' | b'\'' | b'`' => {
                    self.at += 1;
                    // Only a backquoted string has escapes.
                    self.string(&[b], b == b'`');
                    self.push(from, Token::String);
                }
                // A directive of the preprocessor such as `%define`, a parameter such as `%1`, or a local `%%label`.
                b'%' if self.peek(1).is_some_and(|b| name_byte(b) || b == b'%') => {
                    self.at += 1;
                    // A directive is a name after one `%`, while a parameter or a local label is not.
                    let directive = self.peek(0).is_some_and(|b| b.is_ascii_alphabetic());
                    if self.peek(0) == Some(b'%') {
                        self.at += 1;
                    }
                    self.word();
                    self.push(from, if directive { Token::Keyword } else { Token::Decorator });
                    start = false;
                }
                // A number, which may have a suffix of its base, as in `0FFh` or `101b`, or be NASM's `$0F`.
                b'0'..=b'9' => {
                    self.number(b"");
                    self.push(from, Token::Number);
                }
                b'$' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                    self.at += 1;
                    self.number(b"");
                    self.push(from, Token::Number);
                }
                b if name_byte(b) || matches!(b, b'.' | b'?' | b'@' | b'$') => {
                    while self.peek(0).is_some_and(|b| name_byte(b) || b"._?@$#~".contains(&b)) {
                        self.step();
                    }
                    let lower = Lower::new(self.text.get(from..self.at).unwrap_or_default());
                    let lower = lower.as_slice();
                    let token = if start && self.peek(0) == Some(b':') {
                        Token::Function
                    } else if !start {
                        match lower {
                            word if data(word) => Token::Keyword,
                            word if register(word, false) => Token::Builtin,
                            b"byte" | b"word" | b"dword" | b"qword" | b"tword" | b"oword"
                            | b"yword" | b"zword" | b"ptr" | b"near" | b"far" | b"short"
                            | b"strict" | b"rel" | b"abs" => Token::Type,
                            b"seg" | b"wrt" | b"offset" => Token::Keyword,
                            _ => continue,
                        }
                    } else if directive(lower) {
                        start = false;
                        Token::Keyword
                    } else if self.asm_data_follows() {
                        // A label may go without its colon before data, as in `msg db "hi"`.
                        Token::Function
                    } else {
                        start = prefix(lower);
                        Token::Keyword
                    };
                    self.push(from, token);
                }
                _ => self.step(),
            }
        }
        Carried::Code
    }

    /// Whether the next word defines data or a name, so that the word before it is a label without its colon.
    fn asm_data_follows(&self) -> bool {
        let rest = self.text.get(self.at..).unwrap_or_default().trim_ascii_start();
        let next = Lower::new(
            rest.get(..rest.iter().take_while(|&&b| name_byte(b)).count()).unwrap_or_default(),
        );
        let next = next.as_slice();
        data(next) || matches!(next, b"proc" | b"endp" | b"macro" | b"struc" | b"label")
    }
}

/// Whether the word after a `#` at the start of a line names a directive of the C preprocessor.
fn cpp(word: &[u8]) -> bool {
    let len = word.iter().take_while(|&&b| name_byte(b)).count();
    words! {word.get(..len).unwrap_or_default();
        b"include" b"define" b"undef" b"if" b"ifdef" b"ifndef" b"elif" b"else" b"endif" b"error" b"warning" b"pragma"
        b"line"
    }
}

/// The lowercase copy of a word.
struct Lower {
    bytes: [u8; 24],
    len: usize,
}

impl Lower {
    fn new(word: &[u8]) -> Lower {
        let mut lower = Lower { bytes: [0; 24], len: 0 };
        if let Some(bytes) = lower.bytes.get_mut(..word.len()) {
            bytes.copy_from_slice(word);
            bytes.make_ascii_lowercase();
            lower.len = word.len();
        }
        lower
    }

    fn as_slice(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }
}

/// Whether the lowercase `word` is a prefix such as `rep` or `lock`.
fn prefix(word: &[u8]) -> bool {
    matches!(word, b"rep" | b"repe" | b"repz" | b"repne" | b"repnz" | b"lock")
}

/// Whether the lowercase `word` defines data or a name in NASM, such as `db`, `resq` or `equ`.
fn data(word: &[u8]) -> bool {
    match word {
        [b'd' | b'r' | b'e', ..] => words! {word;
            b"db" b"dw" b"dd" b"dq" b"dt" b"do" b"dy" b"dz" b"resb" b"resw" b"resd" b"resq" b"rest" b"reso" b"resy"
            b"resz" b"equ"
        },
        _ => matches!(word, b"times" | b"incbin"),
    }
}

/// Whether the lowercase `word` is a directive of NASM or MASM that starts a statement, such as `section` or `.model`.
fn directive(word: &[u8]) -> bool {
    word.first() == Some(&b'.')
        || data(word)
        || words! {word;
            b"section" b"segment" b"global" b"extern" b"bits" b"default" b"org" b"align" b"alignb" b"struc" b"endstruc"
            b"istruc" b"iend" b"at" b"cpu" b"common" b"static" b"absolute" b"use16" b"use32" b"use64" b"proc" b"endp"
            b"ends" b"end" b"public" b"extrn" b"assume" b"include" b"includelib" b"option"
        }
}

/// Whether the lowercase `word` names a register of x86, or where `risc` also one of ARM or RISC-V.
fn register(word: &[u8], risc: bool) -> bool {
    let digits = |n: &[u8]| (1..=2).contains(&n.len()) && n.iter().all(u8::is_ascii_digit);
    let tail = match word {
        [b'e' | b'r', tail @ ..] => tail,
        _ => word,
    };
    let x86 = matches!(
        word,
        [b'a'..=b'd', b'l' | b'h' | b'x']
            | [b'e' | b'r', b'a'..=b'd', b'x']
            | [b's' | b'd', b'i', b'l']
            | [b's' | b'b', b'p', b'l']
            | [b'c'..=b'g' | b's', b's']
    ) || matches!(tail, b"si" | b"di" | b"sp" | b"bp" | b"ip" | b"flags")
        || match word {
            [b'r', n @ .., b'd' | b'w' | b'b']
            | [b'r' | b'k', n @ ..]
            | [b'x'..=b'z', b'm', b'm', n @ ..]
            | [b'm', b'm', n @ ..]
            | [b'c' | b'd', b'r', n @ ..]
            | [b's', b't', n @ ..] => digits(n),
            _ => false,
        };
    let risc = risc
        && match word {
            b"sp" | b"lr" | b"pc" | b"fp" | b"ip" | b"xzr" | b"wzr" | b"zero" | b"ra" | b"gp"
            | b"tp" => true,
            [b'f', b'a' | b's' | b't', n @ ..]
            | [
                b'x' | b'w' | b'v' | b'q' | b'd' | b's' | b'h' | b'b' | b'a' | b't' | b'f',
                n @ ..,
            ] => digits(n),
            _ => false,
        };
    x86 || risc
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Gas)]

        fn a_gnu_statement_colors_its_label_mnemonic_registers_and_immediates() {
            "main:\tmovl\t$-1, -4(%rbp)" => [
                Function("main"), Keyword("movl"), Number("$-1"), Number("4"), Builtin("%rbp"),
            ],
            "1:\tleaq .LC0(%rip), %rdi; ret" => [
                Function("1"), Keyword("leaq"), Builtin("%rip"), Builtin("%rdi"), Keyword("ret"),
            ],
            "\tjmp 1f" => [Keyword("jmp"), Number("1f")],
            "\tcall printf@PLT" => [Keyword("call")],
        }

        fn a_gnu_directive_is_a_keyword_and_a_dotted_label_a_function() {
            ".LC0:" => [Function(".LC0")],
            "\t.section .rodata,\"a\",@progbits" => [Keyword(".section"), String(r#""a""#), Type("@progbits")],
            "\t.type f, %function" => [Keyword(".type"), Type("%function")],
            "\t.byte 'a, '\\n'" => [Keyword(".byte"), String("'a"), String(r"'\n'")],
        }

        fn a_prefix_leaves_the_mnemonic_after_it_still_to_come() {
            "\trep movsb" => [Keyword("rep"), Keyword("movsb")],
            #[lang(Nasm)] "\tlock xadd [rdx], eax" => [
                Keyword("lock"), Keyword("xadd"), Builtin("rdx"), Builtin("eax"),
            ],
        }

        fn a_hash_is_a_comment_a_directive_of_the_preprocessor_or_an_immediate_of_arm() {
            "# a comment" => [Comment("# a comment")],
            "#APP" => [Comment("#APP")],
            "\tret\t# done" => [Keyword("ret"), Comment("# done")],
            "#include <asm/unistd.h>" => [Keyword("#include"), String("<asm/unistd.h>")],
            r#"#  include "x.h""# => [Keyword("#  include"), String(r#""x.h""#)],
            "  #ifdef __linux__" => [Keyword("#ifdef")],
            "\tadd w0, w0, #1\t// one more" => [
                Keyword("add"), Builtin("w0"), Builtin("w0"), Number("#1"), Comment("// one more"),
            ],
            "\tstp x29, x30, [sp, #-16]!" => [
                Keyword("stp"), Builtin("x29"), Builtin("x30"), Builtin("sp"), Number("#-16"),
            ],
        }

        fn an_at_sign_before_a_space_is_an_arm_comment() {
            "\t.word 1\t@ one" => [Keyword(".word"), Number("1"), Comment("@ one")],
        }

        fn registers_of_arm_and_risc_v_are_builtins_and_other_names_are_plain() {
            "\tfadd.d fa0, fa1, ft2" => [Keyword("fadd.d"), Builtin("fa0"), Builtin("fa1"), Builtin("ft2")],
            "\tlui a0, %hi(table)" => [Keyword("lui"), Builtin("a0"), Builtin("%hi")],
            "\tb.eq .Ldone" => [Keyword("b.eq")],
            "\tbl x100" => [Keyword("bl")],
        }

        fn a_gnu_block_comment_carries_to_the_next_line() {
            "\tnop /* one" => ([Keyword("nop"), Comment("/* one")], Block { depth: 1, doc: false }),
            "two */ ret" => [Comment("two */"), Keyword("ret")],
        }

        #[lang(Nasm)]
        fn a_nasm_statement_colors_its_label_mnemonic_registers_and_sizes() {
            ".loop:\tmov eax, dword [rbx + rcx*4 + 8] ; load" => [
                Function(".loop"), Keyword("mov"), Builtin("eax"), Type("dword"), Builtin("rbx"), Builtin("rcx"),
                Number("4"), Number("8"), Comment("; load"),
            ],
            "\tMOV RAX, R8D" => [Keyword("MOV"), Builtin("RAX"), Builtin("R8D")],
            "\tvaddps ymm0, ymm15, [rel buf]" => [Keyword("vaddps"), Builtin("ymm0"), Builtin("ymm15"), Type("rel")],
        }

        #[lang(Nasm)]
        fn a_nasm_label_may_go_without_its_colon_before_data() {
            "msg\tdb\t\"hi\", 10, 0" => [Function("msg"), Keyword("db"), String(r#""hi""#), Number("10"), Number("0")],
            "len equ $ - msg" => [Function("len"), Keyword("equ")],
            "main PROC" => [Function("main"), Keyword("PROC")],
            "\ttimes 4 db 0" => [Keyword("times"), Number("4"), Keyword("db"), Number("0")],
        }

        #[lang(Nasm)]
        fn nasm_directives_and_the_preprocessor_are_keywords_but_parameters_are_decorators() {
            "section .text" => [Keyword("section")],
            "\tglobal _start" => [Keyword("global")],
            ".model flat" => [Keyword(".model")],
            "%define SYS_EXIT 60" => [Keyword("%define"), Number("60")],
            "\tmov rdi, %2" => [Keyword("mov"), Builtin("rdi"), Decorator("%2")],
            "%%skip:" => [Decorator("%%skip")],
        }

        #[lang(Nasm)]
        fn nasm_numbers_take_a_suffix_or_prefix_of_their_base_and_strings_any_quote() {
            "\tdd 0FFh, 101b, 0x1F, $0A" => [
                Keyword("dd"), Number("0FFh"), Number("101b"), Number("0x1F"), Number("$0A"),
            ],
            "\tdb 'it''s', \"x\", `a\\`b`" => [
                Keyword("db"), String("'it'"), String("'s'"), String(r#""x""#), String(r"`a\`b`"),
            ],
        }
    }
}
