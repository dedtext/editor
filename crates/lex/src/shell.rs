//! Shell scripts (supports sh, bash and zsh).

use crate::{Carried, Lexer, Token, name_byte, terminator_hash};

/// The state that a line of a shell script carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside a string closed by `quote`.
    Quoted { quote: u8 },
    /// A heredoc body.
    Heredoc { terminator: u64, tabs: bool },
    /// The arguments of a command whose line ended in a backslash, so that the next line starts with no command name.
    Continued,
}

/// The keywords that a command's name may be.
fn keyword(word: &[u8]) -> bool {
    words! {word;
        b"case" b"do" b"done" b"elif" b"else" b"esac" b"export" b"fi" b"for" b"function" b"if" b"select" b"then"
        b"unset" b"until" b"while"
    }
}

/// The bytes that end a word, outside of quotes.
fn ends_word(b: u8) -> bool {
    b.is_ascii_whitespace() || b"|&;()<>'\"$`".contains(&b)
}

impl Lexer<'_> {
    pub(crate) fn shell(&mut self, carried: Carried) -> Carried {
        // Whether the next word is a command's name, as at the start of a line or after `|`, `;` or `then`.
        let mut command = true;
        match carried {
            Carried::Shell(State::Heredoc { terminator, tabs }) => {
                let indent: &[u8] = if tabs { b"\t" } else { b"" };
                return match self.heredoc_closes(terminator, indent) {
                    true => Carried::Code,
                    false => carried,
                };
            }
            Carried::Shell(State::Quoted { quote }) => {
                let closed = if quote == b'"' {
                    self.shell_double(0)
                } else {
                    self.closes(0, b"'", Token::String)
                };
                if !closed {
                    return carried;
                }
                command = false;
            }
            Carried::Shell(State::Continued) => command = false,
            _ => {}
        }
        // Whether a `for`, `select` or `case` awaits its `in`.
        let mut awaits_in = false;
        // Whether the word after `function` is the name that it defines.
        let mut defines = false;
        // Whether the word piece just read is an assignment's value, after which a space leaves a command's name next.
        let mut value = false;
        // The `$(` substitutions open on this line, whose `)` is embedded.
        let mut substitutions = 0u32;
        let mut heredoc = None;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let glued = from > 0 && !ends_word(self.text[from - 1]);
            match b {
                b if b.is_ascii_whitespace() => {
                    self.at += 1;
                    if std::mem::take(&mut value) {
                        command = true;
                    }
                }
                b'#' if !glued => {
                    self.color_rest(from, Token::Comment);
                }
                b'\\' if self.at + 1 == self.text.trim_ascii_end().len() => {
                    self.at = self.text.len();
                    if heredoc.is_none() {
                        return Carried::Shell(State::Continued);
                    }
                }
                b'\\' => {
                    self.skip_escape();
                    command = false;
                }
                b'\'' => {
                    self.at += 1;
                    command = false;
                    if !self.closes(from, b"'", Token::String) {
                        return Carried::Shell(State::Quoted { quote: b'\'' });
                    }
                }
                b'"' => {
                    self.at += 1;
                    command = false;
                    if !self.shell_double(from) {
                        return Carried::Shell(State::Quoted { quote: b'"' });
                    }
                }
                b'$' if self.peek(1) == Some(b'\'') => {
                    self.at += 2;
                    self.string(b"'", true);
                    self.push(from, Token::String);
                    command = false;
                }
                b'$' if self.peek(1) == Some(b'(') && self.peek(2) != Some(b'(') => {
                    self.at += 2;
                    self.push(from, Token::Builtin);
                    substitutions += 1;
                    (command, value) = (true, false);
                }
                b'$' => {
                    self.shell_expansion();
                    command = false;
                }
                b')' if substitutions > 0 => {
                    self.at += 1;
                    self.push(from, Token::Builtin);
                    substitutions -= 1;
                    command = false;
                }
                b'`' => {
                    self.at += 1;
                    self.push(from, Token::Builtin);
                    (command, value) = (true, false);
                }
                b'<' if self.at(b"<<<") => {
                    self.at += 3;
                    self.push(from, Token::Operator);
                }
                b'<' if self.at(b"<<") => {
                    self.at += 2;
                    self.push(from, Token::Operator);
                    // The first heredoc's body comes first, and only it is colored.
                    let start = self.shell_heredoc_start();
                    heredoc = heredoc.or(start);
                }
                b'}' => {
                    self.at += 1;
                    command = false;
                }
                b'!' if self.peek(1).is_none_or(|b| b.is_ascii_whitespace()) => {
                    self.at += 1;
                    command = true;
                }
                b'|' | b'&' | b';' | b'(' | b'{' => {
                    let run = match &self.text[from..] {
                        [b'|' | b'&', b'|' | b'&', ..] | [b';', b';', ..] => 2,
                        _ => 1,
                    };
                    self.at += run;
                    if matches!(&self.text[from..self.at], b"|" | b"&&") {
                        self.push(from, Token::Operator);
                    }
                    (command, value) = (true, false);
                }
                b'>' | b'<' => {
                    self.at += 1 + usize::from(self.peek(1) == Some(b'>') && b == b'>');
                    self.push(from, Token::Operator);
                    // A duplicated descriptor, as in `2>&1` or `>&-`, is a number rather than a background `&`.
                    if self.peek(0) == Some(b'&') {
                        self.at += 1;
                        let to = self.at;
                        while self.peek(0).is_some_and(|b| b.is_ascii_digit() || b == b'-') {
                            self.at += 1;
                        }
                        self.push(to, Token::Number);
                    }
                }
                b')' => {
                    self.at += 1;
                    command = true;
                }
                _ => {
                    while self.peek(0).is_some_and(|b| !ends_word(b) && b != b'\\') {
                        self.step();
                    }
                    let word = &self.text[from..self.at];
                    if word.is_empty() {
                        self.step();
                        continue;
                    }
                    if command
                        && !glued
                        && let Some(name) = assigned(word)
                    {
                        self.at = from + name;
                        self.push(from, Token::Defined);
                        self.at = from + word.len();
                        value = true;
                        continue;
                    }
                    let redirect = matches!(self.peek(0), Some(b'>' | b'<'));
                    let token = match word {
                        _ if redirect && word.iter().all(u8::is_ascii_digit) => Some(Token::Number),
                        _ if glued || value => None,
                        // A `case` pattern, such as `start)`, which is a word rather than a command's name.
                        _ if substitutions == 0 && self.shell_pattern() => None,
                        _ if std::mem::take(&mut defines) => Some(Token::Function),
                        _ if command && keyword(word) => {
                            defines = word == b"function";
                            awaits_in = matches!(word, b"for" | b"select" | b"case");
                            command = !matches!(
                                word,
                                b"for" | b"select" | b"case" | b"function" | b"unset"
                            );
                            self.push(from, Token::Keyword);
                            continue;
                        }
                        b"in" if std::mem::take(&mut awaits_in) => Some(Token::Keyword),
                        // A test's brackets are not a command's name.
                        b"[" | b"[[" | b"]" | b"]]" => None,
                        _ if command => Some(Token::Function),
                        [b'-', ..] => Some(Token::Number),
                        _ => None,
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                    command = false;
                }
            }
        }
        heredoc.map_or(Carried::Code, Carried::Shell)
    }

    /// Whether the word at the cursor's end closes a `case` pattern, as in `start)` or `a|b)`.
    fn shell_pattern(&mut self) -> bool {
        let rest = &self.text[self.at..];
        let end = self.look.get_or_insert_default().end.find(rest, |rest| {
            rest[0].is_ascii_whitespace() || matches!(rest[0], b'(' | b')' | b';')
        });
        end.is_some_and(|end| rest[end] == b')')
    }

    /// Reads a double-quoted string from the cursor.
    fn shell_double(&mut self, mut from: usize) -> bool {
        while let Some(b) = self.peek(0) {
            match b {
                b'\\' => self.skip_escape(),
                b'"' => {
                    self.at += 1;
                    self.push(from, Token::String);
                    return true;
                }
                b'$' if !self
                    .peek(1)
                    .is_some_and(|b| name_byte(b) || b"{(@*#?$!-".contains(&b)) =>
                {
                    self.at += 1;
                }
                b'$' | b'`' => {
                    self.push(from, Token::String);
                    match b {
                        b'$' => self.shell_expansion(),
                        _ => {
                            let start = self.at;
                            self.at += 1;
                            self.string(b"`", true);
                            self.push(start, Token::Builtin);
                        }
                    }
                    from = self.at;
                }
                _ => self.step(),
            }
        }
        self.push(from, Token::String);
        false
    }

    /// Reads an expansion at a `$`, which is a variable, a `${…}` expansion or a substitution inside a string.
    fn shell_expansion(&mut self) {
        let from = self.at;
        self.at += 1;
        match self.peek(0) {
            Some(b'{' | b'(') => {
                self.at = self.shell_closing_bracket(self.at).map_or(self.text.len(), |at| at + 1);
                self.push(from, Token::Builtin);
            }
            Some(b) if name_byte(b) || b"@*#?$!-".contains(&b) => {
                self.push(from, Token::Operator);
                let name = self.at;
                match b.is_ascii_digit() || !name_byte(b) {
                    true => self.at += 1,
                    false => {
                        while self.peek(0).is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_') {
                            self.at += 1;
                        }
                    }
                }
                self.push(name, Token::Defined);
            }
            _ => {}
        }
    }

    /// Returns where the bracket at `at` closes.
    fn shell_closing_bracket(&self, at: usize) -> Option<usize> {
        let (open, close) = if self.text[at] == b'{' { (b'{', b'}') } else { (b'(', b')') };
        let (mut depth, mut i, mut quote) = (0u32, at, None);
        while let Some(&b) = self.text.get(i) {
            match (quote, b) {
                (_, b'\\') if quote != Some(b'\'') => i += 1,
                (None, b'\'' | b'"') => quote = Some(b),
                (Some(q), b) if b == q => quote = None,
                (None, b) if b == open => depth += 1,
                (None, b) if b == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// Reads the delimiter of a heredoc after its `<<`, and returns the state that its body starts in.
    fn shell_heredoc_start(&mut self) -> Option<State> {
        let tabs = self.peek(0) == Some(b'-');
        self.at += usize::from(tabs);
        self.at += self.run(self.at, b' ');
        let from = self.at;
        let quote = self.peek(0).filter(|b| matches!(b, b'\'' | b'"'));
        self.at += usize::from(quote.is_some());
        let start = self.at;
        while self.peek(0).is_some_and(|b| !ends_word(b) && Some(b) != quote) {
            self.at += 1;
        }
        let end = self.at;
        if quote.is_some() && self.peek(0) == quote {
            self.at += 1;
        }
        self.push(from, Token::String);
        let terminator = terminator_hash(&self.text[start..end]);
        (end > start).then_some(State::Heredoc { terminator, tabs })
    }
}

/// Measures the name that `word` assigns, as in `NAME=value`, `NAME+=value` or `list[0]=value`.
fn assigned(word: &[u8]) -> Option<usize> {
    let name = word.iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
    if name == 0 || word[0].is_ascii_digit() {
        return None;
    }
    let rest = &word[name..];
    let rest = match rest.first() {
        Some(b'[') => &rest[rest.iter().position(|b| *b == b']')? + 1..],
        _ => rest,
    };
    (rest.starts_with(b"=") || rest.starts_with(b"+=")).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Shell)]

        fn a_commands_name_is_a_function_and_a_flag_is_a_constant() {
            "ls -la ~/src | grep -v x && ./run --port 80" => [
                Function("ls"), Number("-la"), Operator("|"), Function("grep"), Number("-v"), Operator("&&"),
                Function("./run"), Number("--port"),
            ],
            "echo done; fi" => [Function("echo"), Keyword("fi")],
        }

        fn keywords_are_colored_only_where_a_command_would_be() {
            r#"for f in *.md; do wc "$f"; done"# => [
                Keyword("for"), Keyword("in"), Keyword("do"), Function("wc"), String("\""), Operator("$"), Defined("f"),
                String("\""), Keyword("done"),
            ],
            "if [[ -f x ]]; then exit; fi" => [
                Keyword("if"), Number("-f"), Keyword("then"), Function("exit"), Keyword("fi"),
            ],
            "function greet {" => [Keyword("function"), Function("greet")],
        }

        fn an_assignment_names_a_property_and_leaves_the_command_after_it() {
            r#"A=1 B="two" make"# => [Defined("A"), Defined("B"), String(r#""two""#), Function("make")],
            "export PATH=$HOME/bin" => [Keyword("export"), Defined("PATH"), Operator("$"), Defined("HOME")],
            "echo A=1" => [Function("echo")],
        }

        fn expansions_inside_a_double_quoted_string_are_colored_apart_from_it() {
            r#"echo "hi $1, ${name:-you} $(whoami) \" $" 'no $x'"# => [
                Function("echo"), String("\"hi "), Operator("$"), Defined("1"), String(", "), Builtin("${name:-you}"),
                String(" "), Builtin("$(whoami)"), String(r#" \" $""#), String("'no $x'"),
            ],
        }

        fn a_substitutions_marks_are_embedded_and_its_command_is_colored() {
            "n=$(wc -l < f) # count" => [
                Defined("n"), Builtin("$("), Function("wc"), Number("-l"), Operator("<"), Builtin(")"),
                Comment("# count"),
            ],
            "echo $# a#b" => [Function("echo"), Operator("$"), Defined("#")],
        }

        fn a_redirect_colors_its_descriptors_as_numbers() {
            "run 2>&1 >> log" => [Function("run"), Number("2"), Operator(">"), Number("1"), Operator(">>")],
        }

        fn a_case_pattern_is_not_a_command() {
            "  start|go) run ;;" => [Operator("|"), Function("run")],
            "echo $(ls)" => [Function("echo"), Builtin("$("), Function("ls"), Builtin(")")],
        }

        fn a_heredoc_body_is_a_string_until_its_delimiter() {
            "cat <<-'EOF' > out" => (
                [Function("cat"), Operator("<<"), String("'EOF'"), Operator(">")],
                Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true }),
            ),
            "echo $x" => (
                [String("echo $x")],
                Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true }),
            ),
            "\tEOF" => [String("\tEOF")],
            "cat <<-EOF" => (
                [Function("cat"), Operator("<<"), String("EOF")],
                Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true }),
            ),
            "EOFS" => ([String("EOFS")], Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true })),
        }

        fn the_body_of_a_dash_heredoc_ends_at_its_delimiter_after_tabs_but_not_after_spaces() {
            "cat <<-EOF" => (
                [Function("cat"), Operator("<<"), String("EOF")],
                Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true }),
            ),
            "\t\tEOF" => [String("\t\tEOF")],
            "cat <<-EOF" => (
                [Function("cat"), Operator("<<"), String("EOF")],
                Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true }),
            ),
            "  EOF" => ([String("  EOF")], Shell(State::Heredoc { terminator: terminator_hash(b"EOF"), tabs: true })),
        }

        fn a_quoted_string_spans_lines() {
            "msg=\"one" => ([Defined("msg"), String("\"one")], Shell(State::Quoted { quote: b'"' })),
            "two\" x" => [String("two\"")],
        }

        fn a_line_ending_in_a_backslash_continues_its_commands_arguments() {
            r"docker run \" => ([Function("docker")], Shell(State::Continued)),
            "  --rm image" => [Number("--rm")],
        }
    }
}
