//! The numbers and constants of a line that a program printed.
//!
//! A printed line is colored only at a literal that stands as its own word, such as the `3` of `the value is: 3`.
//! Its strings, keywords and brackets stay plain.

use std::ops::Range;

use crate::{Lang, Token};

/// The chars before a `-` that let the `-` sign the next number.
const SIGNED_AFTER: &str = "([{,=:";

/// The units that a number takes in where they touch it.
const UNITS: &str = "%$€£¥₹₩₽₺₪¢₫₱₴₦฿";

impl Lang {
    /// The words that a program in the language prints for its constants.
    ///
    /// Each is the word that the language prints, which may differ from the word in its source:
    ///
    ///   - C# prints `True` for `true`;
    ///   - Python prints `nan`, pandas `NaN` and `NaT`, and both print `inf`;
    ///   - Rust prints `None` for an empty `Option`, which its lexer colors as a type.
    ///
    /// A template prints the constants of its host.
    pub fn constants(self) -> &'static [&'static str] {
        match self {
            Lang::Toml | Lang::C | Lang::Coq => &["true", "false"],
            Lang::Json | Lang::Yaml | Lang::Hcl | Lang::HclTemplate | Lang::Dafny | Lang::Java => {
                &["true", "false", "null"]
            }
            Lang::Ruby | Lang::Go | Lang::Swift | Lang::Clojure => &["true", "false", "nil"],
            Lang::JavaScript | Lang::TypeScript | Lang::Zig => {
                &["true", "false", "null", "undefined"]
            }
            Lang::ObjC => &["true", "false", "YES", "NO", "nil"],
            Lang::Rust => &["true", "false", "None"],
            Lang::Lean => &["true", "false", "none"],
            Lang::CSharp => &["True", "False"],
            Lang::Python => &["True", "False", "None", "nan", "NaN", "NaT", "inf"],
            Lang::Haskell => &["True", "False", "Nothing"],
            Lang::CommonLisp => &["T", "NIL"],
            Lang::Template(_, host) => host.lang().map_or(&[], Lang::constants),
            _ => &[],
        }
    }
}

/// The numbers and the `constants` of the line `text` that a program printed.
///
/// The constants are the words that the program's language prints for its constants, which are colored as keywords.
///
/// A literal counts only where no letter, digit, `_` or `.` touches it, so `x86`, `file_2.txt` and `v1.2.3` have none.
/// A number takes in a unit of [`UNITS`] that touches it on either side, as in `$1.50`, `3€` and `100%`.
pub fn literals(constants: &[&str], text: &str) -> Vec<(Range<usize>, Token)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut before: Option<char> = None;
    // The end of the number last read, inside which a `-` such as an exponent's starts no number of its own.
    let mut read = 0;
    for (at, c) in text.char_indices() {
        let free = at >= read && !before.is_some_and(|b| joins(b) || b == '.');
        before = Some(c);
        if !free {
            continue;
        }
        if c.is_ascii_digit() {
            read = number(bytes, at);
            let unit = |c: Option<char>| c.filter(|&c| UNITS.contains(c)).map_or(0, char::len_utf8);
            let end = read + unit(text[read..].chars().next());
            if ends(text, end) {
                let start = at - unit(text[..at].chars().next_back());
                tokens.push((signed(text, start)..end, Token::Number));
            }
        } else if c.is_alphabetic() {
            let end = text[at..].find(|c: char| !joins(c)).map_or(text.len(), |n| at + n);
            if constants.contains(&&text[at..end]) {
                tokens.push((at..end, Token::Keyword));
            }
        }
    }
    tokens
}

/// Whether `c` belongs to the word that it touches.
fn joins(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether a number may end at byte `end` of `text`, which a letter, a digit, `_` or a `.` before a digit forbid.
fn ends(text: &str, end: usize) -> bool {
    let mut after = text[end..].chars();
    match after.next() {
        Some('.') => !after.next().is_some_and(|c| c.is_ascii_digit()),
        Some(c) => !joins(c),
        None => true,
    }
}

/// Locates where the number at byte `at` of `text` starts, taking in a `-` just before where the `-` signs the number.
fn signed(text: &str, at: usize) -> usize {
    let Some(head) = text[..at].strip_suffix('-') else { return at };
    match head.chars().next_back() {
        None => at - 1,
        Some(c) if c.is_whitespace() || SIGNED_AFTER.contains(c) => at - 1,
        Some(_) => at,
    }
}

/// Scans past the Python number that starts at byte `at`.
///
/// It reads a hexadecimal, octal or binary integer, or a decimal with an optional fraction and exponent. A `_` counts
/// only between two digits.
fn number(bytes: &[u8], at: usize) -> usize {
    let digits = |from: usize, digit: fn(&u8) -> bool| {
        let mut end = from;
        while bytes.get(end).is_some_and(digit)
            || end > from && bytes.get(end) == Some(&b'_') && bytes.get(end + 1).is_some_and(digit)
        {
            end += 1;
        }
        end
    };
    let decimal: fn(&u8) -> bool = u8::is_ascii_digit;
    let radix: Option<fn(&u8) -> bool> = match bytes.get(at..at + 2) {
        Some([b'0', b'x' | b'X']) => Some(u8::is_ascii_hexdigit),
        Some([b'0', b'o' | b'O']) => Some(|b| (b'0'..=b'7').contains(b)),
        Some([b'0', b'b' | b'B']) => Some(|b| matches!(b, b'0' | b'1')),
        _ => None,
    };
    if let Some(digit) = radix {
        let end = digits(at + 2, digit);
        // A lone `0x` is the `0` of a word, which the `x` after it rules out.
        return if end > at + 2 { end } else { at + 1 };
    }
    let mut end = digits(at, decimal);
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(decimal) {
        end = digits(end + 1, decimal);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        if bytes.get(end + 1 + sign).is_some_and(decimal) {
            end = digits(end + 1 + sign, decimal);
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYTHON: &[&str] = &["True", "False", "None"];

    fn colored(text: &str) -> Vec<&str> {
        with(PYTHON, text)
    }

    fn with<'t>(constants: &[&str], text: &'t str) -> Vec<&'t str> {
        literals(constants, text).into_iter().map(|(range, _)| &text[range]).collect()
    }

    #[test]
    fn a_number_that_stands_as_a_word_is_colored() {
        assert_eq!(colored("the value is: 3"), ["3"]);
        assert_eq!(colored("Epoch 3/10 loss 0.42"), ["3", "10", "0.42"]);
        assert_eq!(colored("rate 1e-5, mask 0x1f, n=1_000"), ["1e-5", "0x1f", "1_000"]);
        assert_eq!(colored("done in 3."), ["3"]);
        assert_eq!(colored("100% of 5"), ["100%", "5"]);
    }

    #[test]
    fn a_minus_signs_a_number_only_where_it_starts_a_value() {
        assert_eq!(colored("-2.5 and (-1) and x=-4"), ["-2.5", "-1", "-4"]);
        assert_eq!(colored("2026-12-05"), ["2026", "12", "05"]);
    }

    #[test]
    fn a_digit_inside_a_word_or_a_dotted_version_is_not_colored() {
        for text in ["x86", "file_2.txt", "v1.2.3", "1.2.3", "1st", "3e", "0x", "a.5", "1j"] {
            assert_eq!(colored(text), Vec::<&str>::new(), "{text}");
        }
    }

    #[test]
    fn true_false_and_none_are_colored_as_whole_words_only() {
        let text = "ok: True, missing: None, NoneType, Falsey, not_True";
        assert_eq!(colored(text), ["True", "None"]);
        assert_eq!(literals(PYTHON, "False")[0].1, Token::Keyword);
        assert_eq!(literals(PYTHON, "7")[0].1, Token::Number);
    }

    #[test]
    fn python_colors_the_missing_and_infinite_values_that_it_prints() {
        let text = "loss nan, max -inf, NaN NaT nano info";
        assert_eq!(with(Lang::Python.constants(), text), ["nan", "inf", "NaN", "NaT"]);
    }

    #[test]
    fn quotes_comments_and_keywords_in_prose_stay_plain() {
        assert_eq!(colored("don't stop at 3 # item #4 is in the list"), ["3", "4"]);
    }

    #[test]
    fn a_literal_after_a_char_of_many_bytes_keeps_its_byte_range() {
        let text = "→ 42 é7";
        assert_eq!(literals(PYTHON, text), [(4..6, Token::Number)]);
    }

    #[test]
    fn a_number_takes_in_a_percent_or_currency_sign_that_touches_it() {
        assert_eq!(colored("$1.50, 3€, ¥200 and 100%"), ["$1.50", "3€", "¥200", "100%"]);
        assert_eq!(colored("down -$5 (-12%)"), ["-$5", "-12%"]);
        assert_eq!(colored("US$5 and 5 % and 1,50 €"), ["$5", "5", "1", "50"]);
        assert_eq!(colored("5ms 2GB 4b825dc 5%off"), Vec::<&str>::new());
    }

    #[test]
    fn a_run_without_constants_colors_its_numbers_alone() {
        assert_eq!(with(&[], "ok True true null 3 passed"), ["3"]);
    }
}
