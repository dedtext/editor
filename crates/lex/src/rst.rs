//! reStructuredText, as Python's documentation, docstrings and Sphinx write it.
//!
//! A line is colored by itself, but for the blocks that set in the lines under it, which are these:
//!
//! - a comment, which `..` opens with text that is not markup;
//! - a literal block, which a paragraph that ends in `::` opens;
//! - the body of a directive whose body is code, such as `.. code-block:: python`, which is lexed in its language.

use crate::look::Next;
use crate::{Carried, Lang, Lexer, Token};

/// The kind of the lines of an indented block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Block {
    /// A comment.
    Comment,
    /// A directive's options.
    Options,
    /// A literal block or the body of a directive.
    Code,
}

/// Picks the lexer for the body of the directive `name` whose argument is `argument`.
///
/// The outer none means that the body is reStructuredText. The inner none means that the code is in no known language.
fn body(lexer: &Lexer, name: &[u8], argument: &str) -> Option<Option<Lang>> {
    let lang = |name: &str| lexer.fences.lang(name).filter(|lang| !lang.nests());
    Some(match name {
        b"code-block" | b"code" | b"sourcecode" | b"raw" => lang(argument),
        b"math" => lang("latex"),
        b"csv-table" => lang("csv"),
        b"ipython" | b"doctest" | b"testcode" | b"testsetup" | b"testcleanup"
        | b"jupyter-execute" | b"plot" => lang("python"),
        _ => return None,
    })
}

/// Whether `b` may be part of a directive's name, such as `code-block` or `py:function`.
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'+' | b'.')
}

/// Counts the bytes of blanks that the line `text` starts with.
fn leading_blanks(text: &[u8]) -> usize {
    text.iter().take_while(|b| matches!(b, b' ' | b'\t')).count()
}

impl Lexer<'_> {
    pub(crate) fn rst(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let indent = leading_blanks(text);
        let blank = text[indent..].iter().all(|b| b.is_ascii_whitespace());
        if let Carried::Indented { indent: base, block, lang, inner } = carried {
            if blank {
                return carried;
            }
            if indent > base as usize {
                return self.rst_indented(indent, base, block, lang, inner);
            }
        }
        if blank {
            return Carried::Code;
        }
        self.rst_line(indent)
    }

    /// Colors a line of an indented block, set in by `indent`, and gives the block's state for the next line.
    fn rst_indented(
        &mut self,
        indent: usize,
        base: u32,
        block: Block,
        lang: Option<Lang>,
        inner: crate::Embedded,
    ) -> Carried {
        let end = self.text.len();
        match block {
            Block::Comment => {
                self.at = indent;
                self.color_rest(indent, Token::Comment);
                return Carried::Indented { indent: base, block, lang, inner };
            }
            Block::Options if self.text[indent] == b':' => {
                self.at = indent;
                if self.rst_field() {
                    self.skip_blanks();
                    self.run_to(end, Token::String);
                    return Carried::Indented { indent: base, block, lang, inner };
                }
            }
            _ => {}
        }
        let Some(lang) = lang else {
            self.at = end;
            self.push(indent, Token::String);
            return Carried::Indented { indent: base, block: Block::Code, lang, inner };
        };
        let text = std::str::from_utf8(self.text).unwrap_or_default();
        let inner = crate::line_into(lang, self.fences, inner.into(), text, &mut self.tokens);
        Carried::Indented {
            indent: base,
            block: Block::Code,
            lang: Some(lang),
            inner: inner.embedded(),
        }
    }

    /// Colors a line outside every indented block.
    fn rst_line(&mut self, indent: usize) -> Carried {
        let text = self.text;
        let end = text.len() - text.iter().rev().take_while(|b| b.is_ascii_whitespace()).count();
        let rest = &text[indent..end];
        let whole = if adornment(rest) {
            Some(Token::Keyword)
        } else if simple_border(rest) || grid_border(rest) {
            Some(Token::Faint)
        } else {
            None
        };
        if let Some(token) = whole {
            self.at = end;
            self.push(indent, token);
            return Carried::Code;
        }
        if rest == b".." || rest.starts_with(b".. ") {
            return self.rst_explicit(indent, end);
        }
        if rest == b">>>"
            || rest.starts_with(b">>> ")
            || rest == b"..."
            || rest.starts_with(b"... ")
        {
            self.rst_doctest(indent);
            return Carried::Code;
        }
        self.at = indent;
        // The column that a literal block under the line must be set in past, which is that of the text of a list item.
        let mut base = indent;
        if rest.starts_with(b":") && self.rst_field() {
            self.skip_blanks();
        } else if let Some(marker) = list_marker(rest) {
            self.at += marker;
            self.push(indent, Token::Keyword);
            self.skip_blanks();
            base = self.at;
        }
        // A grid table's row, whose bars are its borders rather than substitutions.
        let row = rest.starts_with(b"|") && rest.ends_with(b"|") && rest.len() > 1;
        let bar = rest.starts_with(b"| ") || rest == b"|";
        if row || bar {
            self.at += 1;
            self.push(indent, Token::Faint);
        }
        self.rst_inline(end, row);
        if !rest.ends_with(b"::") {
            return Carried::Code;
        }
        if self.tokens.last().is_none_or(|(range, _)| range.end <= end - 2) {
            self.at = end;
            self.push(end - 2, Token::Comment);
        }
        Carried::Indented {
            indent: base as u32,
            block: Block::Code,
            lang: None,
            inner: Carried::Code,
        }
    }

    /// Colors a line of explicit markup.
    fn rst_explicit(&mut self, indent: usize, end: usize) -> Carried {
        let text = self.text;
        let comment = Carried::Indented {
            indent: indent as u32,
            block: Block::Comment,
            lang: None,
            inner: Carried::Code,
        };
        self.at = indent + 2;
        self.push(indent, Token::Comment);
        self.skip_blanks();
        let from = self.at;
        match self.peek(0) {
            Some(b'_') => {
                // A target's name ends at the first `:` that is not escaped and is outside backquotes.
                let mut at = from + 1;
                let quoted = text.get(at) == Some(&b'`');
                if quoted {
                    at += 1 + text[at + 1..end]
                        .iter()
                        .position(|&b| b == b'`')
                        .unwrap_or(end - at - 1);
                }
                while at < end && text[at] != b':' {
                    at += if text[at] == b'\\' { 2 } else { 1 };
                }
                if at < end {
                    self.at = at + 1;
                    self.push(from, Token::Defined);
                    self.skip_blanks();
                    self.run_to(end, Token::Comment);
                    return Carried::Code;
                }
            }
            Some(b'[') => {
                if let Some(close) = text[from..end].iter().position(|&b| b == b']') {
                    self.at = from + close + 1;
                    self.push(from, Token::Defined);
                    self.skip_blanks();
                    self.rst_inline(end, false);
                    return Carried::Code;
                }
            }
            Some(b'|') => {
                if let Some(close) = text[from + 1..end].iter().position(|&b| b == b'|') {
                    self.at = from + close + 2;
                    self.push(from, Token::Defined);
                    self.skip_blanks();
                }
            }
            _ => {}
        }
        // The line's trailing blanks lie past `end`, and the cursor may have skipped them.
        let name = self.at.min(end);
        let length = text[name..end].iter().take_while(|&&b| name_byte(b)).count();
        // A name may hold a `:`, as `py:function` does, so the `::` that ends it is where the name stops being one.
        let close = (text[name..name + length].windows(2).position(|pair| pair == b"::"))
            .or_else(|| text[name + length..end].starts_with(b"::").then_some(length));
        let Some(close) = close.filter(|&close| close > 0) else {
            if self.at > from {
                return Carried::Code;
            }
            self.color_rest(from, Token::Comment);
            return comment;
        };
        let after = name + close + 2;
        if text.get(after).is_some_and(|b| !b.is_ascii_whitespace()) {
            self.color_rest(from, Token::Comment);
            return comment;
        }
        self.at = name + close;
        self.push(name, Token::Keyword);
        self.at = after;
        self.push(name + close, Token::Comment);
        self.skip_blanks();
        let argument = std::str::from_utf8(&text[self.at.min(end)..end]).unwrap_or_default();
        let lang = body(self, &text[name..name + close], argument);
        self.rst_inline(end, false);
        match lang {
            Some(lang) => Carried::Indented {
                indent: indent as u32,
                block: Block::Options,
                lang,
                inner: Carried::Code,
            },
            None => Carried::Code,
        }
    }

    /// Colors a doctest's line.
    fn rst_doctest(&mut self, indent: usize) {
        let prompt = indent + 3;
        self.at = prompt;
        self.push(indent, Token::Comment);
        let Some(python) = self.fences.lang("python") else {
            return;
        };
        // The line with its prompt blanked, so that its code keeps its place.
        let mut code = String::from_utf8_lossy(self.text).into_owned();
        code.replace_range(..prompt, &" ".repeat(prompt));
        let mut tokens = Vec::new();
        crate::line_into(python, self.fences, Carried::Code, &code, &mut tokens);
        self.tokens.extend(tokens);
        self.at = self.text.len();
    }

    /// Colors the field name at the cursor, such as `:param x:`, and whether there is one.
    fn rst_field(&mut self) -> bool {
        let text = self.text;
        let from = self.at;
        let mut at = from + 1;
        if text.get(at).is_none_or(|b| b.is_ascii_whitespace() || *b == b':') {
            return false;
        }
        while at < text.len() {
            match text[at] {
                b'\\' => at += 1,
                b':' if text.get(at + 1).is_none_or(|b| b.is_ascii_whitespace()) => {
                    self.at = at + 1;
                    self.push(from, Token::Key);
                    return true;
                }
                // A role, such as `:func:` before a backquote, is inline markup rather than a field.
                b':' if text.get(at + 1) == Some(&b'`') => return false,
                _ => {}
            }
            at += 1;
        }
        false
    }

    /// Colors the inline markup from the cursor to `end`.
    fn rst_inline(&mut self, end: usize, row: bool) {
        let text = self.text;
        let (mut bars, mut roles, mut labels, mut blanks) =
            (Next::default(), Next::default(), Next::default(), Next::default());
        let mut quotes = [Next::default(), Next::default()];
        while self.at < end {
            let from = self.at;
            let b = text[from];
            // Inline markup starts at the start of a word and before a char that is not blank.
            let starts = (from == 0 || !text[from - 1].is_ascii_alphanumeric())
                && text.get(from + 1).is_some_and(|b| !b.is_ascii_whitespace());
            match b {
                b'\\' => self.skip_escape(),
                b'`' if starts => self.rst_quoted(end, &mut quotes),
                b'*' if starts => {
                    let run = self.run(from, b'*').min(2);
                    self.at += run;
                    match self.closing(b'*', run).filter(|&close| close <= end) {
                        Some(close) => {
                            self.at = close;
                            self.push(from, if run == 1 { Token::Emphasis } else { Token::Strong });
                        }
                        None => self.at = from + run,
                    }
                }
                b'|' if row => {
                    self.at += 1;
                    self.push(from, Token::Faint);
                }
                b'|' if starts => {
                    let close = bars.byte(&text[from + 1..end], b'|');
                    match close.filter(|&close| !text[from + close].is_ascii_whitespace()) {
                        Some(close) => {
                            self.at = from + close + 2;
                            self.at += self.run(self.at, b'_').min(2);
                            self.push(from, Token::Decorator);
                        }
                        None => self.at += 1,
                    }
                }
                b':' if starts => {
                    let rest = &text[from + 1..end];
                    let length = roles.find(rest, |rest| {
                        !rest[0].is_ascii_alphanumeric()
                            && !matches!(rest[0], b'-' | b'_' | b'.' | b'+' | b':')
                    });
                    let length = length.unwrap_or(rest.len());
                    let role = length > 1
                        && text[from + length] == b':'
                        && text.get(from + length + 1) == Some(&b'`');
                    if role {
                        self.at = from + length + 1;
                        self.push(from, Token::Decorator);
                        self.rst_quoted(end, &mut quotes);
                    } else {
                        self.at += 1;
                    }
                }
                b'[' if starts => {
                    let rest = &text[from..end];
                    let close = labels.byte(rest, b']');
                    let blank = blanks.find(rest, |rest| rest[0].is_ascii_whitespace());
                    let label = close.filter(|&close| {
                        close > 1
                            && text.get(from + close + 1) == Some(&b'_')
                            && blank.is_none_or(|blank| blank > close)
                    });
                    match label {
                        Some(close) => {
                            self.at = from + close + 2;
                            self.push(from, Token::Keyword);
                        }
                        None => self.at += 1,
                    }
                }
                b if b.is_ascii_alphanumeric() => {
                    // A word that ends in `_` or `__` refers to a target, though not inside a name like `__init__`.
                    let length =
                        text[from..end].iter().take_while(|b| b.is_ascii_alphanumeric()).count();
                    let underscores = self.run(from + length, b'_');
                    let ends = text
                        .get(from + length + underscores)
                        .is_none_or(|b| !b.is_ascii_alphanumeric());
                    let inside = from > 0 && text[from - 1] == b'_';
                    self.at = from + length;
                    if (1..=2).contains(&underscores) && ends && !inside {
                        self.at += underscores;
                        self.push(from, Token::Keyword);
                    }
                }
                _ => self.step(),
            }
        }
    }

    /// Colors the backquoted text at the cursor.
    ///
    /// A reference ends in `_` or `__`, and the target in its angle brackets, as in `` `Python <url>`_ ``, is faint.
    fn rst_quoted(&mut self, end: usize, [single, double]: &mut [Next; 2]) {
        let text = self.text;
        let from = self.at;
        if text[from..end].starts_with(b"``") {
            let close = double.find(&text[from + 2..end], |rest| rest.starts_with(b"``"));
            match close {
                Some(close) => {
                    self.at = from + close + 4;
                    self.push(from, Token::String);
                }
                None => self.at = from + 2,
            }
            return;
        }
        let close = single.byte(&text[from + 1..end], b'`').map(|close| from + 1 + close);
        let Some(close) = close else {
            self.at += 1;
            return;
        };
        let underscores = self.run(close + 1, b'_').min(2);
        if underscores == 0 {
            self.at = close + 1;
            self.push(from, Token::String);
            return;
        }
        let target = (text[close - 1] == b'>')
            .then(|| text[from..close].iter().rposition(|&b| b == b'<'))
            .flatten()
            .map(|open| from + open);
        match target {
            Some(open) => {
                self.at = open;
                self.push(from, Token::Keyword);
                self.at = close;
                self.push(open, Token::Comment);
                self.at = close + 1 + underscores;
                self.push(close, Token::Keyword);
            }
            None => {
                self.at = close + 1 + underscores;
                self.push(from, Token::Keyword);
            }
        }
    }
}

/// Whether `line` is a section title's adornment.
fn adornment(line: &[u8]) -> bool {
    line.len() >= 3
        && line[0].is_ascii_punctuation()
        && line.iter().all(|&b| b == line[0])
        && line != b"..."
}

/// Whether `line` is a border of a simple table, runs of `=` or of `-` apart, as in `=====  =====`.
fn simple_border(line: &[u8]) -> bool {
    let mark = line[0];
    matches!(mark, b'=' | b'-')
        && line.iter().all(|&b| b == mark || b == b' ')
        && line.windows(2).any(|pair| pair[0] == b' ' && pair[1] == mark)
}

/// Whether `line` is a border of a grid table, as in `+-----+=====+`.
pub(crate) fn grid_border(line: &[u8]) -> bool {
    line.len() >= 3
        && line[0] == b'+'
        && line[line.len() - 1] == b'+'
        && line.iter().all(|b| matches!(b, b'+' | b'-' | b'=' | b':'))
        && line.iter().any(|b| matches!(b, b'-' | b'='))
}

/// Measures the marker of a list item that starts `line`, such as `-` or `3.` or `(a)`.
fn list_marker(line: &[u8]) -> Option<usize> {
    let length = match line.first()? {
        b'-' | b'*' | b'+' => 1,
        _ if line.starts_with("•".as_bytes()) => "•".len(),
        b'(' => {
            let label =
                line[1..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'#').count();
            (label > 0 && line.get(1 + label) == Some(&b')')).then_some(label + 2)?
        }
        _ => {
            let label =
                line.iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'#').count();
            let numbered = line[..label].iter().all(u8::is_ascii_digit) || label == 1;
            (label > 0 && numbered && matches!(line.get(label), Some(b'.' | b')')))
                .then_some(label + 1)?
        }
    };
    line.get(length).is_none_or(|b| b.is_ascii_whitespace()).then_some(length)
}

#[cfg(test)]
mod tests {
    use crate::{Carried, Fences, Lang, Token, line, line_into};

    const FENCES: Fences = Fences(|name| match name {
        "python" | "py" => Some(Lang::Python),
        "latex" => Some(Lang::Tex),
        "rst" => Some(Lang::Rst),
        _ => None,
    });

    fn lexed(lines: &[&str]) -> Vec<Vec<(String, Token)>> {
        let mut carried = Carried::Code;
        let mut tokens = Vec::new();
        lines
            .iter()
            .map(|text| {
                carried = line_into(Lang::Rst, FENCES, carried, text, &mut tokens);
                tokens
                    .iter()
                    .map(|(range, token)| (text[range.clone()].to_string(), *token))
                    .collect()
            })
            .collect()
    }

    fn runs(text: &str) -> Vec<(String, Token)> {
        lexed(&[text]).remove(0)
    }

    fn run(text: &str, token: Token) -> (String, Token) {
        (text.to_string(), token)
    }

    #[test]
    fn an_adornment_is_a_keyword_and_a_table_border_is_faint() {
        assert_eq!(runs("========"), [run("========", Token::Keyword)]);
        assert_eq!(runs("=====  ====="), [run("=====  =====", Token::Faint)]);
        assert_eq!(runs("+-----+=====+"), [run("+-----+=====+", Token::Faint)]);
        assert_eq!(runs("..."), [run("...", Token::Comment)]);
    }

    #[test]
    fn inline_markup_colors_literals_roles_references_and_emphasis() {
        assert_eq!(
            runs(
                "Call :func:`numpy.ndim` on ``x``, see `NumPy <https://numpy.org>`_ or Python_ and *this*."
            ),
            [
                run(":func:", Token::Decorator),
                run("`numpy.ndim`", Token::String),
                run("``x``", Token::String),
                run("`NumPy ", Token::Keyword),
                run("<https://numpy.org>", Token::Comment),
                run("`_", Token::Keyword),
                run("Python_", Token::Keyword),
                run("*this*", Token::Emphasis),
            ]
        );
    }

    #[test]
    fn a_dunder_name_is_not_a_reference() {
        assert_eq!(runs("Override __init__ and snake_case."), []);
    }

    #[test]
    fn a_grid_tables_bars_are_faint_inside_its_row() {
        assert_eq!(
            runs("|``isscalar(x)``| a |"),
            [
                run("|", Token::Faint),
                run("``isscalar(x)``", Token::String),
                run("|", Token::Faint),
                run("|", Token::Faint)
            ]
        );
        assert_eq!(runs("Replace |name| here."), [run("|name|", Token::Decorator)]);
    }

    #[test]
    fn a_field_name_is_a_key_and_a_list_marker_a_keyword() {
        assert_eq!(runs(":param x: The value."), [run(":param x:", Token::Key)]);
        assert_eq!(runs("- item"), [run("-", Token::Keyword)]);
        assert_eq!(runs("#. item"), [run("#.", Token::Keyword)]);
        assert_eq!(runs("(a) item"), [run("(a)", Token::Keyword)]);
        assert_eq!(runs("-1 is not an item"), []);
    }

    #[test]
    fn a_directive_names_itself_and_its_code_body_is_lexed_in_its_language() {
        let lines = lexed(&[
            ".. code-block:: python",
            "   :linenos:",
            "",
            "   def f(): pass",
            "",
            "After.",
        ]);
        assert_eq!(lines[0][..2], [run("..", Token::Comment), run("code-block", Token::Keyword)]);
        assert_eq!(lines[1], [run(":linenos:", Token::Key)]);
        assert_eq!(
            lines[3],
            line(Lang::Python, Carried::Code, "   def f(): pass")
                .0
                .iter()
                .map(|(range, token)| (("   def f(): pass")[range.clone()].to_string(), *token))
                .collect::<Vec<_>>()
        );
        assert_eq!(lines[5], []);
    }

    #[test]
    fn a_paragraph_ending_in_two_colons_opens_a_literal_block() {
        let lines = lexed(&["For example::", "", "    x = 1", "", "Done."]);
        assert_eq!(lines[0], [run("::", Token::Comment)]);
        assert_eq!(lines[2], [run("x = 1", Token::String)]);
        assert_eq!(lines[4], []);
    }

    #[test]
    fn a_comment_runs_over_the_lines_set_in_under_it() {
        let lines = lexed(&[".. A comment", "   that goes on", "Text."]);
        assert_eq!(lines[0], [run("..", Token::Comment), run("A comment", Token::Comment)]);
        assert_eq!(lines[1], [run("that goes on", Token::Comment)]);
        assert_eq!(lines[2], []);
    }

    #[test]
    fn explicit_markup_may_end_in_blanks() {
        assert_eq!(runs(".. "), [run("..", Token::Comment)]);
        assert_eq!(runs(".. |name| "), [run("..", Token::Comment), run("|name|", Token::Defined)]);
        assert_eq!(
            runs(".. note:: "),
            [run("..", Token::Comment), run("note", Token::Keyword), run("::", Token::Comment)]
        );
    }

    #[test]
    fn a_target_defines_its_name_and_dims_its_url() {
        assert_eq!(
            runs(".. _Python: https://www.python.org"),
            [
                run("..", Token::Comment),
                run("_Python:", Token::Defined),
                run("https://www.python.org", Token::Comment)
            ]
        );
    }

    #[test]
    fn a_doctest_dims_its_prompt_and_colors_its_code_as_python() {
        let tokens = runs(">>> import numpy");
        assert_eq!(tokens[0], run(">>>", Token::Comment));
        assert_eq!(tokens[1], run("import", Token::Keyword));
    }

    #[test]
    fn a_fence_does_not_hold_restructured_text() {
        let carried = line_into(Lang::Markdown, FENCES, Carried::Code, "```rst", &mut Vec::new());
        assert!(matches!(carried, Carried::Fence { lang: None, .. }));
    }
}
