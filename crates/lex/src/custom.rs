//! Lexers defined as data.

use std::collections::HashMap;
use std::sync::{PoisonError, RwLock};

use crate::clike::{CLike, Syntax};
use crate::{Carried, Lang, Lexer, Token};

/// A lexer defined as data.
#[derive(Debug, Clone, PartialEq)]
pub struct Scheme {
    line: Box<[u8]>,
    block: [Box<[u8]>; 2],
    nests: bool,
    quotes: Box<[u8]>,
    words: HashMap<Box<[u8]>, Token>,
    classes: [u8; 256],
}

/// The marks of a [`Scheme`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Marks<'a> {
    /// The opener of a line comment.
    pub line: &'a str,
    /// The opener and the closer of a block comment.
    pub block: [&'a str; 2],
    pub nests: bool,
    /// The quotes of a string.
    pub quotes: &'a str,
}

impl Scheme {
    /// Builds a scheme, or says which mark the shared loop could not read.
    pub fn new(
        marks: Marks<'_>,
        words: impl IntoIterator<Item = (String, Token)>,
    ) -> Result<Scheme, String> {
        let Marks { line, block: [open, close], nests, quotes } = marks;
        if let Some(quote) = quotes.chars().find(|c| !c.is_ascii_punctuation()) {
            return Err(format!("{quote:?} cannot be a quote"));
        }
        let opens = |c: char| c.is_ascii_punctuation() && !quotes.contains(c);
        for opener in [line, open] {
            if !opener.chars().next().is_none_or(opens) {
                return Err(format!("{opener:?} must start with punctuation other than a quote"));
            }
        }
        if open.is_empty() != close.is_empty() {
            return Err("A block comment needs an opener and a closer".to_string());
        }
        let bytes = |mark: &str| Box::<[u8]>::from(mark.as_bytes());
        let mut scheme = Scheme {
            line: bytes(line),
            block: [bytes(open), bytes(close)],
            nests,
            quotes: bytes(quotes),
            words: words.into_iter().map(|(word, token)| (bytes(&word), token)).collect(),
            classes: [0; 256],
        };
        scheme.classes = Words(&scheme).syntax().classes();
        Ok(scheme)
    }
}

/// The published schemes by the number in their [`Lang::Custom`].
static SCHEMES: RwLock<Vec<(u8, Scheme)>> = RwLock::new(Vec::new());

/// Replaces the published schemes and returns the lexer of each.
///
/// An unchanged scheme keeps its number. The number of a dropped scheme colors nothing until its reuse.
pub fn publish(schemes: Vec<Scheme>) -> Vec<Option<Lang>> {
    let mut published = SCHEMES.write().unwrap_or_else(PoisonError::into_inner);
    let mut fresh: Vec<(u8, Scheme)> = Vec::with_capacity(schemes.len());
    let mut langs = Vec::with_capacity(schemes.len());
    for scheme in schemes {
        let free = |id: &u8, among: &[(u8, Scheme)]| among.iter().all(|(used, _)| used != id);
        let id = match published.iter().find(|(_, old)| *old == scheme) {
            Some(&(id, _)) => Some(id),
            // The numbers of dropped schemes go last, because a text may still have one.
            None => (0..=u8::MAX)
                .find(|id| free(id, &fresh) && free(id, &published))
                .or_else(|| (0..=u8::MAX).find(|id| free(id, &fresh))),
        };
        langs.push(id.map(Lang::Custom));
        if let Some(id) = id {
            fresh.push((id, scheme));
        }
    }
    *published = fresh;
    langs
}

struct Words<'s>(&'s Scheme);

impl<'s> CLike<'s> for Words<'s> {
    fn syntax(&self) -> Syntax<'s> {
        let Scheme { line, block: [open, close], nests, quotes, .. } = self.0;
        Syntax { line, block: [open, close], nests: *nests, quotes, ..Syntax::C }
    }

    fn classes(&self) -> &'s [u8; 256] {
        &self.0.classes
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        if let Some(&token) = self.0.words.get(lexer.word_bytes()) {
            lexer.push(from, token);
        }
        None
    }
}

impl Lexer<'_> {
    pub(crate) fn custom(&mut self, id: u8, carried: Carried) -> Carried {
        let schemes = SCHEMES.read().unwrap_or_else(PoisonError::into_inner);
        match schemes.iter().find(|(at, _)| *at == id) {
            Some((_, scheme)) => self.scan(Words(scheme), carried),
            None => Carried::Code,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line;

    fn scheme(marks: Marks<'_>) -> Scheme {
        let words = [("let", Token::Keyword), ("int", Token::Type)];
        Scheme::new(marks, words.map(|(w, t)| (w.to_string(), t))).unwrap()
    }

    #[test]
    fn a_scheme_colors_its_words_comments_strings_and_numbers() {
        let marks = Marks { line: "--", block: ["{-", "-}"], nests: true, quotes: "\"" };
        let [Some(lang)] = publish(vec![scheme(marks)])[..] else { panic!() };
        let text = r#"let x: int = "a" -- note"#;
        let (tokens, carried) = line(lang, Carried::Code, text);
        let runs: Vec<_> = tokens.iter().map(|(r, t)| (&text[r.clone()], *t)).collect();
        assert_eq!(
            runs,
            [
                ("let", Token::Keyword),
                ("int", Token::Type),
                ("\"a\"", Token::String),
                ("-- note", Token::Comment)
            ]
        );
        assert_eq!(carried, Carried::Code);
        let (_, carried) = line(lang, Carried::Code, "{- a {- b -}");
        assert_eq!(carried, Carried::Block { depth: 1, doc: false });
        assert_eq!(line(lang, Carried::Code, "x = 1.5").0, [(4..7, Token::Number)]);
    }

    #[test]
    fn an_equal_scheme_keeps_its_lexer_and_a_dropped_one_colors_nothing() {
        let marks = |line| Marks { line, ..Marks::default() };
        let first = publish(vec![scheme(marks("#")), scheme(marks(";"))]);
        let second = publish(vec![scheme(marks("#"))]);
        assert_eq!(second[0], first[0]);
        assert_eq!(line(first[1].unwrap(), Carried::Code, "let ; x").0, []);
    }

    #[test]
    fn a_mark_that_would_hide_a_name_or_a_quote_is_refused() {
        let refused = |marks| Scheme::new(marks, []).is_err();
        assert!(refused(Marks { line: "rem", ..Marks::default() }));
        assert!(refused(Marks { line: "'", quotes: "'", ..Marks::default() }));
        assert!(refused(Marks { block: ["/*", ""], ..Marks::default() }));
        assert!(refused(Marks { quotes: "a", ..Marks::default() }));
    }
}
