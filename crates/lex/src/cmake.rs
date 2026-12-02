//! CMake's `CMakeLists.txt` and `.cmake` scripts.
//!
//! A line is a command and its arguments. An argument in capitals, such as `STREQUAL` or `PUBLIC`, is a number, as a
//! constant is in the other languages.

use crate::{Carried, Lexer, Token};

/// The state that a line of CMake carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside a command's arguments, `depth` parentheses deep.
    Arguments { depth: u8 },
    /// Inside a quoted argument, `depth` parentheses deep.
    Quoted { depth: u8 },
    /// Inside a bracket argument or a bracket comment.
    Bracket { equals: u8, comment: bool, depth: u8 },
}

/// The commands that open, divide or close a block.
fn keyword(word: &str) -> bool {
    words! {word;
        "if" "elseif" "else" "endif" "foreach" "endforeach" "while" "endwhile" "function" "endfunction" "macro"
        "endmacro" "block" "endblock" "return" "break" "continue"
    }
}

/// The commands that CMake defines, apart from its keywords.
fn builtin(word: &str) -> bool {
    ["add_", "target_", "set_", "get_", "cmake_", "ctest_", "find_"]
        .iter()
        .any(|prefix| word.starts_with(prefix))
        || words! {word;
            "set" "unset" "project" "include" "include_directories" "include_guard" "link_directories"
            "link_libraries" "file" "list" "string" "math" "message" "option" "configure_file" "execute_process"
            "install" "export" "enable_language" "enable_testing" "separate_arguments" "mark_as_advanced"
            "define_property" "try_compile" "try_run" "source_group" "aux_source_directory" "build_command"
            "create_test_sourcelist" "load_cache" "remove_definitions" "site_name" "variable_watch"
        }
}

/// Whether `word` is a constant such as `@ONLY`.
fn constant(word: &[u8]) -> bool {
    word.len() > 1
        && matches!(word[0], b'A'..=b'Z' | b'@')
        && word[1..].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

/// The bytes that end an unquoted argument.
fn ends_argument(b: u8) -> bool {
    b.is_ascii_whitespace() || b"()\"#".contains(&b)
}

impl Lexer<'_> {
    pub(crate) fn cmake(&mut self, carried: Carried) -> Carried {
        let mut depth = match carried {
            Carried::CMake(State::Arguments { depth }) => depth,
            Carried::CMake(State::Quoted { depth }) => {
                if !self.cmake_quoted(0) {
                    return carried;
                }
                depth
            }
            Carried::CMake(State::Bracket { equals, comment, depth }) => {
                if !self.cmake_bracket(0, equals, comment) {
                    return carried;
                }
                depth
            }
            _ => 0,
        };
        // Whether the next argument is the name that a `function` or `macro` defines.
        let mut defines = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                _ if b.is_ascii_whitespace() => self.at += 1,
                b'#' => {
                    if let Some(equals) = self.cmake_opens_bracket(1) {
                        self.at += 3 + equals as usize;
                        if !self.cmake_bracket(from, equals, true) {
                            return Carried::CMake(State::Bracket { equals, comment: true, depth });
                        }
                    } else {
                        self.color_rest(from, Token::Comment);
                    }
                }
                b'(' => {
                    self.at += 1;
                    depth = depth.saturating_add(1);
                }
                b')' => {
                    self.at += 1;
                    depth = depth.saturating_sub(1);
                    defines = false;
                }
                _ if depth == 0 => {
                    let len = self.text[from..]
                        .iter()
                        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                        .count();
                    if len == 0 {
                        self.step();
                        continue;
                    }
                    let name =
                        std::str::from_utf8(&self.text[from..from + len]).unwrap_or_default();
                    let lower = name.to_ascii_lowercase();
                    let token = match lower.as_str() {
                        word if keyword(word) => Token::Keyword,
                        word if builtin(word) => Token::Builtin,
                        _ => Token::Function,
                    };
                    defines = matches!(lower.as_str(), "function" | "macro");
                    self.run_to(from + len, token);
                }
                b'"' => {
                    defines = false;
                    self.at += 1;
                    if !self.cmake_quoted(from) {
                        return Carried::CMake(State::Quoted { depth });
                    }
                }
                b'[' if self.cmake_opens_bracket(0).is_some() => {
                    defines = false;
                    let equals = self.cmake_opens_bracket(0).unwrap_or_default();
                    self.at += 2 + equals as usize;
                    if !self.cmake_bracket(from, equals, false) {
                        return Carried::CMake(State::Bracket { equals, comment: false, depth });
                    }
                }
                _ => {
                    let len = self.cmake_argument();
                    let word = &self.text[from..from + len];
                    if std::mem::take(&mut defines) {
                        self.run_to(from + len, Token::Function);
                    } else if constant(word) {
                        self.run_to(from + len, Token::Number);
                    } else {
                        self.cmake_variables(from + len);
                    }
                }
            }
        }
        match depth {
            0 => Carried::Code,
            depth => Carried::CMake(State::Arguments { depth }),
        }
    }

    /// Measures the unquoted argument at the cursor.
    fn cmake_argument(&self) -> usize {
        let text = &self.text[self.at..];
        let (mut at, mut braces) = (0, 0u32);
        while at < text.len() && (braces > 0 || !ends_argument(text[at])) {
            match text[at] {
                b'\\' => at += 1,
                b'{' => braces += 1,
                b'}' => braces = braces.saturating_sub(1),
                _ => {}
            }
            at += 1;
        }
        at.max(1).min(text.len())
    }

    /// Colors the variables up to `end`, such as `${NAME}`, `$ENV{HOME}` and `$CACHE{X}`.
    fn cmake_variables(&mut self, end: usize) {
        while self.at < end {
            match self.cmake_variable_length() {
                0 if self.text[self.at] == b'\\' => self.at = (self.at + 2).min(end),
                0 => self.at += 1,
                len => self.run_to((self.at + len).min(end), Token::Builtin),
            }
        }
    }

    /// Reads a quoted argument and returns whether it closed on this line.
    fn cmake_quoted(&mut self, mut from: usize) -> bool {
        while let Some(b) = self.peek(0) {
            match b {
                b'\\' => self.skip_escape(),
                b'"' => {
                    self.at += 1;
                    self.push(from, Token::String);
                    return true;
                }
                b'$' if self.cmake_variable_length() > 0 => {
                    self.push(from, Token::String);
                    from = self.at + self.cmake_variable_length();
                    self.run_to(from, Token::Builtin);
                }
                _ => self.step(),
            }
        }
        self.push(from, Token::String);
        false
    }

    /// Measures the variable at the cursor, such as `${NAME}`.
    fn cmake_variable_length(&self) -> usize {
        let rest = &self.text[self.at..];
        let Some(opener) =
            [&b"${"[..], b"$ENV{", b"$CACHE{"].into_iter().find(|opener| rest.starts_with(opener))
        else {
            return 0;
        };
        let mut depth = 0u32;
        for (at, b) in rest.iter().enumerate().skip(opener.len() - 1) {
            match b {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return at + 1;
            }
        }
        rest.len()
    }

    /// Counts the `=` between the two `[` that open a bracket at `ahead` past the cursor, if a bracket opens there.
    fn cmake_opens_bracket(&self, ahead: usize) -> Option<u8> {
        let rest = self.text.get(self.at + ahead..)?;
        let equals = rest.iter().skip(1).take_while(|b| **b == b'=').count();
        (rest.first() == Some(&b'[') && rest.get(1 + equals) == Some(&b'[')).then_some(equals as u8)
    }

    /// Reads a bracket from past its opening to its closing brackets.
    ///
    /// It colors the bracket from `from` as a comment where `comment` and returns whether the bracket closed.
    fn cmake_bracket(&mut self, from: usize, equals: u8, comment: bool) -> bool {
        let mut close = vec![b']'];
        close.extend(std::iter::repeat_n(b'=', equals as usize));
        close.push(b']');
        let token = if comment { Token::Comment } else { Token::String };
        self.closes(from, &close, token)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(CMake)]

        fn a_command_is_a_keyword_a_builtin_or_a_function_by_its_name() {
            "if(USE_X STREQUAL \"valgrind\")" => [Keyword("if"), Number("USE_X"), Number("STREQUAL"), String("\"valgrind\"")],
            "add_definitions(-DX)" => [Builtin("add_definitions")],
            "check_symbol(qsort_r ${DIR})" => [Function("check_symbol"), Builtin("${DIR}")],
            "ENDIF()" => [Keyword("ENDIF")],
            "function(add_tests name)" => [Keyword("function"), Function("add_tests")],
        }

        fn a_variable_colors_its_whole_reference_even_inside_another_argument() {
            "set(SRC ${PROJECT}_src $ENV{HOME} @ONLY)" => [
                Builtin("set"), Number("SRC"), Builtin("${PROJECT}"), Builtin("$ENV{HOME}"), Number("@ONLY"),
            ],
        }

        fn arguments_and_strings_continue_on_the_next_line() {
            "message(STATUS" => ([Builtin("message"), Number("STATUS")], CMake(crate::cmake::State::Arguments { depth: 1 })),
            "  \"a ${B} c" => (
                [String("\"a "), Builtin("${B}"), String(" c")],
                CMake(crate::cmake::State::Quoted { depth: 1 }),
            ),
            "b\")" => [String("b\"")],
        }

        fn a_bracket_comment_or_argument_closes_at_its_own_number_of_equals() {
            "# a comment" => [Comment("# a comment")],
            "#[==[ a ]] b" => ([Comment("#[==[ a ]] b")], CMake(crate::cmake::State::Bracket { equals: 2, comment: true, depth: 0 })),
            "c ]==] set(x)" => [Comment("c ]==]"), Builtin("set")],
            "set(x [[y]])" => [Builtin("set"), String("[[y]]")],
        }
    }
}
