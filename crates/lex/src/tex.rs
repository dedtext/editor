//! TeX and LaTeX.

use std::ops::Range;

use crate::{Carried, Lexer, Token};

/// The environments whose body is not TeX.
const VERBATIM: &[&str] = &[
    "verbatim", "verbatim*", "Verbatim", "Verbatim*", "BVerbatim", "lstlisting", "minted",
    "comment",
];

/// The environments whose body is math.
const MATH: &[&str] = &[
    "math", "displaymath", "equation", "equation*", "align", "align*", "alignat", "alignat*",
    "flalign", "flalign*", "gather", "gather*", "multline", "multline*", "eqnarray", "eqnarray*",
];

/// The commands that structure a document or load its parts.
fn keyword(word: &str) -> bool {
    words! {word;
        "documentclass" "usepackage" "RequirePackage" "PassOptionsToPackage" "NeedsTeXFormat" "ProvidesPackage"
        "ProvidesClass" "LoadClass" "DeclareOption" "ProcessOptions" "input" "include" "includeonly" "part" "chapter"
        "section" "subsection" "subsubsection" "paragraph" "subparagraph" "item" "maketitle" "tableofcontents"
        "frontmatter" "mainmatter" "backmatter" "appendix" "bibliography" "bibliographystyle" "addbibresource"
        "printbibliography" "makeatletter" "makeatother" "else" "fi" "or"
    }
}

/// The commands that define the name after them.
fn definition(word: &str) -> bool {
    words! {word;
        "newcommand" "renewcommand" "providecommand" "DeclareRobustCommand" "DeclareMathOperator" "newenvironment"
        "renewenvironment" "newtheorem" "newcounter" "newlength" "newif" "def" "gdef" "edef" "xdef" "let"
    }
}

/// The state that a line of TeX carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Math(Math),
    /// Inside the environment `VERBATIM[env]`.
    Verbatim {
        env: u8,
    },
}

/// The delimiter that opened math.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Math {
    /// Between `$` and `$`.
    Dollar,
    /// Between `$$` and `$$`.
    Display,
    /// Between `\(` and `\)`.
    Paren,
    /// Between `\[` and `\]`.
    Bracket,
    /// Inside the environment `MATH[env]`.
    Environment(u8),
}

impl<'t> Lexer<'t> {
    pub(crate) fn tex(&mut self, carried: Carried) -> Carried {
        let mut open = match carried {
            // A blank line ends a paragraph, which math between delimiters cannot span, so a stray `$` colors one
            // paragraph at most.
            Carried::Tex(State::Math(math))
                if !matches!(math, Math::Environment(_)) && self.text.trim_ascii().is_empty() =>
            {
                return Carried::Code;
            }
            Carried::Tex(state) => Some((state, 0)),
            _ => None,
        };
        loop {
            open = match open {
                None => match self.tex_code() {
                    Some(state) => Some(state),
                    None => return Carried::Code,
                },
                Some((State::Math(math), from)) => {
                    if !self.tex_math(math, from) {
                        return Carried::Tex(State::Math(math));
                    }
                    None
                }
                Some((State::Verbatim { env }, _)) => {
                    if !self.tex_verbatim(env) {
                        return Carried::Tex(State::Verbatim { env });
                    }
                    None
                }
            };
        }
    }

    /// Colors text up to the end of the line or the next opener.
    ///
    /// It returns the state that the opener begins and where the opener starts, with the cursor past the opener.
    fn tex_code(&mut self) -> Option<(State, usize)> {
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'%' => {
                    self.color_rest(from, Token::Comment);
                }
                b'$' => {
                    let display = self.peek(1) == Some(b'$');
                    self.at += 1 + usize::from(display);
                    let math = if display { Math::Display } else { Math::Dollar };
                    return Some((State::Math(math), from));
                }
                b'\\' => match self.peek(1) {
                    Some(b'(') => {
                        self.at += 2;
                        return Some((State::Math(Math::Paren), from));
                    }
                    Some(b'[') => {
                        self.at += 2;
                        return Some((State::Math(Math::Bracket), from));
                    }
                    Some(b) if letter(b) => {
                        self.at += 1;
                        let word = self.tex_word();
                        if let Some(state) = self.tex_command(from, word) {
                            return Some((state, self.at));
                        }
                    }
                    // A control symbol, such as `\\`, `\%` or `\$`, is one char after the backslash.
                    Some(_) => {
                        self.at += 1;
                        self.step();
                        self.push(from, Token::Operator);
                    }
                    None => {
                        self.at += 1;
                        self.push(from, Token::Operator);
                    }
                },
                b'&' | b'~' => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                }
                // The parameter of a definition, such as `#1`.
                b'#' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                    self.at += 2;
                    self.push(from, Token::Builtin);
                }
                _ => self.step(),
            }
        }
        None
    }

    /// Colors the command `word`.
    fn tex_command(&mut self, from: usize, word: &str) -> Option<State> {
        match word {
            "begin" | "end" => {
                self.push(from, Token::Keyword);
                let name = self.tex_environment()?;
                if word == "end" {
                    return None;
                }
                if let Some(env) = VERBATIM.iter().position(|&v| v == name) {
                    self.tex_options();
                    return Some(State::Verbatim { env: env as u8 });
                }
                let env = MATH.iter().position(|&m| m == name)?;
                Some(State::Math(Math::Environment(env as u8)))
            }
            "verb" => {
                if self.peek(0) == Some(b'*') {
                    self.at += 1;
                }
                self.push(from, Token::Function);
                self.tex_verb();
                None
            }
            _ if definition(word) => {
                if self.peek(0) == Some(b'*') {
                    self.at += 1;
                }
                self.push(from, Token::Keyword);
                self.tex_defined();
                None
            }
            // `\iff` is the arrow of math, and every other command that starts with `if` is a conditional.
            _ if keyword(word) || (word.starts_with("if") && word != "iff") => {
                self.push(from, Token::Keyword);
                None
            }
            _ => {
                self.push(from, Token::Function);
                None
            }
        }
    }

    /// Colors math from `from` and returns whether it closed.
    fn tex_math(&mut self, math: Math, mut from: usize) -> bool {
        while let Some(b) = self.peek(0) {
            match b {
                b'%' => {
                    self.push(from, Token::String);
                    let comment = self.at;
                    self.color_rest(comment, Token::Comment);
                    return false;
                }
                b'$' if math == Math::Dollar => {
                    self.at += 1;
                    self.push(from, Token::String);
                    return true;
                }
                b'$' if math == Math::Display && self.peek(1) == Some(b'$') => {
                    self.at += 2;
                    self.push(from, Token::String);
                    return true;
                }
                b'\\' => match self.peek(1) {
                    Some(b')') if math == Math::Paren => {
                        self.at += 2;
                        self.push(from, Token::String);
                        return true;
                    }
                    Some(b']') if math == Math::Bracket => {
                        self.at += 2;
                        self.push(from, Token::String);
                        return true;
                    }
                    Some(b) if letter(b) => {
                        self.push(from, Token::String);
                        let start = self.at;
                        self.at += 1;
                        match self.tex_word() {
                            word @ ("begin" | "end") => {
                                self.push(start, Token::Keyword);
                                let name = self.tex_environment();
                                if let (Math::Environment(env), "end", Some(name)) =
                                    (math, word, name)
                                    && MATH[usize::from(env)] == name
                                {
                                    return true;
                                }
                            }
                            _ => self.push(start, Token::Function),
                        }
                        from = self.at;
                    }
                    Some(_) => {
                        self.at += 1;
                        self.step();
                    }
                    None => self.at += 1,
                },
                _ => self.step(),
            }
        }
        self.push(from, Token::String);
        false
    }

    /// Colors the body of the environment `VERBATIM[env]` and returns whether it closed.
    fn tex_verbatim(&mut self, env: u8) -> bool {
        let name = VERBATIM[usize::from(env)];
        let token = if name == "comment" { Token::Comment } else { Token::String };
        let from = self.at;
        let rest = &self.text[from..];
        let closes = |at: &usize| {
            rest[at + 5..]
                .strip_prefix(name.as_bytes())
                .is_some_and(|after| after.first() == Some(&b'}'))
        };
        let found = rest
            .windows(5)
            .enumerate()
            .filter(|(_, w)| *w == b"\\end{")
            .map(|(at, _)| at)
            .find(closes);
        let Some(found) = found else {
            self.color_rest(from, token);
            return false;
        };
        self.at = from + found;
        self.push(from, token);
        let start = self.at;
        self.at += "\\end".len();
        self.push(start, Token::Keyword);
        self.tex_environment();
        true
    }

    /// Colors the environment name in the braces at the cursor as a type and passes the braces.
    fn tex_environment(&mut self) -> Option<&'t str> {
        let text: &'t [u8] = self.text;
        let (name, close) = self.tex_braces()?;
        if !name.is_empty() {
            self.tokens.push((name.clone(), Token::Type));
        }
        self.at = close + 1;
        std::str::from_utf8(&text[name]).ok()
    }

    /// Locates the trimmed text inside the braces that follow the cursor.
    ///
    /// The result is none where the braces do not close on the line or contain another brace.
    fn tex_braces(&self) -> Option<(Range<usize>, usize)> {
        let text = self.text;
        let open = self.at + text[self.at..].iter().position(|&b| b != b' ' && b != b'\t')?;
        if text[open] != b'{' {
            return None;
        }
        let close = open + 1 + text[open + 1..].iter().position(|&b| b == b'}' || b == b'{')?;
        if text[close] != b'}' {
            return None;
        }
        let inside = &text[open + 1..close];
        let from = open + 1 + (inside.len() - inside.trim_ascii_start().len());
        Some((from..from + inside.trim_ascii().len(), close))
    }

    /// Passes over the options of a listing, such as `[language=C]` or `{python}`, right after its `\begin`.
    fn tex_options(&mut self) {
        while let Some(close @ (b']' | b'}')) = match self.peek(0) {
            Some(b'[') => Some(b']'),
            Some(b'{') => Some(b'}'),
            _ => None,
        } {
            match self.text[self.at..].iter().position(|&b| b == close) {
                Some(end) => self.at += end + 1,
                None => return,
            }
        }
    }

    /// Colors the name that a definition defines, which is a command, such as `\foo` or `{\foo}`, or a name in braces.
    fn tex_defined(&mut self) {
        let text = self.text;
        self.skip_blanks();
        let braced = self.peek(0) == Some(b'{');
        if braced {
            self.at += 1;
            self.skip_blanks();
        }
        let from = self.at;
        match self.peek(0) {
            Some(b'\\') => {
                self.at += 1;
                if self.peek(0).is_some_and(letter) {
                    self.tex_word();
                } else if self.at < text.len() {
                    self.step();
                }
            }
            Some(_) if braced => {
                while self.peek(0).is_some_and(|b| !matches!(b, b'}' | b'{' | b' ' | b'\t')) {
                    self.step();
                }
            }
            _ => return,
        }
        self.push(from, Token::Defined);
        if braced && let Some(end) = text[self.at..].iter().position(|&b| b == b'}') {
            self.at += end + 1;
        }
    }

    /// Colors the delimited text of a `\verb` as a string.
    fn tex_verb(&mut self) {
        let Some(delimiter) = self.peek(0).filter(|&b| !letter(b) && b != b' ' && b < 0x80) else {
            return;
        };
        let from = self.at;
        self.at += 1;
        match self.text[self.at..].iter().position(|&b| b == delimiter) {
            Some(end) => self.at += end + 1,
            None => self.at = self.text.len(),
        }
        self.push(from, Token::String);
    }

    /// Reads the letters of a command's name from the cursor.
    fn tex_word(&mut self) -> &'t str {
        let text: &'t [u8] = self.text;
        let from = self.at;
        while self.peek(0).is_some_and(letter) {
            self.at += 1;
        }
        std::str::from_utf8(&text[from..self.at]).unwrap_or_default()
    }
}

/// Whether `b` can be in the name of a command.
fn letter(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'@'
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Tex)]

        fn a_comment_runs_from_a_percent_that_is_not_escaped() {
            "% note" => [Comment("% note")],
            r"5\% off % note" => [Operator(r"\%"), Comment("% note")],
        }

        fn a_structural_command_is_a_keyword_and_any_other_is_a_function() {
            r"\section{Intro}\label{a}" => [Keyword(r"\section"), Function(r"\label")],
            r"\usepackage[utf8]{inputenc}" => [Keyword(r"\usepackage")],
            r"\@title\foo@bar" => [Function(r"\@title"), Function(r"\foo@bar")],
        }

        fn a_conditional_is_a_keyword_but_iff_is_not() {
            r"\ifx\a\b" => [Keyword(r"\ifx"), Function(r"\a"), Function(r"\b")],
            r"\else\fi" => [Keyword(r"\else"), Keyword(r"\fi")],
            r"\iff" => [Function(r"\iff")],
        }

        fn the_name_of_an_environment_is_a_type() {
            r"\begin{itemize}" => [Keyword(r"\begin"), Type("itemize")],
            r"\end { itemize }" => [Keyword(r"\end"), Type("itemize")],
            r"\begin" => [Keyword(r"\begin")],
        }

        fn a_definition_colors_the_name_that_it_defines() {
            r"\newcommand{\fine}[2]{#1}" => [Keyword(r"\newcommand"), Defined(r"\fine"), Builtin("#1")],
            r"\newcommand*\cents{c}" => [Keyword(r"\newcommand*"), Defined(r"\cents")],
            r"\def\@x{}" => [Keyword(r"\def"), Defined(r"\@x")],
            r"\newenvironment{proof}" => [Keyword(r"\newenvironment"), Defined("proof")],
            r"\let\a\b" => [Keyword(r"\let"), Defined(r"\a"), Function(r"\b")],
        }

        fn inline_math_is_a_string_with_its_commands_as_functions() {
            r"so $a \cdot b$ and \$5" => [String("$a "), Function(r"\cdot"), String(" b$"), Operator(r"\$")],
            r"\(x\)" => [String(r"\(x\)")],
            "$$x$$ y" => [String("$$x$$")],
        }

        fn a_blank_line_ends_math_between_delimiters_but_not_a_math_environment() {
            "a stray $ here" => ([String("$ here")], Tex(State::Math(Math::Dollar))),
            "  " => [],
            r"\begin{align}" => ([Keyword(r"\begin"), Type("align")], Tex(State::Math(Math::Environment(4)))),
            "" => ([], Tex(State::Math(Math::Environment(4)))),
        }

        fn a_verbatim_body_ends_only_at_its_own_end() {
            r"\begin{verbatim}\end{verbatim*} $x$\end{verbatim}%" => [
                Keyword(r"\begin"), Type("verbatim"), String(r"\end{verbatim*} $x$"), Keyword(r"\end"),
                Type("verbatim"), Comment("%"),
            ],
        }

        fn a_verb_is_a_string_between_its_delimiters() {
            r"\verb|a % b| c" => [Function(r"\verb"), String("|a % b|")],
            r"\verb*+x+" => [Function(r"\verb*"), String("+x+")],
        }

        fn an_alignment_tab_a_tie_and_a_line_break_are_operators() {
            r"a & b~c \\" => [Operator("&"), Operator("~"), Operator(r"\\")],
        }

        fn math_spans_lines_until_its_own_closer() {
            r"\[" => ([String(r"\[")], Tex(State::Math(Math::Bracket))),
            r"  e^{x} $ \)" => ([String(r"  e^{x} $ \)")], Tex(State::Math(Math::Bracket))),
            r"\] after" => [String(r"\]")],
        }

        fn a_math_environment_closes_only_at_its_own_end() {
            r"\begin{equation*} % note" => (
                [Keyword(r"\begin"), Type("equation*"), String(" "), Comment("% note")],
                Tex(State::Math(Math::Environment(3))),
            ),
            r"  \begin{aligned} x &= 1 \end{aligned}" => (
                [
                    String("  "), Keyword(r"\begin"), Type("aligned"), String(" x &= 1 "), Keyword(r"\end"),
                    Type("aligned"),
                ],
                Tex(State::Math(Math::Environment(3))),
            ),
            r"\end{equation*} after" => [Keyword(r"\end"), Type("equation*")],
        }

        fn a_verbatim_body_is_a_string_and_a_comment_body_is_a_comment() {
            r"\begin{lstlisting}[language=C]" => (
                [Keyword(r"\begin"), Type("lstlisting")],
                Tex(State::Verbatim { env: 5 }),
            ),
            "x = $1; % kept" => ([String("x = $1; % kept")], Tex(State::Verbatim { env: 5 })),
            r"\end{lstlisting}" => [Keyword(r"\end"), Type("lstlisting")],
            r"\begin{comment}" => ([Keyword(r"\begin"), Type("comment")], Tex(State::Verbatim { env: 7 })),
            "left out" => ([Comment("left out")], Tex(State::Verbatim { env: 7 })),
            r"\end{comment}" => [Keyword(r"\end"), Type("comment")],
        }
    }
}
