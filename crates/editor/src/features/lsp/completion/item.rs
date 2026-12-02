//! The items of `textDocument/completion` as the protocol defines them.

use serde_json::Value;
use ui::code::CompletionKind;

use crate::features::lsp::{self, Position, Replacement, markdown, position};

/// The report of a server on its completions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    /// The chars that ask for completions as they are typed, such as `.`, besides the chars of a name.
    pub triggers: Vec<char>,
    /// Whether it gives an item's documentation and detail only once asked to resolve that item.
    pub resolves: bool,
}

impl Options {
    /// Reads the `completionProvider` of the capabilities of a server.
    pub fn from_provider(provider: &Value) -> Option<Options> {
        if !provider.is_object() {
            return None;
        }
        let triggers = provider["triggerCharacters"].as_array().into_iter().flatten();
        let triggers = triggers.filter_map(|c| c.as_str()?.chars().next()).collect();
        let resolves = provider["resolveProvider"].as_bool() == Some(true);
        Some(Options { triggers, resolves })
    }
}

/// The cause of a completion request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Requested by a key or by typing a name's char.
    Invoked,
    /// Requested by typing one of the server's trigger chars.
    Char(char),
    /// Requested again as the word grows, because the last list was incomplete.
    Incomplete,
}

impl Trigger {
    /// Encodes the trigger as a request's `context`.
    pub fn context(self) -> Value {
        match self {
            Trigger::Invoked => serde_json::json!({"triggerKind": 1}),
            Trigger::Char(c) => serde_json::json!({"triggerKind": 2, "triggerCharacter": c}),
            Trigger::Incomplete => serde_json::json!({"triggerKind": 3}),
        }
    }
}

/// An item of a list of completions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub label: String,
    /// The protocol's `labelDetails.detail`, which follows the label.
    pub label_detail: String,
    /// The text at the right of its row.
    pub detail: String,
    pub kind: Option<CompletionKind>,
    /// Whether it is deprecated.
    pub deprecated: bool,
    pub filter: String,
    /// The key that the server orders the list by.
    pub sort: String,
    /// The plain text that a pick types, without the marks of a snippet.
    pub insert: String,
    /// The start of the range that its edit replaces.
    pub from: Option<Position>,
    /// The edits that it makes elsewhere, such as an import.
    pub extra_edits: Vec<Replacement>,
    /// Its documentation as Markdown or as plain text.
    pub doc: String,
    /// The item as the server sent it.
    pub raw: Option<Value>,
}

/// Reads the items of a completion and whether the list is incomplete.
///
/// The result is a list of items or a `CompletionList`. The editor requests an incomplete list again as the word grows.
pub fn items(result: &Value, resolves: bool) -> (Vec<Item>, bool) {
    let (list, incomplete) = match result {
        Value::Array(items) => (items.as_slice(), false),
        Value::Object(_) => (
            result["items"].as_array().map_or(&[][..], Vec::as_slice),
            result["isIncomplete"].as_bool() == Some(true),
        ),
        _ => (&[][..], false),
    };
    let mut items: Vec<Item> = list.iter().map(|item| self::item(item, resolves)).collect();
    items.sort_by(|a, b| a.sort.cmp(&b.sort));
    (items, incomplete)
}

/// The item `sent`, kept whole where `resolves`.
pub fn item(sent: &Value, resolves: bool) -> Item {
    let text = |key: &str| sent[key].as_str().unwrap_or_default().to_string();
    let label = text("label");
    let edit = &sent["textEdit"];
    // An edit that inserts or replaces gives both ranges, which start at the same place.
    let range = edit.get("range").or_else(|| edit.get("replace"));
    let written = edit["newText"].as_str().or(sent["insertText"].as_str()).unwrap_or(&label);
    let insert = match sent["insertTextFormat"].as_u64() {
        Some(2) => plain(written),
        _ => written.to_string(),
    };
    let filter = sent["filterText"].as_str().unwrap_or(&label).to_string();
    let sort = sent["sortText"].as_str().unwrap_or(&label).to_string();
    let extra_edits = sent["additionalTextEdits"].as_array().into_iter().flatten().map(lsp::edit);
    let tags = sent["tags"].as_array().into_iter().flatten();
    let deprecated = sent["deprecated"].as_bool() == Some(true)
        || tags.into_iter().any(|tag| tag.as_u64() == Some(DEPRECATED));
    Item {
        label_detail: sent["labelDetails"]["detail"].as_str().unwrap_or_default().to_string(),
        detail: detail(sent),
        kind: sent["kind"].as_u64().and_then(kind),
        deprecated,
        filter,
        sort,
        insert,
        from: range.map(|range| position(&range["start"])),
        extra_edits: extra_edits.collect(),
        doc: sent.get("documentation").map(markdown).unwrap_or_default(),
        raw: resolves.then(|| sent.clone()),
        label,
    }
}

/// The protocol's `CompletionItemTag` of a deprecated item.
const DEPRECATED: u64 = 1;

/// Describes the label of `sent` by its description, or else its detail, such as a type.
pub fn detail(sent: &Value) -> String {
    let description = sent["labelDetails"]["description"].as_str().unwrap_or_default().trim();
    match description.is_empty() {
        true => sent["detail"].as_str().unwrap_or_default().trim().to_string(),
        false => description.to_string(),
    }
}

/// Maps the protocol's `CompletionItemKind` to a kind, or none where the item has no glyph of its own.
fn kind(kind: u64) -> Option<CompletionKind> {
    match kind {
        2 | 3 => Some(CompletionKind::Function),
        4 | 7 | 22 | 25 => Some(CompletionKind::Class),
        5 | 10 => Some(CompletionKind::Field),
        6 => Some(CompletionKind::Variable),
        8 => Some(CompletionKind::Interface),
        9 => Some(CompletionKind::Module),
        13 => Some(CompletionKind::Enum),
        14 => Some(CompletionKind::Keyword),
        15 => Some(CompletionKind::Snippet),
        20 | 21 => Some(CompletionKind::Constant),
        _ => None,
    }
}

/// The plain text that `snippet` types.
pub fn plain(snippet: &str) -> String {
    let chars: Vec<char> = snippet.chars().collect();
    let mut out = String::with_capacity(snippet.len());
    plain_from(&chars, &mut 0, &mut out, false);
    out
}

/// Writes the snippet `chars` from `at` to `out`, up to the `}` that closes a placeholder where `nested`.
fn plain_from(chars: &[char], at: &mut usize, out: &mut String, nested: bool) {
    while let Some(&c) = chars.get(*at) {
        *at += 1;
        match c {
            '\\' => out.extend(chars.get(*at).inspect(|_| *at += 1)),
            '}' if nested => return,
            '$' if chars.get(*at) == Some(&'{') => {
                *at += 1;
                while chars.get(*at).is_some_and(|c| c.is_alphanumeric() || *c == '_') {
                    *at += 1;
                }
                match chars.get(*at) {
                    Some(':') => {
                        *at += 1;
                        plain_from(chars, at, out, true);
                    }
                    Some('|') => {
                        let first: String = chars[*at + 1..]
                            .iter()
                            .take_while(|c| !matches!(c, ',' | '|'))
                            .collect();
                        out.push_str(&first);
                        while chars.get(*at).is_some_and(|c| *c != '}') {
                            *at += 1;
                        }
                        *at += 1;
                    }
                    // A tab stop or a variable, such as `${1}` or `${TM_FILENAME}`, types nothing.
                    _ => *at += 1,
                }
            }
            '$' if chars.get(*at).is_some_and(|c| c.is_alphanumeric() || *c == '_') => {
                while chars.get(*at).is_some_and(|c| c.is_alphanumeric() || *c == '_') {
                    *at += 1;
                }
            }
            c => out.push(c),
        }
    }
}

/// The detail and the documentation of the item `resolved` that a resolve gave back.
pub fn resolved(resolved: &Value) -> (String, String) {
    let doc = resolved.get("documentation").map(markdown).unwrap_or_default();
    (detail(resolved), doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_snippet_types_its_placeholders_defaults_and_its_first_choice_without_its_tab_stops() {
        assert_eq!(plain("seek(${1:target}, ${2|Left,Right|})$0"), "seek(target, Left)");
        assert_eq!(plain("${1:outer ${2:inner}} \\$x $TM_FILENAME"), "outer inner $x ");
        assert_eq!(plain("vec![$1]"), "vec![]");
    }

    #[test]
    fn an_items_edit_text_wins_over_its_insert_text_and_its_label() {
        let sent = json!({
            "label": "seek",
            "insertText": "seek_wrong",
            "textEdit": {"range": {"start": {"line": 2, "character": 7}, "end": {"line": 2, "character": 9}}, "newText": "seek"},
            "kind": 2,
            "detail": "fn(&mut self, &D, Bias) -> bool",
            "documentation": {"kind": "markdown", "value": "Moves the cursor."},
            "additionalTextEdits": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "use a::B;\n"}],
        });
        let item = item(&sent, false);
        assert_eq!((item.insert.as_str(), item.from), ("seek", Some((2, 7))));
        assert_eq!(item.kind, Some(CompletionKind::Function));
        assert_eq!(item.extra_edits, vec![((0, 0), (0, 0), "use a::B;\n".to_string())]);
        assert_eq!(item.doc, "Moves the cursor.");
        assert_eq!(item.raw, None);
    }

    #[test]
    fn a_list_is_ordered_by_its_sort_text_and_says_whether_it_is_incomplete() {
        let result = json!({"isIncomplete": true, "items": [
            {"label": "b", "sortText": "1"},
            {"label": "a", "sortText": "2"},
        ]});
        let (items, incomplete) = items(&result, true);
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!((labels, incomplete), (vec!["b", "a"], true));
        assert!(items[0].raw.is_some());
    }

    #[test]
    fn a_labels_description_wins_over_the_detail_and_its_detail_follows_the_label() {
        let sent = json!({
            "label": "clone",
            "detail": "fn clone(&self) -> Self",
            "labelDetails": {"detail": " (as Clone)", "description": "fn(&self) -> Self"},
            "tags": [1],
        });
        let item = item(&sent, false);
        let (label_detail, detail) = (item.label_detail.as_str(), item.detail.as_str());
        assert_eq!((label_detail, detail), (" (as Clone)", "fn(&self) -> Self"));
        assert!(item.deprecated);
        assert_eq!(super::detail(&json!({"label": "count", "detail": "int"})), "int");
    }
}
