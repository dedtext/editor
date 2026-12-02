//! JSX is the markup that JavaScript and TSX write among their code.

use super::{State, quoted, word_byte};
use crate::{Carried, FIELDS, Lexer, Token};

/// The most frames that a line carries.
const FRAMES: usize = 8;

/// The kind of a frame, in its top two bits.
const KIND: u8 = 0xC0;
/// The count of a frame, in the rest of its bits.
const COUNT: u8 = 0x3F;
/// Code in braces, counting the braces opened inside it.
const BRACES: u8 = 0x00;
/// The attributes of an opening tag.
const TAG: u8 = 0x40;
/// The children of elements nested one in another, counting the elements.
const CHILDREN: u8 = 0x80;

/// The JSX left open at the end of a line, outermost first, as frames of braces, tags and children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Frames {
    frames: [u8; FRAMES],
    len: u8,
}

impl Frames {
    fn one(frame: u8) -> Frames {
        let mut frames = [0; FRAMES];
        frames[0] = frame;
        Frames { frames, len: 1 }
    }

    /// Puts `frame` around these frames, dropping the innermost where the frames are full.
    fn inside(self, frame: u8) -> Frames {
        let mut frames = [0; FRAMES];
        frames[0] = frame;
        let fitting = usize::from(self.len).min(FRAMES - 1);
        frames[1..=fitting].copy_from_slice(&self.frames[..fitting]);
        Frames { frames, len: fitting as u8 + 1 }
    }

    pub(super) fn as_slice(&self) -> &[u8] {
        &self.frames[..usize::from(self.len)]
    }
}

/// Builds the frames `open` for a test to name a state.
#[cfg(test)]
pub(super) fn frames(open: &[u8]) -> Frames {
    let mut frames = [0; FRAMES];
    frames[..open.len()].copy_from_slice(open);
    Frames { frames, len: open.len() as u8 }
}

/// Makes a frame of `kind` with `count`.
fn frame(kind: u8, count: u32) -> u8 {
    kind | u8::try_from(count).unwrap_or(COUNT).min(COUNT)
}

/// The end of an opening tag.
enum Tag {
    /// A `>` opened the element, whose children follow.
    Opened,
    /// A `/>` closed the element.
    Closed,
    /// The line ended inside the tag with these frames open.
    Open(Frames),
}

/// Whether `b` is a byte of a tag's or an attribute's name.
fn tag_byte(b: u8) -> bool {
    word_byte(b) || matches!(b, b'-' | b'.' | b':')
}

impl Lexer<'_> {
    /// Whether the `<` at the cursor opens an element rather than type arguments.
    ///
    /// Markup nested past [`FIELDS`] is read as operators and names.
    ///
    /// Type arguments are read where the name after the `<` has a `,` or `extends` after it, or a `>` and then a `(`.
    pub(super) fn jsx_starts(&self) -> bool {
        if self.fields >= FIELDS {
            return false;
        }
        let rest = self.text.get(self.at + 1..).unwrap_or_default();
        match rest.first() {
            Some(b'>') => true,
            Some(&b) if word_byte(b) && !b.is_ascii_digit() => {
                let name = rest.iter().take_while(|b| tag_byte(**b)).count();
                let after = rest[name..].trim_ascii_start();
                match after.first() {
                    Some(b',') => false,
                    Some(b'>') => after[1..].trim_ascii_start().first() != Some(&b'('),
                    _ => !after.starts_with(b"extends "),
                }
            }
            _ => false,
        }
    }

    /// Colors an element from its `<` at the cursor, returning the frames left open at the end of the line.
    pub(super) fn jsx_element(&mut self) -> Option<Frames> {
        self.fields += 1;
        let tag = self.jsx_open_tag();
        let open = self.jsx_after_tag(tag);
        self.fields -= 1;
        open
    }

    /// Resumes the element of `frames`.
    pub(super) fn jsx_resume(&mut self, frames: &[u8]) -> Option<Frames> {
        let (&outer, inner) = frames.split_first()?;
        match outer & KIND {
            TAG => {
                let tag = self.jsx_attributes(inner);
                self.jsx_after_tag(tag)
            }
            _ => self.jsx_children(u32::from(outer & COUNT), inner),
        }
    }

    /// Goes on from the end of an element's opening tag into its children, if the tag opened it.
    fn jsx_after_tag(&mut self, tag: Tag) -> Option<Frames> {
        match tag {
            Tag::Opened => self.jsx_children(1, &[]),
            Tag::Closed => None,
            Tag::Open(frames) => Some(frames),
        }
    }

    /// Colors an opening tag from its `<` at the cursor.
    fn jsx_open_tag(&mut self) -> Tag {
        self.at += 1;
        self.push(self.at - 1, Token::Operator);
        self.jsx_name();
        self.jsx_attributes(&[])
    }

    /// Colors the name of a tag at the cursor.
    ///
    /// An element of HTML is a keyword. A component is a type up to its first `.`, and plain in the rest.
    fn jsx_name(&mut self) {
        let from = self.at;
        while self.peek(0).is_some_and(tag_byte) {
            self.at += 1;
        }
        let name = &self.text[from..self.at];
        if name.first().is_some_and(u8::is_ascii_uppercase) {
            let end = self.at;
            self.at = from + name.iter().position(|b| *b == b'.').unwrap_or(name.len());
            self.push(from, Token::Type);
            self.at = end;
        } else {
            self.push(from, Token::Keyword);
        }
    }

    /// Colors the attributes of an opening tag through its `>` or `/>`.
    fn jsx_attributes(&mut self, inner: &[u8]) -> Tag {
        if !inner.is_empty()
            && let Some(frames) = self.jsx_braces_resume(inner)
        {
            return Tag::Open(frames.inside(TAG));
        }
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'>' => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                    return Tag::Opened;
                }
                b'/' if self.peek(1) == Some(b'>') => {
                    self.at += 2;
                    self.push(from, Token::Operator);
                    return Tag::Closed;
                }
                b'{' => {
                    self.at += 1;
                    if let Some(frames) = self.jsx_braces(false, 0) {
                        return Tag::Open(frames.inside(TAG));
                    }
                }
                b'"' | b'\'' => {
                    self.at += 1;
                    quoted(self, b);
                    self.push(from, Token::String);
                }
                b'=' => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                }
                b if word_byte(b) => {
                    while self.peek(0).is_some_and(tag_byte) {
                        self.at += 1;
                    }
                    self.push(from, Token::Decorator);
                }
                _ => self.step(),
            }
        }
        Tag::Open(Frames::one(TAG))
    }

    /// Colors the children of `depth` elements nested one in another.
    ///
    /// Text is plain, and code in braces and the tags of children are colored as their own.
    fn jsx_children(&mut self, mut depth: u32, inner: &[u8]) -> Option<Frames> {
        if let Some((&first, rest)) = inner.split_first() {
            let open = match first & KIND {
                TAG => match self.jsx_attributes(rest) {
                    Tag::Opened => {
                        depth += 1;
                        None
                    }
                    Tag::Closed => None,
                    Tag::Open(frames) => Some(frames),
                },
                _ => self.jsx_braces_resume(inner),
            };
            if let Some(frames) = open {
                return Some(frames.inside(frame(CHILDREN, depth)));
            }
        }
        while let Some(b) = self.peek(0) {
            match b {
                b'{' => {
                    self.at += 1;
                    if let Some(frames) = self.jsx_braces(false, 0) {
                        return Some(frames.inside(frame(CHILDREN, depth)));
                    }
                }
                b'<' if self.peek(1) == Some(b'/') => {
                    self.at += 2;
                    self.push(self.at - 2, Token::Operator);
                    self.jsx_name();
                    while self.peek(0).is_some_and(|b| b != b'>') {
                        self.step();
                    }
                    if self.peek(0) == Some(b'>') {
                        self.at += 1;
                        self.push(self.at - 1, Token::Operator);
                    }
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return None;
                    }
                }
                b'<' => match self.jsx_open_tag() {
                    Tag::Opened => depth += 1,
                    Tag::Closed => {}
                    Tag::Open(frames) => return Some(frames.inside(frame(CHILDREN, depth))),
                },
                _ => self.step(),
            }
        }
        Some(Frames::one(frame(CHILDREN, depth)))
    }

    /// Colors code in braces through its `}`.
    ///
    /// It returns the frames left open where the line ends first. The code starts as a value where `value` is true.
    fn jsx_braces(&mut self, value: bool, braces: u32) -> Option<Frames> {
        match self.javascript_code(value, true, braces) {
            (Carried::Code, None) => {
                self.at += 1;
                None
            }
            (Carried::JavaScript(State::Jsx(frames)), open) => {
                Some(frames.inside(frame(BRACES, open.unwrap_or(0))))
            }
            (_, open) => Some(Frames::one(frame(BRACES, open.unwrap_or(0)))),
        }
    }

    /// Resumes code in braces from `frames`.
    fn jsx_braces_resume(&mut self, frames: &[u8]) -> Option<Frames> {
        let (&outer, inner) = frames.split_first()?;
        if !inner.is_empty()
            && let Some(open) = self.jsx_resume(inner)
        {
            return Some(open.inside(outer));
        }
        self.jsx_braces(!inner.is_empty(), u32::from(outer & COUNT))
    }
}
