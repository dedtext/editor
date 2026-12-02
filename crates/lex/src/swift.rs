use crate::clike::{Byte, CLike, Pending, Syntax};
use crate::{After, Carried, Fraction, Lexer, Token, name_byte};

/// The state that a line of Swift carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside `depth` block comments.
    Block { depth: u32 },
    /// Inside a multi-line string.
    Multiline { hashes: u8 },
}

#[derive(Default)]
pub(crate) struct Swift {
    pending: Pending,
}

impl CLike<'_> for Swift {
    const SYNTAX: Syntax<'static> = Syntax {
        nests: true,
        quotes: b"",
        fraction: Fraction::BeforeDigit,
        hex_float: true,
        leading_dot: false,
        extra: b"\"#@$`",
        ..Syntax::C
    };

    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        match carried {
            Carried::Swift(State::Block { depth }) => lexer.comment(self, 0, depth, false),
            Carried::Swift(State::Multiline { hashes }) => {
                let closed = lexer.swift_quoted(3, usize::from(hashes));
                lexer.push(0, Token::String);
                (!closed).then_some(carried)
            }
            // A shebang is a comment on the first line of a script.
            Carried::Code if lexer.at(b"#!") => {
                lexer.color_rest(0, Token::Comment);
                Some(Carried::Code)
            }
            _ => None,
        }
    }

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            b'"' | b'#' => {
                if let Some(left) = lexer.swift_pound_or_string(from) {
                    return Byte::Open(left);
                }
            }
            b'@' if lexer.peek(1).is_some_and(name_byte) => {
                lexer.at += 1;
                lexer.word();
                lexer.push(from, Token::Decorator);
            }
            // A closure's argument such as `$0` is a name, so its digits are not a number.
            b'$' => {
                lexer.at += 1;
                lexer.word();
            }
            // A name in backticks, such as `` `default` ``, is a name even where its word is a keyword.
            b'`' => {
                lexer.at += 1;
                lexer.string(b"`", false);
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let was = self.pending.at(lexer, from);
        let word = lexer.word();
        let token = match word {
            _ if was == After::Type && !keyword(word) => Some(Token::Type),
            // A contextual keyword such as `get` is a name after `func`.
            _ if was == After::Function => Some(Token::Function),
            word if keyword(word) => Some(Token::Keyword),
            "true" | "false" | "nil" => Some(Token::Keyword),
            "self" | "super" => Some(Token::Builtin),
            word if word.starts_with(|c: char| c.is_ascii_uppercase()) => Some(Token::Type),
            _ if lexer.peek(0) == Some(b'(') => Some(Token::Function),
            _ => None,
        };
        let after = match word {
            "class" | "struct" | "enum" | "protocol" | "extension" | "actor" | "typealias"
            | "associatedtype" => After::Type,
            "func" => After::Function,
            _ => After::Nothing,
        };
        self.pending = Pending { after, end: lexer.at };
        if let Some(token) = token {
            lexer.push(from, token);
        }
        None
    }

    fn block(depth: u32, _doc: bool) -> Carried {
        Carried::Swift(State::Block { depth })
    }
}

impl Lexer<'_> {
    /// Reads a string, a directive or a macro at `from`.
    ///
    /// It returns a state where a multi-line string is still open at the end of the line. A one-line string left open
    /// is colored to the end and carries nothing.
    fn swift_pound_or_string(&mut self, from: usize) -> Option<Carried> {
        let hashes = self.text[self.at..].iter().take_while(|b| **b == b'#').count();
        self.at += hashes;
        if self.peek(0) != Some(b'"') {
            if hashes == 1 && self.peek(0).is_some_and(name_byte) {
                let word = self.word();
                let token = if directive(word) { Token::Keyword } else { Token::Function };
                self.push(from, token);
            }
            return None;
        }
        let quotes = if self.at(b"\"\"\"") { 3 } else { 1 };
        self.at += quotes;
        let closed = self.swift_quoted(quotes, hashes);
        self.push(from, Token::String);
        (!closed && quotes == 3).then(|| {
            Carried::Swift(State::Multiline { hashes: u8::try_from(hashes).unwrap_or(u8::MAX) })
        })
    }

    /// Reads the rest of a string and returns whether it closed on this line.
    ///
    /// A string closes at `quotes` quotes and then `hashes` of `#`, and its escapes start with a backslash and as many
    /// `#`. A string inside an interpolation's hole is read whole, so that its quote does not close the outer one.
    fn swift_quoted(&mut self, quotes: usize, hashes: usize) -> bool {
        let mut depth = 0_u32;
        while let Some(b) = self.peek(0) {
            match b {
                b'(' if depth > 0 => {
                    depth += 1;
                    self.at += 1;
                }
                b')' if depth > 0 => {
                    depth -= 1;
                    self.at += 1;
                }
                b'"' if depth > 0 => {
                    self.at += 1;
                    self.string(b"\"", true);
                }
                b'\\'
                    if self.text[self.at + 1..].iter().take_while(|b| **b == b'#').count()
                        >= hashes =>
                {
                    self.at += 1 + hashes;
                    if self.peek(0) == Some(b'(') {
                        depth += 1;
                        self.at += 1;
                    } else if self.peek(0).is_some() {
                        self.step();
                    }
                }
                b'"' if depth == 0 && self.swift_closes(quotes, hashes) => {
                    self.at += quotes + hashes;
                    return true;
                }
                _ => self.step(),
            }
        }
        false
    }

    /// Whether `quotes` quotes and then `hashes` of `#` start at the cursor.
    fn swift_closes(&self, quotes: usize, hashes: usize) -> bool {
        let rest = &self.text[self.at..];
        rest.len() >= quotes + hashes
            && rest[..quotes].iter().all(|b| *b == b'"')
            && rest[quotes..quotes + hashes].iter().all(|b| *b == b'#')
    }
}

/// Whether `word` is a keyword or a contextual keyword that is seldom a name.
///
/// The contextual words that are common names, such as `copy`, `consume` and `optional`, are left out.
fn keyword(word: &str) -> bool {
    words! {word;
        "actor" "any" "as" "associatedtype" "async" "await" "break" "case" "catch" "class" "continue" "convenience"
        "default" "defer" "deinit" "didSet" "do" "dynamic" "else" "enum" "extension" "fallthrough" "fileprivate" "final"
        "for" "func" "get" "guard" "if" "import" "in" "indirect" "infix" "init" "inout" "internal" "is" "isolated"
        "lazy" "let" "macro" "mutating" "nonisolated" "nonmutating" "open" "operator" "override" "postfix"
        "precedencegroup" "prefix" "private" "protocol" "public" "repeat" "required" "rethrows" "return" "set" "some"
        "static" "struct" "subscript" "switch" "throw" "throws" "try" "typealias" "unowned" "var" "weak" "where" "while"
        "willSet"
    }
}

/// Whether `word` after a `#` is a compiler directive or a condition.
fn directive(word: &str) -> bool {
    words! {word;
        "if" "elseif" "else" "endif" "available" "unavailable" "sourceLocation" "warning" "error" "selector" "keyPath"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Swift)]

        fn keywords_types_constants_and_called_names_are_colored() {
            "public static func get(id: String) async throws -> Int? { return try await find(nil, true) }" => [
                Keyword("public"), Keyword("static"), Keyword("func"), Function("get"), Type("String"),
                Keyword("async"), Keyword("throws"), Type("Int"), Keyword("return"), Keyword("try"), Keyword("await"),
                Function("find"), Keyword("nil"), Keyword("true"),
            ],
            "x = y + z.w" => [],
            "items.map { $0.name }" => [],
            "self.items = Self.empty" => [Builtin("self"), Type("Self")],
        }

        fn the_name_after_a_declaring_keyword_is_a_type_and_after_func_a_function() {
            "final class store: Base" => [Keyword("final"), Keyword("class"), Type("store"), Type("Base")],
            "typealias id = UUID" => [Keyword("typealias"), Type("id"), Type("UUID")],
            "func `default`() {}" => [Keyword("func")],
            "mutating func reset()" => [Keyword("mutating"), Keyword("func"), Function("reset")],
        }

        fn attributes_directives_and_macros_are_colored_apart() {
            "@MainActor @objc(name) func f()" => [
                Decorator("@MainActor"), Decorator("@objc"), Keyword("func"), Function("f"),
            ],
            "#if DEBUG" => [Keyword("#if"), Type("DEBUG")],
            "#Preview {" => [Function("#Preview")],
            "if #available(iOS 17, *) {" => [Keyword("if"), Keyword("#available"), Number("17")],
        }

        fn numbers_with_separators_bases_and_exponents_are_whole_and_ranges_stay_apart() {
            "1_000 0xFF_FF 0b1010 0o17 3.14 1e-9 0x1.8p+3" => [
                Number("1_000"), Number("0xFF_FF"), Number("0b1010"), Number("0o17"), Number("3.14"), Number("1e-9"),
                Number("0x1.8p+3"),
            ],
            "1...5" => [Number("1"), Number("5")],
            "0..<n" => [Number("0")],
            "pair.0" => [Number("0")],
        }

        fn a_string_keeps_its_escapes_and_the_strings_of_its_holes_inside() {
            r#"s = "a \"quoted\" \(f("x)")) word" + y"# => [String(r#""a \"quoted\" \(f("x)")) word""#)],
            "\"open to the end" => [String("\"open to the end")],
        }

        fn a_raw_string_closes_only_at_its_own_number_of_hashes() {
            r###"let r = ##"a "# b \n"## + x"### => [Keyword("let"), String(r###"##"a "# b \n"##"###)],
        }

        fn a_multiline_string_is_carried_to_its_closing_quotes() {
            r#"let s = """"# => ([Keyword("let"), String(r#"""""#)], Swift(State::Multiline { hashes: 0 })),
            r#"    a "quote" and \(x)"# => (
                [String(r#"    a "quote" and \(x)"#)],
                Swift(State::Multiline { hashes: 0 }),
            ),
            r#"    """ + t"# => [String(r#"    """"#)],
            r#"#""""# => ([String(r#"#""""#)], Swift(State::Multiline { hashes: 1 })),
            r#"""" still open"# => ([String(r#"""" still open"#)], Swift(State::Multiline { hashes: 1 })),
            r##"""""#"## => [String(r##"""""#"##)],
        }

        fn a_block_comment_nests_across_lines() {
            "x /* a /* b */ c" => ([Comment("/* a /* b */ c")], Swift(State::Block { depth: 1 })),
            "/* d */ */ let" => [Comment("/* d */ */"), Keyword("let")],
            "let x // note" => [Keyword("let"), Comment("// note")],
        }

        fn a_shebang_is_a_comment() {
            "#!/usr/bin/env swift" => [Comment("#!/usr/bin/env swift")],
        }
    }
}
