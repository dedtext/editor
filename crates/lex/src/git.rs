use crate::{Carried, Lexer, Token};

/// The part of a commit message that a line after the subject is in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum State {
    /// The body below the subject.
    #[default]
    Body,
    /// The lines below the scissors line.
    Cut,
}

/// The line that git cuts a message at, together with every line below it.
const SCISSORS: &str = "# ------------------------ >8 ------------------------";

/// The commands of a rebase's todo list.
const COMMANDS: &[&str] = &[
    "pick", "p", "reword", "r", "edit", "e", "squash", "s", "fixup", "f", "exec", "x", "break",
    "b", "drop", "d", "label", "l", "reset", "t", "merge", "m", "update-ref", "u",
];

/// The commands of a rebase's todo list whose next word is a commit.
const COMMITS: &[&str] = &[
    "pick", "p", "reword", "r", "edit", "e", "squash", "s", "fixup", "f", "drop", "d", "merge", "m",
];

impl<'t> Lexer<'t> {
    /// Colors a line of a commit message.
    pub(crate) fn commit(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        if carried == Carried::Commit(State::Cut) {
            self.color_rest(0, Token::Comment);
            return carried;
        }
        if text.starts_with(SCISSORS.as_bytes()) {
            self.color_rest(0, Token::Comment);
            return Carried::Commit(State::Cut);
        }
        if text.first() == Some(&b'#') {
            self.color_rest(0, Token::Comment);
            return carried;
        }
        if carried == Carried::Code {
            if text.iter().all(u8::is_ascii_whitespace) {
                return Carried::Code;
            }
            self.color_rest(0, Token::Keyword);
            return Carried::Commit(State::Body);
        }
        if let Some(key) = trailer_key(text) {
            self.run_to(key, Token::Key);
        }
        carried
    }

    /// Colors a line of a rebase's todo list.
    pub(crate) fn rebase(&mut self) -> Carried {
        let text = self.text;
        let Some(end) = self.trim_comment() else { return Carried::Code };
        let from = self.at;
        let command = self.word_to(end);
        if !COMMANDS.iter().any(|known| known.as_bytes() == command) {
            self.at = end;
            return Carried::Code;
        }
        self.push(from, Token::Keyword);
        if !COMMITS.iter().any(|known| known.as_bytes() == command) {
            return Carried::Code;
        }
        self.skip_blanks();
        // `fixup -C` and `merge -C` take the commit whose message they keep after the flag.
        if matches!(text.get(self.at..self.at + 2), Some(b"-C" | b"-c")) {
            let flag = self.at;
            self.at += 2;
            self.push(flag, Token::Operator);
            self.skip_blanks();
        }
        let from = self.at;
        let commit = self.word_to(end);
        if (4..=64).contains(&commit.len()) && commit.iter().all(u8::is_ascii_hexdigit) {
            self.push(from, Token::Number);
        }
        self.at = end;
        Carried::Code
    }

    /// Colors a line of a `.gitattributes` file.
    ///
    /// An attribute is set by its name, unset by `-`, left unspecified by `!` and given a value by `=`.
    pub(crate) fn attributes(&mut self) -> Carried {
        let text = self.text;
        let Some(end) = self.trim_comment() else { return Carried::Code };
        if text[self.at..end].starts_with(b"[attr]") {
            let from = self.at;
            self.at += b"[attr]".len();
            self.push(from, Token::Keyword);
            let name = self.at;
            self.word_to(end);
            self.push(name, Token::Defined);
        } else if text[self.at] == b'"' {
            self.at += 1;
            self.string(b"\"", true);
        } else {
            self.word_to(end);
        }
        while self.at < end {
            // A carriage return or a form feed also parts attributes.
            if text[self.at].is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            if matches!(text[self.at], b'-' | b'!') {
                let sign = self.at;
                self.at += 1;
                self.push(sign, Token::Operator);
            }
            let name = self.at;
            while self.at < end && !text[self.at].is_ascii_whitespace() && text[self.at] != b'=' {
                self.at += 1;
            }
            self.push(name, Token::Key);
            if text.get(self.at) == Some(&b'=') {
                let equals = self.at;
                self.at += 1;
                self.push(equals, Token::Comment);
                let value = self.at;
                self.word_to(end);
                self.push(value, Token::String);
            }
        }
        Carried::Code
    }
}

/// Finds where the key of a trailer at the start of `text` ends.
///
/// A key has a hyphen between words of letters and digits, so that a line of prose such as `Note: x` is none.
fn trailer_key(text: &[u8]) -> Option<usize> {
    let key = text.iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'-').count();
    let words = &text[..key];
    let hyphenated = words.contains(&b'-') && !words.starts_with(b"-") && !words.ends_with(b"-");
    let colon = text.get(key) == Some(&b':') && text.get(key + 1).is_none_or(|b| *b == b' ');
    (hyphenated && colon).then_some(key)
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(GitCommit)]

        fn a_commit_messages_subject_is_its_first_line_that_is_not_blank_or_a_comment() {
            "" => [],
            "# Please enter the commit message" => [Comment("# Please enter the commit message")],
            "Add a parser" => ([Keyword("Add a parser")], Commit(crate::git::State::Body)),
            "" => ([], Commit(crate::git::State::Body)),
            "It reads the whole file." => ([], Commit(crate::git::State::Body)),
            "# On branch main" => ([Comment("# On branch main")], Commit(crate::git::State::Body)),
        }

        fn a_trailers_key_is_colored_and_a_line_of_prose_with_a_colon_is_not() {
            "Fix a leak" => ([Keyword("Fix a leak")], Commit(crate::git::State::Body)),
            "Signed-off-by: A <a@b.c>" => ([Key("Signed-off-by")], Commit(crate::git::State::Body)),
            "Co-authored-by: B <b@c.d>" => ([Key("Co-authored-by")], Commit(crate::git::State::Body)),
            "Note: it is slow" => ([], Commit(crate::git::State::Body)),
            "-x: y" => ([], Commit(crate::git::State::Body)),
        }

        fn every_line_below_the_scissors_is_a_comment() {
            "Fix a leak" => ([Keyword("Fix a leak")], Commit(crate::git::State::Body)),
            "# ------------------------ >8 ------------------------" => (
                [Comment("# ------------------------ >8 ------------------------")],
                Commit(crate::git::State::Cut),
            ),
            "+Signed-off-by: A" => ([Comment("+Signed-off-by: A")], Commit(crate::git::State::Cut)),
        }
    }

    cases! {
        #![lang(GitRebase)]

        fn a_todo_line_colors_its_command_and_its_commit() {
            "pick 1a2b3c4 Add a parser" => [Keyword("pick"), Number("1a2b3c4")],
            "f deadbeef Fix it" => [Keyword("f"), Number("deadbeef")],
            "fixup -C 1a2b3c4 Fix it" => [Keyword("fixup"), Operator("-C"), Number("1a2b3c4")],
            "merge -C 1a2b3c4 topic # Merge topic" => [Keyword("merge"), Operator("-C"), Number("1a2b3c4")],
            "exec make test" => [Keyword("exec")],
            "update-ref refs/heads/topic" => [Keyword("update-ref")],
            "break" => [Keyword("break")],
        }

        fn a_comment_and_an_unknown_command_are_not_commands() {
            "# Rebase 1a2b..3c4d onto 1a2b" => [Comment("# Rebase 1a2b..3c4d onto 1a2b")],
            "pickle 1a2b3c4" => [],
            "pick topic" => [Keyword("pick")],
        }
    }

    cases! {
        #![lang(GitAttributes)]

        fn an_attributes_line_colors_each_attribute_and_its_sign_and_value() {
            "# Line endings" => [Comment("# Line endings")],
            "*.sh text eol=lf" => [Key("text"), Key("eol"), Comment("="), String("lf")],
            "*.png -text !diff" => [Operator("-"), Key("text"), Operator("!"), Key("diff")],
            r#""a b.txt" binary"# => [Key("binary")],
            "[attr]binary -diff -merge -text" => [
                Keyword("[attr]"), Defined("binary"), Operator("-"), Key("diff"), Operator("-"), Key("merge"),
                Operator("-"), Key("text"),
            ],
        }
    }
}
