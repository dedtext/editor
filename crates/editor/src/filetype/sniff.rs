//! The kind of a file whose extension several languages share.
//!
//! Each sniffer scores every line of the start for the two languages that its extension may be. It stops at the first
//! line after which one score leads by its margin, and [`score`] sums the scores. The margins differ:
//!
//! - a header or a shader stops at a lead of [`MARGIN`], the weight of one sign that only one language writes;
//! - a `.pl` or `.v` file stops at a lead of eight.
//!
//! A `//` or `/* */` comment is skipped where it is a comment, but the `.pl` and `.v` sniffers score comments.
//!
//! Each sniffer has a default for a start without a sign of either language, which [`Kind::detect`] documents. A `.h`
//! file is C and a `.pl` file Perl. A `.v` file has no kind.
//!
//! [`Kind::detect`] strips a byte order mark and reads a shebang before a sniffer runs, so no sniffer does either.

use std::ops::ControlFlow::{self, Break, Continue};

use super::detect::original;
use crate::filetype::{Kind, extension};

/// The bytes at the start of a file that [`Kind::detect`] reads.
pub const START: usize = 8 << 10;

/// Skips the blank lines and comments of `start` and returns the next line.
///
/// It is the first line that is neither blank nor a comment, though a comment that `test` accepts is one, as AppArmor's
/// `#include` and Rust's `//!` are.
pub fn statement<'s>(
    start: &'s str,
    comment: Option<&str>,
    test: impl Fn(&str) -> bool,
) -> Option<&'s str> {
    let comment = |line: &str| comment.is_some_and(|mark| line.starts_with(mark));
    let mut lines = start.lines().map(str::trim);
    lines.find(|line| !line.is_empty() && (!comment(line) || test(line)))
}

/// Whether `start` fits a kind that its path only suggests.
///
/// The statement is found past `#` comments. A text without one fits, since it is a new file's or one that was not read.
pub fn suggested(start: &str, test: impl Fn(&str) -> bool) -> bool {
    statement(start, Some("#"), &test).is_none_or(&test)
}

/// The extensions that several languages use.
pub const SHARED: [&str; 6] = ["h", "pl", "fs", "vs", "v", "cl"];

/// The lead in score after which the scan of a header or a shader stops.
const MARGIN: u32 = 3;

/// The lead in score after which the scan of a `.pl` file stops.
const PL_MARGIN: u32 = 8;

/// The lead in score after which the scan of a `.v` file stops.
const V_MARGIN: u32 = 8;

/// The prefixes of a line that only Objective-C writes.
const OBJC: &[&str] = &[
    "@interface",
    "@protocol",
    "@implementation",
    "@end",
    "@property",
    "@class ",
    "@import ",
    "#import ",
    "#import<",
    "NS_ASSUME_NONNULL_BEGIN",
    "typedef NS_ENUM(",
    "typedef NS_OPTIONS(",
];

/// The directives of GLSL's preprocessor.
const GLSL_DIRECTIVES: &[&str] = &["#version ", "#extension "];

/// The directives that open a module of Prolog.
const PROLOG_DIRECTIVES: &[&str] = &[":- module(", ":- use_module("];

/// The pragmas that open most scripts of Perl.
const PERL_PRAGMAS: &[&str] = &["use strict", "use warnings"];

/// The directives of Verilog's preprocessor after their backtick.
const VERILOG_DIRECTIVES: &[&[u8]] = &[b"timescale", b"include", b"define", b"ifdef", b"ifndef"];

/// The least score for Coq of one line that decides a buffer.
const COQ_SENTENCE: u32 = 5;

/// Sums the weights that `weigh` gives each of `lines` for two languages.
///
/// `weigh` breaks with the weights of a line after which nothing is code, such as Perl's `__END__`.
fn score<T>(
    lines: impl IntoIterator<Item = T>,
    margin: u32,
    mut weigh: impl FnMut(T) -> ControlFlow<(u32, u32), (u32, u32)>,
) -> (u32, u32) {
    let (mut first, mut second) = (0, 0);
    for line in lines {
        let ((a, b), last) = match weigh(line) {
            Continue(weights) => (weights, false),
            Break(weights) => (weights, true),
        };
        (first, second) = (first + a, second + b);
        if last || first.abs_diff(second) >= margin {
            break;
        }
    }
    (first, second)
}

/// Whether the extension of `path` is one that several languages use.
///
/// It names every extension that [`Kind::detect`] sends to this module.
/// A backup, such as `x.h.bak`, is read by the extension of the file that it backs up.
pub fn shared_extension(path: &str) -> bool {
    let extension = extension(original(path));
    extension.is_some_and(|extension| SHARED.contains(&extension.as_str()))
}

/// The kind that the first line of a buffer decides by itself.
///
/// It reads the signs that the sniffers weigh most, and an `#include` as a header's line, so that `<vector>` is C++.
pub fn first_line(line: &str) -> Option<Kind> {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| line.starts_with(prefix));
    let kind = match () {
        () if line.starts_with("#include") => header(line),
        () if starts(OBJC) => Kind::ObjC,
        () if starts(GLSL_DIRECTIVES) => Kind::Glsl,
        () if starts(PROLOG_DIRECTIVES) => Kind::Prolog,
        () if starts(PERL_PRAGMAS) => Kind::Perl,
        () => {
            let mut scores = Scores::default();
            let mut at = 0;
            while let Some(rest) = line.as_bytes().get(at..).filter(|rest| !rest.is_empty()) {
                at += scores.token(rest);
            }
            scores.end_line();
            return match () {
                () if scores.directive && scores.coq == 0 => Some(Kind::Verilog),
                () if scores.coq >= COQ_SENTENCE && scores.verilog == 0 => Some(Kind::Coq),
                () => None,
            };
        }
    };
    Some(kind)
}

/// Detects the kind of a `.h` file whose text starts with `start`.
///
/// A header that shows signs of both Objective-C and C++ is Objective-C++, which Objective-C's lexer colors.
pub fn header(start: &str) -> Kind {
    let (objc, cpp) = score(code(start), MARGIN, |line| Continue(header_line(line)));
    match () {
        () if objc > 0 && objc >= cpp => Kind::ObjC,
        () if cpp > 0 => Kind::Cpp,
        () => Kind::C,
    }
}

/// The scores for Objective-C and C++ of a header's trimmed `line`.
///
/// A sign that only one language writes weighs [`MARGIN`]. A sign that a C header could also contain in a macro
/// or a string, such as `::`, weighs one.
fn header_line(line: &str) -> (u32, u32) {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| line.starts_with(prefix));
    if starts(OBJC) {
        return (MARGIN, 0);
    }
    if starts(&["- (", "+ (", "-(", "+("]) {
        return (1, 0);
    }
    if starts(&[
        "namespace ", "template <", "template<", "class ", "public:", "private:", "protected:",
        "using ",
    ]) {
        return (0, MARGIN);
    }
    // A standard header of C++ has no extension, as `<vector>` does, where one of C ends in `.h`.
    if let Some(header) = line.strip_prefix("#include <")
        && let Some((name, _)) = header.split_once('>')
        && !name.contains('.')
    {
        return (0, MARGIN);
    }
    let cpp = ["::", "nullptr", "constexpr", "virtual "].iter().any(|sign| line.contains(sign));
    (0, u32::from(cpp))
}

/// Detects whether a `.pl` file is Prolog or Perl.
///
/// Prolog must score higher to win, so that a tie stays Perl. That includes a file with no sign of either language.
///
/// - A directive such as `:- module(` is a strong sign of Prolog, and `use strict` and `my $` are strong signs of Perl.
/// - A `/* */` or `%` comment, a line ending in `:-` or `.`, and a clause with `:-` in it are weaker signs of Prolog.
/// - A `#` comment, a line that ends in `;`, `{` or `}`, and a sigil such as `$x` are weaker signs of Perl.
///
/// The lines of Perl's POD are skipped, and the scan stops at Perl's `__END__` or `__DATA__`.
pub fn pl(start: &str) -> Kind {
    let mut pod = false;
    let (prolog, perl) = score(lines(start, false), PL_MARGIN, |line| match line {
        Line::Comment => Continue((1, 0)),
        Line::Code(code) if pod => {
            pod = !code.starts_with("=cut");
            Continue((0, 0))
        }
        Line::Code(code) if code.starts_with("__END__") || code.starts_with("__DATA__") => {
            Break((0, 3))
        }
        Line::Code(code) => Continue(pl_line(code, &mut pod)),
    });
    if prolog > perl { Kind::Prolog } else { Kind::Perl }
}

/// The scores for Prolog and for Perl of the trimmed line `line` of a `.pl` file.
fn pl_line(line: &str, pod: &mut bool) -> (u32, u32) {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| line.starts_with(prefix));
    match line.as_bytes() {
        // A `%` that a word or a sigil follows is a Perl hash, as in `%ENV` or `%$h`.
        [b'%', b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'{' | b'(', ..] => return (0, 1),
        [b'%', ..] => return (1, 0),
        [b'#', ..] => return (0, 1),
        // POD starts with a command such as `=head1` or `=pod`.
        [b'=', b'a'..=b'z', ..] => {
            *pod = !starts(&["=cut"]);
            return (0, 3);
        }
        _ => {}
    }
    if starts(PROLOG_DIRECTIVES) {
        return (4, 0);
    }
    if starts(&[":-"]) {
        return (2, 0);
    }
    if starts(PERL_PRAGMAS) {
        return (0, 4);
    }
    let mut perl = 0;
    if starts(&["my ", "our ", "sub ", "package "]) {
        perl += 2;
    }
    if starts(&["use ", "require "]) {
        perl += 1;
    }
    // A sigil before a name, which a Prolog variable does not have. A `$` inside a quoted atom, as in `'$skip'`,
    // follows the quote.
    let sigil = line.match_indices('$').any(|(at, _)| {
        let after =
            line[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '{');
        after && !line[..at].ends_with('\'')
    });
    perl += u32::from(sigil);
    // The code of the line, without a trailing `%` or `#` comment after a space.
    let code = [" % ", " # "]
        .iter()
        .filter_map(|mark| line.find(mark))
        .min()
        .map_or(line, |at| line[..at].trim_end());
    let mut prolog = u32::from(code.contains(":-"));
    match code.as_bytes().last() {
        Some(b'.') => prolog += 1,
        Some(b';' | b'{' | b'}') => perl += 1,
        _ => {}
    }
    if code.ends_with(":-") {
        prolog += 1;
    }
    (prolog, perl)
}

/// Detects whether a `.cl` file is Common Lisp or an OpenCL kernel's C.
///
/// The first line that is not blank decides the kind. A Lisp opens with a form, a `;` comment, a `#|` comment or a
/// feature expression such as `#+sbcl`, and no line of OpenCL C does. An OpenCL kernel is colored as C, and clangd
/// reads a `.cl` file as OpenCL by its extension.
pub fn cl(start: &str) -> Kind {
    let first = start.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let lisp = ["(", ";", "#|", "#+", "#-"].iter().any(|prefix| first.starts_with(prefix));
    if lisp { Kind::CommonLisp } else { Kind::C }
}

/// Detects whether a `.fs` or `.vs` file is GLSL.
///
/// GLSL writes a fragment shader to `.fs` and a vertex shader to `.vs`, and F# also writes its source to `.fs`. GLSL
/// must score higher to win, so a file without a sign of either has no kind, as an F# file has none.
pub fn shader(start: &str) -> Option<Kind> {
    let (glsl, fsharp) = score(code(start), MARGIN, |line| Continue(shader_line(line)));
    (glsl > fsharp).then_some(Kind::Glsl)
}

/// The scores for GLSL and F# of a shader's trimmed `line`.
///
/// A sign that only one language writes weighs [`MARGIN`], such as GLSL's `#version` or F#'s `module`. A line that
/// ends in `;` weighs one for GLSL, and a `->`, a `|>` or a line that opens a match arm weighs one for F#.
fn shader_line(line: &str) -> (u32, u32) {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| line.starts_with(prefix));
    if starts(GLSL_DIRECTIVES)
        || starts(&[
            "#ifdef GL_ES", "precision ", "layout(", "layout (", "uniform ", "varying ",
            "attribute ", "void main(",
        ])
        || line.contains("gl_")
    {
        return (MARGIN, 0);
    }
    // F# comments with `(*`, which no GLSL line opens with.
    if starts(&[
        "module ", "namespace ", "open ", "let ", "type ", "member ", "[<", "(*", "#r ", "#load ",
        "#nowarn",
    ]) {
        return (0, MARGIN);
    }
    let fsharp = starts(&["| "]) || line.contains(" -> ") || line.contains(" |> ");
    (u32::from(line.ends_with(';')), u32::from(fsharp))
}

/// A trimmed line of the start of a file.
enum Line<'a> {
    Code(&'a str),
    /// The line that opens a `/* */` comment.
    Comment,
}

/// Lists the trimmed lines of `start` that are not blank.
///
/// A line that opens a `/* */` comment is one [`Line::Comment`], and the lines inside the comment are left out. Code
/// after a comment that closes on its line is kept. A `//` comment is left out too where `slashes` is set.
fn lines(start: &str, slashes: bool) -> impl Iterator<Item = Line<'_>> {
    let mut comment = false;
    start.lines().filter_map(move |line| {
        let mut line = line.trim();
        if comment {
            let end = line.find("*/")?;
            (line, comment) = (line[end + 2..].trim_start(), false);
        }
        if let Some(rest) = line.strip_prefix("/*") {
            comment = !rest.contains("*/");
            return Some(Line::Comment);
        }
        let skipped = line.is_empty() || (slashes && line.starts_with("//"));
        (!skipped).then_some(Line::Code(line))
    })
}

/// Lists the lines of `start` that contain code.
fn code(start: &str) -> impl Iterator<Item = &str> {
    lines(start, true).filter_map(|line| match line {
        Line::Code(code) => Some(code),
        Line::Comment => None,
    })
}

/// Detects whether a `.v` file that starts with `start` is Verilog or Coq.
///
/// The start of the file is scored for each language, and Verilog must score higher to win. The rules are these.
///
/// - Keywords are whole words and case-sensitive, so `Module` is Coq and `module` is Verilog.
/// - A distinctive keyword, such as `Lemma` or `endmodule`, weighs more than a common one, such as `End` or `begin`.
/// - A line that ends in `.` after a capitalized command is a Coq sentence, and one that ends in `;` is Verilog's.
/// - The text of comments and strings is skipped, and each kind of comment scores once.
///
/// A tie goes to Coq. Scanning stops at the end of the first line after which the scores differ by [`V_MARGIN`].
pub fn v(start: &str) -> Option<Kind> {
    if start.is_empty() {
        return None;
    }
    let start = start.as_bytes();
    let mut scores = Scores::default();
    // Whether a `//`, a `/*` or a `(*` comment has been scored.
    let (mut line_comment, mut c_comment, mut ml_comment) = (false, false, false);
    let mut i = 0;
    while let Some(rest) = start.get(i..).filter(|rest| !rest.is_empty()) {
        let (verilog, seen, close): (bool, _, &[u8]) = match rest {
            [b'\n', ..] => {
                scores.end_line();
                if scores.coq.abs_diff(scores.verilog) >= V_MARGIN {
                    break;
                }
                i += 1;
                continue;
            }
            [b'/', b'/', ..] => (true, &mut line_comment, b"\n"),
            [b'/', b'*', ..] => (true, &mut c_comment, b"*/"),
            [b'(', b'*', ..] => (false, &mut ml_comment, b"*)"),
            _ => {
                i += scores.token(rest);
                continue;
            }
        };
        let score = if verilog { &mut scores.verilog } else { &mut scores.coq };
        *score += u32::from(!*seen);
        *seen = true;
        // A line comment ends before its newline, which ends the line of code before it.
        let body = rest.get(2..).unwrap_or_default();
        i += 2 + match close {
            b"\n" => body.iter().position(|&b| b == b'\n').unwrap_or(body.len()),
            _ => body.windows(2).position(|pair| pair == close).map_or(body.len(), |at| at + 2),
        };
    }
    scores.end_line();
    Some(if scores.verilog > scores.coq { Kind::Verilog } else { Kind::Coq })
}

/// The scores of Coq and Verilog so far, and the line of code being read.
#[derive(Default)]
struct Scores<'a> {
    coq: u32,
    verilog: u32,
    /// The first word of the line's code.
    first_word: Option<&'a [u8]>,
    /// The last byte of the line's code that is not whitespace.
    last: Option<u8>,
    /// Whether a directive of Verilog's preprocessor has been read.
    directive: bool,
}

impl<'a> Scores<'a> {
    /// Scores the end of a line and starts the next.
    fn end_line(&mut self) {
        let command = self.first_word.and_then(<[u8]>::first).is_some_and(u8::is_ascii_uppercase);
        match self.last {
            Some(b';') => self.verilog += 1,
            Some(b'.') if command => self.coq += 1,
            _ => {}
        }
        (self.first_word, self.last) = (None, None);
    }

    /// Scores the token at the start of `code` and returns its length.
    fn token(&mut self, code: &'a [u8]) -> usize {
        let is_word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'\'';
        let Some(&byte) = code.first() else { return 1 };
        match byte {
            b'"' => {
                // A string is taken to end with its line, so that the line's end is still scored.
                let body = code.get(1..).unwrap_or_default();
                self.last = Some(b'"');
                match body.iter().position(|&b| b == b'"' || b == b'\n') {
                    Some(n) if body.get(n) == Some(&b'"') => n + 2,
                    Some(n) => n + 1,
                    None => code.len(),
                }
            }
            b'`' => {
                let len =
                    1 + code.get(1..).map_or(0, |s| s.iter().take_while(|b| is_word(b)).count());
                let directive = code.get(1..len).unwrap_or_default();
                if VERILOG_DIRECTIVES.contains(&directive) {
                    self.verilog += 3;
                    self.directive = true;
                }
                self.last = Some(b'`');
                len
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let len = code.iter().take_while(|b| is_word(b)).count();
                let word = code.get(..len).unwrap_or_default();
                let dot = code.get(len) == Some(&b'.');
                let (coq, verilog) = match word {
                    b"Proof" | b"Qed" | b"Defined" | b"Admitted" if dot => (3, 0),
                    b"Require" | b"Theorem" | b"Lemma" | b"Definition" | b"Fixpoint"
                    | b"Inductive" => (3, 0),
                    b"Module" | b"Section" | b"Variable" | b"Hypothesis" | b"Implicit" => (2, 0),
                    b"Import" | b"Export" | b"From" | b"End" | b"Set" | b"Arguments" => (1, 0),
                    b"module" | b"endmodule" | b"posedge" | b"negedge" => (0, 3),
                    b"always" | b"assign" | b"wire" | b"reg" | b"input" | b"output" => (0, 2),
                    b"begin" | b"end" | b"parameter" | b"localparam" | b"initial" => (0, 1),
                    _ => (0, 0),
                };
                (self.coq, self.verilog) = (self.coq + coq, self.verilog + verilog);
                self.first_word.get_or_insert(word);
                self.last = word.last().copied();
                len.max(1)
            }
            _ => {
                if !byte.is_ascii_whitespace() {
                    self.last = Some(byte);
                }
                1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_without_a_sign_of_another_language_is_c() {
        assert_eq!(header(""), Kind::C);
        assert_eq!(header("#pragma once\n#include <stdio.h>\nint add(int a, int b);\n"), Kind::C);
        assert_eq!(header("#ifdef __cplusplus\nextern \"C\" {\n#endif\n"), Kind::C);
    }

    #[test]
    fn an_interface_or_an_import_makes_a_header_objective_c() {
        assert_eq!(header("#import <Foundation/Foundation.h>\n"), Kind::ObjC);
        assert_eq!(
            header("#include <stdint.h>\n\n@interface Store : NSObject\n@end\n"),
            Kind::ObjC
        );
        assert_eq!(header("NS_ASSUME_NONNULL_BEGIN\n"), Kind::ObjC);
    }

    #[test]
    fn a_namespace_a_class_or_a_standard_header_makes_a_header_cpp() {
        assert_eq!(header("#pragma once\n#include <vector>\n"), Kind::Cpp);
        assert_eq!(header("namespace app {\nint f();\n}\n"), Kind::Cpp);
        assert_eq!(header("class Store {\npublic:\n  Store();\n};\n"), Kind::Cpp);
    }

    #[test]
    fn a_word_of_another_language_inside_a_comment_does_not_count() {
        assert_eq!(header("/* Mirrors the\n   @interface of Store. */\nint f(void);\n"), Kind::C);
        assert_eq!(header("// namespace app\nint f(void);\n"), Kind::C);
    }

    #[test]
    fn a_header_with_signs_of_both_languages_is_objective_c() {
        assert_eq!(header("#import <Foundation/Foundation.h>\n#include <vector>\n"), Kind::ObjC);
    }

    #[test]
    fn a_shader_opening_with_a_version_or_a_precision_is_glsl() {
        assert_eq!(shader("#version 330 core\nout vec4 color;\n"), Some(Kind::Glsl));
        assert_eq!(shader("// Lit.\n\nprecision mediump float;\n"), Some(Kind::Glsl));
        assert_eq!(
            shader("/* A blur.\n   module of the post pass */\nuniform sampler2D t;\n"),
            Some(Kind::Glsl)
        );
        assert_eq!(
            shader("in vec2 uv;\nout vec4 color;\nvoid run() {\n  color = vec4(uv, 0.0, 1.0);\n"),
            Some(Kind::Glsl)
        );
    }

    #[test]
    fn an_fs_file_without_a_sign_of_glsl_stays_fsharp() {
        assert_eq!(shader(""), None);
        assert_eq!(shader("// Either language could open with this comment.\n"), None);
        assert_eq!(shader("module Program\n\n[<EntryPoint>]\nlet main argv = 0\n"), None);
        assert_eq!(shader("namespace Shop\n\nopen System\n"), None);
        assert_eq!(shader("(* The uniform of a type. *)\nlet x = 1\n"), None);
        assert_eq!(shader("#if INTERACTIVE\n#r \"nuget: FSharp.Data\"\n#endif\n"), None);
        assert_eq!(shader("match x with\n| Some y -> y;\n| None -> 0\n"), None);
    }

    #[test]
    fn a_cl_file_is_common_lisp_where_it_opens_as_a_lisp_and_else_opencl_c() {
        assert_eq!(cl(";;;; Shop.\n(in-package #:shop)\n"), Kind::CommonLisp);
        assert_eq!(cl("\n(defpackage #:shop)\n"), Kind::CommonLisp);
        assert_eq!(cl("#| A comment. |#\n(defun f ())\n"), Kind::CommonLisp);
        assert_eq!(cl("#+sbcl (require :sb-posix)\n"), Kind::CommonLisp);
        assert_eq!(cl("__kernel void add(__global float* a) {\n"), Kind::C);
        assert_eq!(cl("// Adds.\n#pragma OPENCL EXTENSION cl_khr_fp64 : enable\n"), Kind::C);
        assert_eq!(cl("/* (a note) */\nkernel void f() {}\n"), Kind::C);
        assert_eq!(cl(""), Kind::C);
    }

    #[test]
    fn a_weak_sign_alone_decides_only_when_nothing_outweighs_it() {
        assert_eq!(header("int f(void) { return std::max(1, 2); }\n"), Kind::Cpp);
        assert_eq!(header("- (void)run;\n"), Kind::ObjC);
    }

    #[test]
    fn a_pl_file_is_prolog_where_its_lines_score_higher_and_else_perl() {
        let cases = [
            (":- module(lists, [append/3]).\n", Kind::Prolog),
            (
                "/* License\n   my $x; use strict;\n*/\n:- use_module(library(lists)).\n",
                Kind::Prolog,
            ),
            (":- dynamic foo/1.\n", Kind::Prolog),
            ("parent(tom, bob).\nparent(bob, ann).\n", Kind::Prolog),
            ("grandparent(X, Z) :-\n    parent(X, Y),\n    parent(Y, Z).\n", Kind::Prolog),
            ("% c\n%% d\n%! e\nfoo.\n", Kind::Prolog),
            ("sum(X, Y) :- X #= Y + 1. % c\n", Kind::Prolog),
            ("'$init'(X) :- X = 1.\n", Kind::Prolog),
            ("foo.", Kind::Prolog),
            ("use strict;\nuse warnings;\n", Kind::Perl),
            ("my $x = 1;\n", Kind::Perl),
            ("sub f {\n    return 1;\n}\n", Kind::Perl),
            ("print \"hi\\n\";\n", Kind::Perl),
            ("%h = (a => 1);\n", Kind::Perl),
            ("=head1 NAME\n\nfoo :- bar.\n\n=cut\n1;\n", Kind::Perl),
            ("# c\npackage Foo;\n1;\n", Kind::Perl),
            ("print <DATA>;\n__DATA__\na.\nb.\nc.\n", Kind::Perl),
            ("1;", Kind::Perl),
            ("", Kind::Perl),
            ("\n\n", Kind::Perl),
            ("foo.\nbar;\n", Kind::Perl),
        ];
        for (start, kind) in cases {
            assert_eq!(pl(start), kind, "{start:?}");
        }
    }

    #[test]
    fn a_v_file_is_verilog_only_where_it_scores_higher_than_coq() {
        let cases = [
            ("module m(input a);\nendmodule\n", Kind::Verilog),
            ("`timescale 1ns/1ps\n", Kind::Verilog),
            ("// a counter\nwire w;\n", Kind::Verilog),
            ("/* Theorem Lemma Proof. Qed. */\nmodule m;\n", Kind::Verilog),
            ("initial $display(\"Lemma Theorem\");\n", Kind::Verilog),
            ("(* keep *) reg r;\nassign a = b;\n", Kind::Verilog),
            ("From Coq Require Import List.\n", Kind::Coq),
            ("Lemma l : True.\nProof. exact I. Qed.\n", Kind::Coq),
            ("(* module m; endmodule *)\nLemma l : True.\n", Kind::Coq),
            ("Module M.\nEnd M.\n", Kind::Coq),
            ("Qed.", Kind::Coq),
            ("\n\n", Kind::Coq),
            ("End x\nend x\n", Kind::Coq),
        ];
        for (start, kind) in cases {
            assert_eq!(v(start), Some(kind), "{start:?}");
        }
        assert_eq!(v(""), None);
        assert_eq!(v(include_str!("../../../lex/samples/sample.sv")), Some(Kind::Verilog));
        assert_eq!(v(include_str!("../../../lex/samples/sample.v")), Some(Kind::Coq));
    }

    #[test]
    fn a_first_line_decides_alone_only_by_the_strongest_signs_of_a_shared_extension() {
        let cases = [
            ("#include <stdio.h>", Some(Kind::C)),
            ("#include <vector>", Some(Kind::Cpp)),
            ("#import <Foundation/Foundation.h>", Some(Kind::ObjC)),
            ("@interface Store : NSObject", Some(Kind::ObjC)),
            ("#version 450 core", Some(Kind::Glsl)),
            (":- module(lists, [app/3]).", Some(Kind::Prolog)),
            ("use strict;", Some(Kind::Perl)),
            ("`timescale 1ns / 1ps", Some(Kind::Verilog)),
            ("From Coq Require Import List.", Some(Kind::Coq)),
            ("Require Import Arith.", Some(Kind::Coq)),
            ("Lemma l : True.", None),
            ("From here on.", None),
            ("module Main where", None),
            ("uniform float t;", None),
            ("class Store {", None),
        ];
        for (line, kind) in cases {
            assert_eq!(first_line(line), kind, "{line:?}");
        }
    }

    #[test]
    fn a_v_file_skips_a_long_license_comment_in_one_step() {
        let start = format!("/*{}*/\nmodule m;\n", " Lemma Theorem.\n".repeat(200));
        assert_eq!(v(&start), Some(Kind::Verilog));
    }
}
