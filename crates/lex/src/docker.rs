//! Dockerfiles and Containerfiles.
//!
//! The command of a `RUN`, `CMD` or `ENTRYPOINT` in its shell form is lexed as a shell script, whose state the next line
//! carries while a backslash continues it.

use crate::{Carried, Lexer, Token, shell};

/// The state that a line of a Dockerfile carries into the next, apart from a shell command's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// The arguments of `instruction`, which a backslash continues.
    Continued(Instruction),
    /// The flags of `instruction` on a line that a backslash continues.
    Flags(Instruction),
}

/// The forms that an instruction's arguments take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Instruction {
    /// An image that `FROM` names.
    From,
    /// A shell command or a JSON array, as `RUN`, `CMD` and `ENTRYPOINT` take.
    Command,
    /// The pairs of `ARG`, `ENV` and `LABEL`, such as `NAME=value`.
    Pairs,
    /// The ports of `EXPOSE`.
    Ports,
    /// The paths and words of the others, such as `COPY` and `WORKDIR`.
    Words,
    /// The instruction that `ONBUILD` defers or the `CMD` that `HEALTHCHECK` runs, or a word such as `NONE`.
    Deferred,
}

/// Reads the instruction that `word` names in any case, if it names one.
fn instruction(word: &[u8]) -> Option<Instruction> {
    let instruction = match word.to_ascii_uppercase().as_slice() {
        b"FROM" => Instruction::From,
        b"RUN" | b"CMD" | b"ENTRYPOINT" | b"SHELL" => Instruction::Command,
        b"ARG" | b"ENV" | b"LABEL" => Instruction::Pairs,
        b"EXPOSE" => Instruction::Ports,
        b"ADD" | b"COPY" | b"VOLUME" | b"USER" | b"WORKDIR" | b"STOPSIGNAL" | b"MAINTAINER"
        | b"CROSS_BUILD" => Instruction::Words,
        b"ONBUILD" | b"HEALTHCHECK" => Instruction::Deferred,
        _ => return None,
    };
    Some(instruction)
}

/// Whether `word` is a constant, which is in capitals, digits and `_` after a capital.
fn constant(word: &[u8]) -> bool {
    word.first().is_some_and(u8::is_ascii_uppercase)
        && word.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

impl Lexer<'_> {
    pub(crate) fn dockerfile(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let blank_or_comment = matches!(text.trim_ascii_start().first(), None | Some(b'#'));
        match carried {
            // Docker drops a comment or a blank line between the continued lines of an instruction.
            Carried::Shell(shell::State::Continued) | Carried::Dockerfile(_)
                if blank_or_comment =>
            {
                self.trim_comment();
                return carried;
            }
            Carried::Shell(_) => return self.shell(carried),
            Carried::Dockerfile(State::Continued(instruction)) => {
                if self.docker_defers(instruction) {
                    return self.docker_flags_and_arguments(instruction);
                }
                return self.docker_arguments(instruction);
            }
            Carried::Dockerfile(State::Flags(instruction)) => {
                self.skip_blanks();
                return self.docker_flags_and_arguments(instruction);
            }
            _ => {}
        }
        if self.trim_comment().is_none() {
            return Carried::Code;
        }
        match self.docker_instruction() {
            Some(instruction) => self.docker_flags_and_arguments(instruction),
            None => Carried::Code,
        }
    }

    /// Colors the name of the instruction at the cursor and moves past the blanks after it.
    fn docker_instruction(&mut self) -> Option<Instruction> {
        let from = self.at;
        let len =
            self.text[from..].iter().take_while(|b| b.is_ascii_alphabetic() || **b == b'_').count();
        let instruction = instruction(&self.text[from..from + len])?;
        self.run_to(from + len, Token::Keyword);
        self.skip_blanks();
        Some(instruction)
    }

    /// Colors the flags of `instruction` at the cursor and then its arguments, and returns the state for the next line.
    fn docker_flags_and_arguments(&mut self, mut instruction: Instruction) -> Carried {
        loop {
            self.docker_flags();
            if self.peek(0) == Some(b'\\') && self.at + 1 == self.text.trim_ascii_end().len() {
                self.at = self.text.len();
                return Carried::Dockerfile(State::Flags(instruction));
            }
            if !self.docker_defers(instruction) {
                return self.docker_arguments(instruction);
            }
            let Some(deferred) = self.docker_instruction() else { return Carried::Code };
            instruction = deferred;
        }
    }

    /// Whether the word at the cursor is an instruction that `instruction` defers.
    fn docker_defers(&self, instruction: Instruction) -> bool {
        instruction == Instruction::Deferred
            && self.peek(0).is_some_and(|b| b.is_ascii_alphabetic())
    }

    /// Colors the flags at the cursor, such as `--mount=type=cache,target=/root`.
    ///
    /// The value of a flag is a list of words split by commas, and a word in it may set a name, as `type=cache` does.
    fn docker_flags(&mut self) {
        while self.at(b"--") {
            let end = self.at
                + self.text[self.at..].iter().take_while(|b| !b.is_ascii_whitespace()).count();
            let flag = self.text[self.at..end].iter().take_while(|b| **b != b'=').count();
            self.run_to(self.at + flag, Token::Key);
            while self.at < end {
                self.at += 1;
                let from = self.at;
                let segment = self.text[from..end].iter().take_while(|b| **b != b',').count();
                let name =
                    self.text[from..from + segment].iter().take_while(|b| **b != b'=').count();
                if name < segment {
                    self.run_to(from + name, Token::Key);
                }
                self.at = from + segment;
            }
            self.skip_blanks();
        }
    }

    /// Colors the arguments of `instruction` from the cursor, and returns the state for the next line.
    fn docker_arguments(&mut self, instruction: Instruction) -> Carried {
        let continued = Carried::Dockerfile(State::Continued(instruction));
        if instruction == Instruction::Command && self.peek(0) != Some(b'[') {
            return self.shell(Carried::Code);
        }
        // Whether the next word is a pair's name, which a blank or an `=` ends.
        let mut name = instruction == Instruction::Pairs;
        // Whether the line is in the old form of `ENV NAME value`, whose value is the rest of the line.
        let mut legacy = false;
        // Whether an image's digest has begun, after which a `:` is a part of it.
        let mut digest = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'\\' if self.at + 1 == self.text.trim_ascii_end().len() => {
                    self.at = self.text.len();
                    return continued;
                }
                _ if b.is_ascii_whitespace() => self.at += 1,
                b'"' | b'\'' => {
                    self.at += 1;
                    self.string(&[b], b == b'"');
                    self.push(from, Token::String);
                }
                b'$' => self.docker_variable(),
                b':' | b'@' if instruction == Instruction::From && !digest => {
                    digest = b == b'@';
                    self.run_to(from + 1, Token::Operator);
                }
                _ if name => {
                    let len = self.text[from..]
                        .iter()
                        .take_while(|b| !b.is_ascii_whitespace() && **b != b'=')
                        .count();
                    self.run_to(from + len, Token::Key);
                    name = false;
                    if self.peek(0) == Some(b'=') {
                        self.at += 1;
                    } else {
                        legacy = true;
                    }
                }
                _ => {
                    let len = self.text[from..]
                        .iter()
                        .take_while(|b| !b.is_ascii_whitespace() && !b"\"'$:@".contains(b))
                        .count()
                        .max(1);
                    self.at += len;
                    let word = &self.text[from..self.at];
                    if instruction == Instruction::Ports {
                        self.push(from, Token::Number);
                    } else if instruction == Instruction::From && word.eq_ignore_ascii_case(b"AS") {
                        self.push(from, Token::Keyword);
                    }
                }
            }
            if instruction == Instruction::Pairs && b.is_ascii_whitespace() && !legacy {
                name = true;
            }
        }
        Carried::Code
    }

    /// Colors the name of a variable at the cursor, such as `$NAME` or `${NAME:-default}`.
    fn docker_variable(&mut self) {
        self.at += 1;
        let braced = self.peek(0) == Some(b'{');
        self.at += usize::from(braced);
        let from = self.at;
        let len = self.text[from..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
            .count();
        let token = constant(&self.text[from..from + len]).then_some(Token::Number);
        self.at += len;
        if let Some(token) = token {
            self.push(from, token);
        }
        if braced {
            let rest = self.text[self.at..]
                .iter()
                .position(|b| *b == b'}')
                .map_or(self.text.len(), |at| self.at + at + 1);
            self.at = rest;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;
    use crate::{Carried, Lang, line};

    #[test]
    fn instructions_deferred_many_times_are_each_a_keyword() {
        let text = "ONBUILD ".repeat(50_000);
        assert_eq!(line(Lang::Dockerfile, Carried::Code, &text).0.len(), 50_000);
    }

    cases! {
        #![lang(Dockerfile)]

        fn an_instruction_is_a_keyword_in_any_case() {
            "# syntax=docker/dockerfile:1" => [Comment("# syntax=docker/dockerfile:1")],
            "FROM rust:1.80@sha256:ab AS build" => [Keyword("FROM"), Operator(":"), Operator("@"), Keyword("AS")],
            "workdir /app" => [Keyword("workdir")],
            "EXPOSE 80/tcp 443" => [Keyword("EXPOSE"), Number("80/tcp"), Number("443")],
        }

        fn a_pairs_names_are_keys_and_its_constants_are_numbers() {
            "ARG NDK=/root/ndk-$NDK_VERSION" => [Keyword("ARG"), Key("NDK"), Number("NDK_VERSION")],
            "LABEL a.b=\"c d\" e=f" => [Keyword("LABEL"), Key("a.b"), String("\"c d\""), Key("e")],
            "ENV PATH /usr/bin" => [Keyword("ENV"), Key("PATH")],
        }

        fn a_commands_shell_form_is_a_shell_script_that_a_backslash_continues() {
            "RUN --mount=type=cache,target=/root apt-get update && \\" => (
                [Keyword("RUN"), Key("--mount"), Key("type"), Key("target"), Function("apt-get"), Operator("&&")],
                Shell(crate::shell::State::Continued),
            ),
            "    # dropped" => ([Comment("# dropped")], Shell(crate::shell::State::Continued)),
            "    apt-get install -y curl" => [Number("-y")],
            "CMD [\"/bin/app\", \"--serve\"]" => [Keyword("CMD"), String("\"/bin/app\""), String("\"--serve\"")],
        }

        fn a_backslash_after_the_flags_of_a_run_continues_its_flags() {
            "RUN --mount=type=cache,target=/a \\" => (
                [Keyword("RUN"), Key("--mount"), Key("type"), Key("target")],
                Dockerfile(crate::docker::State::Flags(crate::docker::Instruction::Command)),
            ),
            "    --mount=type=cache,target=/b \\" => (
                [Key("--mount"), Key("type"), Key("target")],
                Dockerfile(crate::docker::State::Flags(crate::docker::Instruction::Command)),
            ),
            "    scripts/build --use \\" => (
                [Function("scripts/build"), Number("--use")],
                Shell(crate::shell::State::Continued),
            ),
            "    && scripts/ship /out" => [Operator("&&"), Function("scripts/ship")],
        }

        fn a_healthcheck_runs_the_cmd_after_its_flags() {
            "HEALTHCHECK --interval=5s \\" => (
                [Keyword("HEALTHCHECK"), Key("--interval")],
                Dockerfile(crate::docker::State::Flags(crate::docker::Instruction::Deferred)),
            ),
            "    CMD curl -f localhost" => [Keyword("CMD"), Function("curl"), Number("-f")],
        }

        fn a_backslash_continues_the_pairs_of_an_instruction() {
            "ENV A=1 \\" => ([Keyword("ENV"), Key("A")], Dockerfile(crate::docker::State::Continued(crate::docker::Instruction::Pairs))),
            "    B=2" => [Key("B")],
        }
    }
}
