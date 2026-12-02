use crate::{Carried, Lexer, Token};

/// The steps of a script.
const STEPS: &[&str] = &[
    "size", "window", "open", "add", "wait", "quick", "type", "key", "at", "drag", "scroll", "shot",
];

/// The words that a step takes as its options, such as `settled` in `wait settled`.
const OPTIONS: &[&str] = &["fullscreen", "windowed", "settled", "on", "off", "hover", "right"];

/// The modifiers of a chord, such as `cmd` in `cmd+shift+p`.
const MODIFIERS: &[&str] = &["cmd", "shift", "alt", "option", "ctrl"];

impl<'t> Lexer<'t> {
    /// Colors a line of a script that the editor plays.
    ///
    /// A line whose first word is not a step is left plain, as the editor stops at it.
    pub(crate) fn play(&mut self) -> Carried {
        let Some(end) = self.trim_comment() else { return Carried::Code };
        let from = self.at;
        let step = self.word_to(end);
        if !STEPS.iter().any(|known| known.as_bytes() == step) {
            self.at = end;
            return Carried::Code;
        }
        self.push(from, Token::Keyword);
        self.skip_blanks();
        self.at = self.at.min(end);
        match step {
            b"open" | b"add" => self.at = end,
            b"key" => self.play_chord(end),
            b"shot" => {
                let name = self.at;
                self.word_to(end);
                self.push(name, Token::Defined);
                self.play_arguments(end);
            }
            _ => self.play_arguments(end),
        }
        Carried::Code
    }

    /// Colors the arguments up to `end`, which are numbers, durations, quoted texts and options.
    ///
    /// Only a quoted text is a string, so a bare word that is not a number or an option stays plain.
    fn play_arguments(&mut self, end: usize) {
        let text = self.text;
        while self.at < end {
            self.skip_blanks();
            let from = self.at;
            if text[from] == b'"' {
                self.at += 1;
                self.string(b"\"", true);
                self.at = self.at.min(end);
                self.push(from, Token::String);
                continue;
            }
            let word = self.word_to(end);
            if number(word) {
                self.push(from, Token::Number);
            } else if OPTIONS.iter().any(|known| known.as_bytes() == word) {
                self.push(from, Token::Builtin);
            } else if word.is_empty() {
                self.step();
            }
        }
    }

    /// Colors a chord up to `end`, such as `cmd+shift+p`.
    fn play_chord(&mut self, end: usize) {
        let text = self.text;
        while self.at < end {
            let from = self.at;
            self.at += text[from..end].iter().take_while(|&&b| b != b'+').count();
            if MODIFIERS.iter().any(|known| known.as_bytes() == &text[from..self.at]) {
                self.push(from, Token::Builtin);
            }
            if self.at < end {
                let plus = self.at;
                self.at += 1;
                self.push(plus, Token::Operator);
            }
        }
    }
}

/// Whether `word` is a number such as `-120` or `1.5`, or a duration such as `300ms` or `2s`.
fn number(word: &[u8]) -> bool {
    let digits = word.strip_suffix(b"ms").or_else(|| word.strip_suffix(b"s")).unwrap_or(word);
    let digits = digits.strip_prefix(b"-").unwrap_or(digits);
    digits.first().is_some_and(u8::is_ascii_digit)
        && digits.iter().all(|&b| b.is_ascii_digit() || b == b'.')
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Play)]

        fn a_step_is_a_keyword_and_its_numbers_and_durations_are_numbers() {
            "size 1100 760" => [Keyword("size"), Number("1100"), Number("760")],
            "scroll -600" => [Keyword("scroll"), Number("-600")],
            "wait 1.5s" => [Keyword("wait"), Number("1.5s")],
            "wait 300ms" => [Keyword("wait"), Number("300ms")],
            "drag 10 20 30 40" => [Keyword("drag"), Number("10"), Number("20"), Number("30"), Number("40")],
        }

        fn a_steps_options_are_builtins() {
            "wait settled" => [Keyword("wait"), Builtin("settled")],
            "window fullscreen" => [Keyword("window"), Builtin("fullscreen")],
            "quick on" => [Keyword("quick"), Builtin("on")],
            "at 700 500 hover" => [Keyword("at"), Number("700"), Number("500"), Builtin("hover")],
            "at 30 40 right" => [Keyword("at"), Number("30"), Number("40"), Builtin("right")],
        }

        fn a_quoted_text_is_a_string_with_its_escapes() {
            r#"type "say \"hi\"\n""# => [Keyword("type"), String(r#""say \"hi\"\n""#)],
            r#"type "open"# => [Keyword("type"), String(r#""open"#)],
        }

        fn a_shot_defines_its_name_and_quotes_its_caption() {
            r#"shot colored "A C# file""# => [Keyword("shot"), Defined("colored"), String(r#""A C# file""#)],
            "shot bare" => [Keyword("shot"), Defined("bare")],
        }

        fn a_step_may_end_in_blanks_or_hold_a_form_feed() {
            "shot " => [Keyword("shot")],
            "key  " => [Keyword("key")],
            "wait \u{c}2s " => [Keyword("wait"), Number("2s")],
        }

        fn a_path_is_plain() {
            "open src/Store.cs" => [Keyword("open")],
            "add second" => [Keyword("add")],
        }

        fn a_chords_modifiers_are_colored() {
            "key cmd+shift+p" => [Keyword("key"), Builtin("cmd"), Operator("+"), Builtin("shift"), Operator("+")],
            "key escape" => [Keyword("key")],
        }

        fn a_comment_and_an_unknown_step_are_not_steps() {
            "# The method below" => [Comment("# The method below")],
            "  # indented" => [Comment("# indented")],
            "click 10 20" => [],
            "" => [],
        }
    }
}
