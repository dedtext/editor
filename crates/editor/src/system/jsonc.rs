//! JSON with `//` and `/* */` comments and trailing commas.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

pub fn parse<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(&strip(text))
}

/// Writes `error` as the headline of a problem, without its place in the text.
pub fn headline(error: &serde_json::Error) -> String {
    let text = error.to_string();
    let text = text.rsplit_once(" at line ").map_or(text.as_str(), |(text, _)| text);
    let mut chars = text.chars();
    match chars.next() {
        _ if error.is_eof() => "Unexpected end of the file".into(),
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The depth of nested objects and lists at which `serde_json` and this reader refuse a text.
const DEPTH: usize = 128;

/// Reads the spans of the values of `text`.
pub fn tree(text: &str) -> Option<Node> {
    let stripped = strip(text);
    let mut parser = Parser { bytes: stripped.as_bytes(), at: 0, depth: 0 };
    let root = parser.value()?;
    parser.space();
    (parser.at == parser.bytes.len()).then_some(root)
}

/// Blanks the comments and trailing commas of `text`, and keeps every other byte and line break at its offset.
pub fn strip(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], bytes.get(at + 1)) {
            (b'"', _) => at = string_end(&bytes, at),
            (b'/', Some(b'/')) => {
                while at < bytes.len() && bytes[at] != b'\n' {
                    bytes[at] = b' ';
                    at += 1;
                }
            }
            (b'/', Some(b'*')) => {
                let end = (at + 2..bytes.len().saturating_sub(1))
                    .find(|&k| bytes[k] == b'*' && bytes[k + 1] == b'/')
                    .map_or(bytes.len(), |k| k + 2);
                bytes[at..end].iter_mut().filter(|b| **b != b'\n').for_each(|b| *b = b' ');
                at = end;
            }
            _ => at += 1,
        }
    }
    // A second pass finds a trailing comma that a comment followed.
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => at = string_end(&bytes, at),
            b',' => {
                let next = bytes[at + 1..].iter().find(|b| !b.is_ascii_whitespace());
                if matches!(next, Some(b'}' | b']')) {
                    bytes[at] = b' ';
                }
                at += 1;
            }
            _ => at += 1,
        }
    }
    // Only ASCII bytes outside strings were replaced, with spaces, so the bytes are still UTF-8.
    String::from_utf8(bytes).unwrap_or_default()
}

/// Finds the offset after the string that opens at `start`, or the end of `bytes` where it does not close.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// Edits the keys of `text` that differ between its value `old` and `new`, and replaces an array whole.
pub fn patch(text: &str, old: &Value, new: &Value) -> String {
    let mut edits = Vec::new();
    diff(&mut Vec::new(), old, new, &mut edits);
    let mut text = text.to_string();
    for (path, value) in edits {
        match edit(&text, &path, value.as_ref()) {
            Some(edited) => text = edited,
            None => return pretty(new, ""),
        }
    }
    text
}

/// Collects the edits from `old` to `new` as paths of keys with new values.
fn diff(
    path: &mut Vec<String>,
    old: &Value,
    new: &Value,
    edits: &mut Vec<(Vec<String>, Option<Value>)>,
) {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            for (key, value) in new {
                path.push(key.clone());
                match old.get(key) {
                    Some(before) => diff(path, before, value, edits),
                    None => edits.push((path.clone(), Some(value.clone()))),
                }
                path.pop();
            }
            for key in old.keys().filter(|key| !new.contains_key(*key)) {
                edits.push(([path.as_slice(), std::slice::from_ref(key)].concat(), None));
            }
        }
        _ if old != new => edits.push((path.clone(), Some(new.clone()))),
        _ => {}
    }
}

/// The span of a value in the text in bytes.
#[derive(Debug)]
pub struct Node {
    pub start: usize,
    pub end: usize,
    pub shape: Shape,
}

#[derive(Debug)]
pub enum Shape {
    Object(Vec<Member>),
    List(Vec<Node>),
    Text(String),
    /// A number, `true`, `false` or `null`.
    Other,
}

#[derive(Debug)]
pub struct Member {
    pub key: String,
    pub key_start: usize,
    pub key_end: usize,
    pub value: Node,
}

impl Node {
    pub fn members(&self) -> Option<&[Member]> {
        if let Shape::Object(members) = &self.shape { Some(members) } else { None }
    }

    pub fn items(&self) -> Option<&[Node]> {
        if let Shape::List(items) = &self.shape { Some(items) } else { None }
    }

    pub fn text(&self) -> Option<&str> {
        if let Shape::Text(text) = &self.shape { Some(text) } else { None }
    }

    pub fn get(&self, key: &str) -> Option<&Node> {
        self.members()?.iter().find(|member| member.key == key).map(|member| &member.value)
    }
}

/// The location of a caret in JSON that may be half typed.
#[derive(Debug, Default, PartialEq)]
pub struct Location {
    /// The keys from the outermost object down to the value that the caret is in.
    pub path: Vec<String>,
    /// Whether the caret is in a key rather than in a value.
    pub in_key: bool,
    /// The other keys of the same object, or the other strings of the same list.
    pub siblings: Vec<String>,
}

/// Locates the byte `caret` inside a string of `text`.
pub fn location_at(text: &str, caret: usize) -> Option<Location> {
    /// An object or a list that the scan is inside.
    #[derive(Default)]
    struct Container {
        object: bool,
        led_by: Option<String>,
        key: Option<String>,
        strings: Vec<String>,
        /// Whether the caret is in one of `strings`.
        has_caret: bool,
    }
    let stripped = strip(text);
    let bytes = stripped.as_bytes();
    let (mut stack, mut found): (Vec<Container>, Option<Location>) = (Vec::new(), None);
    let close = |open: Container, found: &mut Option<Location>| {
        if let Some(found) = found.as_mut().filter(|_| open.has_caret) {
            found.siblings = open.strings;
        }
    };
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            opener @ (b'{' | b'[') => {
                let led_by = stack.last_mut().and_then(|outer| outer.key.take());
                stack.push(Container { object: opener == b'{', led_by, ..Container::default() });
                at += 1;
            }
            b'}' | b']' => {
                stack.pop().into_iter().for_each(|open| close(open, &mut found));
                at += 1;
            }
            b'"' => {
                // A string that is not closed yet ends with its line.
                let line =
                    bytes[at..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |n| at + n);
                let end = string_end(bytes, at).min(line);
                let raw = stripped.get(at..end).unwrap_or_default();
                let closed = raw.len() > 1 && raw.ends_with('"');
                let inner = raw[1..raw.len() - usize::from(closed)].to_string();
                let keys =
                    stack.iter().map(|open| &open.led_by).chain(stack.last().map(|open| &open.key));
                let path = keys.flatten().cloned().collect();
                let open = stack.last_mut()?;
                let in_key = open.object && open.key.is_none();
                let has_siblings = in_key || !open.object;
                if at < caret && caret <= end - usize::from(closed) {
                    open.has_caret = has_siblings;
                    found = Some(Location { path, in_key, siblings: Vec::new() });
                } else if has_siblings {
                    open.strings.push(inner.clone());
                }
                if in_key {
                    open.key = Some(inner);
                }
                at = end.max(at + 1);
            }
            b',' => {
                if let Some(open) = stack.last_mut() {
                    open.key = None;
                }
                at += 1;
            }
            _ => at += 1,
        }
    }
    stack.into_iter().rev().for_each(|open| close(open, &mut found));
    found
}

/// Sets or removes the key at `path` where `text` is an object.
fn edit(text: &str, path: &[String], value: Option<&Value>) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let stripped = strip(text);
    let root = Parser { bytes: stripped.as_bytes(), at: 0, depth: 0 }.value()?;
    root.members()?;
    // Wraps a value in the objects that the text lacks between it and `depth`.
    let nest = |value: &Value, depth: usize| {
        path[depth + 1..]
            .iter()
            .rev()
            .fold(value.clone(), |inner, key| Value::Object(Map::from_iter([(key.clone(), inner)])))
    };
    let (mut object, mut depth) = (&root, 0);
    loop {
        let members = object.members()?;
        let Some(position) = members.iter().position(|m| m.key == path[depth]) else {
            return Some(insert(text, object, &path[depth], &nest(value?, depth)));
        };
        let member = &members[position];
        if depth + 1 == path.len() || member.value.members().is_none() {
            let Some(value) = value else {
                // A key below a value that is not an object is not there to remove.
                let below = depth + 1 < path.len();
                return Some(if below { text.to_string() } else { remove(text, object, position) });
            };
            let rendered = pretty(&nest(value, depth), &indent_at(text, member.key_start));
            return Some(splice(text, member.value.start..member.value.end, &rendered));
        }
        (object, depth) = (&member.value, depth + 1);
    }
}

/// Adds the member `key` with `value` as the last of `object`.
fn insert(text: &str, object: &Node, key: &str, value: &Value) -> String {
    let members = object.members().unwrap_or_default();
    let close = object.end - 1;
    let key = serde_json::to_string(key).unwrap_or_default();
    match members.last() {
        Some(last) => {
            let indent = indent_at(text, members[0].key_start);
            let member = format!(",\n{indent}{key}: {}", pretty(value, &indent));
            splice(text, last.value.end..last.value.end, &member)
        }
        None => {
            let outer = indent_at(text, object.start);
            let indent = format!("{outer}  ");
            let member = format!("\n{indent}{key}: {}", pretty(value, &indent));
            match text[object.start + 1..close].trim().is_empty() {
                true => splice(text, object.start + 1..close, &format!("{member}\n{outer}")),
                false => splice(text, object.start + 1..object.start + 1, &member),
            }
        }
    }
}

/// Removes the member at `position` of `object` and the comma that parts it from a neighbor.
fn remove(text: &str, object: &Node, position: usize) -> String {
    let members = object.members().unwrap_or_default();
    let member = &members[position];
    let range = match (members.get(position + 1), position.checked_sub(1)) {
        (Some(next), _) => member.key_start..next.key_start,
        (None, Some(before)) => members[before].value.end..member.value.end,
        (None, None) => object.start + 1..object.end - 1,
    };
    splice(text, range, "")
}

fn splice(text: &str, range: std::ops::Range<usize>, with: &str) -> String {
    [&text[..range.start], with, &text[range.end..]].concat()
}

/// Copies the spaces and tabs that open the line of the offset `at`.
fn indent_at(text: &str, at: usize) -> String {
    let line = text[..at].rfind('\n').map_or(0, |k| k + 1);
    text[line..].chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// Writes `value` indented by two spaces and puts `indent` before each line after the first.
pub fn pretty(value: &Value, indent: &str) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.replace('\n', &format!("\n{indent}"))
}

/// A reader of the spans of a text's values.
struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    /// The count of objects and lists that are open.
    depth: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    /// Reads the string that starts at `start` and ends where the parser is.
    fn text(&self, start: usize) -> Option<String> {
        serde_json::from_slice(&self.bytes[start..self.at]).ok()
    }

    fn value(&mut self) -> Option<Node> {
        self.space();
        if !matches!(self.bytes.get(self.at), Some(b'{' | b'[')) {
            return self.shape();
        }
        self.depth += 1;
        let value = if self.depth >= DEPTH { None } else { self.shape() };
        self.depth -= 1;
        value
    }

    /// Reads the value that starts where the parser is.
    fn shape(&mut self) -> Option<Node> {
        let start = self.at;
        match *self.bytes.get(start)? {
            b'{' => {
                self.at += 1;
                let mut members = Vec::new();
                loop {
                    self.space();
                    match *self.bytes.get(self.at)? {
                        b'}' => break,
                        b',' => self.at += 1,
                        b'"' => {
                            let key_start = self.at;
                            self.at = string_end(self.bytes, key_start);
                            let (key, key_end) = (self.text(key_start)?, self.at);
                            self.space();
                            (self.bytes.get(self.at) == Some(&b':')).then_some(())?;
                            self.at += 1;
                            let value = self.value()?;
                            members.push(Member { key, key_start, key_end, value });
                        }
                        _ => return None,
                    }
                }
                self.at += 1;
                Some(Node { start, end: self.at, shape: Shape::Object(members) })
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.space();
                    match *self.bytes.get(self.at)? {
                        b']' => break,
                        b',' => self.at += 1,
                        _ => items.push(self.value()?),
                    }
                }
                self.at += 1;
                Some(Node { start, end: self.at, shape: Shape::List(items) })
            }
            b'"' => {
                self.at = string_end(self.bytes, start);
                Some(Node { start, end: self.at, shape: Shape::Text(self.text(start)?) })
            }
            _ => {
                let scalar = |b: &u8| !(b.is_ascii_whitespace() || b",]}".contains(b));
                while self.bytes.get(self.at).is_some_and(scalar) {
                    self.at += 1;
                }
                (self.at > start).then_some(Node { start, end: self.at, shape: Shape::Other })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn comments_and_trailing_commas_read_and_keep_their_lines() {
        let text = "{\n  // a\n  \"a\": \"//not\", /* b\n */ \"b\": [1, 2,],\n}";
        let value: Value = parse(text).unwrap();
        assert_eq!(value, json!({"a": "//not", "b": [1, 2]}));
        assert_eq!(strip(text).len(), text.len());
        let why = parse::<Value>("{\n  // a\n  \"a\": nope\n}").unwrap_err();
        assert_eq!(why.line(), 3, "{why}");
    }

    #[test]
    fn a_change_edits_only_its_key_and_keeps_the_comments() {
        let text = "{\n  // the view\n  \"view\": {\n    \"theme\": \"dark\", // mine\n  },\n  \"keep\": 1\n}\n";
        let old: Value = parse(text).unwrap();
        let mut new = old.clone();
        new["view"]["theme"] = json!("light");
        new["view"]["whitespace"] = json!(true);
        let patched = patch(text, &old, &new);
        assert!(patched.contains("// the view") && patched.contains("// mine"), "{patched}");
        assert!(patched.contains("    \"whitespace\": true"), "{patched}");
        assert_eq!(parse::<Value>(&patched).unwrap(), new);
    }

    #[test]
    fn a_key_goes_into_an_empty_object_and_a_missing_one_nests() {
        let (old, new) = (json!({}), json!({"folders": {"/a": {"server": "ty"}}}));
        let patched = patch("{}\n", &old, &new);
        assert_eq!(
            patched,
            "{\n  \"folders\": {\n    \"/a\": {\n      \"server\": \"ty\"\n    }\n  }\n}\n"
        );
        assert_eq!(patch("", &old, &new), pretty(&new, ""));
    }

    #[test]
    fn a_caret_in_a_half_typed_text_is_located_with_the_other_strings_there() {
        let at = |text: &str| location_at(&text.replace('|', ""), text.find('|').unwrap());
        let found =
            at("{\n  \"colors\": {\n    \"bg\": \"#111111\",\n    \"su|\n    \"text\": 1\n")
                .unwrap();
        assert_eq!((found.path.join("/"), found.in_key), ("colors".into(), true));
        assert!(found.siblings.contains(&"bg".into()), "{found:?}");
        let found =
            at("{\"folders\": {\"/a\": {\"servers\": [\"ty\", \"py|\", \"ruff\"]}}}").unwrap();
        assert_eq!(found.path, ["folders", "/a", "servers"]);
        assert_eq!((found.in_key, found.siblings), (false, vec!["ty".into(), "ruff".into()]));
        let found = at("{\"extends\": \"da|\"}").unwrap();
        assert_eq!(found, Location { path: vec!["extends".into()], ..Location::default() });
        assert_eq!(at("{ ex| }"), None);
    }

    #[test]
    fn a_tree_nests_as_deep_as_the_reader_of_values_and_no_deeper() {
        for depth in [1, DEPTH - 1, DEPTH, 100_000] {
            for inner in ["", "1"] {
                let text = "[".repeat(depth) + inner + &"]".repeat(depth);
                assert_eq!(tree(&text).is_some(), depth < DEPTH, "{depth}");
                assert_eq!(parse::<Value>(&text).is_ok(), depth < DEPTH, "{depth}");
            }
        }
    }

    #[test]
    fn a_removed_key_takes_its_comma_with_it() {
        let text = "{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}";
        let old: Value = parse(text).unwrap();
        let first = patch(text, &old, &json!({"b": 2, "c": 3}));
        assert_eq!(first, "{\n  \"b\": 2,\n  \"c\": 3\n}");
        let last = patch(text, &old, &json!({"a": 1, "b": 2}));
        assert_eq!(last, "{\n  \"a\": 1,\n  \"b\": 2\n}");
        assert_eq!(patch("{\"a\": 1}", &json!({"a": 1}), &json!({})), "{}");
    }
}
