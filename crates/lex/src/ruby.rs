use crate::{
    Carried, Fraction, Lexer, Token, WHITESPACE, closing_bracket, name_start, terminator_hash,
};

/// The state that a line of Ruby carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A `=begin` comment.
    Block,
    /// A string closed by `quote`.
    Quoted { quote: u8 },
    /// A heredoc body.
    Heredoc { terminator: u64, indented: bool },
    /// A percent literal such as `%w[`.
    Percent { open: u8, close: u8, depth: u8 },
}

/// The bracket that closes a percent literal opened by `open`.
fn closing(open: u8) -> Option<u8> {
    closing_bracket(open).or_else(|| matches!(open, b'|' | b'!' | b'/' | b'^').then_some(open))
}

impl Lexer<'_> {
    pub(crate) fn ruby(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::Ruby(State::Block) => return self.ruby_block(),
            Carried::Ruby(State::Heredoc { terminator, indented }) => {
                let indent = if indented { WHITESPACE } else { b"" };
                return match self.heredoc_closes(terminator, indent) {
                    true => Carried::Code,
                    false => carried,
                };
            }
            Carried::Ruby(State::Percent { open, close, depth }) => {
                let left = self.ruby_percent_body(open, close, depth);
                self.push(0, Token::String);
                if let Some(state) = left {
                    return Carried::Ruby(state);
                }
            }
            Carried::Ruby(State::Quoted { quote }) => {
                let closed = self.ruby_quoted(quote);
                self.push(0, Token::String);
                if !closed {
                    return carried;
                }
            }
            _ if self.text.starts_with(b"=begin") && self.ruby_ends_word(6) => {
                self.color_rest(0, Token::Comment);
                return Carried::Ruby(State::Block);
            }
            _ => {}
        }
        self.ruby_code()
    }

    /// Whether the line has nothing or a space at byte `at`.
    fn ruby_ends_word(&self, at: usize) -> bool {
        self.text.get(at).is_none_or(u8::is_ascii_whitespace)
    }

    fn ruby_block(&mut self) -> Carried {
        self.color_rest(0, Token::Comment);
        if self.text.starts_with(b"=end") && self.ruby_ends_word(4) {
            Carried::Code
        } else {
            Carried::Ruby(State::Block)
        }
    }

    /// Reads a string closed by `quote` and returns whether it closed.
    ///
    /// Inside a double quote or backtick, a quote within `#{...}` does not close the string.
    fn ruby_quoted(&mut self, quote: u8) -> bool {
        if quote == b'\'' {
            return self.string(b"'", true);
        }
        let mut depth = 0u32;
        while let Some(b) = self.peek(0) {
            match b {
                b'\\' => self.skip_escape(),
                b'#' if depth == 0 && self.peek(1) == Some(b'{') => {
                    depth = 1;
                    self.at += 2;
                }
                b'{' if depth > 0 => {
                    depth += 1;
                    self.at += 1;
                }
                b'}' if depth > 0 => {
                    depth -= 1;
                    self.at += 1;
                }
                _ if b == quote && depth == 0 => {
                    self.at += 1;
                    return true;
                }
                _ => self.step(),
            }
        }
        false
    }

    /// Reads a heredoc's opener and gives the state of its body.
    ///
    /// A plain `<<` opens one only before a capital or a quote, so that `x <<y` and `class <<self` stay operators.
    fn ruby_heredoc_opener(&mut self) -> Option<State> {
        let mut at = self.at + 2;
        let indented = matches!(self.text.get(at), Some(b'~' | b'-'));
        at += usize::from(indented);
        let quote = self.text.get(at).copied().filter(|b| matches!(b, b'\'' | b'"' | b'`'));
        at += usize::from(quote.is_some());
        let first = *self.text.get(at)?;
        let opens = first.is_ascii_uppercase()
            || ((indented || quote.is_some()) && (first.is_ascii_alphabetic() || first == b'_'));
        if !opens {
            return None;
        }
        let start = at;
        while self.text.get(at).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
            at += 1;
        }
        let terminator = terminator_hash(&self.text[start..at]);
        if let Some(quote) = quote {
            if self.text.get(at) != Some(&quote) {
                return None;
            }
            at += 1;
        }
        self.at = at;
        Some(State::Heredoc { terminator, indented })
    }

    /// Reads the opener of a percent literal such as `%w[` from the `%` at the cursor, returning its brackets.
    fn ruby_percent_opener(&mut self) -> Option<(u8, u8)> {
        let mut at = self.at + 1;
        if self.text.get(at).is_some_and(|b| b"wWiIqQrsx".contains(b)) {
            at += 1;
        }
        let open = self.text.get(at).copied()?;
        let close = closing(open)?;
        self.at = at + 1;
        Some((open, close))
    }

    /// Reads a percent literal's body to its `close`, returning the state that carries it on if the line ends first.
    fn ruby_percent_body(&mut self, open: u8, close: u8, mut depth: u8) -> Option<State> {
        while let Some(b) = self.peek(0) {
            if b == b'\\' {
                self.skip_escape();
                continue;
            }
            self.step();
            if b == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return None;
                }
            } else if b == open {
                depth = depth.saturating_add(1);
            }
        }
        Some(State::Percent { open, close, depth })
    }

    /// Reads a regular expression from the `/` at the cursor.
    fn ruby_regex(&mut self) {
        self.at += 1;
        if self.string(b"/", true) {
            while self.peek(0).is_some_and(|b| b.is_ascii_alphabetic()) {
                self.at += 1;
            }
        }
    }

    fn ruby_code(&mut self) -> Carried {
        // Whether a value may begin at the cursor, so that a `/` or `%` there opens a literal rather than dividing.
        let mut value = true;
        // Whether the last word was `def`, so that the next name is the defined method.
        let mut def = false;
        let mut heredoc = None;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            if matches!(b, b' ' | b'\t' | b'\r') {
                self.at += 1;
                continue;
            }
            let after_def = std::mem::replace(&mut def, false);
            let may_open = std::mem::replace(&mut value, false);
            match b {
                b'#' => {
                    self.color_rest(from, Token::Comment);
                }
                b'"' | b'\'' | b'`' => {
                    self.at += 1;
                    let closed = self.ruby_quoted(b);
                    self.push(from, Token::String);
                    if !closed {
                        return Carried::Ruby(State::Quoted { quote: b });
                    }
                }
                b'0'..=b'9' => {
                    self.number_with(b"", Fraction::BeforeDigit, false);
                    self.push(from, Token::Number);
                }
                // An instance or a class variable is a defined name, and a global is plain.
                b'@' | b'$' => {
                    self.at += 1;
                    if b == b'@' && self.peek(0) == Some(b'@') {
                        self.at += 1;
                    }
                    let name = self.at;
                    self.word();
                    if b == b'@' && self.at > name {
                        self.push(from, Token::Defined);
                    }
                }
                b':' => self.ruby_colon(from, &mut value),
                b'<' if self.peek(1) == Some(b'<') => match self.ruby_heredoc_opener() {
                    Some(state) => {
                        self.push(from, Token::String);
                        heredoc = heredoc.or(Some(state));
                    }
                    None => {
                        self.at += 2;
                        value = true;
                    }
                },
                b'/' if may_open => {
                    self.ruby_regex();
                    self.push(from, Token::String);
                }
                b'%' if may_open => match self.ruby_percent_opener() {
                    Some((open, close)) => {
                        let left = self.ruby_percent_body(open, close, 1);
                        self.push(from, Token::String);
                        if let Some(state) = left {
                            return Carried::Ruby(state);
                        }
                    }
                    None => {
                        self.step();
                        value = true;
                    }
                },
                b if name_start(b) => (def, value) = self.ruby_word(from, after_def),
                _ => {
                    self.step();
                    value = !matches!(b, b')' | b']' | b'}');
                    // The `.` of `def self.name` keeps the name that follows it defined.
                    def = after_def && b == b'.';
                }
            }
        }
        match heredoc {
            Some(state) => Carried::Ruby(state),
            None => Carried::Code,
        }
    }

    /// Reads a `:`.
    fn ruby_colon(&mut self, from: usize, value: &mut bool) {
        match self.peek(1) {
            Some(b':') => {
                self.at += 2;
                *value = true;
            }
            Some(quote @ (b'"' | b'\'')) => {
                self.at += 2;
                // A quoted symbol left open ends with its line.
                self.ruby_quoted(quote);
                self.push(from, Token::String);
            }
            Some(b) if name_start(b) => {
                self.at += 1;
                self.word();
                if self.peek(0).is_some_and(|b| b == b'?' || b == b'!') {
                    self.at += 1;
                }
                self.push(from, Token::String);
            }
            _ => {
                self.at += 1;
                *value = true;
            }
        }
    }

    /// Colors the word at `from`, returning whether the next name is a defined method and whether a value may follow.
    fn ruby_word(&mut self, from: usize, after_def: bool) -> (bool, bool) {
        self.word();
        let mark = self.peek(0).filter(|b| matches!(b, b'?' | b'!'));
        if mark.is_some() && !matches!(self.peek(1), Some(b'=' | b':')) {
            self.at += 1;
        }
        let word = &self.text[from..self.at];
        let after_dot = from > 0
            && self.text.get(from - 1) == Some(&b'.')
            && (from < 2 || self.text.get(from - 2) != Some(&b'.'));
        if !after_dot && self.peek(0) == Some(b':') && self.peek(1) != Some(b':') {
            // A label such as `key:` in a hash or a call's arguments.
            self.at += 1;
            self.push(from, Token::String);
            return (false, true);
        }
        if after_def {
            if word == b"self" {
                self.push(from, Token::Builtin);
                return (true, false);
            }
            self.push(from, Token::Function);
            return (false, false);
        }
        let calls = self.peek(0) == Some(b'(');
        if after_dot {
            if calls {
                self.push(from, Token::Function);
            }
            return (false, false);
        }
        let token = match word {
            b"alias" | b"and" | b"begin" | b"break" | b"case" | b"class" | b"def" | b"defined?"
            | b"do" | b"else" | b"elsif" | b"end" | b"ensure" | b"for" | b"if" | b"in"
            | b"module" | b"next" | b"not" | b"or" | b"redo" | b"rescue" | b"retry" | b"return"
            | b"then" | b"undef" | b"unless" | b"until" | b"when" | b"while" | b"yield"
            | b"private" | b"protected" | b"public" => Token::Keyword,
            b"self" | b"super" => Token::Builtin,
            b"true" | b"false" | b"nil" | b"__FILE__" | b"__LINE__" | b"__ENCODING__" => {
                Token::Keyword
            }
            b"require" | b"require_relative" | b"include" | b"extend" | b"attr_reader"
            | b"attr_writer" | b"attr_accessor" => Token::Function,
            _ if word.first().is_some_and(u8::is_ascii_uppercase) => Token::Type,
            _ if calls => Token::Function,
            _ => return (false, false),
        };
        self.push(from, token);
        let value = (token == Token::Keyword && word != b"end") || word == b"super";
        (word == b"def", value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;
    use crate::{Carried, Lang, line};

    #[test]
    fn an_empty_line_keeps_its_state() {
        assert_eq!(line(Lang::Ruby, Carried::Code, ""), (Vec::new(), Carried::Code));
        let quoted = Carried::Ruby(State::Quoted { quote: b'`' });
        assert_eq!(line(Lang::Ruby, quoted, ""), (Vec::new(), quoted));
        let block = Carried::Ruby(State::Block);
        assert_eq!(line(Lang::Ruby, block, ""), (Vec::new(), block));
    }

    cases! {
        #![lang(Ruby)]

        fn each_kind_of_token_is_colored_as_it_is_spelled() {
            "def self.load(path) = File.read(path, 1_024) if @ready && $debug # go" => [
                Keyword("def"), Builtin("self"), Function("load"), Type("File"), Function("read"), Number("1_024"),
                Keyword("if"), Defined("@ready"), Comment("# go"),
            ],
            r#"x = [true, nil, 'a\'b', "n #{h["k"]} é", @@count]"# => [
                Keyword("true"), Keyword("nil"), String(r"'a\'b'"), String(r#""n #{h["k"]} é""#), Defined("@@count"),
            ],
            "return unless defined?(x)" => [Keyword("return"), Keyword("unless"), Keyword("defined?")],
        }

        fn numbers_end_before_a_method_call_or_a_range() {
            "3.times; 1..9; 0x1F; 1.5e-3; 0b1010; 2r" => [
                Number("3"), Number("1"), Number("9"), Number("0x1F"), Number("1.5e-3"), Number("0b1010"), Number("2r"),
            ],
        }

        fn a_symbol_is_a_string_but_a_ternary_and_a_scope_are_not() {
            r#"go(:ready?, :"a b", key: 1)"# => [
                Function("go"), String(":ready?"), String(r#":"a b""#), String("key:"), Number("1"),
            ],
            "a ? b : c" => [],
            "x.empty? ? 0 : 1" => [Number("0"), Number("1")],
            "a::B::C" => [Type("B"), Type("C")],
        }

        fn a_regex_and_a_percent_literal_open_only_where_a_value_may_begin() {
            r"when /a\/b/i then" => [Keyword("when"), String(r"/a\/b/i"), Keyword("then")],
            "x = a / b / 2" => [Number("2")],
            "w = %w[a [b] c] % 3" => [String("%w[a [b] c]"), Number("3")],
            "n = count % 2" => [Number("2")],
        }

        fn a_percent_literal_spans_lines_until_its_brackets_close() {
            "files = %W[" => (
                [String("%W[")],
                Ruby(State::Percent { open: b'[', close: b']', depth: 1 }),
            ),
            "  #{A_FILE} [b" => (
                [String("  #{A_FILE} [b")],
                Ruby(State::Percent { open: b'[', close: b']', depth: 2 }),
            ),
            "  c]" => (
                [String("  c]")],
                Ruby(State::Percent { open: b'[', close: b']', depth: 1 }),
            ),
            "].freeze # done" => [String("]"), Comment("# done")],
            "r = %r{open" => (
                [String("%r{open")],
                Ruby(State::Percent { open: b'{', close: b'}', depth: 1 }),
            ),
            "}.source" => [String("}")],
        }

        fn a_squiggly_heredoc_ends_at_its_indented_terminator() {
            "  text = <<~EOS.strip + tail(1)" => (
                [String("<<~EOS"), Function("tail"), Number("1")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"EOS"), indented: true }),
            ),
            (Code, "  text = <<~EOS.strip + tail(1)") => (
                [String("<<~EOS"), Function("tail"), Number("1")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"EOS"), indented: true }),
            ),
            "    def # not code" => (
                [String("    def # not code")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"EOS"), indented: true }),
            ),
            "    EOSX" => (
                [String("    EOSX")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"EOS"), indented: true }),
            ),
            "  EOS" => [String("  EOS")],
        }

        fn a_plain_heredoc_ends_only_at_a_terminator_in_the_first_column() {
            "sql = <<SQL" => (
                [String("<<SQL")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"SQL"), indented: false }),
            ),
            "  SQL" => (
                [String("  SQL")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"SQL"), indented: false }),
            ),
            "SQL" => [String("SQL")],
            "body = <<-'END'" => (
                [String("<<-'END'")],
                Ruby(State::Heredoc { terminator: terminator_hash(b"END"), indented: true }),
            ),
            "    END" => [String("    END")],
            "class <<self" => [Keyword("class"), Builtin("self")],
            "list << item" => [],
        }

        fn a_begin_comment_is_carried_until_its_end_line() {
            "=begin" => ([Comment("=begin")], Ruby(State::Block)),
            "def x \"open" => ([Comment("def x \"open")], Ruby(State::Block)),
            " =end" => ([Comment(" =end")], Ruby(State::Block)),
            "=ending" => ([Comment("=ending")], Ruby(State::Block)),
            "=end" => [Comment("=end")],
            "  =begin" => [Keyword("begin")],
        }

        fn a_string_spans_lines_until_its_own_quote() {
            "s = \"first 'line" => ([String("\"first 'line")], Ruby(State::Quoted { quote: b'"' })),
            "it's still open" => ([String("it's still open")], Ruby(State::Quoted { quote: b'"' })),
            "last\" + :done" => [String("last\""), String(":done")],
            "x = \"a #{b" => ([String("\"a #{b")], Ruby(State::Quoted { quote: b'"' })),
            "last\" + :done" => [String("last\""), String(":done")],
            "'single" => ([String("'single")], Ruby(State::Quoted { quote: b'\'' })),
        }

        fn unterminated_constructs_end_with_their_line_or_carry_only_a_string() {
            "x = :\"open" => [String(":\"open")],
            "x = /open" => [String("/open")],
            "x = \"a #{b" => ([String("\"a #{b")], Ruby(State::Quoted { quote: b'"' })),
            (Code, r"x = 'a\") => ([String(r"'a\")], Ruby(State::Quoted { quote: b'\'' })),
            (Code, "@ $ : % / <<") => [String("/ <<")],
        }

        fn non_ascii_names_and_text_are_whole_runs() {
            r#"ünit = größe("€") # ✓"# => [Function("größe"), String(r#""€""#), Comment("# ✓")],
        }
    }
}
