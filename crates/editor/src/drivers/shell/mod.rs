//! The completions of a shell script, from its commands, its variables, and the flags and arguments of each command.

pub(crate) mod integration;

use lex::{Lang, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use crate::filetype::Completer;
use crate::filetype::complete::{Candidate, Line, Word, is_word, lex_lines};

pub(crate) static COMPLETER: Completer =
    Completer { name_chars: NAME_CHARS, strings: false, offer };

/// The chars of a flag and of a command's name besides those of a name, such as in `--dry-run`.
const NAME_CHARS: &str = "-";

/// The keywords after which a command comes.
const LEADS: &[&str] =
    &["if", "then", "else", "elif", "while", "until", "do", "!", "time", "fi", "done", "esac"];

/// The keywords that a script may use at a command's place.
const KEYWORDS: &[&str] = &[
    "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "local",
    "readonly", "return", "select", "then", "until", "while",
];

/// The commands that declare the variables that they name.
const DECLARES: &[&str] = &["export", "local", "declare", "readonly", "typeset"];

/// The variables of the environment that any script may read.
const ENVIRONMENT: &[&str] =
    &["HOME", "PATH", "PWD", "OLDPWD", "USER", "SHELL", "TMPDIR", "LANG", "IFS", "HOSTNAME"];

/// The role of a word in the script.
#[derive(Clone, PartialEq)]
enum Role {
    /// A command or a keyword.
    Command,
    /// A variable.
    Variable { dollar: bool },
    /// A flag of the command `command`.
    Flag { command: Option<String> },
    /// An argument of the command `command`, such as a subcommand of `git`.
    Argument { command: Option<String> },
}

/// The state of a walk through the lines near the caret.
#[derive(Default)]
struct Walk {
    /// Whether the next name is a command.
    at_command: bool,
    command: Option<String>,
    /// Whether the next name is a variable.
    names_variable: bool,
    /// Whether the command declares the variables that it names.
    declares: bool,
    /// The byte where an assigned value ends.
    value_end: usize,
    found: Vec<(usize, String, Role, CompletionKind)>,
    /// The role of the word at the caret.
    ///
    /// It is `None` until the walk reaches the caret, and `Some(None)` where nothing completes at the caret.
    caret_role: Option<Option<Role>>,
}

fn offer(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(Some(Lang::Shell), text, caret, NAME_CHARS);
    let mut walk = Walk::default();
    let mut continued = false;
    for (index, line) in lines.iter().enumerate() {
        if !continued {
            walk.restart();
        }
        let start = (index == word.line).then_some(word.start);
        walk.line(line, start, &word);
        continued = line.text.ends_with('\\');
    }
    let Some(Some(caret_role)) = walk.caret_role.take() else { return Vec::new() };
    candidates(&word, walk, &caret_role)
}

fn candidates(word: &Word, walk: Walk, caret_role: &Role) -> Vec<Completion> {
    let rank = |role: &Role| -> Option<u8> {
        match (caret_role, role) {
            (Role::Command, Role::Command) | (Role::Variable { .. }, Role::Variable { .. }) => {
                Some(0)
            }
            (Role::Flag { command }, Role::Flag { command: other }) => {
                Some(u8::from(command != other))
            }
            (Role::Argument { command }, Role::Argument { command: other }) if command == other => {
                Some(0)
            }
            _ => None,
        }
    };
    let dollar = if *caret_role == (Role::Variable { dollar: true }) { "$" } else { "" };
    let mut candidates: Vec<Candidate> = walk
        .found
        .into_iter()
        .filter_map(|(at, name, role, kind)| {
            let name =
                if kind == CompletionKind::Variable { format!("{dollar}{name}") } else { name };
            Some(Candidate { rank: rank(&role)?, at: Some(at), name, kind })
        })
        .collect();
    match caret_role {
        Role::Command => {
            candidates
                .extend(KEYWORDS.iter().map(|k| Candidate::builtin(1, k, CompletionKind::Keyword)));
        }
        Role::Variable { .. } => candidates.extend(ENVIRONMENT.iter().map(|name| {
            Candidate::builtin(1, &format!("{dollar}{name}"), CompletionKind::Variable)
        })),
        _ => {}
    }
    word.offer(candidates)
}

/// Whether `name` can name a variable.
fn is_variable(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

impl Walk {
    /// Starts a new command, as a line, a `;` or a `|` does.
    fn restart(&mut self) {
        (self.at_command, self.command, self.names_variable, self.declares) =
            (true, None, false, false);
    }

    fn line(&mut self, line: &Line, start: Option<usize>, word: &Word) {
        self.value_end = 0;
        let names = line.names(0..line.text.len(), NAME_CHARS);
        let mut names = names.into_iter().peekable();
        let mut at = 0;
        while at < line.text.len() {
            if let Some(start) = start.filter(|start| self.caret_role.is_none() && *start <= at) {
                self.caret_role = Some(self.caret_role(line, start, word));
            }
            let run = line.tokens.iter().find(|(range, _)| range.start == at);
            match run {
                Some((_, Token::Comment)) => break,
                Some((range, Token::String)) => {
                    at = range.end;
                    continue;
                }
                Some((range, Token::Builtin)) => {
                    let text = &line.text[range.clone()];
                    if let Some(inner) = text.strip_prefix("${") {
                        let name: String = inner
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || *c == '_')
                            .collect();
                        let role = Role::Variable { dollar: false };
                        self.found.push((
                            line.char(range.start + 2),
                            name,
                            role,
                            CompletionKind::Variable,
                        ));
                    } else {
                        self.restart();
                    }
                    at = range.end;
                    continue;
                }
                _ => {}
            }
            if let Some((range, name)) = names.next_if(|(range, _)| range.start <= at) {
                if range.start >= at {
                    let token = line
                        .tokens
                        .iter()
                        .find(|(run, _)| run.start == range.start)
                        .map(|(_, t)| *t);
                    self.name(line, range.clone(), name, token);
                }
                at = at.max(range.end);
                continue;
            }
            let c = line.text[at..].chars().next().unwrap_or(' ');
            if matches!(c, '|' | ';' | '&' | '(' | ')' | '{' | '}' | '`') {
                self.restart();
            }
            at += c.len_utf8();
        }
        if let Some(start) = start.filter(|_| self.caret_role.is_none()) {
            self.caret_role = Some(self.caret_role(line, start, word));
        }
    }

    /// Works out the role of the word at the caret.
    fn caret_role(&self, line: &Line, start: usize, word: &Word) -> Option<Role> {
        let run = line.run_at(start).map(|(range, token)| (&line.text[range], token));
        let prefix = word.prefix.clone();
        match run {
            // A `$` in double quotes is a variable as it is outside them, but single quotes keep it as it is.
            Some((text, Token::String)) if prefix.starts_with('$') && !text.starts_with('\'') => {
                return Some(Role::Variable { dollar: true });
            }
            Some((_, Token::Comment | Token::String)) => return None,
            Some((text, Token::Builtin)) if text.starts_with("${") => {
                return Some(Role::Variable { dollar: false });
            }
            _ => {}
        }
        if line.follows_string(start) || start < self.value_end {
            return None;
        }
        if prefix.starts_with('$') {
            return Some(Role::Variable { dollar: true });
        }
        if line.text[..start].ends_with("${") {
            return Some(Role::Variable { dollar: false });
        }
        if prefix.starts_with('-') {
            return Some(Role::Flag { command: self.command.clone() });
        }
        match () {
            _ if self.names_variable => None,
            _ if self.at_command => Some(Role::Command),
            _ => Some(Role::Argument { command: self.command.clone() }),
        }
    }

    /// Reads a name outside a string.
    fn name(
        &mut self,
        line: &Line,
        range: std::ops::Range<usize>,
        name: &str,
        token: Option<Token>,
    ) {
        let at = line.char(range.start);
        let mut add =
            |name: &str, role: Role, kind| self.found.push((at, name.to_string(), role, kind));
        if range.start < self.value_end || name == "$" {
            return;
        }
        if let Some(variable) = name.strip_prefix('$') {
            if is_variable(variable) {
                add(variable, Role::Variable { dollar: false }, CompletionKind::Variable);
            }
            self.at_command = false;
            return;
        }
        let assigned = line.text[range.end..].starts_with('=');
        if assigned && is_variable(name) && (self.at_command || self.declares) {
            add(name, Role::Variable { dollar: false }, CompletionKind::Variable);
            let value = &line.text[range.end..];
            self.value_end = range.end + value.find(char::is_whitespace).unwrap_or(value.len());
            return;
        }
        if self.names_variable {
            add(name, Role::Variable { dollar: false }, CompletionKind::Variable);
            self.names_variable = false;
            return;
        }
        if self.at_command {
            if (token == Some(Token::Keyword) || KEYWORDS.contains(&name))
                && !DECLARES.contains(&name)
            {
                add(name, Role::Command, CompletionKind::Keyword);
                self.names_variable = matches!(name, "for" | "select");
                self.at_command = LEADS.contains(&name);
                return;
            }
            add(name, Role::Command, CompletionKind::Function);
            (self.command, self.at_command) = (Some(name.to_string()), false);
            self.declares = DECLARES.contains(&name);
            return;
        }
        let command = self.command.clone();
        if name.starts_with('-') {
            add(name, Role::Flag { command }, CompletionKind::Constant);
        } else if (self.declares || command.as_deref() == Some("read")) && is_variable(name) {
            add(name, Role::Variable { dollar: false }, CompletionKind::Variable);
        } else if is_word(name) {
            add(name, Role::Argument { command }, CompletionKind::Word);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::filetype::complete::offered;

    fn labels(text: &str) -> Vec<String> {
        offered(super::offer, text)
    }

    #[test]
    fn a_command_offers_the_commands_and_functions_of_the_script_then_keywords() {
        let text = "deploy() { :; }\ndate +%s\necho done\nd‸";
        assert_eq!(labels(text), ["date", "deploy", "do", "done"]);
    }

    #[test]
    fn a_dollar_offers_variables_that_are_assigned_declared_or_read() {
        let text =
            "export FOO=1\nlocal bar=\"x\"\nfor item in a b; do :; done\nread -r line\necho \"$‸\"";
        let labels = labels(text);
        assert_eq!(labels[..4], ["$line", "$item", "$bar", "$FOO"]);
        assert!(labels.contains(&"$HOME".to_string()));
    }

    #[test]
    fn a_flag_offers_the_flags_of_the_same_command_first() {
        let text = "git commit --amend\nls --all\ngit push --force\ngit commit --a‸";
        assert_eq!(labels(text), ["--amend", "--all"]);
    }

    #[test]
    fn an_argument_offers_the_arguments_of_the_same_command() {
        let text = "git commit -m x\necho complete\ngit push\ngit c‸";
        assert_eq!(labels(text), ["commit"]);
    }

    #[test]
    fn a_string_or_a_comment_offers_nothing() {
        assert!(labels("deploy\necho 'd‸'").is_empty());
        assert!(labels("deploy\n# d‸").is_empty());
    }
}
