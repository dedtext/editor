//! Syntax coloring of a file's text one line at a time.
//!
//! The state at the start of a line is carried from the line before. An edit lexes again from its first changed line
//! until a line starts in the same state and has the same text.

use std::borrow::Cow;
use std::convert::Infallible;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use look::{Bracket, Look, Next};

/// Matches a word against lists of literal words.
///
/// It is the token of the list that contains the word, and none where the word is in none of them. With one list and
/// no token, it is whether the list contains the word. A word may be a `&str` or a `&[u8]`, with literals to match.
///
/// It expands to one `match`.
///
/// ```ignore
/// words! {word;
///     Keyword: "if" "else" "while";
///     Type: "int" "char";
/// }
/// ```
macro_rules! words {
    ($word:expr; $($token:ident: $($literal:literal)+;)+) => {
        match $word {
            $($($literal)|+ => Some($crate::Token::$token),)+
            _ => None,
        }
    };
    ($word:expr; $($literal:literal)+) => {
        matches!($word, $($literal)|+)
    };
}

/// Writes [`Lang`], [`sample`] and the lexer's dispatch from a table of lexers.
///
/// A row is `Name { lex: |l, c| call }`, where the call lexes a line, and adds `sample: "file", bench: name` where the
/// lexer has a sample. Several files are joined into one sample in order, and the bench is named `bench::name`.
/// A template that has a sample has a row `Template(Name, Host) { sample: "file", bench: name }`.
///
/// The rows are read one at a time, because a row that starts with `Template` and one that starts with a name are
/// otherwise ambiguous. The rows of lexers and of templates are gathered apart, and then written at the end.
macro_rules! lexers {
    (@rows [$($langs:tt)*] [$($templates:tt)*]
        Template($template:ident, $host:ident) { sample: $($file:literal)+, bench: $bench:ident $(,)? },
        $($rest:tt)*
    ) => {
        lexers!(@rows [$($langs)*] [$($templates)* ($template $host [$($file)+] $bench)] $($rest)*);
    };
    (@rows [$($langs:tt)*] [$($templates:tt)*]
        $(#[$doc:meta])*
        $lang:ident { lex: |$l:tt, $c:tt| $lex:expr $(, sample: $($file:literal)+, bench: $bench:ident)? $(,)? },
        $($rest:tt)*
    ) => {
        lexers!(@rows
            [$($langs)* ([$(#[$doc])*] $lang |$l, $c| $lex; $([$($file)+] $bench)?)]
            [$($templates)*]
            $($rest)*
        );
    };
    (@rows
        [$(([$(#[$doc:meta])*] $lang:ident |$l:tt, $c:tt| $lex:expr; $([$($file:literal)+] $bench:ident)?))*]
        [$(($template:ident $host:ident [$($template_file:literal)+] $template_bench:ident))*]
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Lang {
            $($(#[$doc])* $lang,)*
            /// Template languages like handlebars or pug
            Template(Template, Host),
            /// A published [`Scheme`] by its number.
            Custom(u8),
        }

        /// Loads `lang`'s sample from `samples/`.
        pub fn sample(lang: Lang) -> Option<&'static str> {
            match lang {
                $(Lang::$lang => lexers!(@sample $($($file)+)?),)*
                $(Lang::Template(Template::$template, Host::$host) => lexers!(@sample $($template_file)+),)*
                Lang::Template(..) | Lang::Custom(_) => None,
            }
        }

        impl Lexer<'_> {
            /// Lexes the line as `lang` after the state `carried`, and returns the state for the next line.
            fn lex(&mut self, lang: Lang, carried: Carried) -> Carried {
                match lang {
                    $(Lang::$lang => {
                        let ($l, $c) = (self, carried);
                        $lex
                    })*
                    Lang::Template(template, host) => self.template(template, host, carried),
                    Lang::Custom(id) => self.custom(id, carried),
                }
            }
        }

        /// Each lexer that has a sample.
        #[cfg(test)]
        const SAMPLED: &[Lang] = &[
            $($(lexers!(@lang $lang $bench),)?)*
            $(Lang::Template(Template::$template, Host::$host),)*
        ];

        /// Each lexer that this macro lists.
        #[cfg(test)]
        const EVERY: &[Lang] = &[
            $(Lang::$lang,)*
            $(Lang::Template(Template::$template, Host::$host),)*
        ];

        /// An ignored test of [`tests::bench`] for each lexer that has a sample.
        #[cfg(test)]
        mod bench {
            use super::*;

            $($(
                #[test]
                #[ignore = "a benchmark, run alone in release"]
                fn $bench() {
                    tests::bench(Lang::$lang);
                }
            )?)*
            $(
                #[test]
                #[ignore = "a benchmark, run alone in release"]
                fn $template_bench() {
                    tests::bench(Lang::Template(Template::$template, Host::$host));
                }
            )*
        }
    };
    (@sample) => { None };
    (@sample $($file:literal)+) => { Some(concat!($(include_str!(concat!("../samples/", $file))),+)) };
    (@lang $lang:ident $bench:ident) => { Lang::$lang };
    ($($rows:tt)*) => {
        lexers!(@rows [] [] $($rows)*);
    };
}

// === Shared lexers ===
pub mod ansi;
mod clike;
mod custom;
pub mod lines;
mod literals;
mod look;
mod percent;

// === Single language lexers ===
mod apparmor;
mod asm;
mod c;
mod caddy;
mod cmake;
mod coq;
mod csharp;
mod css;
mod dafny;
mod diff;
mod docker;
mod git;
mod go;
mod haskell;
mod hcl;
mod html;
mod ini;
mod java;
mod javascript;
mod json;
mod just;
mod lean;
mod lisp;
mod log;
mod lua;
mod make;
mod mermaid;
mod nginx;
mod objc;
mod pem;
mod perl;
mod pip;
mod play;
mod prolog;
mod query;
mod rst;
mod ruby;
mod rust;
mod shader;
mod shell;
mod sql;
mod swift;
mod template;
mod tex;
mod verilog;
mod vhdl;
mod wat;
mod yaml;
mod zig;

pub use custom::{Marks, Scheme, publish};
pub use just::{Recipe, recipe};
pub use literals::literals;
pub use percent::{CellKind, marker};
pub use pip::requirement_line;
pub use template::{Host, Template};

lexers! {
    Python      { lex: |l, c| l.python(c),                            sample: "sample.py",                bench: python },
    Toml        { lex: |l, c| l.toml(c) },
    Markdown    { lex: |l, c| l.markdown(c) },
    Rst         { lex: |l, c| l.rst(c),                               sample: "sample.rst",               bench: rst },
    Csv         { lex: |l, c| l.csv(b',', c) },
    Tsv         { lex: |l, c| l.csv(b'\t', c) },
    Json        { lex: |l, c| l.json(c),                              sample: "sample.json",              bench: json },
    Sql         { lex: |l, c| l.sql(c),                               sample: "sample.sql",               bench: sql },
    C           { lex: |l, c| l.scan(c::C { objc: None }, c),         sample: "sample.c",                 bench: c },
    ObjC        { lex: |l, c| l.objc(c),                              sample: "sample.m",                 bench: objc },
    JavaScript  { lex: |l, c| l.javascript(c),                        sample: "sample.js",                bench: javascript },
    TypeScript  { lex: |l, c| l.typescript(c) },
    Java        { lex: |l, c| l.scan(java::Java, c),                  sample: "sample.java",              bench: java },
    CSharp      { lex: |l, c| l.scan(csharp::CSharp::default(), c),   sample: "sample.cs",                bench: csharp },
    Swift       { lex: |l, c| l.scan(swift::Swift::default(), c),     sample: "sample.swift",             bench: swift },
    Zig         { lex: |l, c| l.scan(zig::Zig::default(), c),         sample: "sample.zig",               bench: zig },
    Go          { lex: |l, c| l.scan(go::Go, c),                      sample: "sample.go",                bench: go },
    Rust        { lex: |l, c| l.scan(rust::Rust, c),                  sample: "sample.rs",                bench: rust },
    Ruby        { lex: |l, c| l.ruby(c),                              sample: "sample.rb",                bench: ruby },
    Lua         { lex: |l, c| l.lua(c),                               sample: "sample.lua",               bench: lua },
    Yaml        { lex: |l, c| l.yaml(c),                              sample: "sample.yaml",              bench: yaml },
    Hcl         { lex: |l, c| l.hcl(c),                               sample: "sample.tf",                bench: hcl },
    HclTemplate { lex: |l, c| l.hcl_template(c) },
    Tex         { lex: |l, c| l.tex(c),                               sample: "sample.tex",               bench: tex },
    Lean        { lex: |l, c| l.lean(c),                              sample: "sample.lean",              bench: lean },
    Wat         { lex: |l, c| l.wat(c),                               sample: "sample.wat",               bench: wat },
    Coq         { lex: |l, c| l.scan(coq::Coq::default(), c),         sample: "sample.v",                 bench: coq },
    Dafny       { lex: |l, c| l.scan(dafny::Dafny::default(), c),     sample: "sample.dfy",               bench: dafny },
    Verilog     { lex: |l, c| l.scan(verilog::Verilog::default(), c), sample: "sample.sv",                bench: verilog },
    Vhdl        { lex: |l, c| l.vhdl(c),                              sample: "sample.vhd",               bench: vhdl },
    Gas         { lex: |l, c| l.gas(c),                               sample: "sample.S" "sample.arm.s",  bench: gas },
    Nasm        { lex: |l, _| l.nasm(),                               sample: "sample.asm",               bench: nasm },
    Nginx       { lex: |l, c| l.nginx(c),                             sample: "sample.nginx",             bench: nginx },
    Caddy       { lex: |l, c| l.caddy(c),                             sample: "sample.caddyfile",         bench: caddy },
    AppArmor    { lex: |l, c| l.apparmor(c),                          sample: "sample.apparmor",          bench: apparmor },
    Make        { lex: |l, c| l.make(c) },
    CMake       { lex: |l, c| l.cmake(c) },
    Dockerfile  { lex: |l, c| l.dockerfile(c) },
    /// A diff or a patch in the unified format.
    Diff        { lex: |l, _| l.diff() },
    /// A tree-sitter query, such as `highlights.scm`.
    Query       { lex: |l, _| l.query() },
    Just        { lex: |l, c| l.just(c),                              sample: "sample.just",              bench: just },
    Pem         { lex: |l, c| l.pem(c) },
    Pip         { lex: |l, _| l.pip() },
    Shell       { lex: |l, c| l.shell(c),                             sample: "sample.sh",                bench: shell },
    Ini         { lex: |l, c| l.ini(c),                               sample: "sample.service",           bench: ini },
    Perl        { lex: |l, c| l.perl(c),                              sample: "sample.pl",                bench: perl },
    Prolog      { lex: |l, c| l.scan(prolog::Prolog, c),              sample: "sample.prolog",            bench: prolog },
    Haskell     { lex: |l, c| l.haskell(c),                           sample: "sample.hs",                bench: haskell },
    Scheme      { lex: |l, c| l.lisp(lisp::Dialect::Scheme, c),       sample: "sample.scm",               bench: scheme },
    Racket      { lex: |l, c| l.lisp(lisp::Dialect::Racket, c),       sample: "sample.rkt",               bench: racket },
    CommonLisp  { lex: |l, c| l.lisp(lisp::Dialect::CommonLisp, c),   sample: "sample.lisp",              bench: common_lisp },
    Clojure     { lex: |l, c| l.lisp(lisp::Dialect::Clojure, c),      sample: "sample.clj",               bench: clojure },
    Html        { lex: |l, c| l.html(html::Dialect::Html, c),         sample: "sample.html",              bench: html },
    Css         { lex: |l, c| l.css(css::Dialect::Css, c),            sample: "sample.css",               bench: css },
    Scss        { lex: |l, c| l.css(css::Dialect::Scss, c),           sample: "sample.scss",              bench: scss },
    Less        { lex: |l, c| l.css(css::Dialect::Less, c),           sample: "sample.less",              bench: less },
    Glsl        { lex: |l, c| l.shader(shader::Dialect::Glsl, c),     sample: "sample.glsl",              bench: glsl },
    Hlsl        { lex: |l, c| l.shader(shader::Dialect::Hlsl, c),     sample: "sample.hlsl",              bench: hlsl },
    Metal       { lex: |l, c| l.shader(shader::Dialect::Metal, c),    sample: "sample.metal",             bench: metal },
    Wgsl        { lex: |l, c| l.shader(shader::Dialect::Wgsl, c),     sample: "sample.wgsl",              bench: wgsl },
    Vue         { lex: |l, c| l.html(html::Dialect::Vue, c),          sample: "sample.vue",               bench: vue },
    Svelte      { lex: |l, c| l.html(html::Dialect::Svelte, c),       sample: "sample.svelte",            bench: svelte },
    Mermaid     { lex: |l, c| l.mermaid(c),                           sample: "sample.mmd",               bench: mermaid },
    Log         { lex: |l, _| l.log(),                                sample: "sample.log",               bench: log },
    Ignore      { lex: |l, _| l.ignore() },
    /// A git commit message, such as `COMMIT_EDITMSG`.
    GitCommit   { lex: |l, c| l.commit(c) },
    /// The todo list of an interactive rebase, `git-rebase-todo`.
    GitRebase   { lex: |l, _| l.rebase() },
    /// A `.gitattributes` file.
    GitAttributes { lex: |l, _| l.attributes() },
    /// A script that the editor plays to take its shots, such as `shots/NAME.play.ded`.
    Play        { lex: |l, _| l.play() },

    Template(Handlebars, Html) { sample: "sample.hbs",        bench: handlebars },
    Template(Jinja, Html)      { sample: "sample.jinja",      bench: jinja },
    Template(Go, Yaml)         { sample: "sample.helm.yaml",  bench: go_template },
    Template(Erb, Html)        { sample: "sample.html.erb",   bench: erb },
    Template(Ejs, Html)        { sample: "sample.ejs",        bench: ejs },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Token {
    /// A keyword, a literal constant such as `true` or `null` or a TOML table header.
    Keyword,
    /// A string with its prefix and quotes, or Markdown code.
    String,
    /// A doc-string in languages with string-like documentation or comments.
    Docstring,
    /// A number, date, time or similar literal.
    Number,
    /// A comment or punctuation
    Comment,
    /// Markdown emphasis, including its delimiters.
    Emphasis,
    /// Markdown strong emphasis, including its delimiters.
    Strong,
    /// Text that is fainter than a comment when contrast is warranted
    Faint,
    Operator,
    Defined,
    /// A key of a data or config file, such as an INI, TOML, JSON or YAML file, or a CSS property.
    Key,
    Class,
    Function,
    Builtin,
    Type,
    Decorator,
    Module,
    /// The level of an error in a log, such as `ERROR` or `fatal`.
    Error,
    /// The level of a warning in a log, such as `WARN`.
    Warning,
    /// An IP or MAC address in a log.
    Address,
}

impl Token {
    /// Every token, in the order of the enum.
    pub const ALL: [Token; 20] = [
        Token::Keyword,
        Token::String,
        Token::Docstring,
        Token::Number,
        Token::Comment,
        Token::Emphasis,
        Token::Strong,
        Token::Faint,
        Token::Operator,
        Token::Defined,
        Token::Key,
        Token::Class,
        Token::Function,
        Token::Builtin,
        Token::Type,
        Token::Decorator,
        Token::Module,
        Token::Error,
        Token::Warning,
        Token::Address,
    ];

    /// Its name in themes and language files, such as `keyword`.
    pub fn name(self) -> &'static str {
        match self {
            Token::Keyword => "keyword",
            Token::String => "string",
            Token::Docstring => "docstring",
            Token::Number => "number",
            Token::Comment => "comment",
            Token::Emphasis => "emphasis",
            Token::Strong => "strong",
            Token::Faint => "faint",
            Token::Operator => "operator",
            Token::Defined => "defined",
            Token::Key => "key",
            Token::Class => "class",
            Token::Function => "function",
            Token::Builtin => "builtin",
            Token::Type => "type",
            Token::Decorator => "decorator",
            Token::Module => "module",
            Token::Error => "error",
            Token::Warning => "warning",
            Token::Address => "address",
        }
    }

    pub fn parse(name: &str) -> Option<Token> {
        Token::ALL.into_iter().find(|token| token.name() == name)
    }
}

/// The map from the first word of a fence's info string, such as `py`, to the lexer of its code.
#[derive(Debug, Clone, Copy)]
pub struct Fences(pub fn(&str) -> Option<Lang>);

impl Fences {
    /// The lexer that the first word of the info string `info` names, as in `{.python}`, past any braces and a dot.
    pub fn lang(self, info: &str) -> Option<Lang> {
        let info = info.trim_start().trim_start_matches(['{', '.']);
        let end = info
            .find(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | ','))
            .unwrap_or(info.len());
        (self.0)(&info[..end])
    }
}

impl Lang {
    /// Whether its lines carry blocks of code in other languages.
    fn nests(self) -> bool {
        matches!(self, Lang::Markdown | Lang::Rst)
    }
}

impl Default for Fences {
    fn default() -> Fences {
        Fences(|_| None)
    }
}

impl PartialEq for Fences {
    fn eq(&self, other: &Fences) -> bool {
        std::ptr::fn_addr_eq(self.0, other.0)
    }
}

/// The state that a line leaves for the next.
///
/// The state inside a fence is an [`Embedded`], whose `Inner` is [`Infallible`], so a fence never contains another.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Carried<Inner = Embedded> {
    #[default]
    Code,
    /// A Python string closed by a run of `quotes` of `quote`, which is 3, or 1 where a backslash ended the line.
    Long {
        quote: u8,
        quotes: u8,
        nest: Nest,
        doc: bool,
        formatted: bool,
        raw: bool,
    },
    /// Python brackets left open.
    Nested(Nest),
    /// A TOML multi-line string inside `depth` arrays, literal when quoted with `'''`.
    TomlLong {
        literal: bool,
        depth: u32,
    },
    /// Open TOML arrays, so a line that starts with `[` continues one rather than heading a table.
    TomlArray {
        depth: u32,
    },
    /// A Markdown code block fenced by `len` of `mark`.
    ///
    /// Its lines are lexed in `lang`, with `inner` carried between them, or are one string where `lang` is none.
    Fence {
        mark: u8,
        len: u32,
        lang: Option<Lang>,
        inner: Inner,
    },
    /// A reStructuredText block of the lines set in deeper than `indent`.
    ///
    /// Its code is lexed in `lang`, with `inner` carried between lines, or is one string where `lang` is none.
    Indented {
        indent: u32,
        block: rst::Block,
        lang: Option<Lang>,
        inner: Inner,
    },
    /// A quoted field of a CSV or TSV in `column` that spans lines.
    CsvQuoted {
        column: usize,
    },
    /// A template's tag left open, and the state of the text of its host.
    ///
    /// The host's state is none where its text is plain or in code. Inside a Markdown fence it is always none.
    Template {
        tag: Option<template::State>,
        host: Option<Inner>,
    },
    /// A block comment inside `depth` openings.
    Block {
        depth: u32,
        doc: bool,
    },
    /// A line comment that a backslash at the end of the line before continues.
    LineContinued,
    /// A string opened by `quote` and still open.
    ///
    /// It is Go's raw string where `quote` is a backquote, and Java's text block where `quote` is the `"` of `"""`.
    Quoted {
        quote: u8,
    },
    /// The state that a line of each fallback language carries.
    Json(json::State),
    Sql(sql::State),
    C(c::State),
    JavaScript(javascript::State),
    CSharp(csharp::State),
    Swift(swift::State),
    Rust(rust::State),
    Ruby(ruby::State),
    Lua(lua::State),
    Yaml(yaml::State),
    Hcl(hcl::State),
    Tex(tex::State),
    Lean(lean::State),
    Nginx(nginx::State),
    Caddy(caddy::State),
    AppArmor(apparmor::State),
    Just(just::State),
    Make(make::State),
    CMake(cmake::State),
    Dockerfile(docker::State),
    Pem(pem::State),
    /// The state that a line of a git commit message carries after its subject.
    Commit(git::State),
    Shell(shell::State),
    Perl(perl::State),
    Haskell(haskell::State),
    /// The state that a line of Scheme, Racket, Common Lisp or Clojure carries.
    Lisp(lisp::State),
    Mermaid(mermaid::State),
    Html(html::State),
    Css(css::State),
    Ini(ini::State),
}

/// The state of a language inside a Markdown fence.
pub type Embedded = Carried<Infallible>;

impl<Inner> Carried<Inner> {
    /// A block comment that is one deep and is not a doc comment.
    pub const BLOCK: Self = Carried::Block { depth: 1, doc: false };

    /// The same state with the kind of inner state that `inner` gives.
    ///
    /// A fence or an indented block whose inner state `inner` makes none becomes code.
    fn map<Other>(self, inner: impl FnOnce(Inner) -> Option<Other>) -> Carried<Other> {
        match self {
            Carried::Code => Carried::Code,
            Carried::Long { quote, quotes, nest, doc, formatted, raw } => {
                Carried::Long { quote, quotes, nest, doc, formatted, raw }
            }
            Carried::Nested(nest) => Carried::Nested(nest),
            Carried::TomlLong { literal, depth } => Carried::TomlLong { literal, depth },
            Carried::TomlArray { depth } => Carried::TomlArray { depth },
            Carried::Fence { mark, len, lang, inner: state } => match inner(state) {
                Some(inner) => Carried::Fence { mark, len, lang, inner },
                None => Carried::Code,
            },
            Carried::Indented { indent, block, lang, inner: state } => match inner(state) {
                Some(inner) => Carried::Indented { indent, block, lang, inner },
                None => Carried::Code,
            },
            Carried::CsvQuoted { column } => Carried::CsvQuoted { column },
            Carried::Block { depth, doc } => Carried::Block { depth, doc },
            Carried::LineContinued => Carried::LineContinued,
            Carried::Quoted { quote } => Carried::Quoted { quote },
            Carried::Template { tag, host } => {
                Carried::Template { tag, host: host.and_then(inner) }
            }
            Carried::Json(state) => Carried::Json(state),
            Carried::Sql(state) => Carried::Sql(state),
            Carried::C(state) => Carried::C(state),
            Carried::JavaScript(state) => Carried::JavaScript(state),
            Carried::CSharp(state) => Carried::CSharp(state),
            Carried::Swift(state) => Carried::Swift(state),
            Carried::Rust(state) => Carried::Rust(state),
            Carried::Ruby(state) => Carried::Ruby(state),
            Carried::Lua(state) => Carried::Lua(state),
            Carried::Yaml(state) => Carried::Yaml(state),
            Carried::Hcl(state) => Carried::Hcl(state),
            Carried::Tex(state) => Carried::Tex(state),
            Carried::Lean(state) => Carried::Lean(state),
            Carried::Nginx(state) => Carried::Nginx(state),
            Carried::Caddy(state) => Carried::Caddy(state),
            Carried::AppArmor(state) => Carried::AppArmor(state),
            Carried::Just(state) => Carried::Just(state),
            Carried::Make(state) => Carried::Make(state),
            Carried::CMake(state) => Carried::CMake(state),
            Carried::Dockerfile(state) => Carried::Dockerfile(state),
            Carried::Pem(state) => Carried::Pem(state),
            Carried::Commit(state) => Carried::Commit(state),
            Carried::Shell(state) => Carried::Shell(state),
            Carried::Perl(state) => Carried::Perl(state),
            Carried::Haskell(state) => Carried::Haskell(state),
            Carried::Lisp(state) => Carried::Lisp(state),
            Carried::Mermaid(state) => Carried::Mermaid(state),
            Carried::Html(state) => Carried::Html(state),
            Carried::Css(state) => Carried::Css(state),
            Carried::Ini(state) => Carried::Ini(state),
        }
    }
}

impl From<Embedded> for Carried {
    fn from(embedded: Embedded) -> Carried {
        embedded.map(|never| match never {})
    }
}

impl Carried {
    /// The state that a fence carries for the language inside it.
    fn embedded(self) -> Embedded {
        self.map(|_| None)
    }
}

/// Whether `word` is a Python keyword, without the soft ones that are keywords only as a statement's first word.
fn keyword(word: &str) -> bool {
    words! {word;
        "False" "None" "True" "and" "as" "assert" "async" "await" "break" "class" "continue" "def" "del" "elif" "else"
        "except" "finally" "for" "from" "global" "if" "import" "in" "is" "lambda" "nonlocal" "not" "or" "pass" "raise"
        "return" "try" "while" "with" "yield"
    }
}

/// Whether `word` begins a Python statement that a `:` ends, such as `if x:`.
fn heads(word: &str) -> bool {
    words! {word;
        "async" "case" "class" "def" "elif" "else" "except" "finally" "for" "if" "match" "try" "while" "with"
    }
}

fn soft(word: &str) -> bool {
    matches!(word, "match" | "case" | "type")
}

/// Whether `word` is a Python builtin function, type or exception.
fn builtin(word: &str) -> bool {
    words! {word;
        // Functions.
        "abs" "all" "any" "ascii" "bin" "breakpoint" "callable" "chr" "compile" "delattr" "dir" "divmod"
        "enumerate" "eval" "exec" "filter" "format" "getattr" "globals" "hasattr" "hash" "help" "hex" "id" "input"
        "isinstance" "issubclass" "iter" "len" "locals" "map" "max" "min" "next" "oct" "open" "ord" "pow" "print"
        "repr" "reversed" "round" "setattr" "sorted" "sum" "vars" "zip" "__import__"
        // Types and constants.
        "bool" "bytearray" "bytes" "classmethod" "complex" "dict" "float" "frozenset" "int" "list" "memoryview"
        "object" "property" "range" "set" "slice" "staticmethod" "str" "super" "tuple" "type" "NotImplemented"
        "Ellipsis"
        // Exceptions.
        "BaseException" "Exception" "ArithmeticError" "AssertionError" "AttributeError" "IndexError" "KeyError"
        "LookupError" "NotImplementedError" "OverflowError" "RuntimeError" "StopIteration" "TypeError" "ValueError"
        "ZeroDivisionError"
    }
}

const OPERATORS: &[u8] = b"=+-*/%<>!~^&|@";

/// The depth of nested code in strings and markup past which the innermost is not read as code.
pub(crate) const FIELDS: u32 = 16;

/// The tokens that color the columns of a CSV or TSV in turn.
const COLUMNS: [Token; 5] =
    [Token::Keyword, Token::Number, Token::String, Token::Module, Token::Function];

/// The places where a `.` continues a number.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fraction {
    /// Every `.` continues it, as in a version such as `1.2.3`.
    Any,
    /// Only a `.` before a digit continues it, so that `1..5` and `3.times` end before the dot.
    BeforeDigit,
}

/// The Python brackets open at the end of a line, and the annotation being read inside them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Nest {
    /// It is a saturating `u16`, so that a fence that contains a nest still fits [`Carried`] in 40 bytes.
    depth: u16,
    /// One bit per open bracket that is set where the bracket contains signature parameters.
    params: u64,
    /// One bit per open bracket as in `params`, set where it contains class bases.
    bases: u64,
    /// The depth where the annotation began, ended by a `,`, `=` or `:` at that depth or when its bracket closes.
    annotation: Option<u16>,
}

impl Nest {
    fn in_params(&self) -> bool {
        (1..=64).contains(&self.depth) && (self.params >> (self.depth - 1)) & 1 == 1
    }

    /// Whether any open bracket contains class bases, so every name inside it is a kind.
    fn in_bases(&self) -> bool {
        let open = if self.depth >= 64 { u64::MAX } else { (1 << self.depth) - 1 };
        self.bases & open != 0
    }

    /// Opens a bracket.
    fn open(&mut self, after: After) {
        self.depth = self.depth.saturating_add(1);
        self.mark(after);
    }

    fn close(&mut self) {
        self.end();
        // Cleared, so two lines inside the same brackets carry the same nest however each was opened before.
        self.mark(After::Nothing);
        self.depth = self.depth.saturating_sub(1);
    }

    fn mark(&mut self, after: After) {
        if (1..=64).contains(&self.depth) {
            let bit = 1 << (self.depth - 1);
            let set = |bits: u64, on: bool| if on { bits | bit } else { bits & !bit };
            self.params = set(self.params, after == After::Function);
            self.bases = set(self.bases, after == After::Type);
        }
    }

    /// Ends the current annotation where it began at the innermost depth.
    fn end(&mut self) {
        if self.annotation == Some(self.depth) {
            self.annotation = None;
        }
    }

    /// The state for the next line.
    fn carried(self) -> Carried {
        if self.depth == 0 { Carried::Code } else { Carried::Nested(self) }
    }
}

/// The coloring that the last word read gives the names after it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum After {
    #[default]
    Nothing,
    /// The next name after a word such as `class`, `struct` or `type` is a type.
    Type,
    /// The next name after a word such as `def`, `func` or `sub` is a function.
    Function,
    /// The next name after a word such as `namespace` or `package` is a module.
    Module,
    /// Every name after a word such as `import` is a module until the statement ends.
    Modules,
}

/// Colors the line `text` from the state `carried` and gives the next line's state.
///
/// A Markdown fence's code is one string, as no fence names a lexer here.
pub fn line(lang: Lang, carried: Carried, text: &str) -> (Vec<(Range<usize>, Token)>, Carried) {
    let mut tokens = Vec::new();
    let carried = line_into(lang, Fences::default(), carried, text, &mut tokens);
    (tokens, carried)
}

/// Colors `text` into `tokens` and gives the next line's state.
///
/// A Markdown fence's code is lexed in the language that `fences` names. It clears `tokens` first.
pub fn line_into(
    lang: Lang,
    fences: Fences,
    carried: Carried,
    text: &str,
    tokens: &mut Vec<(Range<usize>, Token)>,
) -> Carried {
    tokens.clear();
    let mut lexer = Lexer {
        text: text.as_bytes(),
        at: 0,
        tokens: std::mem::take(tokens),
        fields: 0,
        fences,
        jsx: true,
        look: None,
    };
    let carried = lexer.lex(lang, carried);
    *tokens = lexer.tokens;
    carried
}

struct Lexer<'t> {
    text: &'t [u8],
    at: usize,
    tokens: Vec<(Range<usize>, Token)>,
    /// The formatted strings, templates and elements of JSX that contain the text.
    fields: u32,
    fences: Fences,
    /// Whether a `<` where a value may begin can open JSX.
    jsx: bool,
    /// The searches ahead in the line.
    look: Option<Box<Look>>,
}

impl<'t> Lexer<'t> {
    /// Lexes `text` from here on, such as a part of the line.
    fn set_text(&mut self, text: &'t [u8]) {
        (self.text, self.look) = (text, None);
    }

    fn peek(&self, ahead: usize) -> Option<u8> {
        self.text.get(self.at + ahead).copied()
    }

    fn push(&mut self, from: usize, token: Token) {
        if from < self.at {
            self.tokens.push((from..self.at, token));
        }
    }

    /// Colors the text from here up to `end` as `token`.
    fn run_to(&mut self, end: usize, token: Token) {
        let from = self.at;
        self.at = end;
        self.push(from, token);
    }

    /// Colors the run from `from` to the end of the line as `token`.
    fn color_rest(&mut self, from: usize, token: Token) {
        self.at = self.text.len();
        self.push(from, token);
    }

    /// Steps past the spaces and tabs at the cursor.
    fn skip_blanks(&mut self) {
        while self.peek(0).is_some_and(|b| b == b' ' || b == b'\t') {
            self.at += 1;
        }
    }

    /// Steps past the backslash at the cursor and the char that it escapes.
    fn skip_escape(&mut self) {
        self.at += 1;
        if self.at < self.text.len() {
            self.step();
        }
    }

    /// Skips the line's leading whitespace and finds where its trailing whitespace starts.
    fn trim(&mut self) -> usize {
        let text = self.text;
        self.at = text.iter().take_while(|b| b.is_ascii_whitespace()).count();
        text.len() - text.iter().rev().take_while(|b| b.is_ascii_whitespace()).count()
    }

    /// Skips the line's leading whitespace and finds where its trailing whitespace starts.
    ///
    /// It colors a line that is a `#` comment, and gives none for a comment or a blank line.
    fn trim_comment(&mut self) -> Option<usize> {
        let end = self.trim();
        if self.at < end && self.text[self.at] == b'#' {
            self.run_to(end, Token::Comment);
        }
        (self.at < end).then_some(end)
    }

    /// Steps past the bytes up to the next whitespace or `end`, and returns them.
    fn word_to(&mut self, end: usize) -> &'t [u8] {
        let (text, from): (&'t [u8], usize) = (self.text, self.at);
        // The cursor may be past `end` where it skipped the line's trailing blanks.
        let rest = text.get(from..end).unwrap_or_default();
        self.at += rest.iter().take_while(|b| !b.is_ascii_whitespace()).count();
        &text[from..self.at]
    }

    /// Colors a char literal from `from` whose escape is at the cursor.
    ///
    /// It returns whether the literal closes within a dozen bytes, and leaves the cursor in place otherwise.
    fn escaped_char(&mut self, from: usize) -> bool {
        let end = self.text.len().min(self.at + 12);
        let rest = self.text.get(self.at + 2..end).unwrap_or_default();
        let Some(close) = rest.iter().position(|&b| b == b'\'') else { return false };
        self.at += 2 + close + 1;
        self.push(from, Token::String);
        true
    }

    /// Reads an attribute to the `]` that closes its first `[`, past its strings, or to the end of the line.
    fn bracketed(&mut self) {
        let mut depth = 0u32;
        while let Some(b) = self.peek(0) {
            self.at += 1;
            match b {
                b'[' => depth += 1,
                b']' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return;
                    }
                }
                b'"' => {
                    self.string(b"\"", true);
                }
                _ => {}
            }
        }
    }

    /// Steps past a line's leading blanks and a directive's `#` with its blanks.
    ///
    /// It is none, with the cursor past the blanks, where no `#` follows them.
    fn directive(&mut self) -> Option<usize> {
        self.skip_blanks();
        let from = self.at;
        if self.peek(0) != Some(b'#') {
            return None;
        }
        self.at += 1;
        self.skip_blanks();
        Some(from)
    }

    /// Colors the line faint where it is an ignore file's comment.
    fn ignore(&mut self) -> Carried {
        if self.text.starts_with(b"#") {
            self.color_rest(0, Token::Faint);
        }
        Carried::Code
    }

    /// Steps past one whole char.
    fn step(&mut self) {
        self.at += 1;
        while self.at < self.text.len() && (self.text[self.at] & 0xC0) == 0x80 {
            self.at += 1;
        }
    }

    fn at(&self, delimiter: &[u8]) -> bool {
        self.text[self.at..].starts_with(delimiter)
    }

    /// Reads a string up to `close` and tells whether it closed on this line.
    fn string(&mut self, close: &[u8], escapes: bool) -> bool {
        while self.at < self.text.len() {
            if escapes && self.text[self.at] == b'\\' {
                self.skip_escape();
            } else if self.at(close) {
                self.at += close.len();
                return true;
            } else {
                self.step();
            }
        }
        false
    }

    /// Reads past the first `close` and colors the run from `from` as `token`.
    ///
    /// The run ends with the line where `close` is missing. Nothing escapes `close`, as in a block comment.
    fn closes(&mut self, from: usize, close: &[u8], token: Token) -> bool {
        let text = self.text;
        while let Some(next) =
            text.get(self.at..).and_then(|rest| rest.iter().position(|&b| b == close[0]))
        {
            self.at += next;
            if text[self.at..].starts_with(close) {
                self.at += close.len();
                self.push(from, token);
                return true;
            }
            self.at += 1;
        }
        self.at = text.len();
        self.push(from, token);
        false
    }

    /// Reads the rest of a C-style string and tells whether a backslash continues it.
    fn quoted_continues(&mut self, from: usize) -> bool {
        let closed = self.string(b"\"", true);
        self.push(from, Token::String);
        !closed && self.text.ends_with(b"\\")
    }

    /// Colors the rest of the line from `from` as a comment, and returns whether a final backslash continues it.
    fn comment_continues(&mut self, from: usize) -> bool {
        self.color_rest(from, Token::Comment);
        self.text.ends_with(b"\\")
    }

    /// Colors the run from `from` as `gap` and its substitutions as `token`.
    ///
    /// A substitution is a variable, a placeholder or a specifier. `substitution` gives the length of the one at the
    /// start of the text that it is given, or 0 where none starts there. The byte after an `escape` never starts one.
    #[inline]
    fn substitutions(
        &mut self,
        from: usize,
        gap: Option<Token>,
        token: Token,
        escape: Option<u8>,
        mut substitution: impl FnMut(&[u8]) -> usize,
    ) {
        let (end, mut at, mut plain) = (self.at, from, from);
        while at < end {
            if Some(self.text[at]) == escape {
                at += 2;
                continue;
            }
            let length = substitution(&self.text[at..end]);
            if length == 0 {
                at += 1;
                continue;
            }
            if let Some(gap) = gap.filter(|_| plain < at) {
                self.tokens.push((plain..at, gap));
            }
            self.tokens.push((at..at + length, token));
            at += length;
            plain = at;
        }
        if let Some(gap) = gap.filter(|_| plain < end) {
            self.tokens.push((plain..end, gap));
        }
    }

    /// Colors the line as a heredoc's body and tells whether it is the terminator.
    ///
    /// The line is the terminator where its text hashes to `terminator` without trailing blanks or a leading `indent`.
    fn heredoc_closes(&mut self, terminator: u64, indent: &[u8]) -> bool {
        self.color_rest(0, Token::String);
        let text = self.text.trim_ascii_end();
        let start = text.iter().take_while(|b| indent.contains(b)).count();
        terminator_hash(&text[start..]) == terminator
    }

    /// Colors a comment nested `depth` deep from `from` as `token` until its outermost `close`.
    ///
    /// It returns the depth still open at the end of the line, which is 0 where the comment closed. The first bytes of
    /// `open` and `close` differ.
    fn nested(
        &mut self,
        from: usize,
        open: &[u8],
        close: &[u8],
        mut depth: u32,
        token: Token,
    ) -> u32 {
        while depth > 0 {
            let rest = self.text.get(self.at..).unwrap_or_default();
            let Some(next) = rest.iter().position(|&b| b == open[0] || b == close[0]) else {
                self.at = self.text.len();
                break;
            };
            self.at += next;
            if self.at(close) {
                depth -= 1;
                self.at += close.len();
            } else if self.at(open) {
                depth = depth.saturating_add(1);
                self.at += open.len();
            } else {
                self.at += 1;
            }
        }
        self.push(from, token);
        depth
    }

    /// Reads a string up to `quote` and tells whether it closed on this line.
    ///
    /// A doubled quote stands for the quote itself, as in `'it''s'`. Where `escapes`, a backslash escapes the
    /// char after it as well.
    fn doubled(&mut self, quote: u8, escapes: bool) -> bool {
        while self.string(&[quote], escapes) {
            if self.peek(0) != Some(quote) {
                return true;
            }
            self.at += 1;
        }
        false
    }

    /// The name that starts at the current byte.
    fn word(&mut self) -> &'t str {
        std::str::from_utf8(self.word_bytes()).unwrap_or_default()
    }

    /// The name that starts at the current byte as bytes.
    fn word_bytes(&mut self) -> &'t [u8] {
        // Every byte of a char that is not ASCII is a name byte, so the name ends on a char boundary.
        let (text, from): (&'t [u8], usize) = (self.text, self.at);
        self.at += text[from..].iter().take_while(|&&b| name_byte(b)).count();
        &text[from..self.at]
    }

    /// A number from the cursor, with its digits, letters, `_`, `.`, an exponent sign and every byte in `also`.
    fn number(&mut self, also: &[u8]) {
        self.number_with(also, Fraction::Any, false);
    }

    /// Reads a number from the cursor.
    ///
    /// A sign follows only the exponent letter, which is `e` outside hex. Where `hex_float`, a hex number takes a `p`
    /// exponent, and a hex digit after a `.` continues its fraction.
    #[inline]
    fn number_with(&mut self, also: &[u8], fraction: Fraction, hex_float: bool) {
        let hex = matches!(self.text[self.at..], [b'0', b'x' | b'X', ..]);
        while let Some(b) = self.peek(0) {
            let signed = matches!(b, b'+' | b'-')
                && match self.text.get(self.at.wrapping_sub(1)) {
                    Some(b'e' | b'E') => !hex,
                    Some(b'p' | b'P') => hex && hex_float,
                    _ => false,
                };
            let dot = b == b'.'
                && match fraction {
                    Fraction::Any => true,
                    Fraction::BeforeDigit => self.peek(1).is_some_and(|b| {
                        b.is_ascii_digit() || (hex && hex_float && b.is_ascii_hexdigit())
                    }),
                };
            if b.is_ascii_alphanumeric() || b == b'_' || dot || signed || also.contains(&b) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn python(&mut self, carried: Carried) -> Carried {
        // A cell marker ends a triple-quoted string left open.
        let row = std::str::from_utf8(self.text).unwrap_or_default().trim_end();
        let carried = match carried {
            Carried::Long { .. } if percent::heading(row).is_some() => Carried::Code,
            carried => carried,
        };
        let mut nest = match carried {
            Carried::Nested(nest) => nest,
            Carried::Long { quote, quotes, nest, doc, formatted, raw } => {
                let close = &[quote; 3][..usize::from(quotes)];
                let closed = if formatted {
                    self.formatted(0, close, raw, false)
                } else {
                    let closed = self.string(close, true);
                    self.push(0, if doc { Token::Docstring } else { Token::String });
                    closed
                };
                if !closed && (quotes == 3 || self.continues()) {
                    return carried;
                }
                nest
            }
            _ => Nest::default(),
        };
        // Whether the line begins a statement, which a name and a `:` annotate.
        let statement = carried == Carried::Code;
        // The offset where the statement being read begins, after a `;` or the `:` of a header such as `if x:`.
        let mut begin = 0;
        // Whether the statement is one that a `:` heads, and the lambdas whose `:` is to come.
        let (mut header, mut lambdas) = (false, 0);
        // The bracket of type parameters that is open, by its depth and what the bracket after it contains.
        let mut generics = None;
        // What the name just read had the bracket after it hold, its `def`'s or `class`'s.
        let (mut starts, mut after, mut pending_bracket) = (true, After::Nothing, After::Nothing);
        while let Some(b) = self.peek(0) {
            let from = self.at;
            if matches!(b, b' ' | b'\t') {
                self.at += 1;
                continue;
            }
            let first = std::mem::replace(&mut starts, false);
            let was = std::mem::replace(&mut after, After::Nothing);
            let opens = std::mem::replace(&mut pending_bracket, After::Nothing);
            match b {
                b'}' | b':' | b'!' if self.fields > 0 && nest.depth == 1 && !self.at(b"!=") => {
                    break;
                }
                b'#' => {
                    self.color_rest(from, Token::Comment);
                }
                b'\'' | b'"' => {
                    if let Some(left) = self.quoted(from, nest, first && statement, false) {
                        return left;
                    }
                }
                b'0'..=b'9' => {
                    self.number(&[]);
                    self.push(from, Token::Number);
                }
                b'.' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                    self.number(&[]);
                    self.push(from, Token::Number);
                }
                b'@' if first && statement => {
                    self.at += 1;
                    while self.peek(0).is_some_and(|b| b == b'.' || name_byte(b)) {
                        self.step();
                    }
                    self.push(from, Token::Decorator);
                }
                b'(' | b'[' | b'{' => {
                    nest.open(match b {
                        b'(' => opens,
                        b'[' if opens != After::Nothing => {
                            generics = Some((nest.depth, opens));
                            // A type parameter's bound follows its `:` as a parameter's kind does.
                            After::Function
                        }
                        _ => After::Nothing,
                    });
                    self.at += 1;
                }
                b')' | b']' | b'}' => {
                    nest.close();
                    if let Some((_, opens)) = generics.take_if(|(depth, _)| *depth == nest.depth) {
                        pending_bracket = opens;
                    }
                    self.at += 1;
                }
                b';' if nest.depth == 0 => {
                    self.at += 1;
                    nest.annotation = None;
                    (begin, starts, header, lambdas) = (self.at, true, false, 0);
                }
                b',' | b'.' => {
                    if b == b',' {
                        nest.end();
                    }
                    if was == After::Modules {
                        after = was;
                    }
                    self.at += 1;
                }
                b':' if self.peek(1) == Some(b'=') => {
                    self.at += 2;
                    self.push(from, Token::Operator);
                }
                b':' if header && lambdas == 0 && nest.depth == 0 => {
                    self.at += 1;
                    nest.annotation = None;
                    (begin, starts, header) = (self.at, true, false);
                }
                b':' => {
                    if nest.depth == 0 && lambdas > 0 {
                        lambdas -= 1;
                    } else if nest.annotation == Some(nest.depth) {
                        nest.annotation = None;
                    } else if nest.annotation.is_none()
                        && ((nest.in_params() && self.parameter(from))
                            || (statement && nest.depth == 0 && self.target(begin, from)))
                    {
                        nest.annotation = Some(nest.depth);
                    }
                    self.at += 1;
                }
                b if OPERATORS.contains(&b) => {
                    while self.peek(0).is_some_and(|b| OPERATORS.contains(&b)) {
                        self.at += 1;
                    }
                    match &self.text[from..self.at] {
                        b"=" => nest.end(),
                        b"->" if nest.annotation.is_none() => nest.annotation = Some(nest.depth),
                        _ => {}
                    }
                    self.push(from, Token::Operator);
                }
                b if name_byte(b) => {
                    let word = self.word();
                    let prefix =
                        word.len() <= 2 && word.bytes().all(|b| b"rRbBuUfFtT".contains(&b));
                    if prefix && matches!(self.peek(0), Some(b'\'' | b'"')) {
                        // A docstring's prefix is a raw or unicode one, never a formatted or bytes one.
                        let doc = first && statement && word.bytes().all(|b| b"rRuU".contains(&b));
                        let formatted = word.bytes().any(|b| b"fFtT".contains(&b));
                        if let Some(left) = self.quoted(from, nest, doc, formatted) {
                            return left;
                        }
                    } else if keyword(word) || (first && soft(word) && self.begins(word)) {
                        self.push(from, Token::Keyword);
                        header |= first && statement && heads(word);
                        lambdas += u32::from(word == "lambda" && nest.depth == 0);
                        after = match word {
                            "def" => After::Function,
                            "class" => After::Type,
                            "import" | "from" if first => After::Modules,
                            "as" => was,
                            _ => After::Nothing,
                        };
                    } else {
                        let called = self.peek(0) == Some(b'(');
                        let attribute =
                            self.text[..from].iter().rev().find(|b| **b != b' ') == Some(&b'.');
                        // A call's keyword argument, which names no kind even inside an annotation's call.
                        let keyword = nest.annotation.is_none_or(|base| nest.depth > base)
                            && nest.depth > 0
                            && self.assigns();
                        let token = match was {
                            After::Function => Some(Token::Defined),
                            After::Type => Some(Token::Class),
                            After::Module | After::Modules => Some(Token::Module),
                            After::Nothing if keyword => None,
                            After::Nothing if nest.annotation.is_some() || nest.in_bases() => {
                                Some(Token::Type)
                            }
                            After::Nothing if !attribute && builtin(word) => Some(Token::Builtin),
                            After::Nothing => called.then_some(Token::Function),
                        };
                        if let Some(token) = token {
                            self.push(from, token);
                        }
                        match was {
                            After::Function | After::Type => pending_bracket = was,
                            After::Modules => after = was,
                            After::Nothing | After::Module => {}
                        }
                    }
                }
                _ => self.step(),
            }
        }
        nest.carried()
    }

    /// Whether a lone `=` follows the cursor.
    fn assigns(&self) -> bool {
        let rest = self.text[self.at..].trim_ascii_start();
        rest.first() == Some(&b'=') && rest.get(1) != Some(&b'=')
    }

    /// Whether the `:` at `colon` inside signature parameters follows a parameter name.
    ///
    /// The name must follow a `(`, `[`, `,`, `*` or the line start, so a `lambda` colon in a default annotates nothing.
    fn parameter(&self, colon: usize) -> bool {
        let before = &self.text[..colon];
        let name = before.trim_ascii_end();
        let start = name.len() - name.iter().rev().take_while(|b| name_byte(**b)).count();
        start < name.len()
            && !name[start].is_ascii_digit()
            && name[..start].trim_ascii_end().last().is_none_or(|b| b"([,*".contains(b))
    }

    /// Whether the text from `begin` to the `:` at `colon` is a dotted name other than a keyword, so the `:` annotates it.
    fn target(&self, begin: usize, colon: usize) -> bool {
        let target = self.text[begin..colon].trim_ascii();
        if !target.iter().all(|b| *b == b'.' || name_byte(*b)) {
            return false;
        }
        let first = target.split(|b| *b == b'.').next().unwrap_or_default();
        !first.is_empty()
            && !first[0].is_ascii_digit()
            && !std::str::from_utf8(first).is_ok_and(keyword)
    }

    /// Whether the soft keyword `word` just read begins a statement.
    ///
    /// A `match` or `case` before a bracket or a sign does so where a `:` heads a block after it. Where the bracket
    /// stays open at the end of the line, it does so after a space, which a call does not have.
    fn begins(&self, word: &str) -> bool {
        let rest = &self.text[self.at..];
        let Some(&next) = rest.trim_ascii_start().first() else { return false };
        match next {
            b'(' | b'[' | b'{' | b'*' | b'-' if word != "type" => {
                self.heads_block().unwrap_or(rest[0] == b' ')
            }
            _ => next.is_ascii_alphanumeric() || b"_'\"".contains(&next) || next >= 0x80,
        }
    }

    /// Whether a `:` outside brackets and strings follows the cursor, or none where a bracket stays open.
    fn heads_block(&self) -> Option<bool> {
        let (mut depth, mut quote) = (0u32, None);
        let mut bytes = self.text[self.at..].iter().copied().peekable();
        while let Some(b) = bytes.next() {
            match (quote, b) {
                (Some(_), b'\\') => _ = bytes.next(),
                (Some(open), _) => quote = quote.filter(|_| b != open),
                (None, b'\'' | b'"') => quote = Some(b),
                (None, b'#') => break,
                (None, b'(' | b'[' | b'{') => depth += 1,
                (None, b')' | b']' | b'}') => depth = depth.saturating_sub(1),
                (None, b':') if depth == 0 => return Some(bytes.peek() != Some(&b'=')),
                _ => {}
            }
        }
        (depth == 0).then_some(false)
    }

    /// Whether the line ends in a backslash that continues it.
    fn continues(&self) -> bool {
        self.text.iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1
    }

    /// Reads a Python string at the cursor whose prefix starts at `from`.
    ///
    /// A backslash in a raw string also stops the quote after it from closing.
    ///
    /// The string is a docstring where it begins a statement and either runs on or is followed only by a comment.
    ///
    /// A `formatted` string is never a docstring.
    fn quoted(&mut self, from: usize, nest: Nest, doc: bool, formatted: bool) -> Option<Carried> {
        let quote = self.text[self.at];
        let raw = self.text[from..self.at].iter().any(|b| matches!(b, b'r' | b'R'));
        let long = self.at(&[quote; 3]);
        self.at += if long { 3 } else { 1 };
        let quotes = if long { 3 } else { 1 };
        let close = &[quote; 3][..usize::from(quotes)];
        let (closed, doc) = if formatted {
            (self.formatted(from, close, raw, false), false)
        } else {
            let closed = self.string(close, true);
            let doc = doc && (long && !closed || self.ends_line());
            self.push(from, if doc { Token::Docstring } else { Token::String });
            (closed, doc)
        };
        let open = !closed && (long || self.continues());
        open.then_some(Carried::Long { quote, quotes, nest, doc, formatted, raw })
    }

    /// Reads a formatted string from `from` and tells whether it closed.
    ///
    /// Its text is a string, the code of each replacement field is lexed as Python and the braces of a field are plain.
    /// A backslash does not escape a `{`, which opens a field after it as in a raw string. The braces of a char's name,
    /// as in `\N{DASH}`, are text unless the string is `raw`.
    ///
    /// If `spec` is true, it reads the conversion and format spec of a field through its `}` instead. The spec stops
    /// before `close` without reading `close`.
    fn formatted(&mut self, mut from: usize, close: &[u8], raw: bool, spec: bool) -> bool {
        let closed = loop {
            let Some(b) = self.peek(0) else { break false };
            match b {
                b'\\' if !raw && self.at(b"\\N{") => {
                    self.at += 3;
                    let name = |b: &u8| b.is_ascii_alphanumeric() || b" -()".contains(b);
                    self.at += self.text[self.at..].iter().take_while(|b| name(b)).count();
                    self.at += usize::from(self.peek(0) == Some(b'}'));
                }
                b'\\' => {
                    self.at += 1;
                    if self.peek(0).is_some_and(|b| b != b'{') {
                        self.step();
                    }
                }
                b'}' if spec => {
                    self.push(from, Token::String);
                    self.at += 1;
                    return true;
                }
                _ if self.at(close) => {
                    self.at += if spec { 0 } else { close.len() };
                    break true;
                }
                b'{' if self.peek(1) == Some(b'{') => self.at += 2,
                b'{' if self.fields < FIELDS => {
                    self.push(from, Token::String);
                    self.at += 1;
                    self.replacement(close, raw);
                    from = self.at;
                }
                _ => self.step(),
            }
        };
        self.push(from, Token::String);
        closed
    }

    /// Colors a replacement field whose `{` the cursor has passed, through its `}`.
    ///
    /// Its expression is lexed as code inside one bracket. The code ends at its `!` conversion, `:` spec or `}`,
    /// and its spec is formatted text.
    fn replacement(&mut self, close: &[u8], raw: bool) {
        self.fields += 1;
        self.python(Carried::Nested(Nest { depth: 1, ..Nest::default() }));
        self.formatted(self.at, close, raw, true);
        self.fields -= 1;
    }

    fn ends_line(&self) -> bool {
        let rest = self.text[self.at..].trim_ascii_start();
        rest.first().is_none_or(|b| *b == b'#')
    }

    fn toml(&mut self, carried: Carried) -> Carried {
        let mut depth = 0;
        if let Carried::TomlLong { literal, depth: open } = carried {
            depth = open;
            let close: &[u8] = if literal { b"'''" } else { b"\"\"\"" };
            let closed = self.string(close, !literal);
            self.push(0, Token::String);
            if !closed {
                return carried;
            }
        } else if let Carried::TomlArray { depth: open } = carried {
            depth = open;
        } else {
            self.skip_blanks();
            let from = self.at;
            if self.peek(0) == Some(b'[') {
                while self.peek(0).is_some_and(|b| b != b'#') {
                    self.at += 1;
                }
                let end = self.text[from..self.at].iter().rposition(|b| *b == b']');
                self.at = end.map_or(self.at, |end| from + end + 1);
                self.push(from, Token::Keyword);
            } else if let Some(key) = self.key() {
                // A key is colored whole, though it is quoted or dotted.
                self.at = from + self.text[from..key - 1].trim_ascii_end().len();
                self.push(from, Token::Key);
                self.at = key;
            }
        }
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'#' => {
                    self.color_rest(from, Token::Comment);
                }
                b'"' | b'\'' => {
                    let literal = b == b'\'';
                    if self.at(&[b; 3]) {
                        self.at += 3;
                        let closed = self.string(&[b; 3], !literal);
                        self.push(from, Token::String);
                        if !closed {
                            return Carried::TomlLong { literal, depth };
                        }
                    } else {
                        self.at += 1;
                        self.string(&[b], !literal);
                        self.push(from, Token::String);
                    }
                }
                b'0'..=b'9' | b'+' | b'-' => {
                    self.number(b":+-");
                    self.push(from, Token::Number);
                }
                b'[' => {
                    depth += 1;
                    self.at += 1;
                }
                b']' => {
                    depth = depth.saturating_sub(1);
                    self.at += 1;
                }
                b if b.is_ascii_alphabetic() || b == b'_' => {
                    // A bare key may contain `-`, such as an inline table's `default-features`.
                    while self.peek(0).is_some_and(|b| name_byte(b) || b == b'-') {
                        self.step();
                    }
                    let word = std::str::from_utf8(&self.text[from..self.at]).unwrap_or_default();
                    let token = match word {
                        // A key inside an inline table, such as `version` in `{ version = "1" }`, is plain.
                        _ if self.toml_assigned() => None,
                        "true" | "false" => Some(Token::Keyword),
                        "inf" | "nan" => Some(Token::Number),
                        _ => None,
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                }
                _ => self.step(),
            }
        }
        match depth {
            0 => Carried::Code,
            depth => Carried::TomlArray { depth },
        }
    }

    /// Lexes a line of fields parted by `sep`.
    fn csv(&mut self, sep: u8, carried: Carried) -> Carried {
        let (mut quoted, mut column) = match carried {
            Carried::CsvQuoted { column } => (true, column),
            _ => (false, 0),
        };
        while quoted || self.at < self.text.len() {
            let token = COLUMNS[column % COLUMNS.len()];
            let (from, field) = (self.at, csv_field(self.text, sep, self.at, quoted));
            let text = &self.text[from..field.end];
            let (start, end) = match field.quote {
                Some(quote) => (from, quote),
                None => (
                    from + text.len() - text.trim_ascii_start().len(),
                    from + text.trim_ascii_end().len(),
                ),
            };
            if start < end {
                self.tokens.push((start..end, token));
            }
            if field.open {
                return Carried::CsvQuoted { column };
            }
            (quoted, self.at) = (false, field.end);
            if self.peek(0) == Some(sep) {
                let from = self.at;
                self.at += 1;
                self.push(from, Token::Comment);
                column += 1;
            }
        }
        Carried::Code
    }

    fn run(&self, at: usize, mark: u8) -> usize {
        self.text[at.min(self.text.len())..].iter().take_while(|b| **b == mark).count()
    }

    fn markdown(&mut self, carried: Carried) -> Carried {
        let indent = self.text.iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
        let rest = &self.text[indent..];
        let end = self.text.len();
        if let Carried::Fence { mark, len, lang, inner } = carried {
            let run = self.run(indent, mark);
            if run >= len as usize && rest[run..].iter().all(|b| b.is_ascii_whitespace()) {
                self.at = end;
                self.push(indent, Token::Comment);
                return Carried::Code;
            }
            let Some(lang) = lang else {
                // A block that does not name a language is not lexed, so a `#` in it heads nothing.
                self.at = end;
                self.push(0, Token::String);
                return carried;
            };
            let text = std::str::from_utf8(self.text).unwrap_or_default();
            let inner =
                line_into(lang, self.fences, inner.into(), text, &mut self.tokens).embedded();
            return Carried::Fence { mark, len, lang: Some(lang), inner };
        }
        let first = rest.first().copied();
        let run = first.map_or(0, |b| self.run(indent, b));
        let mut marks = rest.iter().copied().filter(|b| !b.is_ascii_whitespace());
        let whole = match first {
            // A backtick fence's info string holds none, or it is inline code.
            Some(mark @ (b'`' | b'~'))
                if run >= 3 && !(mark == b'`' && rest[run..].contains(&b'`')) =>
            {
                let len = u32::try_from(run).unwrap_or(u32::MAX);
                let info = std::str::from_utf8(&rest[run..]).unwrap_or_default();
                // A fence never holds Markdown or reStructuredText, since a block inside a fence cannot carry its own
                // state.
                let lang = self.fences.lang(info).filter(|&lang| !lang.nests());
                Some((Token::Comment, Carried::Fence { mark, len, lang, inner: Carried::Code }))
            }
            // A table's delimiter row, such as `| --- | :-: |`, is only symbols.
            Some(b'|' | b'-' | b':')
                if marks.clone().all(|b| matches!(b, b'|' | b'-' | b':'))
                    && rest.contains(&b'|')
                    && rest.contains(&b'-') =>
            {
                Some((Token::Faint, Carried::Code))
            }
            Some(b'#') if run <= 6 && rest.get(run).is_none_or(|b| b.is_ascii_whitespace()) => {
                Some((Token::Keyword, Carried::Code))
            }
            Some(b'-' | b'*' | b'_')
                if marks.clone().take(3).count() == 3 && marks.all(|b| Some(b) == first) =>
            {
                Some((Token::Comment, Carried::Code))
            }
            _ => None,
        };
        if let Some((token, carried)) = whole {
            self.at = end;
            self.push(indent, token);
            return carried;
        }
        self.at = indent;
        while self.peek(0) == Some(b'>') {
            self.at += 1;
            self.push(self.at - 1, Token::Keyword);
            self.at += self.run(self.at, b' ');
        }
        let from = self.at;
        let digits = self.text[from..].iter().take_while(|b| b.is_ascii_digit()).count();
        let marker = match self.peek(digits) {
            Some(b'-' | b'*' | b'+') if digits == 0 => 1,
            Some(b'.' | b')') if (1..=9).contains(&digits) => digits + 1,
            _ => 0,
        };
        if marker > 0 && self.text.get(from + marker).is_none_or(|b| b.is_ascii_whitespace()) {
            self.at += marker;
            self.push(from, Token::Keyword);
        }
        self.inline();
        Carried::Code
    }

    /// Markdown runs within a line, which are code, emphasis, links and table pipes.
    fn inline(&mut self) {
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'\\' => self.skip_escape(),
                b'`' => {
                    let run = self.run(from, b'`');
                    self.at += run;
                    if let Some(end) = self.closing(b'`', run) {
                        self.at = end;
                        self.push(from, Token::String);
                    }
                }
                b'*' | b'_' => {
                    let run = self.run(from, b);
                    self.at += run;
                    // `_` inside a word, or a run before a space, opens nothing.
                    let inside =
                        b == b'_' && from > 0 && self.text[from - 1].is_ascii_alphanumeric();
                    let opens = !inside && self.peek(0).is_some_and(|b| !b.is_ascii_whitespace());
                    if let Some(end) = opens.then(|| self.closing(b, run)).flatten() {
                        self.emphasized(
                            from,
                            end,
                            if run == 1 { Token::Emphasis } else { Token::Strong },
                        );
                    }
                }
                b'[' | b'!' => self.link(),
                b'|' => {
                    self.at += 1;
                    self.push(from, Token::Faint);
                }
                _ => self.step(),
            }
        }
    }

    /// Colors the bytes from `from` to `end` as `token` but for the code spans within them.
    fn emphasized(&mut self, from: usize, end: usize, token: Token) {
        let (mut start, mut at) = (from, from);
        while at < end {
            match self.text[at] {
                b'\\' => at += 2,
                b'`' => {
                    let run = self.run(at, b'`');
                    self.at = at + run;
                    match self.closing(b'`', run).filter(|&close| close <= end) {
                        Some(close) => {
                            self.at = at;
                            self.push(start, token);
                            self.at = close;
                            self.push(at, Token::String);
                            (start, at) = (close, close);
                        }
                        None => at += run,
                    }
                }
                _ => at += 1,
            }
        }
        self.at = end;
        self.push(start, token);
    }

    /// Locates an emphasis closer of exactly `len` of `mark` after the cursor.
    ///
    /// An emphasis closer may not follow a space, and an `_` closer must end a word.
    fn closing(&mut self, mark: u8, len: usize) -> Option<usize> {
        // A run that nothing closes leaves nothing to close a later run of its length either. The rest of a longer run
        // is read by itself, because its length differs from that of the whole.
        let whole = self.peek(0) != Some(mark);
        if whole && self.look.as_ref().is_some_and(|look| look.unclosed.contains(&(mark, len))) {
            return None;
        }
        let end = self.closing_run(mark, len);
        if whole && end.is_none() {
            self.look.get_or_insert_default().unclosed.push((mark, len));
        }
        end
    }

    /// Searches the line for the closer that [`Lexer::closing`] gives.
    fn closing_run(&self, mark: u8, len: usize) -> Option<usize> {
        let mut at = self.at;
        while at < self.text.len() {
            let b = self.text[at];
            if b == b'\\' && mark != b'`' {
                at += 2;
            } else if b == mark {
                let run = self.run(at, mark);
                let after = self.text.get(at + run).is_some_and(|b| b.is_ascii_alphanumeric());
                let closes = mark == b'`'
                    || (!self.text[at - 1].is_ascii_whitespace() && !(mark == b'_' && after));
                if run == len && closes {
                    return Some(at + run);
                }
                at += run;
            } else {
                at += 1;
            }
        }
        None
    }

    /// Colors a link or image at the cursor.
    ///
    /// If it is not a link, the `[` or `!` is text and its text lexes as usual.
    fn link(&mut self) {
        let from = self.at;
        let open = from + usize::from(self.text[from] == b'!');
        let close = (self.text.get(open) == Some(&b'[')).then(|| self.matching(open)).flatten();
        let Some(close) = close else {
            return self.step();
        };
        let target = match self.text.get(close + 1) {
            Some(b'(' | b'[') => self.matching(close + 1).map(|end| end + 1),
            Some(b':') if self.text[..from].iter().all(|b| b.is_ascii_whitespace()) => {
                Some(self.text.len())
            }
            _ => None,
        };
        let Some(target) = target else {
            self.at = open + 1;
            return;
        };
        self.at = close + 1;
        self.push(from, Token::Keyword);
        self.at = target;
        self.push(close + 1, Token::Comment);
    }

    /// Finds where the `[` or `(` at `at` closes.
    fn matching(&mut self, at: usize) -> Option<usize> {
        let (open, close, pairs) = match self.text[at] {
            b'[' => (b'[', b']', &mut self.look.get_or_insert_default().brackets),
            _ => (b'(', b')', &mut self.look.get_or_insert_default().parens),
        };
        let end = pairs.close(&self.text[at..], |b| match b {
            b'\\' => Bracket::Escape,
            b if b == open => Bracket::Open,
            b if b == close => Bracket::Close,
            _ => Bracket::Other,
        });
        end.map(|end| at + end)
    }

    /// Whether an `=` follows the cursor past any blanks.
    fn toml_assigned(&self) -> bool {
        self.text.get(self.at..).unwrap_or_default().trim_ascii_start().first() == Some(&b'=')
    }

    /// Scans to the end of a key line's key.
    fn key(&self) -> Option<usize> {
        let rest = self.text.get(self.at..).unwrap_or_default();
        match unquoted(rest).find(|(_, b)| matches!(b, b'=' | b'#')) {
            Some((at, b'=')) => Some(self.at + at + 1),
            _ => None,
        }
    }
}

/// Classifies a name by the naming conventions of C, Java and similar languages.
///
/// A constant is a number, which is two or more capitals, digits and underscores that start with a capital after any
/// underscores, such as `MAX_ID`. Any other name that starts with a capital is a type, such as `Point`.
fn conventional(word: &[u8]) -> Option<Token> {
    let name = &word[word.iter().take_while(|&&b| b == b'_').count()..];
    let constant = name.len() >= 2
        && name[0].is_ascii_uppercase()
        && name.iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    match word.first() {
        _ if constant => Some(Token::Number),
        Some(b) if b.is_ascii_uppercase() => Some(Token::Type),
        _ => None,
    }
}

/// Whether `word` is a number, a size, a duration, a port or an address.
///
/// It starts with a digit, or a `:` before one, and has only letters, digits, dots, colons and slashes.
fn quantity(word: &str) -> bool {
    let digits = word.strip_prefix(':').unwrap_or(word);
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'/'))
}

/// Measures the variable at the start of `text`.
///
/// A name starts with a byte that `start` matches and goes on with the bytes that `name` matches. It is 0 where no
/// variable starts the text.
fn variable(text: &[u8], start: fn(u8) -> bool, name: fn(u8) -> bool, braces: &mut Next) -> usize {
    match text {
        [b'$', b'{', rest @ ..] => braces.byte(rest, b'}').map_or(0, |close| close + 3),
        [b'$', b, rest @ ..] if start(*b) => 2 + rest.iter().take_while(|&&b| name(b)).count(),
        _ => 0,
    }
}

/// Hashes a heredoc's terminator with FNV-1a.
fn terminator_hash(text: &[u8]) -> u64 {
    text.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Lowercases the ASCII letters of `word` in `buffer`.
fn lowered<'b>(word: &[u8], buffer: &'b mut [u8]) -> &'b [u8] {
    let Some(lower) = buffer.get_mut(..word.len()) else { return b"" };
    lower.copy_from_slice(word);
    lower.make_ascii_lowercase();
    lower
}

/// The ASCII whitespace that [`u8::is_ascii_whitespace`] matches.
const WHITESPACE: &[u8] = b" \t\n\x0C\r";

/// Whether `b` begins a name, which is a letter, `_` or a byte of a non-ASCII char, but not a digit.
fn name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// The bracket that closes the bracket `open`.
fn closing_bracket(open: u8) -> Option<u8> {
    match open {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        b'<' => Some(b'>'),
        _ => None,
    }
}

/// Yields the bytes of `text` and their indices outside its quoted strings.
fn unquoted(text: &[u8]) -> impl Iterator<Item = (usize, u8)> + '_ {
    let mut quote = None;
    text.iter().enumerate().filter_map(move |(at, &b)| match (quote, b) {
        (None, b'"' | b'\'') => {
            quote = Some(b);
            None
        }
        (Some(q), b) if b == q => {
            quote = None;
            None
        }
        (None, b) => Some((at, b)),
        (Some(_), _) => None,
    })
}

/// Whether `b` is a letter, digit, `_` or a byte of a non-ASCII char.
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// One line as last lexed.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    hash: u64,
    len: usize,
    starts: Carried,
    tokens: Vec<(Range<usize>, Token)>,
    ends: Carried,
}

/// The lines of a text as lexed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lexed {
    lang: Option<(Lang, Fences)>,
    lines: Vec<Line>,
}

impl Lexed {
    /// Lexes `text` again from its first changed line and counts the lines lexed.
    ///
    /// It stops at the first line that starts in the same state and has the same text as before. A Markdown fence's
    /// code is lexed in the language that `fences` names.
    pub fn update(&mut self, lang: Lang, fences: Fences, text: &str) -> usize {
        if self.lang != Some((lang, fences)) {
            *self = Lexed { lang: Some((lang, fences)), lines: Vec::new() };
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let hashes: Vec<u64> = lines.iter().map(|l| hashed(l)).collect();
        let old = std::mem::take(&mut self.lines);
        // The lines alike at the start, and those alike at the end apart from them, which an edit leaves as they were.
        let before = old.iter().zip(&hashes).take_while(|(l, h)| l.hash == **h).count();
        let rest = old.len().min(lines.len()) - before;
        let after = (old[before..].iter().rev())
            .zip(hashes[before..].iter().rev())
            .take(rest)
            .take_while(|(l, h)| l.hash == **h)
            .count();
        let (mut lexed, mut carried) = (0, Carried::Code);
        let mut fresh = Vec::with_capacity(lines.len());
        for (at, line) in lines.iter().enumerate() {
            // A line of the end alike, as it was before the edit.
            let reusable = (at >= lines.len() - after).then(|| &old[at + old.len() - lines.len()]);
            let reusable = reusable.or_else(|| old.get(at).filter(|_| at < before));
            match reusable.filter(|l| l.starts == carried) {
                Some(reusable) => fresh.push(reusable.clone()),
                None => {
                    let mut tokens = Vec::new();
                    let ends = line_into(lang, fences, carried, line, &mut tokens);
                    let (hash, len) = (hashes[at], line.len());
                    fresh.push(Line { hash, len, starts: carried, tokens, ends });
                    lexed += 1;
                }
            }
            carried = fresh[at].ends;
        }
        self.lines = fresh;
        lexed
    }

    /// Counts the lines in the text last lexed.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Lists the colored runs of line `at` of the last lexed text.
    pub fn runs(&self, at: usize) -> &[(Range<usize>, Token)] {
        self.lines.get(at).map_or(&[], |line| &line.tokens)
    }

    /// Yields the colored runs of the last lexed text.
    pub fn tokens(&self) -> impl Iterator<Item = (Range<usize>, Token)> + '_ {
        let mut start = 0;
        self.lines.iter().flat_map(move |line| {
            let at = start;
            start += line.len + 1;
            line.tokens.iter().map(move |(range, token)| (range.start + at..range.end + at, *token))
        })
    }
}

/// A field of a CSV line that [`csv_field`] scans.
struct CsvField {
    /// The end of a quoted field's quotes.
    quote: Option<usize>,
    /// The end of the field.
    end: usize,
    /// Whether its quote is still open at the line's end.
    open: bool,
}

/// Reads the field of the line `text` that starts at `from`.
///
/// A quote opens a field only at its start, and a doubled quote inside one stands for a quote.
fn csv_field(text: &[u8], sep: u8, from: usize, quoted: bool) -> CsvField {
    let (mut at, mut open) = (from, quoted || text.get(from) == Some(&b'"'));
    if !open {
        let end = text[at..].iter().position(|b| *b == sep).map_or(text.len(), |n| at + n);
        return CsvField { quote: None, end, open };
    }
    at += usize::from(!quoted);
    while at < text.len() && open {
        open = text[at] != b'"' || text.get(at + 1) == Some(&b'"');
        at += if open && text[at] == b'"' { 2 } else { 1 };
    }
    let end = if open { at } else { csv_field(text, sep, at, false).end };
    CsvField { quote: Some(at), end, open }
}

/// Splits the CSV `text` into rows of their fields' values.
///
/// A quoted field is its text between the quotes, a doubled quote read as one and a line break kept, then any text
/// after its closing quote. An unquoted field is trimmed.
pub fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row) = (Vec::new(), Vec::new());
    csv_fields(text, |field, ends| {
        row.push(field.into_owned());
        if ends {
            rows.push(std::mem::take(&mut row));
        }
    });
    rows
}

/// Calls `each` with every field of the CSV `text` in order.
///
/// The values are those of [`csv_rows`]. A value is borrowed from `text`, unless a doubled quote or a line break
/// inside quotes makes the value a copy.
pub fn csv_fields<'t>(text: &'t str, mut each: impl FnMut(Cow<'t, str>, bool)) {
    csv_fields_from(text, b',', true, |field, ends, _| each(field, ends));
}

/// Calls `each` with every field of `text` and the start of its row.
///
/// A row always starts at the start of a line. Where `ended` is false, more text follows `text`, so a row whose quotes
/// are still open at its end is unfinished. Its open field is then not given, and the row's first byte is returned.
pub fn csv_fields_from<'t>(
    text: &'t str,
    sep: u8,
    ended: bool,
    mut each: impl FnMut(Cow<'t, str>, bool, usize),
) -> Option<usize> {
    // The value of a quoted field so far, where its quotes span lines.
    let (mut value, mut quoted) = (String::new(), false);
    // The byte that the row being read starts at, and whether the next field starts a row.
    let (mut row, mut fresh) = (0, true);
    for line in text.lines() {
        let mut at = 0;
        while quoted || !line.is_empty() {
            if fresh {
                (row, fresh) = (line.as_ptr() as usize - text.as_ptr() as usize, false);
            }
            let field = csv_field(line.as_bytes(), sep, at, quoted);
            let found = match field.quote {
                Some(quote) => {
                    let start = at + usize::from(!quoted);
                    let inner = if field.open { quote } else { quote - 1 };
                    let unquoted = unescaped(&line[start..inner]);
                    quoted = field.open;
                    if quoted {
                        value.push_str(&unquoted);
                        value.push('\n');
                        break;
                    }
                    let after = &line[quote..field.end];
                    match value.is_empty() && after.is_empty() {
                        true => unquoted,
                        false => Cow::Owned(std::mem::take(&mut value) + &unquoted + after),
                    }
                }
                None => match value.is_empty() {
                    true => Cow::Borrowed(line[at..field.end].trim_ascii()),
                    false => {
                        Cow::Owned(std::mem::take(&mut value) + line[at..field.end].trim_ascii())
                    }
                },
            };
            let ends = field.end == line.len();
            each(found, ends, row);
            if ends {
                fresh = true;
                break;
            }
            at = field.end + 1;
        }
    }
    if quoted && !ended {
        return Some(row);
    }
    if quoted {
        value.pop();
        each(Cow::Owned(value), true, row);
    }
    None
}

/// Unescapes the text of a quoted field between its quotes, reading each doubled quote as one.
fn unescaped(text: &str) -> Cow<'_, str> {
    match text.contains("\"\"") {
        true => Cow::Owned(text.replace("\"\"", "\"")),
        false => Cow::Borrowed(text),
    }
}

/// Splits the Python notebook `text` into cells.
///
/// A head is a marker line with its banners, which `percent::head` finds. Whether a line is a marker depends on that
/// line alone, so an edit within a cell never moves another cell. The lines before the first head are a code cell
/// with no marker unless they are blank, and a text with no marker has no cells.
pub fn cells(text: &str) -> Vec<(Option<usize>, Range<usize>, CellKind, String)> {
    let (mut cells, mut from, mut lo) = (Vec::new(), 0, 0);
    for (at, whole) in text.split('\n').enumerate() {
        // A line is read without the `\r` that ends it in a file written with CRLF.
        let row = whole.strip_suffix('\r').unwrap_or(whole);
        if let Some((title, kind)) = percent::heading(row) {
            let head = percent::head(text, from, lo);
            if cells.is_empty() && !text[..head.start].trim().is_empty() {
                cells.push((None, 0..0, CellKind::Code, String::new()));
            }
            let lines = at - usize::from(head.start < lo)
                ..at + 1 + usize::from(head.end > lo + whole.len() + 1);
            cells.push((Some(at), lines, kind, title));
            from = head.end;
        }
        lo += whole.len() + 1;
    }
    cells
}

/// The name in a message of the cell titled `title`, without the runs of a banner's sigil around it.
pub fn name(title: &str) -> String {
    percent::name(title).to_string()
}

/// The marker `line` retitled as `title`.
pub fn retitled(line: &str, title: &str) -> String {
    let (words, metadata) = percent::marker(line).unwrap_or(("".split_whitespace(), ""));
    let kinds = words.filter(|word| CellKind::from_word(word).is_some());
    let parts = [title.trim()].into_iter().chain(kinds).chain([metadata]);
    let mut marker = String::from("# %%");
    parts.filter(|part| !part.is_empty()).for_each(|part| marker.extend([" ", part]));
    marker
}

/// Rewrites the marker `line` for a cell of `kind`.
pub fn rekinded(line: &str, kind: CellKind) -> String {
    let (words, metadata) = percent::marker(line).unwrap_or(("".split_whitespace(), ""));
    let titles = words.filter(|word| CellKind::from_word(word).is_none());
    let word = match kind {
        CellKind::Code => "",
        CellKind::Markdown => "[markdown]",
        CellKind::Raw => "[raw]",
    };
    let parts = titles.chain([word, metadata]);
    let mut marker = String::from("# %%");
    parts.filter(|part| !part.is_empty()).for_each(|part| marker.extend([" ", part]));
    marker
}

fn hashed(line: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests;
