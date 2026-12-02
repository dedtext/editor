use crate::{
    After, Carried, Fraction, Lexer, Token, WHITESPACE, closing_bracket, name_byte, terminator_hash,
};

/// The state that a line of Perl carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A block of POD.
    Pod,
    /// The data after `__END__` or `__DATA__`.
    Data,
    /// A string, quote-like operator or regular expression closed by `close`.
    ///
    /// If `open` differs from `close`, they are brackets that nest to `depth`. `parts` counts the delimited parts that
    /// come after this one, such as the replacement of `s/a/b/`. If `flags` is true, letters may follow the last part,
    /// as they follow a regular expression.
    Quoted { open: u8, close: u8, depth: u8, parts: u8, flags: bool },
    /// A heredoc body.
    Heredoc { terminator: u64, indented: bool },
}

/// The bracket that closes a delimiter opened by `open`.
///
/// It is none for a byte that cannot open a quote-like operator. These bytes are:
///
/// - a closing bracket;
/// - a `=`, as in the hash key `s => 1`;
/// - a `,` or `;`, which may end a word such as `y`.
fn closing(open: u8) -> Option<u8> {
    let other = !matches!(open, b')' | b']' | b'}' | b'>' | b'=' | b',' | b';');
    closing_bracket(open).or_else(|| (other && open.is_ascii_punctuation()).then_some(open))
}

impl Lexer<'_> {
    pub(crate) fn perl(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::Perl(State::Data) => {
                self.color_rest(0, Token::Comment);
                return carried;
            }
            Carried::Perl(State::Pod) => {
                self.color_rest(0, Token::Docstring);
                return if self.text.starts_with(b"=cut") { Carried::Code } else { carried };
            }
            Carried::Perl(State::Heredoc { terminator, indented }) => {
                let indent = if indented { WHITESPACE } else { b"" };
                return match self.heredoc_closes(terminator, indent) {
                    true => Carried::Code,
                    false => carried,
                };
            }
            Carried::Perl(State::Quoted { open, close, depth, parts, flags }) => {
                let left = self.perl_quoted(open, close, depth, parts, flags);
                self.push(0, Token::String);
                if let Some(state) = left {
                    return Carried::Perl(state);
                }
            }
            _ => {
                // POD starts with a command such as `=head1` or `=pod` at the start of a line.
                if let [b'=', b'a'..=b'z' | b'A'..=b'Z', ..] = self.text {
                    self.color_rest(0, Token::Docstring);
                    let cut = self.text.starts_with(b"=cut");
                    return if cut { Carried::Code } else { Carried::Perl(State::Pod) };
                }
                if matches!(self.text.trim_ascii_end(), b"__END__" | b"__DATA__") {
                    self.color_rest(0, Token::Keyword);
                    return Carried::Perl(State::Data);
                }
            }
        }
        self.perl_code()
    }

    fn perl_code(&mut self) -> Carried {
        // Whether a value may begin at the cursor, so that a `/` there opens a pattern rather than dividing, a `%` names
        // a hash and a `<<` opens a heredoc.
        let mut value = true;
        // What the last word makes of the next name, such as a subroutine after `sub` or a package after `use`.
        let mut after = After::Nothing;
        let mut heredoc = None;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            if b.is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            let was = std::mem::replace(&mut after, After::Nothing);
            let may_open = std::mem::replace(&mut value, false);
            match b {
                b'#' => {
                    self.color_rest(from, Token::Comment);
                }
                b'"' | b'\'' | b'`' => {
                    self.at += 1;
                    let left = self.perl_quoted(b, b, 1, 0, false);
                    self.push(from, Token::String);
                    if let Some(state) = left {
                        return Carried::Perl(state);
                    }
                }
                b'0'..=b'9' => {
                    self.number_with(b"", Fraction::BeforeDigit, false);
                    self.push(from, Token::Number);
                }
                // A fraction such as `.5`, which the second dot of a range such as `1..10` never starts.
                b'.' if self.peek(1).is_some_and(|b| b.is_ascii_digit())
                    && self.text[..from].last() != Some(&b'.') =>
                {
                    self.number_with(b"", Fraction::BeforeDigit, false);
                    self.push(from, Token::Number);
                }
                b'$' | b'@' => self.perl_variable(),
                b'%' | b'&' | b'*' if may_open && self.perl_sigil_follows() => self.perl_variable(),
                b'/' if may_open => {
                    self.at += 1;
                    let left = self.perl_quoted(b'/', b'/', 1, 0, true);
                    self.push(from, Token::String);
                    if let Some(state) = left {
                        return Carried::Perl(state);
                    }
                }
                // A division, read with the rest of `//`, `/=` or `//=` so that its second `/` opens no pattern.
                b'/' => {
                    self.at += 1;
                    while matches!(self.peek(0), Some(b'/' | b'=')) {
                        self.at += 1;
                    }
                    value = true;
                }
                b'<' if may_open && self.peek(1) == Some(b'<') => match self.perl_heredoc() {
                    Some(state) => {
                        self.push(from, Token::String);
                        heredoc = heredoc.or(Some(state));
                    }
                    None => {
                        self.at += 2;
                        value = true;
                    }
                },
                b'-' if self.peek(1) == Some(b'>') => {
                    self.at += 2;
                    after = After::Function;
                    value = true;
                }
                b':' if self.peek(1) == Some(b':') => {
                    self.at += 2;
                }
                b if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 => {
                    match self.perl_word(from, was) {
                        Role::Quote { parts, flags } => {
                            let open = self.text[self.at];
                            let close = closing(open).unwrap_or(open);
                            self.at += 1;
                            let left = self.perl_quoted(open, close, 1, parts, flags);
                            self.push(from, Token::String);
                            if let Some(state) = left {
                                return Carried::Perl(state);
                            }
                        }
                        Role::Read { next, opens } => (after, value) = (next, opens),
                    }
                }
                _ => {
                    self.step();
                    value = !matches!(b, b')' | b']' | b'}');
                }
            }
        }
        match heredoc {
            Some(state) => Carried::Perl(state),
            None => Carried::Code,
        }
    }

    /// Whether a name, a `$`, a `{` or a `:` follows the cursor's sigil, so that `%h`, `&f` and `*STDOUT` are names.
    fn perl_sigil_follows(&self) -> bool {
        self.peek(1).is_some_and(|b| b.is_ascii_alphabetic() || b"_${:^".contains(&b))
    }

    /// Reads a variable from its sigil at the cursor.
    ///
    /// A `$#` reads the last index of the array after it. Sigils may stack, as in `$$ref` or `@$list`, and a `{` after
    /// them is left to read as code.
    fn perl_variable(&mut self) {
        let from = self.at;
        let sigil = self.text[from];
        self.at += 1;
        if sigil == b'$' && self.peek(0) == Some(b'#') && self.peek(1) != Some(b' ') {
            self.at += 1;
        }
        while self.peek(0) == Some(b'$') && self.peek(1).is_some_and(|b| b == b'$' || name_byte(b))
        {
            self.at += 1;
        }
        let name = self.at;
        match self.peek(0) {
            Some(b'^') if self.peek(1).is_some_and(|b| b.is_ascii_uppercase()) => self.at += 2,
            Some(b) if b.is_ascii_digit() => {
                while self.peek(0).is_some_and(|b| b.is_ascii_digit()) {
                    self.at += 1;
                }
            }
            Some(b) if b.is_ascii_alphabetic() || b == b'_' || b == b':' || b >= 0x80 => {
                self.perl_qualified();
            }
            // A punctuation variable, such as `$@`, `$!` or `$/`. It holds a quote too, as `$"` and `$'` do.
            Some(b) if sigil == b'$' && b.is_ascii_punctuation() && b != b'{' => self.at += 1,
            _ => {}
        }
        let special = match &self.text[name..self.at] {
            b"" => false,
            b"ENV" | b"ARGV" | b"INC" | b"ARGVOUT" | b"SIG" | b"STDIN" | b"STDOUT" | b"STDERR"
            | b"_" | b"a" | b"b" => true,
            [b'^', ..] => true,
            [first, ..] => (!name_byte(*first) && *first != b':') || first.is_ascii_digit(),
        };
        if special {
            self.push(from, Token::Builtin);
        } else if sigil == b'&' {
            self.push(from, Token::Function);
        }
    }

    /// Reads a name that may be qualified by its package.
    fn perl_qualified(&mut self) {
        loop {
            while self.peek(0).is_some_and(name_byte) {
                self.step();
            }
            let more = self.at(b"::") && self.peek(2).is_some_and(|b| name_byte(b) || b == b':');
            if !more {
                break;
            }
            self.at += 2;
        }
        if self.at(b"::") {
            self.at += 2;
        }
    }

    /// Reads and colors the word at `from`.
    fn perl_word(&mut self, from: usize, was: After) -> Role {
        self.perl_qualified();
        let word = &self.text[from..self.at];
        let rest = self.text[self.at..].trim_ascii_start();
        let calls = rest.first() == Some(&b'(');
        // A word before `=>` is a string, as a hash key is, even where Perl reserves it.
        if rest.starts_with(b"=>") {
            self.push(from, Token::String);
            return Role::Read { next: After::Nothing, opens: true };
        }
        match was {
            After::Function => {
                self.push(from, Token::Function);
                return Role::Read { next: After::Nothing, opens: false };
            }
            After::Module => {
                // A pragma such as `strict` or a version such as `5.036` is no package, but colors as one all the same.
                self.push(from, Token::Module);
                return Role::Read { next: After::Nothing, opens: true };
            }
            _ => {}
        }
        // A quote-like operator, which its delimiter must follow at once so that `y => 1` and `$h{s}` stay words.
        let quote = match word {
            b"q" | b"qq" | b"qw" | b"qx" => Some((0, false)),
            b"m" | b"qr" => Some((0, true)),
            b"s" | b"tr" | b"y" => Some((1, true)),
            _ => None,
        };
        if let Some((parts, flags)) = quote
            && self.peek(0).and_then(closing).is_some()
        {
            return Role::Quote { parts, flags };
        }
        let (token, next, opens) = match word {
            b"sub" | b"method" => (Token::Keyword, After::Function, false),
            b"package" | b"use" | b"no" | b"require" | b"class" => {
                (Token::Keyword, After::Module, false)
            }
            b"my" | b"our" | b"local" | b"state" | b"field" | b"return" | b"if" | b"elsif"
            | b"else" | b"unless" | b"while" | b"until" | b"for" | b"foreach" | b"do" | b"last"
            | b"next" | b"redo" | b"goto" | b"continue" | b"and" | b"or" | b"not" | b"xor"
            | b"eq" | b"ne" | b"lt" | b"gt" | b"le" | b"ge" | b"cmp" | b"isa" | b"x" | b"eval"
            | b"try" | b"catch" | b"finally" | b"defer" | b"BEGIN" | b"END" | b"INIT"
            | b"CHECK" | b"UNITCHECK" => (Token::Keyword, After::Nothing, true),
            b"undef" => (Token::Keyword, After::Nothing, false),
            b"__PACKAGE__" | b"__FILE__" | b"__LINE__" | b"__SUB__" | b"STDIN" | b"STDOUT"
            | b"STDERR" | b"ARGV" | b"wantarray" => (Token::Builtin, After::Nothing, false),
            _ if builtin(word) => (Token::Builtin, After::Nothing, true),
            _ if calls => (Token::Function, After::Nothing, false),
            // A class whose method is called, as in `Foo::Bar->new`.
            _ if rest.starts_with(b"->") && word.first().is_some_and(u8::is_ascii_uppercase) => {
                (Token::Type, After::Nothing, false)
            }
            _ => return Role::Read { next: After::Nothing, opens: false },
        };
        self.push(from, token);
        Role::Read { next, opens }
    }

    /// Reads a string, quote-like operator or regular expression through its last part and flags.
    ///
    /// The cursor starts past its opening delimiter. It returns the state for the next line where the text runs on.
    ///
    /// A bracketed first part is followed by a second part in brackets of its own, as in `s{a}{b}`. Where the
    /// delimiter is not a bracket, one delimiter both closes a part and opens the next, as in `s/a/b/`.
    fn perl_quoted(
        &mut self,
        mut open: u8,
        mut close: u8,
        mut depth: u8,
        mut parts: u8,
        flags: bool,
    ) -> Option<State> {
        loop {
            loop {
                let Some(b) = self.peek(0) else {
                    return Some(State::Quoted { open, close, depth, parts, flags });
                };
                if b == b'\\' {
                    self.skip_escape();
                    continue;
                }
                self.step();
                if b == close {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                } else if b == open {
                    depth = depth.saturating_add(1);
                }
            }
            if parts == 0 {
                break;
            }
            parts -= 1;
            depth = 1;
            if open != close {
                self.skip_blanks();
                let Some((next, end)) = self.peek(0).and_then(|b| Some((b, closing(b)?))) else {
                    break;
                };
                (open, close) = (next, end);
                self.at += 1;
            }
        }
        if flags {
            while self.peek(0).is_some_and(|b| b.is_ascii_alphabetic()) {
                self.at += 1;
            }
        }
        None
    }

    /// Reads a heredoc's opener and gives the state of its body.
    ///
    /// A bare `<<` opens one only before a name, so that `<< 2` shifts. A `~` lets the terminator be indented, and a
    /// quoted terminator may follow spaces.
    fn perl_heredoc(&mut self) -> Option<State> {
        let mut at = self.at + 2;
        let indented = self.text.get(at) == Some(&b'~');
        at += usize::from(indented);
        let spaces = self.text[at..].iter().take_while(|b| **b == b' ').count();
        let quote =
            self.text.get(at + spaces).copied().filter(|b| matches!(b, b'\'' | b'"' | b'`'));
        let (start, end) = match quote {
            Some(quote) => {
                let start = at + spaces + 1;
                let len = self.text[start..].iter().position(|b| *b == quote)?;
                (start, start + len)
            }
            None => {
                let first = *self.text.get(at)?;
                if !(first.is_ascii_alphabetic() || first == b'_') {
                    return None;
                }
                let len = self.text[at..].iter().take_while(|b| name_byte(**b)).count();
                (at, at + len)
            }
        };
        self.at = end + usize::from(quote.is_some());
        Some(State::Heredoc { terminator: terminator_hash(&self.text[start..end]), indented })
    }
}

/// The role of a word.
enum Role {
    /// A quote-like operator whose delimiter is at the cursor.
    Quote { parts: u8, flags: bool },
    /// Any other word.
    Read { next: After, opens: bool },
}

/// Whether `word` is a function that Perl defines.
fn builtin(word: &[u8]) -> bool {
    words! {word;
        b"print" b"printf" b"say" b"open" b"close" b"binmode" b"die" b"warn" b"exit" b"push" b"pop" b"shift" b"unshift"
        b"splice" b"join" b"split" b"map" b"grep" b"sort" b"reverse" b"keys" b"values" b"each" b"exists" b"delete"
        b"defined" b"ref" b"bless" b"scalar" b"sprintf" b"length" b"substr" b"index" b"rindex" b"lc" b"uc" b"lcfirst"
        b"ucfirst" b"chomp" b"chop" b"chr" b"ord" b"abs" b"int" b"sqrt" b"hex" b"oct" b"rand" b"time" b"localtime"
        b"gmtime" b"sleep" b"system" b"exec" b"fork" b"wait" b"waitpid" b"kill" b"eof" b"read" b"readline" b"seek"
        b"tell" b"opendir" b"readdir" b"closedir" b"mkdir" b"rmdir" b"unlink" b"rename" b"chdir" b"chmod" b"chown"
        b"stat" b"lstat" b"glob" b"pack" b"unpack" b"caller" b"select" b"pos" b"quotemeta" b"lock" b"tie" b"untie"
        b"utime" b"symlink" b"link" b"readlink" b"sysopen" b"sysread" b"syswrite" b"wantarray"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Perl)]

        fn keywords_builtins_and_called_names_are_colored_but_not_plain_variables() {
            "my $x = shift; return undef unless defined $x;" => [
                Keyword("my"), Builtin("shift"), Keyword("return"), Keyword("undef"), Keyword("unless"),
                Builtin("defined"),
            ],
            "$total = add($x, 2) * 1_000;" => [Function("add"), Number("2"), Number("1_000")],
            "foreach my $i (1..10) {" => [Keyword("foreach"), Keyword("my"), Number("1"), Number("10")],
        }

        fn special_variables_are_builtins() {
            "print $_ for @ARGV; $ENV{HOME}; $1; $@; $0; $^W; @_;" => [
                Builtin("print"), Builtin("$_"), Keyword("for"), Builtin("@ARGV"), Builtin("$ENV"), Builtin("$1"),
                Builtin("$@"), Builtin("$0"), Builtin("$^W"), Builtin("@_"),
            ],
            "my $s = $\"; # c" => [Keyword("my"), Builtin("$\""), Comment("# c")],
            "$#list; $#{$r}; $$ref; @$list;" => [],
        }

        fn a_sub_a_package_and_a_method_name_their_names() {
            "sub new {" => [Keyword("sub"), Function("new")],
            "package Foo::Bar;" => [Keyword("package"), Module("Foo::Bar")],
            "use List::Util qw(max);" => [Keyword("use"), Module("List::Util"), String("qw(max)")],
            "my $o = Foo::Bar->new(name => 'x');" => [
                Keyword("my"), Type("Foo::Bar"), Function("new"), String("name"), String("'x'"),
            ],
            "$self->{items}; $self->count;" => [Function("count")],
            "&helper($x);" => [Function("&helper")],
        }

        fn a_word_before_a_fat_comma_or_inside_a_subscript_is_no_quote() {
            "(s => 1, y => 2, if => 3)" => [
                String("s"), Number("1"), String("y"), Number("2"), String("if"), Number("3"),
            ],
            "$h{s} + $h{y};" => [],
        }

        fn patterns_and_quote_like_operators_are_strings_with_their_flags() {
            r"if ($line =~ /^#\s+(\w+)/i) {" => [Keyword("if"), String(r"/^#\s+(\w+)/i")],
            "$s =~ s/a/b/g;" => [String("s/a/b/g")],
            "$s =~ s{a}{b}gr;" => [String("s{a}{b}gr")],
            "$s =~ tr/a-z/A-Z/;" => [String("tr/a-z/A-Z/")],
            "my @w = split /,/, $text;" => [Keyword("my"), Builtin("split"), String("/,/")],
            "my $r = $a / $b / 2;" => [Keyword("my"), Builtin("$a"), Builtin("$b"), Number("2")],
            "my %h = %$ref; $x % 2;" => [Keyword("my"), Number("2")],
            "q{a {nested} b} . qq#hash#;" => [String("q{a {nested} b}"), String("qq#hash#")],
        }

        fn a_string_and_a_pattern_carry_across_lines() {
            "my $sql = \"SELECT *" => (
                [Keyword("my"), String("\"SELECT *")],
                Perl(State::Quoted { open: b'"', close: b'"', depth: 1, parts: 0, flags: false }),
            ),
            "  FROM t\";" => [String("  FROM t\"")],
            "$x =~ s{" => (
                [String("s{")],
                Perl(State::Quoted { open: b'{', close: b'}', depth: 1, parts: 1, flags: true }),
            ),
            "  a }{b}x;" => [String("  a }{b}x")],
        }

        fn a_heredoc_body_is_a_string_through_its_terminator() {
            r#"print <<"EOT";"# => (
                [Builtin("print"), String(r#"<<"EOT""#)],
                Perl(State::Heredoc { terminator: terminator_hash(b"EOT"), indented: false }),
            ),
            "Hi $name" => (
                [String("Hi $name")],
                Perl(State::Heredoc { terminator: terminator_hash(b"EOT"), indented: false }),
            ),
            "EOT" => [String("EOT")],
            "my $t = <<~EOT;" => (
                [Keyword("my"), String("<<~EOT")],
                Perl(State::Heredoc { terminator: terminator_hash(b"EOT"), indented: true }),
            ),
            "    EOT" => [String("    EOT")],
            "my $n = 1 << 2;" => [Keyword("my"), Number("1"), Number("2")],
        }

        fn pod_is_a_doc_and_the_data_section_a_comment() {
            "=head1 NAME" => ([Docstring("=head1 NAME")], Perl(State::Pod)),
            "my $x;" => ([Docstring("my $x;")], Perl(State::Pod)),
            "=cut" => [Docstring("=cut")],
            "__END__" => ([Keyword("__END__")], Perl(State::Data)),
            "sub x {" => ([Comment("sub x {")], Perl(State::Data)),
        }
    }
}
