//! A shared lexing loop for C-like languages.

use crate::{After, Carried, Fraction, Lexer, Token};

/// An outcome of a language's hook for the byte at the cursor.
pub(crate) enum Byte {
    /// It left the byte to the shared loop.
    Shared,
    /// It read past the byte and what the byte starts.
    Read,
    /// It read past what the byte starts and gives the next line's state.
    Open(Carried),
}

/// The coloring that the last keyword gives the name after it.
///
/// The coloring is an [`After`] unless a lexer has kinds of its own, whose default colors nothing.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pending<A = After> {
    pub(crate) after: A,
    /// Where the keyword ends.
    pub(crate) end: usize,
}

impl<A: Copy + Default + PartialEq> Pending<A> {
    /// Resolves the coloring for the name at `from`.
    pub(crate) fn at(self, lexer: &Lexer<'_>, from: usize) -> A {
        let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\r');
        if self.after != A::default() && lexer.text[self.end..from].iter().all(blank) {
            self.after
        } else {
            A::default()
        }
    }
}

// The classes of byte that `Syntax::classes` tells apart.
const OTHER: u8 = 0;
const BLANK: u8 = 1;
/// A byte that starts a name, which is a letter, `_` or a byte of a char outside ASCII.
const NAME: u8 = 2;
const DIGIT: u8 = 3;
/// A `.` that starts a number before a digit.
const DOT: u8 = 4;
/// The first byte of a comment's opener.
const COMMENT: u8 = 5;
const QUOTE: u8 = 6;
/// The flag of a byte that [`CLike::extra`] reads first.
const EXTRA: u8 = 0x80;

/// The marks of a C-like language that the shared loop of [`Lexer::scan`] reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Syntax<'a> {
    /// The opener of a line comment, or empty.
    pub(crate) line: &'a [u8],
    /// The opener and the closer of a block comment, or empty.
    pub(crate) block: [&'a [u8]; 2],
    pub(crate) nests: bool,
    pub(crate) quotes: &'a [u8],
    /// The bytes besides letters, digits, `_` and `.` that a number may contain, such as the `'` between C's digits.
    pub(crate) digits: &'a [u8],
    /// The places where a `.` continues a number.
    pub(crate) fraction: Fraction,
    /// Whether a hex number may have a fraction and a `p` exponent, as in `0x1.8p3`.
    pub(crate) hex_float: bool,
    /// Whether a `.` before a digit starts a number, as in `.5`.
    pub(crate) leading_dot: bool,
    /// The bytes that [`CLike::extra`] reads before the shared loop.
    pub(crate) extra: &'a [u8],
}

impl Syntax<'_> {
    pub(crate) const C: Syntax<'static> = Syntax {
        line: b"//",
        block: [b"/*", b"*/"],
        nests: false,
        quotes: b"\"'",
        digits: b"",
        fraction: Fraction::Any,
        hex_float: false,
        leading_dot: true,
        extra: b"",
    };

    pub(crate) const fn classes(&self) -> [u8; 256] {
        let mut classes = [OTHER; 256];
        let mut b = 0;
        while b < 256 {
            let byte = b as u8;
            let class = match byte {
                _ if starts(self.block[0], byte) || starts(self.line, byte) => COMMENT,
                _ if has(self.quotes, byte) => QUOTE,
                b' ' | b'\t' | b'\r' => BLANK,
                b'0'..=b'9' => DIGIT,
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => NAME,
                b'.' if self.leading_dot => DOT,
                _ => OTHER,
            };
            classes[b] = if has(self.extra, byte) { class | EXTRA } else { class };
            b += 1;
        }
        classes
    }
}

const fn starts(mark: &[u8], b: u8) -> bool {
    matches!(mark.first(), Some(&first) if first == b)
}

/// Returns whether `bytes` contains `b` in a constant.
const fn has(bytes: &[u8], b: u8) -> bool {
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b {
        i += 1;
    }
    i < bytes.len()
}

/// A lexer for one line of a C-like language.
pub(crate) trait CLike<'s>: Sized {
    const SYNTAX: Syntax<'static> = Syntax::C;
    const CLASSES: [u8; 256] = Self::SYNTAX.classes();

    fn syntax(&self) -> Syntax<'s> {
        Self::SYNTAX
    }

    fn classes(&self) -> &'s [u8; 256] {
        &Self::CLASSES
    }

    /// Reads what the line before left open in `carried`, and returns the state for the next line where it is still open.
    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        lexer.resume(self, carried)
    }

    /// Reads a form of the language's own that starts at `from`.
    ///
    /// The shared loop calls `extra` only for the bytes in [`Syntax::extra`], and reads a byte left as `Shared` itself.
    fn extra(&mut self, _lexer: &mut Lexer<'_>, _b: u8, _from: usize) -> Byte {
        Byte::Shared
    }

    /// Reads and colors the name at `from`.
    ///
    /// It returns the state for the next line where the name starts something that is still open, such as a string.
    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried>;

    /// Reads a number from its first digit.
    fn number(&mut self, lexer: &mut Lexer<'_>) {
        let syntax = self.syntax();
        lexer.number_with(syntax.digits, syntax.fraction, syntax.hex_float);
    }

    /// Reads and colors the rest of a string that `quote` at `from` opened.
    ///
    /// It returns the state for the next line where the string is still open. A plain string ends with its line.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        lexer.line_string(from, quote);
        None
    }

    /// Returns whether the block comment whose opener is at the cursor is a doc comment.
    fn doc(_lexer: &Lexer<'_>) -> bool {
        false
    }

    /// Encodes a block comment left open `depth` deep as a state.
    fn block(depth: u32, doc: bool) -> Carried {
        Carried::Block { depth, doc }
    }
}

impl Lexer<'_> {
    /// Lexes the line as the language `lang`, after the state `carried`, and returns the state for the next line.
    #[inline]
    pub(crate) fn scan<'s, L: CLike<'s>>(&mut self, mut lang: L, carried: Carried) -> Carried {
        if let Some(left) = lang.resume(self, carried) {
            return left;
        }
        let (syntax, classes) = (lang.syntax(), lang.classes());
        let (line, open) = (syntax.line, syntax.block[0]);
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let class = classes[usize::from(b)];
            if class & EXTRA != 0 {
                match lang.extra(self, b, from) {
                    Byte::Shared => {}
                    Byte::Read => continue,
                    Byte::Open(left) => return left,
                }
            }
            let left = match class & !EXTRA {
                BLANK => {
                    self.at += 1;
                    None
                }
                NAME => lang.name(self, from),
                COMMENT if !line.is_empty() && self.at(line) => {
                    self.color_rest(from, Token::Comment);
                    None
                }
                COMMENT if !open.is_empty() && self.at(open) => {
                    let doc = L::doc(self);
                    self.at += open.len();
                    self.comment(&lang, from, 1, doc)
                }
                QUOTE => {
                    self.at += 1;
                    lang.string(self, from, b)
                }
                DIGIT | DOT if b != b'.' || self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                    lang.number(self);
                    self.push(from, Token::Number);
                    None
                }
                _ => {
                    self.step();
                    None
                }
            };
            if let Some(left) = left {
                return left;
            }
        }
        Carried::Code
    }

    /// Reads the block comment or string that the line before left open.
    ///
    /// It returns the state for the next line where the comment or string is still open.
    pub(crate) fn resume<'s, L: CLike<'s>>(
        &mut self,
        lang: &mut L,
        carried: Carried,
    ) -> Option<Carried> {
        match carried {
            Carried::Block { depth, doc } => self.comment(lang, 0, depth, doc),
            Carried::Quoted { quote } => lang.string(self, 0, quote),
            _ => None,
        }
    }

    /// Reads a block comment of `lang` `depth` deep to its closer.
    pub(crate) fn comment<'s, L: CLike<'s>>(
        &mut self,
        lang: &L,
        from: usize,
        depth: u32,
        doc: bool,
    ) -> Option<Carried> {
        let Syntax { block: [open, close], nests, .. } = lang.syntax();
        let token = if doc { Token::Docstring } else { Token::Comment };
        let depth = if nests {
            self.nested(from, open, close, depth, token)
        } else {
            u32::from(!self.closes(from, close, token))
        };
        (depth > 0).then(|| L::block(depth, doc))
    }

    /// Reads and colors a string after the opening `quote`.
    ///
    /// A backslash escapes the char after it, and a string left open carries nothing to the next line.
    pub(crate) fn line_string(&mut self, from: usize, quote: u8) {
        self.string(&[quote], true);
        self.push(from, Token::String);
    }
}
