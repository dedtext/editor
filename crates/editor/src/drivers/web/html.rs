//! The completions of an HTML or XML file, from its elements, their attributes, their values and its text.

use lex::{Lang, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use crate::filetype::Completer;
use crate::filetype::complete::{self, Candidate, Line, is_word, lex_lines};

pub(crate) static HTML: Completer = Completer { name_chars: "-", strings: true, offer: html };

pub(crate) static XML: Completer = Completer { name_chars: "-:", strings: true, offer: xml };

/// The elements of HTML that have no content and so no closing tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// The elements of HTML whose content is in another language until their closing tag.
const RAW: &[&str] = &["script", "style"];

/// The attributes that most HTML elements may have.
const ATTRIBUTES: &[&str] = &[
    "accesskey",
    "action",
    "alt",
    "aria-hidden",
    "aria-label",
    "autofocus",
    "charset",
    "checked",
    "class",
    "content",
    "contenteditable",
    "dir",
    "disabled",
    "draggable",
    "for",
    "height",
    "hidden",
    "href",
    "id",
    "inert",
    "lang",
    "method",
    "name",
    "placeholder",
    "popover",
    "rel",
    "role",
    "src",
    "style",
    "tabindex",
    "target",
    "title",
    "type",
    "value",
    "width",
];

/// The names that a dialect knows besides those of the file.
struct Dialect {
    name_chars: &'static str,
    tags: &'static [&'static str],
    attributes: &'static [&'static str],
    void: &'static [&'static str],
    raw: &'static [&'static str],
}

const HTML_DIALECT: Dialect =
    Dialect { name_chars: "-", tags: super::TAGS, attributes: ATTRIBUTES, void: VOID, raw: RAW };

const XML_DIALECT: Dialect =
    Dialect { name_chars: "-:", tags: &[], attributes: &[], void: &[], raw: &[] };

/// The role of a word in the file.
#[derive(Clone, PartialEq)]
enum Role {
    /// The name of an element, after `<`.
    Open,
    /// The name of an element that is still open.
    Close,
    /// An attribute of an element named `tag`.
    Attribute { tag: String },
    /// A word of a value of the attribute `attribute`.
    Value { attribute: String },
    /// A word of the text between the tags.
    Text,
    /// A word of a script or a style sheet inside the file.
    Raw,
}

/// A tag that a walk is inside, between the `<` and the `>`.
#[derive(Default)]
struct Tag {
    name: String,
    closing: bool,
    /// Whether it is a comment, a doctype or an instruction.
    special: bool,
    /// Its last attribute, and whether an `=` follows it.
    attribute: Option<String>,
    equals: bool,
    attributes: Vec<String>,
}

/// The state of a walk through the lines near the caret.
#[derive(Default)]
struct Walk {
    tag: Option<Tag>,
    /// The element whose content is in another language, such as a script.
    raw: Option<String>,
    /// The open elements.
    open: Vec<(String, usize)>,
    found: Vec<(usize, String, Role)>,
    /// The role of the word at the caret.
    ///
    /// It is `None` until the walk reaches the caret, and `Some(None)` where nothing completes at the caret.
    caret_role: Option<Option<Role>>,
    /// The attributes that the caret's tag has already.
    taken: Vec<String>,
}

fn html(path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    offer(&HTML_DIALECT, path, text, caret)
}

fn xml(path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    offer(&XML_DIALECT, path, text, caret)
}

fn offer(dialect: &Dialect, _path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(Some(Lang::Html), text, caret, dialect.name_chars);
    let mut walk = Walk::default();
    for (index, line) in lines.iter().enumerate() {
        walk.line(dialect, line, (index == word.line).then_some(word.start));
        if walk.caret_role.is_some() && index == word.line {
            break;
        }
    }
    let Some(Some(caret_role)) = walk.caret_role.take() else { return Vec::new() };
    let taken = &walk.taken;
    if caret_role == Role::Raw {
        return complete::words(Some(Lang::Html), text, caret);
    }
    if caret_role == Role::Close {
        let open = walk.open.iter().rev();
        let candidates = open.map(|(name, at)| Candidate {
            rank: 0,
            at: Some(*at),
            name: name.clone(),
            kind: CompletionKind::Keyword,
        });
        return word.offer(candidates.collect());
    }
    // The rest of the file after the caret's line still names elements, attributes and values.
    let mut rest = Walk::default();
    for line in &lines[word.line + 1..] {
        rest.line(dialect, line, None);
    }
    let rank = |name: &str, role: &Role| -> Option<u8> {
        match (&caret_role, role) {
            (Role::Attribute { .. }, Role::Attribute { .. }) if taken.iter().any(|t| t == name) => {
                None
            }
            (Role::Attribute { tag }, Role::Attribute { tag: other }) => {
                Some(u8::from(tag != other))
            }
            (Role::Open, Role::Open | Role::Close) => Some(0),
            (a, b) if a == b => Some(0),
            _ => None,
        }
    };
    let kind = match &caret_role {
        Role::Open => CompletionKind::Keyword,
        Role::Attribute { .. } => CompletionKind::Field,
        _ => CompletionKind::Word,
    };
    let candidates = walk.found.iter().chain(&rest.found).filter_map(|(at, name, role)| {
        Some(Candidate { rank: rank(name, role)?, at: Some(*at), name: name.clone(), kind })
    });
    let mut candidates: Vec<Candidate> = candidates.collect();
    match &caret_role {
        Role::Open => {
            candidates.extend(dialect.tags.iter().map(|tag| Candidate::builtin(1, tag, kind)))
        }
        Role::Attribute { .. } => {
            let free = dialect.attributes.iter().filter(|name| !taken.iter().any(|t| t == *name));
            candidates.extend(free.map(|name| Candidate::builtin(2, name, kind)));
        }
        _ => {}
    }
    word.offer(candidates)
}

impl Walk {
    fn line(&mut self, dialect: &Dialect, line: &Line, start: Option<usize>) {
        let names = line.names(0..line.text.len(), dialect.name_chars);
        let mut names = names.into_iter().peekable();
        let mut at = 0;
        while at < line.text.len() {
            if let Some(start) = start.filter(|start| self.caret_role.is_none() && *start <= at) {
                self.reach_caret(line, start);
            }
            let rest = &line.text[at..];
            if let Some(raw) = &self.raw {
                let closes = rest.len() > raw.len() + 2
                    && rest.starts_with("</")
                    && rest.get(2..2 + raw.len()).is_some_and(|n| n.eq_ignore_ascii_case(raw));
                if !closes {
                    at += rest.chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                self.raw = None;
            }
            let run = line.tokens.iter().find(|(range, _)| range.start == at);
            match run {
                Some((range, Token::Comment | Token::Number)) if self.tag.is_none() => {
                    at = range.end;
                    continue;
                }
                Some((range, Token::String)) if self.tag.is_some() => {
                    self.value(line, range.clone(), dialect.name_chars);
                    at = range.end;
                    continue;
                }
                _ => {}
            }
            if let Some((range, name)) = names.next_if(|(range, _)| range.start <= at) {
                if range.start == at {
                    self.name(line, range.clone(), name);
                }
                at = at.max(range.end);
                continue;
            }
            let c = rest.chars().next().unwrap_or(' ');
            self.punctuation(dialect, line, at, c);
            at += c.len_utf8();
        }
        if let Some(start) = start.filter(|_| self.caret_role.is_none()) {
            self.reach_caret(line, start);
        }
    }

    /// Works out the role of the word at the caret, and lists the attributes that the open tag has already.
    fn reach_caret(&mut self, line: &Line, start: usize) {
        let run = line.run_at(start).map(|(_, token)| token);
        let role = match (&self.tag, run) {
            _ if self.raw.is_some() => Some(Role::Raw),
            (Some(tag), _) if tag.special => None,
            (None, Some(Token::Comment | Token::Number)) => None,
            (Some(tag), Some(Token::String)) => {
                tag.attribute.clone().map(|attribute| Role::Value { attribute })
            }
            (Some(tag), _) if tag.name.is_empty() => {
                Some(if tag.closing { Role::Close } else { Role::Open })
            }
            (Some(tag), _) if tag.equals => {
                tag.attribute.clone().map(|attribute| Role::Value { attribute })
            }
            (Some(tag), _) => Some(Role::Attribute { tag: tag.name.clone() }),
            (None, _) if line.text[..start].ends_with('&') => None,
            (None, _) => Some(Role::Text),
        };
        self.caret_role = Some(role);
        self.taken = self.tag.as_ref().map(|tag| tag.attributes.clone()).unwrap_or_default();
    }

    /// Reads a name outside a quoted value.
    fn name(&mut self, line: &Line, range: std::ops::Range<usize>, name: &str) {
        let at = line.char(range.start);
        let Some(tag) = self.tag.as_mut() else {
            if is_word(name) && !line.text[..range.start].ends_with('&') {
                self.found.push((at, name.to_string(), Role::Text));
            }
            return;
        };
        if tag.special {
            return;
        }
        if tag.name.is_empty() {
            tag.name = name.to_string();
            let role = if tag.closing { Role::Close } else { Role::Open };
            self.found.push((at, name.to_string(), role));
        } else if tag.equals {
            if let Some(attribute) = tag.attribute.clone() {
                self.found.push((at, name.to_string(), Role::Value { attribute }));
            }
            tag.equals = false;
        } else {
            tag.attribute = Some(name.to_string());
            tag.attributes.push(name.to_string());
            self.found.push((at, name.to_string(), Role::Attribute { tag: tag.name.clone() }));
        }
    }

    /// Reads a quoted value of the tag's last attribute.
    fn value(&mut self, line: &Line, range: std::ops::Range<usize>, name_chars: &str) {
        let Some(tag) = self.tag.as_mut() else { return };
        if let Some(attribute) = tag.attribute.clone() {
            for (bytes, name) in line.names(range, name_chars) {
                if is_word(name) {
                    self.found.push((
                        line.char(bytes.start),
                        name.to_string(),
                        Role::Value { attribute: attribute.clone() },
                    ));
                }
            }
        }
        tag.equals = false;
    }

    fn punctuation(&mut self, dialect: &Dialect, line: &Line, at: usize, c: char) {
        match (c, self.tag.as_mut()) {
            ('<', None) => {
                let next = line.text[at + 1..].chars().next();
                self.tag = Some(Tag {
                    closing: next == Some('/'),
                    special: matches!(next, Some('!' | '?')),
                    ..Tag::default()
                });
            }
            ('>', Some(_)) => {
                let Some(tag) = self.tag.take() else { return };
                let name = tag.name.to_lowercase();
                let fold = |other: &str| {
                    if dialect.void.is_empty() {
                        other == tag.name
                    } else {
                        other.eq_ignore_ascii_case(&name)
                    }
                };
                if tag.special || tag.name.is_empty() {
                } else if tag.closing {
                    if let Some(open) = self.open.iter().rposition(|(other, _)| fold(other)) {
                        self.open.truncate(open);
                    }
                } else if !line.text[..at].ends_with('/') && !dialect.void.contains(&name.as_str())
                {
                    self.open.push((tag.name.clone(), line.char(at)));
                    if dialect.raw.contains(&name.as_str()) {
                        self.raw = Some(name);
                    }
                }
            }
            ('=', Some(tag)) => tag.equals = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::filetype::complete::offered;

    fn labels(text: &str) -> Vec<String> {
        offered(super::html, text)
    }

    #[test]
    fn an_open_tag_offers_the_elements_of_the_file_then_of_html() {
        assert_eq!(labels("<spark></spark>\n<sp‸"), ["spark", "span"]);
    }

    #[test]
    fn a_script_may_hold_a_multibyte_char_where_its_closing_tag_would_end() {
        let text = "<script>\n</scrip\u{e9}t>\n</script>\n<spark></spark>\n<spa‸";
        assert_eq!(labels(text), ["spark", "span"]);
    }

    #[test]
    fn a_closing_tag_offers_the_open_elements_innermost_first() {
        assert_eq!(labels("<div><section><p>a</p><br>\n</‸"), ["section", "div"]);
    }

    #[test]
    fn an_attribute_offers_those_of_the_same_element_first_but_not_its_own() {
        let text = "<a href=\"x\" hreflang=\"en\">a</a>\n<img height=1>\n<a href=\"y\" h‸>";
        assert_eq!(labels(text), ["hreflang", "height", "hidden"]);
    }

    #[test]
    fn a_value_offers_the_values_of_the_same_attribute() {
        let text = "<div class=\"card big\" id=\"bar\">\n<p class=\"b‸\">";
        assert_eq!(labels(text), ["big"]);
    }

    #[test]
    fn text_offers_the_words_of_the_text_and_a_comment_offers_nothing() {
        assert_eq!(labels("<p class=\"hello\">Hello there</p>\n<p>He‸"), ["Hello"]);
        assert!(labels("<p>Hello</p>\n<!-- He‸ -->").is_empty());
    }

    #[test]
    fn xml_offers_the_elements_of_the_file_with_their_prefixes() {
        assert_eq!(offered(super::xml, "<xs:element/>\n<xs:e‸"), ["xs:element"]);
    }
}
