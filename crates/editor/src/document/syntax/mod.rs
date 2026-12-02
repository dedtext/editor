//! The coloring of a file by `lex`.

use std::ops::Range;

use lex::{Lang, Token};
use ropey::Rope;
use ui::code::{Lexing, Runs};

use crate::filetype::{FENCES, Kind};

/// A file's coloring.
#[derive(Default)]
pub struct Syntax {
    lexing: Lexing,
}

impl Syntax {
    /// Picks the coloring of a file by `lang`, or plain where it has none.
    pub fn new(lang: Option<Lang>) -> Syntax {
        Syntax { lexing: Lexing::new(lang, FENCES) }
    }

    /// Picks the coloring of a file of `kind` by its lexer.
    pub fn from_kind(kind: Option<Kind>) -> Syntax {
        Syntax::new(kind.and_then(Kind::lang))
    }

    /// Lexes the text again from the line of byte `at`.
    pub fn edit(&mut self, text: &Rope, at: usize) {
        self.lexing.edited(text.byte_to_line(at));
    }
}

impl Runs for Syntax {
    fn runs(&self, text: &Rope, bytes: Range<usize>) -> Vec<(Range<usize>, Token)> {
        self.lexing.runs(text, bytes)
    }

    fn settled(&self) -> bool {
        self.lexing.settled()
    }
}

#[cfg(test)]
mod tests;
