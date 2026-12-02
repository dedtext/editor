//! The linter and the completions of a language file.

use std::collections::HashMap;

use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use super::FieldType::{Anything, Flag, List, Object, Text};
use super::{
    FieldType, Report, completion, field_names, lint_json, location_at, text_range,
    value_completions, without_siblings,
};
use crate::document::diagnostics::Diagnostic;
use crate::filetype::overlay;
use crate::system::jsonc::Node;
use crate::system::preferences::{self, LANGUAGES, LanguageFile, LexerFile, stem};

const FIELDS: &[(&str, FieldType)] = &[
    ("name", Text),
    ("extensions", List),
    ("filenames", List),
    ("shebangs", List),
    ("lexer", Object),
    ("language_id", Text),
    ("servers", List),
    ("formatters", List),
    ("server", Text),
    ("formatter", Text),
    ("format_on_save", Flag),
    ("indent", Anything),
    ("folders", Object),
];

const LEXER_FIELDS: &[(&str, FieldType)] = &[
    ("comment", Text),
    ("block", List),
    ("nests", Flag),
    ("quotes", Text),
    ("keywords", List),
    ("builtins", List),
    ("types", List),
];

pub(crate) fn lint(path: &str, lines: &[&str]) -> Vec<Diagnostic> {
    let file_stem = preferences::stem_in(path, LANGUAGES).unwrap_or_default().to_lowercase();
    lint_json::<LanguageFile>(lines, |report, tree| {
        if overlay::template_stems().contains(&file_stem) {
            report.error(0..0, format!("Reserved name `{file_stem}`")).help =
                Some("A template takes the coloring of its host".into());
        }
        report.fields(tree, FIELDS);
        for (field, what, known) in [
            ("servers", "server", overlay::server_names()),
            ("formatters", "formatter", overlay::formatter_names()),
        ] {
            let Some(list) = tree.get(field) else { continue };
            for (value, name) in report.texts(list, field) {
                if !known.contains(&stem(name)) {
                    report.unknown(
                        text_range(value),
                        (what, name),
                        known.iter().map(String::as_str),
                    );
                }
            }
        }
        if let Some(lexer) = tree.get("lexer") {
            lint_lexer(report, path, lexer);
        }
    })
}

/// Marks the problems of the `lexer` of the language at `path`.
fn lint_lexer(report: &mut Report, path: &str, lexer: &Node) {
    report.fields(lexer, LEXER_FIELDS);
    let quotes = lexer.get("quotes").and_then(Node::text).unwrap_or("\"'");
    if let Some(value) = lexer.get("quotes")
        && let Some(quote) = quotes.chars().find(|c| !c.is_ascii_punctuation())
    {
        report.error(text_range(value), format!("Invalid quote `{quote}`"));
    }
    let opens = |text: &str| {
        text.chars().next().is_some_and(|c| c.is_ascii_punctuation() && !quotes.contains(c))
    };
    let check_opener = |report: &mut Report, value: &Node, text: &str| {
        if !opens(text) {
            report.error(text_range(value), format!("Invalid comment opener `{text}`")).help =
                Some("Use punctuation such as `#`".into());
        }
    };
    if let Some((value, text)) = lexer.get("comment").and_then(|mark| Some((mark, mark.text()?))) {
        check_opener(report, value, text);
    }
    if let Some(block) = lexer.get("block").filter(|block| block.items().is_some()) {
        match report.texts(block, "block")[..] {
            [(opener, open), (closer, close)] => {
                check_opener(report, opener, open);
                if close.is_empty() {
                    report
                        .error(closer.start..closer.end, format!("Missing closer after `{open}`"));
                }
            }
            [(_, open)] => {
                report.error(block.start..block.end, format!("Missing closer after `{open}`"));
            }
            _ => {
                let why = "Expected an opener and a closer after `block`";
                report.error(block.start..block.end, why.into());
            }
        }
    }
    let mut seen: HashMap<&str, (&str, usize)> = HashMap::new();
    for (field, _) in LexerFile::LISTS {
        let Some(list) = lexer.get(field).filter(|list| list.items().is_some()) else { continue };
        for (value, text) in report.texts(list, field) {
            // The lexer reads a name of letters, digits and underscores, and looks up only that.
            let odd = text.chars().find(|c| !(c.is_alphanumeric() || *c == '_'));
            if let Some(odd) = odd {
                report.warn(text_range(value), format!("Unexpected `{odd}` in `{text}`"));
            } else if let Some((token, at)) = seen.get(text) {
                let related = report.relate(path, *at, format!("Used by `{token}`"));
                report.warn(value.start..value.end, format!("Duplicate word `{text}`")).related =
                    vec![related];
            } else {
                seen.insert(text, (field, value.start + 1));
            }
        }
    }
}

/// Offers the names of fields, servers and formatters, and each list of a lexer's words in the color of its token.
pub(crate) fn complete(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let Some(location) = location_at(text, caret) else { return Vec::new() };
    let path: Vec<&str> = location.path.iter().map(String::as_str).collect();
    let (servers, formatters) = (overlay::server_names(), overlay::formatter_names());
    let offered = match (path.as_slice(), location.in_key) {
        ([], true) => field_names(FIELDS),
        (["lexer"], true) => {
            let published = preferences::published();
            let palettes = ui::resolve_themes(&published.themes);
            let palette = palettes.get(&published.view.theme).or_else(|| palettes.get("dark"));
            let colored = |field: &str| {
                let (_, token) = LexerFile::LISTS.into_iter().find(|(list, _)| *list == field)?;
                let color = ui::token_color(token);
                let what =
                    ui::COLORS.iter().find(|(name, _)| *name == color).map_or("", |(_, w)| w);
                let kind = CompletionKind::Color(palette?.color(&color));
                Some(completion(kind, field, String::new(), what))
            };
            let plain = |field: &str| completion(CompletionKind::Field, field, String::new(), "");
            LEXER_FIELDS
                .iter()
                .map(|(field, _)| colored(field).unwrap_or_else(|| plain(field)))
                .collect()
        }
        (["servers" | "server"], false) => value_completions(servers.iter().map(String::as_str)),
        (["formatters" | "formatter"], false) => {
            value_completions(formatters.iter().map(String::as_str))
        }
        _ => Vec::new(),
    };
    without_siblings(offered, &location.siblings)
}

#[cfg(test)]
mod tests {
    use super::super::tests::marked;
    use super::*;
    use crate::system::jsonc;

    const PATH: &str = "/ded/languages/just.json";

    #[test]
    fn each_fault_of_a_language_is_marked_where_it_is() {
        let text = r##"{
  "name": "Just",
  "servers": ["pyrigt"],
  "lexer": {
    "comment": "rem",
    "block": ["/*", ""],
    "keyword": ["set"],
    "keywords": ["if", "else"],
    "builtins": ["dotenv-load", "if"]
  }
}"##;
        let found = lint(PATH, &text.lines().collect::<Vec<_>>());
        let mark = |line, part: &str, why: &str| (line, part.to_string(), why.to_string());
        assert_eq!(
            marked(text, &found),
            [
                mark(3, "pyrigt", "Unknown server `pyrigt`"),
                mark(5, "rem", "Invalid comment opener `rem`"),
                mark(6, "\"\"", "Missing closer after `/*`"),
                mark(7, "keyword", "Unknown field `keyword`"),
                mark(9, "dotenv-load", "Unexpected `-` in `dotenv-load`"),
                mark(9, "\"if\"", "Duplicate word `if`"),
            ]
        );
        let why = |headline: &str| &found.iter().find(|d| d.why.headline == headline).unwrap().why;
        assert_eq!(why("Unknown server `pyrigt`").help.as_deref(), Some("Did you mean `pyright`?"));
        assert_eq!(
            why("Unknown field `keyword`").help.as_deref(),
            Some("Did you mean `keywords`?")
        );
        assert_eq!(why("Duplicate word `if`").related[0].message, "Used by `keywords`");
    }

    #[test]
    fn a_lexer_that_the_linter_finds_no_error_in_builds() {
        let lexers = [
            r##"{"comment": "#", "keywords": ["if"], "types": ["int"]}"##,
            r##"{"comment": "--", "block": ["{-", "-}"], "nests": true, "quotes": "\""}"##,
            r##"{"comment": "'", "quotes": "\""}"##,
            r##"{"comment": "'"}"##,
            r##"{"block": ["", "*/"]}"##,
            r##"{"quotes": "a"}"##,
        ];
        for lexer in lexers {
            let text = format!("{{\"lexer\": {lexer}}}");
            let clean = !lint(PATH, &[&text]).iter().any(Diagnostic::error);
            let built = overlay::scheme(&jsonc::parse(lexer).unwrap()).is_ok();
            assert_eq!(clean, built, "{lexer}");
        }
    }

    #[test]
    fn the_tokens_and_the_servers_that_the_file_lacks_are_offered() {
        let labels = |text: &str| {
            let caret = text.find('|').unwrap();
            let found = complete(PATH, &text.replace('|', "").into(), caret);
            found.into_iter().map(|c| c.label).collect::<Vec<_>>()
        };
        let fields = labels(r#"{"lexer": {"keywords": ["if"], "|"}}"#);
        assert!(fields.contains(&"builtins".into()) && !fields.contains(&"keywords".into()));
        let servers = labels(r#"{"servers": ["ty", "|"]}"#);
        assert!(servers.contains(&"pyright".into()) && !servers.contains(&"ty".into()));
        assert!(labels(r#"{"server": "|"}"#).contains(&"ty".into()));
        assert!(labels(r#"{"lexer": {"keywords": ["|"]}}"#).is_empty());
    }
}
