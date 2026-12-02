use crate::{After, Carried, Lexer, Token};

/// The state that a line of Haskell carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A string whose line ended in the backslash of a gap.
    Gap,
    /// A block comment inside `depth` openings.
    Block { depth: u32, doc: bool },
    /// A pragma such as `{-# LANGUAGE GADTs #-}`.
    Pragma,
}

/// The bytes that make up an operator, such as `>>=`, `<$>` or `::`.
const SYMBOLS: &[u8] = b"!#$%&*+./<=>?@\\^|-~:";

/// Whether `word` is a keyword of Haskell or of a common extension, and how the keyword colors the names that follow.
fn keyword(word: &str) -> Option<After> {
    #[rustfmt::skip]
    let after = match word {
        "module" | "import" => After::Modules,
        "data" | "newtype" | "type" | "class" | "family" => After::Type,
        "where" | "let" | "in" | "do" | "mdo" | "case" | "of" | "if" | "then" | "else"
        | "instance" | "deriving" | "forall" | "foreign" | "infix" | "infixl" | "infixr"
        | "default" | "otherwise" => After::Nothing,
        _ => return None,
    };
    Some(after)
}

/// Whether `word` is a common function of the Prelude or of `Control.Monad`.
fn builtin(word: &str) -> bool {
    words! {word;
        "return" "pure" "print" "putStrLn" "putStr" "getLine" "show" "read" "error" "undefined" "fmap" "map" "filter"
        "foldr" "foldl" "foldl'" "mapM" "mapM_" "forM" "forM_" "sequence" "sequence_" "traverse" "traverse_" "when"
        "unless" "not" "fst" "snd" "head" "tail" "length" "null" "elem" "zip" "zipWith" "concat" "concatMap" "reverse"
        "lookup" "maybe" "either" "id" "const" "flip" "seq" "fromIntegral" "toEnum" "fromEnum" "max" "min" "succ" "pred"
        "div" "mod" "quot" "rem"
    }
}

/// Whether `b` may continue a name.
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'\'' || b >= 0x80
}

impl<'t> Lexer<'t> {
    pub(crate) fn haskell(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::Haskell(State::Gap) => {
                if let Some(open) = self.haskell_string(0) {
                    return Carried::Haskell(open);
                }
            }
            Carried::Haskell(State::Block { depth, doc }) => {
                let token = if doc { Token::Docstring } else { Token::Comment };
                let depth = self.nested(0, b"{-", b"-}", depth, token);
                if depth > 0 {
                    return Carried::Haskell(State::Block { depth, doc });
                }
            }
            Carried::Haskell(State::Pragma) if !self.closes(0, b"#-}", Token::Decorator) => {
                return carried;
            }
            _ => {}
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
                // A directive of the C preprocessor.
                b'#' if from == 0 && self.peek(1).is_some_and(|b| b.is_ascii_alphabetic()) => {
                    self.at += 1;
                    self.word();
                    self.push(from, Token::Keyword);
                }
                b'-' if self.haskell_comment() => {
                    // A Haddock comment is written `-- |`, `-- ^`, `-- $` or `-- *`.
                    let mark = self.text[self.at..].iter().find(|b| !matches!(b, b' ' | b'-'));
                    let doc = matches!(mark, Some(b'|' | b'^' | b'$' | b'*'));
                    self.color_rest(from, if doc { Token::Docstring } else { Token::Comment });
                }
                b'{' if self.peek(1) == Some(b'-') => {
                    self.at += 2;
                    if self.peek(0) == Some(b'#') {
                        if !self.closes(from, b"#-}", Token::Decorator) {
                            return Carried::Haskell(State::Pragma);
                        }
                        continue;
                    }
                    let mark = self.text[self.at..].iter().find(|b| **b != b' ');
                    let doc = matches!(mark, Some(b'|' | b'^' | b'$' | b'*'));
                    let token = if doc { Token::Docstring } else { Token::Comment };
                    let depth = self.nested(from, b"{-", b"-}", 1, token);
                    if depth > 0 {
                        return Carried::Haskell(State::Block { depth, doc });
                    }
                }
                b'"' => {
                    self.at += 1;
                    if let Some(open) = self.haskell_string(from) {
                        return Carried::Haskell(open);
                    }
                }
                b'\'' => self.haskell_char(from),
                b'`' => {
                    // A function used as an operator, such as `` `div` ``.
                    let close = self.text[from + 1..].iter().position(|b| *b == b'`');
                    match close {
                        Some(close) => {
                            self.at = from + close + 2;
                            self.push(from, Token::Operator);
                        }
                        None => self.at += 1,
                    }
                }
                b'0'..=b'9' => {
                    self.rust_number();
                    self.push(from, Token::Number);
                }
                b'A'..=b'Z' => self.haskell_constructor(from, was, &mut after),
                b if b == b'_' || b.is_ascii_lowercase() || b >= 0x80 => {
                    self.haskell_word(from, was, &mut after);
                }
                b if SYMBOLS.contains(&b) => {
                    while self.peek(0).is_some_and(|b| SYMBOLS.contains(&b)) {
                        self.at += 1;
                    }
                    self.push(from, Token::Operator);
                }
                // Brackets end the names of an import, though a list of imported names follows them.
                _ => self.at += 1,
            }
        }
        Carried::Code
    }

    /// Whether the dashes at the cursor start a comment.
    fn haskell_comment(&self) -> bool {
        let dashes = self.text[self.at..].iter().take_while(|b| **b == b'-').count();
        dashes >= 2 && !self.peek(dashes).is_some_and(|b| SYMBOLS.contains(&b))
    }

    /// Reads a string to its closing quote from the cursor.
    ///
    /// A string is open at the end of a line only where it ends in the backslash of a gap, which the next line closes.
    fn haskell_string(&mut self, from: usize) -> Option<State> {
        let closed = self.string(b"\"", true);
        self.push(from, Token::String);
        (!closed && self.text.ends_with(b"\\")).then_some(State::Gap)
    }

    /// Colors a char literal from the quote at the cursor.
    ///
    /// Template Haskell quotes a name as `'map` or a type as `''Int`, and neither closes. A quoted name stays plain.
    fn haskell_char(&mut self, from: usize) {
        self.at += 1;
        if self.peek(0) == Some(b'\\') {
            self.escaped_char(from);
            return;
        }
        let len = match self.peek(0) {
            Some(0..0x80) => 1,
            Some(0xF0..) => 4,
            Some(0xE0..) => 3,
            Some(_) => 2,
            None => return,
        };
        if self.peek(len) == Some(b'\'') && self.peek(0) != Some(b'\'') {
            self.at += len + 1;
            self.push(from, Token::String);
        } else if self.peek(0).is_some_and(|b| b == b'_' || b.is_ascii_lowercase()) {
            self.haskell_name();
        }
    }

    /// Reads and colors a name that starts in lowercase.
    fn haskell_word(&mut self, from: usize, was: After, after: &mut After) {
        let word = self.haskell_name();
        // A name of GHC's primitives ends in `#`, as in `Int#`, where `MagicHash` is on.
        while self.peek(0) == Some(b'#') && !self.peek(1).is_some_and(|b| SYMBOLS.contains(&b)) {
            self.at += 1;
        }
        let token = if was == After::Modules && matches!(word, "qualified" | "as" | "hiding") {
            *after = After::Modules;
            Some(Token::Keyword)
        } else if let Some(next) = keyword(word) {
            *after = next;
            Some(Token::Keyword)
        } else if from == 0 {
            Some(Token::Function)
        } else if builtin(word) {
            Some(Token::Builtin)
        } else {
            None
        };
        if let Some(token) = token {
            self.push(from, token);
        }
    }

    /// Reads a name that starts in uppercase with the parts of a qualified name.
    ///
    /// A name after `module` or `import` is a module, the one after `data` or `class` is the type that it defines, and
    /// any other is a type or a constructor. The qualifier of a name that ends in lowercase or an operator is a module.
    fn haskell_constructor(&mut self, from: usize, was: After, after: &mut After) {
        let end = loop {
            self.haskell_name();
            if self.peek(0) != Some(b'.') || !self.peek(1).is_some_and(|b| b.is_ascii_uppercase()) {
                break self.at;
            }
            self.at += 1;
        };
        let qualifies = self.peek(0) == Some(b'.')
            && self
                .peek(1)
                .is_some_and(|b| b == b'_' || b.is_ascii_lowercase() || SYMBOLS.contains(&b));
        if qualifies && was != After::Modules {
            // The qualifier and its dot, and then the name after it is read on its own.
            self.at += 1;
            self.push(from, Token::Module);
            return;
        }
        self.at = end;
        let token = match (was, &self.text[from..end]) {
            (After::Modules, _) => {
                *after = After::Modules;
                Token::Module
            }
            (After::Type, _) => Token::Class,
            (_, b"True" | b"False") => Token::Keyword,
            _ => Token::Type,
        };
        self.push(from, token);
    }

    /// Reads a name from the cursor, with its digits, underscores and primes.
    fn haskell_name(&mut self) -> &'t str {
        let from = self.at;
        while self.peek(0).is_some_and(name_byte) {
            self.at += 1;
        }
        let text: &'t [u8] = self.text;
        std::str::from_utf8(&text[from..self.at]).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Haskell)]

        fn a_top_level_name_is_a_function_and_a_type_is_a_type() {
            "restock :: String -> Int -> Stock" => [
                Function("restock"), Operator("::"), Type("String"), Operator("->"), Type("Int"), Operator("->"),
                Type("Stock"),
            ],
            "  where go x = return x" => [Keyword("where"), Operator("="), Builtin("return")],
        }

        fn a_declaration_colors_the_type_that_it_defines() {
            "data Item = Item deriving Show" => [
                Keyword("data"), Class("Item"), Operator("="), Type("Item"), Keyword("deriving"), Type("Show"),
            ],
            "class Priced a where" => [Keyword("class"), Class("Priced"), Keyword("where")],
        }

        fn an_import_colors_its_modules_and_its_own_keywords() {
            "import qualified Data.Map.Strict as Map (insert)" => [
                Keyword("import"), Keyword("qualified"), Module("Data.Map.Strict"), Keyword("as"), Module("Map"),
            ],
            "f as = as" => [Function("f"), Operator("=")],
        }

        fn a_qualified_name_colors_its_qualifier_as_a_module() {
            "  Map.insert k v . Map.empty" => [Module("Map."), Operator("."), Module("Map.")],
            "  x Map.! k" => [Module("Map."), Operator("!")],
            "  Map.Map" => [Type("Map.Map")],
        }

        fn dashes_start_a_comment_unless_a_symbol_follows_them() {
            "  x -- note" => [Comment("-- note")],
            "  x --> y" => [Operator("-->")],
            "  x ---- y" => [Comment("---- y")],
            "-- | Docs." => [Docstring("-- | Docs.")],
            "  -- ^ Field." => [Docstring("-- ^ Field.")],
        }

        fn a_block_comment_nests_across_lines() {
            "  {- a {- b -} c" => ([Comment("{- a {- b -} c")], Haskell(State::Block { depth: 1, doc: false })),
            "d -} 1" => [Comment("d -}"), Number("1")],
            "{-| Docs" => ([Docstring("{-| Docs")], Haskell(State::Block { depth: 1, doc: true })),
        }

        fn a_pragma_is_a_decorator_across_lines() {
            "{-# LANGUAGE GADTs #-}" => [Decorator("{-# LANGUAGE GADTs #-}")],
            "{-# LANGUAGE GADTs," => ([Decorator("{-# LANGUAGE GADTs,")], Haskell(State::Pragma)),
            "  LambdaCase #-}" => [Decorator("  LambdaCase #-}")],
        }

        fn a_string_spans_lines_only_through_a_gap() {
            r#"s = "a \"b\" \"# => ([Function("s"), Operator("="), String(r#""a \"b\" \"#)], Haskell(State::Gap)),
            r#"  \c" ++ d"# => [String(r#"  \c""#), Operator("++")],
            "s = \"open" => [Function("s"), Operator("="), String("\"open")],
        }

        fn a_char_is_a_string_but_a_prime_or_a_quoted_name_is_not() {
            r"  ['a', '\n', '\'', 'λ'] x' foldl' 'map ''Int" => [
                String("'a'"), String(r"'\n'"), String(r"'\''"), String("'λ'"), Builtin("foldl'"), Type("Int"),
            ],
        }

        fn numbers_operators_and_infix_functions_are_colored() {
            "  0xFF + 1_000 * 2.5e-3 `div` n" => [
                Number("0xFF"), Operator("+"), Number("1_000"), Operator("*"), Number("2.5e-3"), Operator("`div`"),
            ],
            "  True && False" => [Keyword("True"), Operator("&&"), Keyword("False")],
        }

        fn a_directive_of_the_preprocessor_is_a_keyword() {
            "#if MIN_VERSION_base(4,8,0)" => [
                Keyword("#if"), Type("MIN_VERSION_base"), Number("4"), Number("8"), Number("0"),
            ],
        }
    }
}
