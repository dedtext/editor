use crate::look::Next;
use crate::{Carried, Lexer, Token, name_byte, quantity};

/// The rule that a line of AppArmor leaves open without its `,`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct State {
    rule: Rule,
    /// Whether a `(` of the rule is open, inside which a `,` separates words rather than ending the rule.
    parens: bool,
}

/// The kind of statement that its first words decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Rule {
    /// A file rule such as `/etc/hosts r,`, or an `alias` or a `link`.
    File,
    /// Any other rule or the head of a profile.
    Other,
    /// An `include` or an `abi`.
    Include,
    /// The definition of a variable.
    Variable,
    /// The test of an `if`, such as `if defined @{X}`.
    Condition,
}

/// The meaning that the last word or operator gives the next word.
#[derive(Debug, Clone, Copy, PartialEq)]
enum After {
    Nothing,
    /// The next word after `profile` or `hat` is the profile's name.
    Profile,
    /// The next word after `->` is the profile that a transition goes to.
    Arrow,
    /// After `=`, the next word is a value.
    Equals,
}

impl<'t> Lexer<'t> {
    pub(crate) fn apparmor(&mut self, carried: Carried) -> Carried {
        let (mut rule, mut parens) = match carried {
            Carried::AppArmor(State { rule, parens }) => (Some(rule), parens),
            _ => (None, false),
        };
        let mut after = After::Nothing;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' => self.at += 1,
                b'#' if rule.is_none()
                    && self.at(b"#include")
                    && !self.peek(8).is_some_and(name_byte) =>
                {
                    self.at += "#include".len();
                    self.push(from, Token::Keyword);
                    rule = Some(Rule::Include);
                }
                // A `#` here starts a word, which is where a comment may start.
                b'#' => self.color_rest(from, Token::Comment),
                b',' if parens => self.at += 1,
                b',' => {
                    self.at += 1;
                    (rule, after) = (None, After::Nothing);
                }
                b'(' | b')' => {
                    self.at += 1;
                    parens = b == b'(';
                    after = After::Nothing;
                }
                // A brace that stands alone opens or closes a block, while one inside a word is a glob's.
                b'{' | b'}' if self.peek(1).is_none_or(|b| matches!(b, b' ' | b'\t' | b'\r')) => {
                    self.at += 1;
                    (rule, parens, after) = (None, false, After::Nothing);
                }
                b'"' => {
                    self.at += 1;
                    self.string(b"\"", true);
                    self.apparmor_path(from);
                    rule = rule.or(Some(Rule::File));
                    after = After::Nothing;
                }
                b'<' if rule == Some(Rule::Include) => {
                    self.closes(from, b">", Token::String);
                }
                b'-' if self.peek(1) == Some(b'>') => {
                    self.at += 2;
                    self.push(from, Token::Operator);
                    after = After::Arrow;
                }
                b'=' | b'<' | b'>' => self.apparmor_operator(&mut after),
                b'+' if self.peek(1) == Some(b'=') => self.apparmor_operator(&mut after),
                _ => {
                    let word = self.apparmor_word();
                    if self.peek(0) == Some(b'=') || self.at(b"+=") {
                        // A variable's name or a condition's key, such as `@{X}=` or `peer=`.
                        if word.starts_with(b"@{") || word.starts_with(b"$") {
                            rule = rule.or(Some(Rule::Variable));
                        }
                        self.push(from, Token::Defined);
                        continue;
                    }
                    let was = std::mem::replace(&mut after, After::Nothing);
                    let path = matches!(word, [b'/' | b'@', ..]);
                    match (was, rule) {
                        // Every value of a variable is a string, the first after its `=` and the rest alike.
                        (_, Some(Rule::Variable)) if matches!(word, b"true" | b"false") => {
                            self.push(from, Token::Keyword);
                        }
                        (_, Some(Rule::Variable)) => self.apparmor_path(from),
                        (After::Equals, _) => self.apparmor_value(from, word),
                        (After::Profile, _) => self.push(from, Token::Class),
                        (After::Arrow, _) if !path => self.push(from, Token::Class),
                        (_, None) => {
                            rule = self.apparmor_first(from, word, &mut after);
                        }
                        (_, Some(Rule::Include)) if matches!(word, b"if" | b"exists") => {
                            self.push(from, Token::Keyword);
                        }
                        (_, Some(Rule::Condition)) => {
                            let token = match word {
                                b"if" | b"defined" | b"not" | b"and" | b"or" | b"true"
                                | b"false" => Some(Token::Keyword),
                                [b'$', ..] => Some(Token::Defined),
                                _ => None,
                            };
                            match token {
                                Some(token) => self.push(from, token),
                                None => self.apparmor_path(from),
                            }
                        }
                        (_, Some(Rule::Include)) => self.apparmor_path(from),
                        _ if path => self.apparmor_path(from),
                        (_, Some(Rule::File)) if word == b"subset" => {
                            self.push(from, Token::Keyword);
                        }
                        (_, Some(Rule::File)) if permissions(word) => {
                            self.push(from, Token::Operator);
                        }
                        (_, Some(Rule::File)) => {}
                        (_, Some(Rule::Other)) => {
                            let token = match word {
                                b"rlimit" | b"true" | b"false" => Token::Keyword,
                                _ if std::str::from_utf8(word).is_ok_and(quantity) => Token::Number,
                                [b'$', ..] => Token::Defined,
                                _ => Token::Builtin,
                            };
                            self.push(from, token);
                        }
                    }
                }
            }
        }
        match rule {
            Some(rule @ (Rule::File | Rule::Other)) => Carried::AppArmor(State { rule, parens }),
            _ => Carried::Code,
        }
    }

    /// Colors the first word of a statement and gives the kind of statement.
    fn apparmor_first(&mut self, from: usize, word: &[u8], after: &mut After) -> Option<Rule> {
        let (token, rule) = match word {
            b"audit" | b"deny" | b"allow" | b"owner" | b"quiet" | b"prompt" => {
                (Some(Token::Keyword), None)
            }
            b"include" | b"abi" => (Some(Token::Keyword), Some(Rule::Include)),
            b"profile" | b"hat" => {
                *after = After::Profile;
                (Some(Token::Keyword), Some(Rule::Other))
            }
            b"if" | b"else" => (Some(Token::Keyword), Some(Rule::Condition)),
            b"alias" | b"file" | b"link" => (Some(Token::Keyword), Some(Rule::File)),
            _ if rule_keyword(word) => (Some(Token::Keyword), Some(Rule::Other)),
            // A hat's head, such as `^hat {`.
            [b'^', ..] => (Some(Token::Class), Some(Rule::Other)),
            [b'$', ..] => (Some(Token::Defined), Some(Rule::Variable)),
            [b'@', ..] if self.apparmor_assigns() => (Some(Token::Defined), Some(Rule::Variable)),
            // A path that opens a block is the name of the profile that it heads, such as `/usr/bin/foo {`.
            [b'/' | b'@', ..] if self.apparmor_opens_block() => {
                (Some(Token::Class), Some(Rule::Other))
            }
            [b'/' | b'@', ..] => {
                self.apparmor_path(from);
                return Some(Rule::File);
            }
            // A file rule may put its permissions first, as in `rw /tmp/x,`.
            _ if permissions(word) => (Some(Token::Operator), Some(Rule::File)),
            _ => (None, Some(Rule::Other)),
        };
        if let Some(token) = token {
            self.push(from, token);
        }
        rule
    }

    /// Colors the value from `from` of a `key=value` condition, which is a path, a number, a constant or else plain.
    fn apparmor_value(&mut self, from: usize, word: &[u8]) {
        match word {
            [b'/' | b'@', ..] => self.apparmor_path(from),
            b"true" | b"false" => self.push(from, Token::Keyword),
            _ if std::str::from_utf8(word).is_ok_and(quantity) => self.push(from, Token::Number),
            _ => {}
        }
    }

    /// Colors an operator such as `=`, `+=` or `<=`.
    fn apparmor_operator(&mut self, after: &mut After) {
        let from = self.at;
        while self.peek(0).is_some_and(|b| matches!(b, b'=' | b'<' | b'>' | b'+')) {
            self.at += 1;
        }
        self.push(from, Token::Operator);
        *after = After::Equals;
    }

    /// Reads a word to a blank, a quote, a parenthesis or a bare `,`.
    ///
    /// A word that is not a path also ends at a `=`, or at the `+` of a `+=`.
    fn apparmor_word(&mut self) -> &'t [u8] {
        let (text, from): (&'t [u8], usize) = (self.text, self.at);
        let path = text[from] == b'/';
        let mut depth = 0u32;
        while let Some(&b) = text.get(self.at) {
            match b {
                b' ' | b'\t' | b'\r' | b'"' | b'(' | b')' => break,
                b',' if depth == 0 => break,
                b'=' if !path && depth == 0 => break,
                b'+' if !path && depth == 0 && text.get(self.at + 1) == Some(&b'=') => break,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.at += 1;
        }
        &text[from..self.at]
    }

    /// Whether the rest of the line starts with a `=` or a `+=` after blanks.
    fn apparmor_assigns(&self) -> bool {
        let rest = self.text[self.at..].trim_ascii_start();
        rest.starts_with(b"=") || rest.starts_with(b"+=")
    }

    /// Whether the rest of the line ends with a `{` outside its strings and comment.
    fn apparmor_opens_block(&mut self) -> bool {
        // Only a comment may follow the brace.
        let brace = self.look.get_or_insert_default().end.find(&self.text[self.at..], |rest| {
            rest[0] == b'{' && matches!(rest[1..].trim_ascii_start().first(), None | Some(b'#'))
        });
        if brace.is_none() {
            return false;
        }
        let mut last = None;
        let mut quoted = false;
        let mut blank = true;
        for &b in &self.text[self.at..] {
            match b {
                b'"' => quoted = !quoted,
                b'#' if !quoted && blank => break,
                _ => {}
            }
            blank = matches!(b, b' ' | b'\t');
            if !b.is_ascii_whitespace() {
                last = Some(b);
            }
        }
        last == Some(b'{')
    }

    /// Colors the run from `from` to the cursor as a path.
    fn apparmor_path(&mut self, from: usize) {
        let mut braces = Next::default();
        self.substitutions(from, Some(Token::String), Token::Defined, None, |rest| match rest {
            [b'@', b'{', name @ ..] => braces.byte(name, b'}').map_or(0, |close| close + 3),
            _ => 0,
        });
    }
}

/// Whether `word` starts a rule other than a file rule, such as `capability` or `dbus`.
fn rule_keyword(word: &[u8]) -> bool {
    words! {word;
        b"capability" b"network" b"mount" b"umount" b"remount" b"pivot_root" b"ptrace" b"signal" b"dbus" b"unix"
        b"change_profile" b"change_hat" b"rlimit" b"set" b"userns" b"io_uring" b"mqueue" b"all"
    }
}

/// Whether `word` is a file's permissions such as `rw`, `mr` or `Px`.
fn permissions(word: &[u8]) -> bool {
    !word.is_empty() && word.iter().all(|b| b"rwaxmklipucPUC".contains(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(AppArmor)]

        fn an_include_and_an_abi_are_keywords_with_their_paths_as_strings() {
            "abi <abi/3.0>," => [Keyword("abi"), String("<abi/3.0>")],
            "#include <tunables/global>" => [Keyword("#include"), String("<tunables/global>")],
            "include if exists <local/usr.bin.foo>" => [
                Keyword("include"), Keyword("if"), Keyword("exists"), String("<local/usr.bin.foo>"),
            ],
            r#"include "/etc/apparmor.d/abstractions/base""# => [
                Keyword("include"), String(r#""/etc/apparmor.d/abstractions/base""#),
            ],
        }

        fn a_hash_that_does_not_spell_include_starts_a_comment() {
            "# include <x>" => [Comment("# include <x>")],
            "#includes" => [Comment("#includes")],
            "/a#b r, # c" => [String("/a#b"), Operator("r"), Comment("# c")],
        }

        fn a_variables_definition_colors_its_name_as_defined_and_its_values_as_strings() {
            "@{HOMES} = @{HOME}/ /root/ mozilla{,-esr}" => [
                Defined("@{HOMES}"), Operator("="), Defined("@{HOME}"), String("/"), String("/root/"),
                String("mozilla{,-esr}"),
            ],
            "@{X}+=/a" => [Defined("@{X}"), Operator("+="), String("/a")],
            "$debug = true" => [Defined("$debug"), Operator("="), Keyword("true")],
            "@{X} = /a" => [Defined("@{X}"), Operator("="), String("/a")],
        }

        fn a_profiles_head_colors_its_name_as_a_class_and_its_flags_as_builtins() {
            "profile foo /usr/bin/foo flags=(complain,attach_disconnected) {" => [
                Keyword("profile"), Class("foo"), String("/usr/bin/foo"), Defined("flags"), Operator("="),
                Builtin("complain"), Builtin("attach_disconnected"),
            ],
            "/usr/bin/foo {" => [Class("/usr/bin/foo")],
            "  ^hat { # x" => [Class("^hat"), Comment("# x")],
            "/usr/bin/foo {" => [Class("/usr/bin/foo")],
        }

        fn a_file_rule_colors_its_path_as_a_string_and_its_permissions_as_operators() {
            "audit deny owner @{HOME}/.ssh/** mrwkl," => [
                Keyword("audit"), Keyword("deny"), Keyword("owner"), Defined("@{HOME}"), String("/.ssh/**"),
                Operator("mrwkl"),
            ],
            "/usr/{bin,sbin}/[a-z]* Px -> foo//bar," => [
                String("/usr/{bin,sbin}/[a-z]*"), Operator("Px"), Operator("->"), Class("foo//bar"),
            ],
            r#"rw "/opt/My App/**","# => [Operator("rw"), String(r#""/opt/My App/**""#)],
            "link subset /a -> /b," => [Keyword("link"), Keyword("subset"), String("/a"), Operator("->"), String("/b")],
        }

        fn a_rules_words_from_its_fixed_set_are_builtins_and_its_keys_are_defined() {
            "deny capability sys_admin net_raw," => [
                Keyword("deny"), Keyword("capability"), Builtin("sys_admin"), Builtin("net_raw"),
            ],
            "signal (send, receive) set=(term) peer=@{profile_name}," => [
                Keyword("signal"), Builtin("send"), Builtin("receive"), Defined("set"), Operator("="), Builtin("term"),
                Defined("peer"), Operator("="), Defined("@{profile_name}"),
            ],
            "set rlimit nofile <= 4096," => [
                Keyword("set"), Keyword("rlimit"), Builtin("nofile"), Operator("<="), Number("4096"),
            ],
            "change_profile -> child," => [Keyword("change_profile"), Operator("->"), Class("child")],
        }

        fn a_conditional_colors_its_operators_as_keywords_and_its_variables_as_defined() {
            "} else if not defined @{X} and $y {" => [
                Keyword("else"), Keyword("if"), Keyword("not"), Keyword("defined"), Defined("@{X}"), Keyword("and"),
                Defined("$y"),
            ],
        }

        fn a_rule_without_its_comma_carries_its_kind_and_parentheses_to_the_next_line() {
            "dbus send" => ([Keyword("dbus"), Builtin("send")], AppArmor(State { rule: Rule::Other, parens: false })),
            "  peer=(name=a.b, label=x" => (
                [Defined("peer"), Operator("="), Defined("name"), Operator("="), Defined("label"), Operator("=")],
                AppArmor(State { rule: Rule::Other, parens: true }),
            ),
            "  complain)," => [Builtin("complain")],
            "owner /a" => ([Keyword("owner"), String("/a")], AppArmor(State { rule: Rule::File, parens: false })),
            "  rw," => [Operator("rw")],
        }
    }
}
