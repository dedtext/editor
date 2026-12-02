//! The objects of a PDF file. The reader reads them from the file's bytes, and each object writes itself back.
//!
//! A number, a name or a string keeps the bytes that the file writes it with, so an object written again is the same.

use std::ops::Range;

/// A dictionary, in the order of its file.
pub(super) type Dict = Vec<(Vec<u8>, Object)>;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Object {
    Null,
    Bool(bool),
    Number(Vec<u8>),
    /// A name without its leading slash.
    Name(Vec<u8>),
    /// A string with its delimiters.
    String(Vec<u8>),
    Array(Vec<Object>),
    Dict(Dict),
    Ref(u32, u16),
    /// A stream's dictionary and the range of the stream's data in the bytes that the reader read.
    Stream(Dict, Range<usize>),
}

impl Object {
    pub(super) fn dict(&self) -> Option<&Dict> {
        match self {
            Object::Dict(dict) | Object::Stream(dict, _) => Some(dict),
            _ => None,
        }
    }

    pub(super) fn integer(&self) -> Option<i64> {
        match self {
            Object::Number(raw) => std::str::from_utf8(raw).ok()?.parse().ok(),
            _ => None,
        }
    }

    /// Reads a number that may have a fraction, such as `90.0`.
    pub(super) fn real(&self) -> Option<f64> {
        match self {
            Object::Number(raw) => std::str::from_utf8(raw).ok()?.parse().ok(),
            _ => None,
        }
    }

    pub(super) fn is_name(&self, name: &[u8]) -> bool {
        matches!(self, Object::Name(bytes) if bytes == name)
    }

    /// Appends the object in the syntax of a PDF file.
    pub(super) fn write(&self, out: &mut Vec<u8>) {
        match self {
            Object::Null => out.extend_from_slice(b"null"),
            Object::Bool(true) => out.extend_from_slice(b"true"),
            Object::Bool(false) => out.extend_from_slice(b"false"),
            Object::Number(raw) | Object::String(raw) => out.extend_from_slice(raw),
            Object::Name(name) => {
                out.push(b'/');
                out.extend_from_slice(name);
            }
            Object::Array(items) => {
                out.push(b'[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push(b' ');
                    }
                    item.write(out);
                }
                out.push(b']');
            }
            Object::Dict(dict) | Object::Stream(dict, _) => write_dict(dict, out),
            Object::Ref(number, generation) => {
                out.extend_from_slice(format!("{number} {generation} R").as_bytes())
            }
        }
    }
}

pub(super) fn get<'a>(dict: &'a Dict, key: &[u8]) -> Option<&'a Object> {
    dict.iter().find(|(entry_key, _)| entry_key == key).map(|(_, value)| value)
}

/// Sets `key` to `value`.
///
/// The value replaces an old value of `key` in its place.
pub(super) fn set(dict: &mut Dict, key: &[u8], value: Object) {
    match dict.iter_mut().find(|(entry_key, _)| entry_key == key) {
        Some((_, old)) => *old = value,
        None => dict.push((key.to_vec(), value)),
    }
}

pub(super) fn write_dict(dict: &Dict, out: &mut Vec<u8>) {
    out.extend_from_slice(b"<<");
    for (key, value) in dict {
        out.push(b'/');
        out.extend_from_slice(key);
        out.push(b' ');
        value.write(out);
    }
    out.extend_from_slice(b">>");
}

fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_regular(byte: u8) -> bool {
    !is_space(byte) && !is_delimiter(byte)
}

/// The deepest that arrays and dictionaries of a file that is not broken nest.
const DEEPEST: usize = 256;

/// A reader of the objects in `bytes` from `at`.
pub(super) struct Reader<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) at: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    /// Starts at `at`, or at the end of `bytes` where a broken file names an offset past it.
    pub(super) fn new(bytes: &'a [u8], at: usize) -> Reader<'a> {
        Reader { bytes, at: at.min(bytes.len()), depth: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Moves past white space and comments.
    pub(super) fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            if is_space(byte) {
                self.at += 1;
            } else if byte == b'%' {
                while self.peek().is_some_and(|byte| byte != b'\n' && byte != b'\r') {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    /// Reads a run of regular bytes, such as a number or a keyword.
    fn token(&mut self) -> &'a [u8] {
        let start = self.at;
        while self.peek().is_some_and(is_regular) {
            self.at += 1;
        }
        &self.bytes[start..self.at]
    }

    /// Moves past the keyword `word` if `word` comes next.
    ///
    /// Returns whether the reader moved.
    pub(super) fn keyword(&mut self, word: &[u8]) -> bool {
        self.skip_space();
        let end = self.at + word.len();
        let ends = self.bytes.get(end).is_none_or(|&byte| !is_regular(byte));
        if self.bytes.get(self.at..end) == Some(word) && ends {
            self.at = end;
            return true;
        }
        false
    }

    /// Reads an unsigned integer where one comes next, and otherwise moves nowhere.
    pub(super) fn unsigned(&mut self) -> Option<u64> {
        self.skip_space();
        let start = self.at;
        let digits = self.token();
        match digits.iter().all(u8::is_ascii_digit) && !digits.is_empty() {
            true => std::str::from_utf8(digits).ok()?.parse().ok(),
            false => {
                self.at = start;
                None
            }
        }
    }

    pub(super) fn object(&mut self) -> Result<Object, String> {
        self.skip_space();
        let start = self.at;
        let Some(byte) = self.peek() else { return Err("the file ends inside an object".into()) };
        match byte {
            b'/' => {
                self.at += 1;
                Ok(Object::Name(self.token().to_vec()))
            }
            b'(' => self.literal().map(|()| Object::String(self.bytes[start..self.at].to_vec())),
            b'<' if self.bytes.get(self.at + 1) == Some(&b'<') => self.dict_or_stream(),
            b'<' => {
                let end = self.bytes[self.at..].iter().position(|&byte| byte == b'>');
                let end = end.ok_or("a hex string has no end")?;
                self.at += end + 1;
                Ok(Object::String(self.bytes[start..self.at].to_vec()))
            }
            b'[' => {
                self.at += 1;
                self.nest()?;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    if self.peek() == Some(b']') {
                        self.at += 1;
                        break;
                    }
                    items.push(self.object()?);
                }
                self.depth -= 1;
                Ok(Object::Array(items))
            }
            _ if is_regular(byte) => self.word(),
            _ => Err(format!("an object starts with `{}`", byte as char)),
        }
    }

    fn nest(&mut self) -> Result<(), String> {
        self.depth += 1;
        match self.depth > DEEPEST {
            true => Err("its objects nest too deep".into()),
            false => Ok(()),
        }
    }

    /// Moves past a literal string.
    ///
    /// Parentheses nest in the string, and a backslash escapes the next byte.
    fn literal(&mut self) -> Result<(), String> {
        let mut open = 0usize;
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'\\' => self.at += 1,
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err("a string has no end".into())
    }

    /// Reads a number or a reference such as `12 0 R`, or else `true`, `false` or `null`.
    fn word(&mut self) -> Result<Object, String> {
        let token = self.token();
        match token {
            b"true" => return Ok(Object::Bool(true)),
            b"false" => return Ok(Object::Bool(false)),
            b"null" => return Ok(Object::Null),
            _ => {}
        }
        let numeric = |byte: &u8| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.');
        if token.is_empty() || !token.iter().all(numeric) {
            return Err(format!("`{}` is not an object", String::from_utf8_lossy(token)));
        }
        let after = self.at;
        if token.iter().all(u8::is_ascii_digit)
            && let Some(generation) = self.unsigned()
            && self.keyword(b"R")
        {
            let number = std::str::from_utf8(token).ok().and_then(|n| n.parse().ok());
            let generation = u16::try_from(generation).ok();
            if let (Some(number), Some(generation)) = (number, generation) {
                return Ok(Object::Ref(number, generation));
            }
        }
        self.at = after;
        Ok(Object::Number(token.to_vec()))
    }

    fn dict_or_stream(&mut self) -> Result<Object, String> {
        self.at += 2;
        self.nest()?;
        let mut dict = Dict::new();
        loop {
            self.skip_space();
            match self.peek() {
                Some(b'>') if self.bytes.get(self.at + 1) == Some(&b'>') => {
                    self.at += 2;
                    break;
                }
                Some(b'/') => {
                    let Object::Name(key) = self.object()? else {
                        return Err("a dictionary's key is not a name".into());
                    };
                    let value = self.object()?;
                    dict.push((key, value));
                }
                _ => return Err("a dictionary's key is not a name".into()),
            }
        }
        self.depth -= 1;
        let before = self.at;
        if !self.keyword(b"stream") {
            self.at = before;
            return Ok(Object::Dict(dict));
        }
        if self.peek() == Some(b'\r') {
            self.at += 1;
        }
        if self.peek() == Some(b'\n') {
            self.at += 1;
        }
        let start = self.at;
        let end = self.stream_end(&dict, start)?;
        Ok(Object::Stream(dict, start..end))
    }

    /// Moves past the stream data that starts at `start` and returns where the data ends.
    ///
    /// A direct `/Length` gives the end if `endstream` follows the data. Otherwise the end is before `endstream`.
    fn stream_end(&mut self, dict: &Dict, start: usize) -> Result<usize, String> {
        let length = get(dict, b"Length").and_then(Object::integer);
        if let Some(end) =
            length.and_then(|length| start.checked_add(usize::try_from(length).ok()?))
            && end <= self.bytes.len()
        {
            self.at = end;
            if self.keyword(b"endstream") {
                return Ok(end);
            }
        }
        let after = find(&self.bytes[start..], b"endstream").ok_or("a stream has no end")?;
        self.at = start + after + b"endstream".len();
        let mut end = start + after;
        for eol in *b"\n\r" {
            if end > start && self.bytes[end - 1] == eol {
                end -= 1;
            }
        }
        Ok(end)
    }

    /// Reads the object `number 0 obj … endobj` at the reader's place, and returns its number and generation.
    pub(super) fn indirect(&mut self) -> Result<(u32, u16, Object), String> {
        let number = self.unsigned().and_then(|n| u32::try_from(n).ok());
        let generation = self.unsigned().and_then(|g| u16::try_from(g).ok());
        let (Some(number), Some(generation), true) = (number, generation, self.keyword(b"obj"))
        else {
            return Err(format!("no object starts at byte {}", self.at));
        };
        Ok((number, generation, self.object()?))
    }
}

/// Searches `haystack` for the first place of `needle`.
pub(super) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Searches `haystack` for the last place of `needle`.
pub(super) fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|window| window == needle)
}
