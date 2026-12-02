//! What a line's lexer found when it looked ahead, so that a long line is not read again from each of its bytes.
//!
//! A place is counted in bytes from the end of the line, which is the length of the text that starts there.

/// The next place that a predicate matches.
///
/// Every text that one `Next` is given ends at the same place, and every predicate matches the same places.
#[derive(Default)]
pub(crate) struct Next {
    /// Where the last search started.
    start: usize,
    /// The place that the last search found, or 0 where it found none.
    found: usize,
}

impl Next {
    /// Searches `rest` for the first offset whose text `matches`.
    pub(crate) fn find(&mut self, rest: &[u8], matches: impl Fn(&[u8]) -> bool) -> Option<usize> {
        if !(self.found..=self.start).contains(&rest.len()) {
            let found = (0..rest.len()).find(|&at| matches(&rest[at..]));
            (self.start, self.found) = (rest.len(), found.map_or(0, |at| rest.len() - at));
        }
        (self.found > 0).then(|| rest.len() - self.found)
    }

    /// Searches `rest` for the first `b`.
    pub(crate) fn byte(&mut self, rest: &[u8], b: u8) -> Option<usize> {
        self.find(rest, |rest| rest[0] == b)
    }
}

/// The effect of a byte on the brackets around the byte.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Bracket {
    Open,
    Close,
    /// The byte after is escaped.
    Escape,
    /// No bracket reaches past the byte.
    Stop,
    Other,
}

/// The brackets of one kind and where each closes.
///
/// Every text that one `Pairs` is given ends at the same place, and every classifier gives a byte the same meaning.
#[derive(Default)]
pub(crate) struct Pairs {
    /// Where the last search started and where it stopped.
    start: usize,
    stop: usize,
    /// The place of each opener from the start of the line and of its closer.
    ///
    /// The closer is 0 where the opener does not close.
    closers: Vec<(usize, usize)>,
}

impl Pairs {
    /// Searches `rest` for the bracket that closes the one at the start.
    pub(crate) fn close(&mut self, rest: &[u8], class: impl Fn(u8) -> Bracket) -> Option<usize> {
        let place = rest.len();
        let known = (self.stop + 1..=self.start).contains(&place);
        let index = known.then(|| self.index(place)).flatten().or_else(|| {
            self.search(rest, class);
            self.index(place)
        })?;
        let (_, closer) = self.closers[index];
        (closer > 0).then(|| place - closer)
    }

    fn index(&self, place: usize) -> Option<usize> {
        self.closers.binary_search_by(|(opener, _)| place.cmp(opener)).ok()
    }

    fn search(&mut self, rest: &[u8], class: impl Fn(u8) -> Bracket) {
        self.closers.clear();
        (self.start, self.stop) = (rest.len(), 0);
        let (mut open, mut at) = (Vec::new(), 0);
        while at < rest.len() {
            match class(rest[at]) {
                Bracket::Open => {
                    open.push(self.closers.len());
                    self.closers.push((rest.len() - at, 0));
                }
                Bracket::Close => {
                    if let Some(index) = open.pop() {
                        self.closers[index].1 = rest.len() - at;
                    }
                    // The brackets after the outermost one are read when they are looked up.
                    if open.is_empty() {
                        self.stop = rest.len() - at - 1;
                        return;
                    }
                }
                Bracket::Escape => at += 1,
                Bracket::Stop => {
                    self.stop = rest.len() - at;
                    return;
                }
                Bracket::Other => {}
            }
            at += 1;
        }
    }
}

/// The searches of a line that are shared between the parts of a lexer.
#[derive(Default)]
pub(crate) struct Look {
    /// The `<` of type arguments, and the first `>` after a `<`.
    pub(crate) angles: Pairs,
    pub(crate) angle: Next,
    pub(crate) parens: Pairs,
    pub(crate) brackets: Pairs,
    /// The start of a flowchart's link after an edge's text, and the next `|`.
    pub(crate) edge: Next,
    pub(crate) bar: Next,
    /// The end of a word or a statement.
    pub(crate) end: Next,
    /// Whether a regex did not close, and the next `/` or `[` that is not escaped.
    pub(crate) open_regex: bool,
    pub(crate) end_regex: Next,
    /// The marks and lengths of the runs that no later run closes.
    pub(crate) unclosed: Vec<(u8, usize)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(b: u8) -> Bracket {
        match b {
            b'(' => Bracket::Open,
            b')' => Bracket::Close,
            b'\\' => Bracket::Escape,
            b';' => Bracket::Stop,
            _ => Bracket::Other,
        }
    }

    #[test]
    fn a_bracket_closes_where_a_search_from_it_alone_finds() {
        for text in ["(a(b)c)(d)", "((a)(b;c)(d)", "(((;)))", r"(a\)b)(\(c)", ")((a)", "(a)(b)((c"]
        {
            let mut pairs = Pairs::default();
            for (at, _) in text.match_indices('(').filter(|(at, _)| !text[..*at].ends_with('\\')) {
                let rest = &text.as_bytes()[at..];
                let fresh = Pairs::default().close(rest, class);
                assert_eq!(pairs.close(rest, class), fresh, "{text} from {at}");
            }
        }
        assert_eq!(Pairs::default().close(br"(a\)(b)c)", class), Some(8));
        assert_eq!(Pairs::default().close(b"(a;)", class), None);
    }

    #[test]
    fn the_next_byte_is_found_from_each_offset_forward_and_back() {
        let text = b"a|bc||d";
        let mut next = Next::default();
        for at in (0..=text.len()).chain((0..=text.len()).rev()) {
            let expected = text[at..].iter().position(|&b| b == b'|');
            assert_eq!(next.byte(&text[at..], b'|'), expected, "from {at}");
        }
    }
}
