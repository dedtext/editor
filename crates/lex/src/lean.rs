use crate::{After, Carried, Lexer, Token};

/// The string or block comment that a line of Lean leaves open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A string in double quotes.
    Quoted,
    /// An interpolated string, inside `depth` braces of its interpolations.
    Interpolated { depth: u32 },
    /// A raw string closed by a double quote and `hashes` of `#`.
    Raw { hashes: u32 },
    /// A block comment inside `depth` openings.
    Block { depth: u32, doc: bool },
}

/// Classifies a name by its text, and tells how the name colors the names that follow.
fn word_token(word: &str) -> Option<(Token, After)> {
    let token = match word {
        "def" | "theorem" | "lemma" | "abbrev" | "instance" | "axiom" | "opaque" | "example"
        | "macro" | "syntax" | "elab" => (Token::Keyword, After::Function),
        "structure" | "class" | "inductive" => (Token::Keyword, After::Type),
        "namespace" | "section" | "end" => (Token::Keyword, After::Module),
        "import" | "open" | "export" => (Token::Keyword, After::Modules),
        "noncomputable" | "private" | "protected" | "partial" | "unsafe" | "mutual" | "where"
        | "extends" | "deriving" | "variable" | "universe" | "set_option" | "attribute"
        | "macro_rules" | "elab_rules" | "notation" | "infix" | "infixl" | "infixr" | "prefix"
        | "postfix" | "scoped" | "local" | "by" | "fun" | "let" | "have" | "show" | "from"
        | "at" | "with" | "match" | "do" | "if" | "then" | "else" | "for" | "in" | "return"
        | "unless" | "mut" | "try" | "catch" | "finally" | "calc" | "suffices" | "using"
        | "hiding" | "renaming" | "termination_by" | "decreasing_by" | "nomatch" | "nofun"
        | "forall" | "exists" | "break" | "continue" => (Token::Keyword, After::Nothing),
        "intro" | "intros" | "exact" | "apply" | "refine" | "rw" | "rwa" | "simp" | "simp_all"
        | "dsimp" | "simpa" | "unfold" | "induction" | "cases" | "rcases" | "obtain"
        | "constructor" | "use" | "omega" | "decide" | "rfl" | "linarith" | "nlinarith"
        | "norm_num" | "ring" | "aesop" | "trivial" | "contradiction" | "assumption"
        | "exfalso" | "specialize" | "generalize" | "subst" | "next" | "case" | "all_goals"
        | "any_goals" | "first" | "repeat" | "exists_intro" | "left" | "right" | "ext"
        | "funext" | "congr" | "positivity" | "gcongr" | "sorry" | "admit" => {
            (Token::Builtin, After::Nothing)
        }
        "true" | "false" | "True" | "False" | "none" => (Token::Keyword, After::Nothing),
        "some" => (Token::Number, After::Nothing),
        "Type" | "Prop" | "Sort" | "Nat" | "Int" | "Bool" | "String" | "Char" | "Float"
        | "Unit" | "List" | "Array" | "Option" | "Fin" | "UInt8" | "UInt16" | "UInt32"
        | "UInt64" | "USize" | "IO" | "Except" | "Id" | "Prod" | "Sum" | "Subtype" | "Rat"
        | "Real" => (Token::Type, After::Nothing),
        _ => return None,
    };
    Some(token)
}

/// Whether `c` is a letter besides ASCII ones that Lean allows in a name.
///
/// It leaves out `λ`, `Π` and `Σ`, which Lean reads as binders.
fn letter_like(c: char) -> bool {
    matches!(c as u32,
        0x3b1..=0x3c9 | 0x391..=0x3a9 | 0x3ca..=0x3fb | 0x1f00..=0x1ffe | 0x2100..=0x214f
        | 0x1d49c..=0x1d59f)
        && !matches!(c, 'λ' | 'Π' | 'Σ')
}

/// Whether `c` is a subscript letter or digit.
fn subscript(c: char) -> bool {
    matches!(c as u32, 0x2080..=0x2089 | 0x2090..=0x209c | 0x1d62..=0x1d6a)
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || letter_like(c)
}

fn name_rest(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '\'' | '!' | '?')
        || letter_like(c)
        || subscript(c)
}

impl<'t> Lexer<'t> {
    pub(crate) fn lean(&mut self, carried: Carried) -> Carried {
        if let Carried::Lean(state) = carried
            && let Some(open) = self.lean_resume(state)
        {
            return Carried::Lean(open);
        }
        let mut after = After::Nothing;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            if matches!(b, b' ' | b'\t' | b'\r') {
                self.at += 1;
                continue;
            }
            let was = std::mem::replace(&mut after, After::Nothing);
            match b {
                b'-' if self.peek(1) == Some(b'-') => {
                    self.color_rest(from, Token::Comment);
                }
                b'/' if self.peek(1) == Some(b'-') => {
                    // A `/--` or `/-!` opens a doc comment, unless it is `/--/`, an empty plain one.
                    let doc =
                        matches!(self.peek(2), Some(b'-' | b'!')) && self.peek(3) != Some(b'/');
                    self.at += 2;
                    let token = if doc { Token::Docstring } else { Token::Comment };
                    let depth = self.nested(from, b"/-", b"-/", 1, token);
                    if depth > 0 {
                        return Carried::Lean(State::Block { depth, doc });
                    }
                }
                b'"' => {
                    self.at += 1;
                    if let Some(open) = self.lean_quoted(from, None) {
                        return Carried::Lean(open);
                    }
                }
                b'\'' => self.lean_char(from),
                b'`' => self.lean_name_literal(from),
                b'@' if self.peek(1) == Some(b'[') => {
                    self.bracketed();
                    self.push(from, Token::Decorator);
                }
                b'#' if self.peek(1).is_some_and(|b| b.is_ascii_alphabetic()) => {
                    // A command such as `#eval` or `#check`.
                    self.at += 1;
                    self.lean_name();
                    self.push(from, Token::Keyword);
                }
                b'0'..=b'9' => {
                    self.rust_number();
                    self.push(from, Token::Number);
                }
                b'(' | b'[' | b'{' | b')' | b']' | b'}' | b',' | b':' => self.at += 1,
                _ => match self.lean_char_at(self.at) {
                    Some(('λ' | '∀' | '∃' | 'Π' | 'Σ', len)) => {
                        self.at += len;
                        self.push(from, Token::Keyword);
                    }
                    Some((c, _)) if name_start(c) || c == '«' => {
                        if let Some(open) = self.lean_word(from, was, &mut after) {
                            return Carried::Lean(open);
                        }
                    }
                    _ => self.step(),
                },
            }
        }
        Carried::Code
    }

    /// Continues what the line before left open, and returns the state left open at the end of this line.
    fn lean_resume(&mut self, state: State) -> Option<State> {
        let open = match state {
            State::Quoted => self.lean_string(None),
            State::Interpolated { depth } => self.lean_string(Some(depth)),
            State::Raw { hashes } => (!self.rust_raw(hashes)).then_some(state),
            State::Block { depth, doc } => {
                let token = if doc { Token::Docstring } else { Token::Comment };
                let depth = self.nested(0, b"/-", b"-/", depth, token);
                return (depth > 0).then_some(State::Block { depth, doc });
            }
        };
        self.push(0, Token::String);
        open
    }

    /// The char that starts at byte `at`, and its length in bytes.
    fn lean_char_at(&self, at: usize) -> Option<(char, usize)> {
        let len = match *self.text.get(at)? {
            0..0x80 => 1,
            0xF0.. => 4,
            0xE0.. => 3,
            _ => 2,
        };
        let c = std::str::from_utf8(self.text.get(at..at + len)?).ok()?.chars().next()?;
        Some((c, len))
    }

    /// Reads a name from the cursor with its dotted parts.
    fn lean_name(&mut self) -> &'t str {
        let from = self.at;
        loop {
            if self.peek(0) == Some(b'\xC2') && self.peek(1) == Some(b'\xAB') {
                // A name in guillemets, such as `«my name»`, may hold any char but its closing one.
                let close = self.text[self.at..].windows(2).position(|pair| pair == "»".as_bytes());
                self.at = close.map_or(self.text.len(), |close| self.at + close + 2);
            } else {
                while let Some((c, len)) = self.lean_char_at(self.at) {
                    if !name_rest(c) {
                        break;
                    }
                    self.at += len;
                }
            }
            let dotted = self.peek(0) == Some(b'.')
                && self.lean_char_at(self.at + 1).is_some_and(|(c, _)| name_start(c) || c == '«');
            if !dotted {
                break;
            }
            self.at += 1;
        }
        let text: &'t [u8] = self.text;
        std::str::from_utf8(&text[from..self.at]).unwrap_or_default()
    }

    /// Reads a name or a prefixed string from `from`.
    ///
    /// It sets `after` by the name, and returns the state of a string left open at the line's end.
    fn lean_word(&mut self, from: usize, was: After, after: &mut After) -> Option<State> {
        if self.peek(0) == Some(b'r') && matches!(self.peek(1), Some(b'"' | b'#')) {
            let hashes = self.text[self.at + 1..].iter().take_while(|b| **b == b'#').count();
            if self.text.get(self.at + 1 + hashes) == Some(&b'"') {
                self.at += hashes + 2;
                let hashes = u32::try_from(hashes).unwrap_or(u32::MAX);
                let closed = self.rust_raw(hashes);
                self.push(from, Token::String);
                return (!closed).then_some(State::Raw { hashes });
            }
        }
        let word = self.lean_name();
        if word.len() == 2 && word.ends_with('!') && self.peek(0) == Some(b'"') {
            // An interpolated string such as `s!"{x}"`, `f!` or `m!`.
            self.at += 1;
            return self.lean_quoted(from, Some(0));
        }
        // A name such as `Nat` after `open` or `namespace` is the module's, though it is also a type.
        let word_coloring =
            word_token(word).filter(|(token, _)| was == After::Nothing || *token == Token::Keyword);
        let token = match word_coloring {
            Some((token, next)) => {
                *after = next;
                Some(token)
            }
            None => match was {
                After::Function => Some(Token::Function),
                After::Type => Some(Token::Class),
                After::Module => Some(Token::Module),
                After::Modules => {
                    *after = After::Modules;
                    Some(Token::Module)
                }
                After::Nothing => None,
            },
        };
        if let Some(token) = token {
            self.push(from, token);
        }
        None
    }

    /// Reads from `from` to the end of a string.
    ///
    /// The string is interpolated where `depth` is some, inside that many braces. It returns the state left open.
    fn lean_quoted(&mut self, from: usize, depth: Option<u32>) -> Option<State> {
        let open = self.lean_string(depth);
        self.push(from, Token::String);
        open
    }

    /// Reads a string to its closing quote.
    ///
    /// Inside the braces of an interpolated string a quote opens a string of its own, which is read past whole.
    fn lean_string(&mut self, depth: Option<u32>) -> Option<State> {
        let Some(mut depth) = depth else {
            return (!self.string(b"\"", true)).then_some(State::Quoted);
        };
        while let Some(b) = self.peek(0) {
            match b {
                b'\\' => self.skip_escape(),
                b'{' => {
                    depth = depth.saturating_add(1);
                    self.at += 1;
                }
                b'}' if depth > 0 => {
                    depth -= 1;
                    self.at += 1;
                }
                b'"' if depth > 0 => {
                    self.at += 1;
                    self.string(b"\"", true);
                }
                b'"' => {
                    self.at += 1;
                    return None;
                }
                _ => self.step(),
            }
        }
        Some(State::Interpolated { depth })
    }

    /// Colors a char literal from the quote at the cursor, or steps past a lone quote without a color.
    fn lean_char(&mut self, from: usize) {
        self.at += 1;
        if self.peek(0) == Some(b'\\') {
            self.escaped_char(from);
            return;
        }
        if let Some((c, len)) = self.lean_char_at(self.at)
            && c != '\''
            && self.text.get(self.at + len) == Some(&b'\'')
        {
            self.at += len + 1;
            self.push(from, Token::String);
        }
    }

    /// Colors a quoted name such as `` `Nat.succ `` or ``` ``List ```, or steps past a backtick that quotes syntax.
    fn lean_name_literal(&mut self, from: usize) {
        self.at += 1;
        if self.peek(0) == Some(b'`') {
            self.at += 1;
        }
        if self.lean_char_at(self.at).is_some_and(|(c, _)| name_start(c) || c == '«') {
            self.lean_name();
            self.push(from, Token::String);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Lean)]

        fn each_kind_of_token_is_colored_as_it_is_spelled() {
            r#"def greet (n : Nat) : String := s!"hi {n}" -- done"# => [
                Keyword("def"), Function("greet"), Type("Nat"), Type("String"), String(r#"s!"hi {n}""#),
                Comment("-- done"),
            ],
            "theorem t : 0 ≤ 1 ∧ True := by simp; exact ⟨rfl⟩" => [
                Keyword("theorem"), Function("t"), Number("0"), Number("1"), Keyword("True"), Keyword("by"),
                Builtin("simp"), Builtin("exact"), Builtin("rfl"),
            ],
            "structure Point where" => [Keyword("structure"), Class("Point"), Keyword("where")],
        }

        fn a_name_keeps_its_primes_marks_subscripts_and_dotted_parts() {
            "h' get! x? x₁ α Nat.succ by'" => [],
            "def x₁' := Nat.succ" => [Keyword("def"), Function("x₁'")],
            "def «a b» := 1" => [Keyword("def"), Function("«a b»"), Number("1")],
        }

        fn binders_are_keywords_but_arrows_are_plain() {
            "fun x => λ y ↦ ∀ z, ∃ w, x → y" => [Keyword("fun"), Keyword("λ"), Keyword("∀"), Keyword("∃")],
        }

        fn imports_and_namespaces_color_their_modules() {
            "import Mathlib.Data.Nat Std" => [Keyword("import"), Module("Mathlib.Data.Nat"), Module("Std")],
            "open Nat in" => [Keyword("open"), Module("Nat"), Keyword("in")],
            "open Std (HashMap)" => [Keyword("open"), Module("Std")],
            "end Inventory" => [Keyword("end"), Module("Inventory")],
            "instance : Repr Foo" => [Keyword("instance")],
        }

        fn attributes_commands_and_quoted_names_are_colored_whole() {
            r#"@[simp, inline "x]"] theorem a"# => [
                Decorator(r#"@[simp, inline "x]"]"#), Keyword("theorem"), Function("a"),
            ],
            "#eval f #[1]" => [Keyword("#eval"), Number("1")],
            "[`Nat.succ, ``List.map]" => [String("`Nat.succ"), String("``List.map")],
            "`(x + $n)" => [],
        }

        fn a_char_is_a_string_but_a_quote_after_a_name_is_part_of_it() {
            r"['a', '\n', '\'', '∀', '\u{1F600}'] h'" => [
                String("'a'"), String(r"'\n'"), String(r"'\''"), String("'∀'"), String(r"'\u{1F600}'"),
            ],
        }

        fn numbers_take_a_radix_an_exponent_and_one_fraction() {
            "0xFF 0b101 1.5e-6 2.5 p.1.2" => [
                Number("0xFF"), Number("0b101"), Number("1.5e-6"), Number("2.5"), Number("1"), Number("2"),
            ],
        }

        fn a_nested_block_comment_is_carried_until_its_last_close() {
            "x /- a /- b -/ c" => ([Comment("/- a /- b -/ c")], Lean(State::Block { depth: 1, doc: false })),
            "/- d -/ still -/ def" => [Comment("/- d -/ still -/"), Keyword("def")],
        }

        fn a_doc_comment_is_colored_as_a_doc_across_its_lines() {
            "/-- A doc" => ([Docstring("/-- A doc")], Lean(State::Block { depth: 1, doc: true })),
            "end -/" => [Docstring("end -/")],
            "/-! Module -/" => [Docstring("/-! Module -/")],
            "/--/ x" => [Comment("/--/")],
        }

        fn a_string_left_open_is_carried_to_its_close() {
            r#"def s := "one \"# => ([Keyword("def"), Function("s"), String(r#""one \"#)], Lean(State::Quoted)),
            "two\" -- x" => [String("two\""), Comment("-- x")],
            r#"def s := "one \"# => ([Keyword("def"), Function("s"), String(r#""one \"#)], Lean(State::Quoted)),
            "  two\" -- x" => [String("  two\""), Comment("-- x")],
            r#"def h := r#"a "quoted" "# => (
                [Keyword("def"), Function("h"), String(r#"r#"a "quoted" "#)],
                Lean(State::Raw { hashes: 1 }),
            ),
            "\"# def" => [String("\"#"), Keyword("def")],
        }

        fn a_quote_inside_an_interpolation_does_not_close_its_string() {
            r#"s!"a {f "x}"} b" ++ c"# => [String(r#"s!"a {f "x}"} b""#)],
            "s!\"a {f" => ([String("s!\"a {f")], Lean(State::Interpolated { depth: 1 })),
            "x} b\" def" => [String("x} b\""), Keyword("def")],
        }
    }
}
