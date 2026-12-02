//! Makefiles in the syntax of GNU make.

use crate::{Carried, Lexer, Token};

/// The state that a line of a Makefile carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// The body of a `define`.
    Define,
    /// A line that a backslash continues.
    Continued { recipe: bool },
}

/// The words that start a directive.
fn directive(word: &[u8]) -> bool {
    words! {word;
        b"include" b"sinclude" b"-include" b"ifeq" b"ifneq" b"ifdef" b"ifndef" b"else" b"endif" b"define" b"endef"
        b"vpath" b"undefine" b"export" b"unexport" b"override" b"private"
    }
}

/// Whether `b` may be in a variable's name inside `$(` and `)`.
fn name_byte(b: u8) -> bool {
    !b.is_ascii_whitespace() && !b"()${}:,=#".contains(&b)
}

impl Lexer<'_> {
    pub(crate) fn make(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let continues = text.ends_with(b"\\");
        match carried {
            Carried::Make(State::Define) => {
                self.skip_blanks();
                if !self.at(b"endef") {
                    self.at = text.len();
                    return carried;
                }
                self.run_to(self.at + 5, Token::Keyword);
                return Carried::Code;
            }
            Carried::Make(State::Continued { recipe }) => {
                self.make_text(false, !recipe);
                return if continues { carried } else { Carried::Code };
            }
            _ => {}
        }
        if text.first() == Some(&b'\t') {
            self.make_text(false, false);
            return if continues {
                Carried::Make(State::Continued { recipe: true })
            } else {
                Carried::Code
            };
        }
        let state = self.make_statement();
        match state {
            Some(state) => Carried::Make(state),
            None if continues => Carried::Make(State::Continued { recipe: false }),
            None => Carried::Code,
        }
    }

    /// Colors a directive, an assignment or a rule from the cursor, and returns the state that it opens.
    fn make_statement(&mut self) -> Option<State> {
        let text = self.text;
        self.skip_blanks();
        if self.peek(0) == Some(b'#') {
            self.color_rest(self.at, Token::Comment);
            return None;
        }
        let from = self.at;
        let word =
            text[from..].iter().take_while(|b| !b.is_ascii_whitespace() && **b != b'(').count();
        if directive(&text[from..from + word]) && !self.make_assigns(from + word) {
            self.run_to(from + word, Token::Keyword);
            return match &text[from..from + word] {
                b"define" => {
                    self.skip_blanks();
                    let name = text[self.at..].iter().take_while(|b| name_byte(**b)).count();
                    self.run_to(self.at + name, Token::Builtin);
                    self.make_text(true, true);
                    Some(State::Define)
                }
                b"export" | b"unexport" | b"override" | b"private" => self.make_statement(),
                _ => {
                    self.make_text(true, true);
                    None
                }
            };
        }
        match self.make_separator() {
            Some((at, len)) if text[at + len - 1] == b'=' => {
                let name =
                    at - text[..at].iter().rev().take_while(|b| b.is_ascii_whitespace()).count();
                self.make_targets(name, Token::Builtin);
                self.at = at;
                self.run_to(at + len, Token::Operator);
                self.make_text(false, true);
            }
            Some((at, len)) => {
                self.make_targets(at, Token::Function);
                self.at = at + len;
                // A recipe may follow its rule on the same line, after a `;`.
                let recipe = text[self.at..]
                    .iter()
                    .take_while(|&&b| b != b'#')
                    .position(|&b| b == b';')
                    .map(|at| self.at + at);
                let prerequisites = self.text;
                self.set_text(&prerequisites[..recipe.unwrap_or(prerequisites.len())]);
                self.make_text(false, true);
                self.set_text(prerequisites);
                if let Some(recipe) = recipe {
                    self.at = recipe + 1;
                    self.make_text(false, false);
                }
            }
            None => self.make_text(false, true),
        }
        None
    }

    /// Whether the line has an assignment's operator after `at`.
    fn make_assigns(&self, at: usize) -> bool {
        let text = self.text[at..].trim_ascii_start();
        text.starts_with(b"=")
            || [&b":="[..], b"::=", b"?=", b"+=", b"!="].iter().any(|op| text.starts_with(op))
    }

    /// Finds where an assignment's operator or a rule's `:` starts and how long it is, outside variables and comments.
    fn make_separator(&self) -> Option<(usize, usize)> {
        let text = self.text;
        let mut depth = 0u32;
        let mut at = self.at;
        while at < text.len() {
            match text[at] {
                b'$' if matches!(text.get(at + 1), Some(b'(' | b'{')) => {
                    depth += 1;
                    at += 1;
                }
                b'(' | b'{' if depth > 0 => depth += 1,
                b')' | b'}' if depth > 0 => depth -= 1,
                b'#' if depth == 0 => return None,
                b'=' if depth == 0 => return Some((at, 1)),
                b'?' | b'+' | b'!' if depth == 0 && text.get(at + 1) == Some(&b'=') => {
                    return Some((at, 2));
                }
                b':' if depth == 0 => {
                    let rest = &text[at..];
                    let len = if rest.starts_with(b"::=") {
                        3
                    } else if rest.starts_with(b":=") {
                        2
                    } else if rest.starts_with(b"::") {
                        // A double-colon rule.
                        return Some((at, 2));
                    } else {
                        return Some((at, 1));
                    };
                    return Some((at, len));
                }
                _ => {}
            }
            at += 1;
        }
        None
    }

    /// Colors each target up to `end` as `token` or as a keyword.
    fn make_targets(&mut self, end: usize, token: Token) {
        while self.at < end {
            self.skip_blanks();
            let from = self.at;
            let len = self.text[from..end].iter().take_while(|b| !b.is_ascii_whitespace()).count();
            if len == 0 {
                self.at = end;
                break;
            }
            let word = &self.text[from..from + len];
            if word.contains(&b'$') {
                let line = self.text;
                self.set_text(&line[..from + len]);
                self.make_text(false, false);
                self.set_text(line);
            } else {
                let token = if word.starts_with(b".") && token == Token::Function {
                    Token::Keyword
                } else {
                    token
                };
                self.run_to(from + len, token);
            }
        }
    }

    /// Colors the variables from the cursor to the end of the line.
    ///
    /// A quoted run is a string where `strings`, as in the arguments of `ifeq`.
    fn make_text(&mut self, strings: bool, comments: bool) {
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'#' if comments => self.color_rest(from, Token::Comment),
                b'\\' => self.skip_escape(),
                b'$' => match self.peek(1) {
                    Some(b'(' | b'{') => {
                        self.at += 2;
                        let name =
                            self.text[self.at..].iter().take_while(|b| name_byte(**b)).count();
                        self.run_to(self.at + name, Token::Builtin);
                    }
                    Some(b'$') | None => self.at += 2,
                    Some(_) => {
                        self.at += 1;
                        self.step();
                        self.push(from, Token::Builtin);
                    }
                },
                b'"' | b'\'' if strings => {
                    self.at += 1;
                    self.string(&[b], false);
                    self.push(from, Token::String);
                }
                _ => self.step(),
            }
        }
        self.at = self.at.min(self.text.len());
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Make)]

        fn a_rule_colors_its_targets_and_leaves_its_prerequisites_plain() {
            "build: src/main.c $(OBJS)" => [Function("build"), Builtin("OBJS")],
            ".PHONY: build test" => [Keyword(".PHONY")],
            "test: ## Run the tests; slowly" => [Function("test"), Comment("## Run the tests; slowly")],
            "%.o: %.c ; $(CC) -c $<" => [Function("%.o"), Builtin("CC"), Builtin("$<")],
            "$(BUILD)/x: y" => [Builtin("BUILD")],
        }

        fn an_assignment_colors_its_name_and_operator_and_the_variables_in_its_value() {
            "SHELL := /bin/bash" => [Builtin("SHELL"), Operator(":=")],
            "SRCDIR ?= . # the sources" => [Builtin("SRCDIR"), Operator("?="), Comment("# the sources")],
            "export PATH += $(HOME)/bin" => [Keyword("export"), Builtin("PATH"), Operator("+="), Builtin("HOME")],
            "x = $(or $(FOLDER),.)" => [Builtin("x"), Operator("="), Builtin("or"), Builtin("FOLDER")],
        }

        fn a_recipe_is_plain_apart_from_its_variables() {
            "\tcargo build $(FLAGS) # not a comment" => [Builtin("FLAGS")],
            "\t@echo $@ $$HOME" => [Builtin("$@")],
        }

        fn a_directive_colors_its_keyword_and_strings() {
            "ifeq ($(OS),\"Darwin\")" => [Keyword("ifeq"), Builtin("OS"), String("\"Darwin\"")],
            "include config.mk" => [Keyword("include")],
            "endif" => [Keyword("endif")],
        }

        fn a_define_is_plain_text_up_to_its_endef() {
            "define HELP" => ([Keyword("define"), Builtin("HELP")], Make(crate::make::State::Define)),
            "build: x" => ([], Make(crate::make::State::Define)),
            "endef" => [Keyword("endef")],
        }

        fn a_backslash_continues_a_value_or_a_recipe() {
            "FILES = a \\" => ([Builtin("FILES"), Operator("=")], Make(crate::make::State::Continued { recipe: false })),
            "  $(B) # c" => [Builtin("B"), Comment("# c")],
            "\techo a \\" => ([], Make(crate::make::State::Continued { recipe: true })),
            "  b # c" => [],
        }
    }
}
