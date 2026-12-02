//! The ways in which the Haskell Language Server differs from the protocol.

use serde_json::Value;

use ui::code::CodeLine;

use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::Dialect;

/// The dialect of the Haskell Language Server.
pub(crate) struct Hls;

impl Dialect for Hls {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        (diagnostic.message, diagnostic.code_lines) = message(&diagnostic.message);
    }
}

/// The labels before a type that GHC sets on a line of its own.
const TYPES: [(&str, &str); 4] = [
    ("Expected: ", "Expected"),
    ("Actual: ", "Actual"),
    ("Expected type: ", "Expected"),
    ("Actual type: ", "Actual"),
];

/// The labels after which GHC sets code without quotes.
const TAILS: [&str; 2] = ["not matched: ", "use: "];

/// Shapes GHC's message as a headline and its notes.
///
/// - Each name in GHC's quotes, as in `‘Int’`, is set between backticks.
/// - A type after a label such as `Expected:` is a code line rather than a note.
/// - The bullets are cut, and the first bullet is the headline.
/// - A line that says where the finding is, such as `In the first argument of ‘map’`, is cut with the lines that it
///   leads, because the span is marked in the text.
/// - A line under a cut line that ends in a colon is kept one level out.
pub(crate) fn message(raw: &str) -> (String, Vec<CodeLine>) {
    let quoted = raw.replace(['‘', '’'], "`");
    let quoted = partial(&quoted).unwrap_or(quoted);
    let (mut lines, mut code_lines): (Vec<String>, Vec<CodeLine>) = (Vec::new(), Vec::new());
    // Whether the lines are in a bullet that says where the finding is.
    let mut placing = false;
    // The indent of a cut line that ends in a colon, whose deeper lines are kept at its indent.
    let mut under = None;
    for line in quoted.lines() {
        let (bullet, line) = line.strip_prefix("• ").map_or((false, line), |rest| (true, rest));
        let indent = line.len() - line.trim_start().len();
        let words = line.trim();
        let first = lines.is_empty();
        if bullet {
            (placing, under) = (!first && places(words), None);
        }
        if placing {
            continue;
        }
        if let Some(at) = under.filter(|&at| indent > at) {
            lines.push(format!("{}{}", " ".repeat(at), coded(words)));
            continue;
        }
        under = None;
        let typed =
            TYPES.iter().find_map(|&(lead, label)| Some((label, words.strip_prefix(lead)?)));
        if let Some((label, code)) = typed.filter(|_| !first) {
            code_lines.push(CodeLine {
                label: label.into(),
                code: code.into(),
                ..CodeLine::default()
            });
            continue;
        }
        if !first && places(words) {
            under = words.ends_with(':').then_some(indent);
            continue;
        }
        lines.push(format!("{}{}", " ".repeat(indent.min(2)), coded(words)));
    }
    (lines.join("\n"), code_lines)
}

/// Whether GHC's line of `words` says where a finding is.
fn places(words: &str) -> bool {
    words.starts_with("In ")
}

/// Sets the code after one of GHC's labels at the end of a line between backticks.
fn coded(words: &str) -> String {
    let at = TAILS.iter().find_map(|tail| Some(words.find(tail)? + tail.len()));
    let Some(at) = at else { return words.to_string() };
    let code = &words[at..];
    if code.is_empty() || code.contains('`') {
        return words.to_string();
    }
    format!("{}`{code}`", &words[..at])
}

/// Reorders a partial function's warning so that its words come first.
///
/// GHC heads the warning with where the function is used and quotes its words on a later line. The first sentence of
/// those words is the headline, and the rest is a note.
fn partial(message: &str) -> Option<String> {
    if !message.starts_with("In the use of ") {
        return None;
    }
    let quote =
        message.lines().map(str::trim).find(|line| line.len() > 1 && line.starts_with('"'))?;
    let words = quote.trim_matches('"');
    let (headline, rest) = words.split_once(". ").map_or((words, ""), |(a, b)| (a, b));
    let headline = headline.strip_suffix('.').unwrap_or(headline);
    Some(if rest.is_empty() { format!("{headline}.") } else { format!("{headline}.\n{rest}") })
}

/// The server of Haskell.
pub(crate) static HLS: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "haskell-language-server",
    &["haskell-language-server-wrapper", "--lsp"],
    crate::filetype::Install::Command("ghcup install hls"),
    &Hls,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&HLS];

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(label: &str, code: &str) -> CodeLine {
        CodeLine { label: label.into(), code: code.into(), ..CodeLine::default() }
    }

    #[test]
    fn a_type_mismatch_heads_with_its_first_bullet_and_sets_its_types_apart_without_where_it_is() {
        let raw = "• Couldn't match type ‘Int’ with ‘[Char]’\n  Expected: Item -> String\n    Actual: Item -> Int\n\
            • In the first argument of ‘map’, namely ‘total’\n  In the first argument of ‘sum’, namely ‘(map total items)’\n  \
            In the expression: sum (map total items) :: String";
        let types = vec![typed("Expected", "Item -> String"), typed("Actual", "Item -> Int")];
        assert_eq!(message(raw), ("Couldn't match type `Int` with `[Char]`".into(), types));
    }

    #[test]
    fn the_patterns_that_a_match_misses_are_kept_out_from_under_the_equation_that_they_are_in() {
        let raw = "Pattern match(es) are non-exhaustive\nIn an equation for ‘describe’:\n    \
            Patterns of type ‘Maybe Item’ not matched: Nothing";
        let shaped = "Pattern match(es) are non-exhaustive\nPatterns of type `Maybe Item` not matched: `Nothing`";
        assert_eq!(message(raw), (shaped.into(), Vec::new()));
    }

    #[test]
    fn a_redundant_import_quotes_its_module_and_the_import_that_it_suggests_as_code() {
        let raw = "The import of ‘Data.Char’ is redundant\n  except perhaps to import instances from ‘Data.Char’\n\
            To import instances alone, use: import Data.Char()";
        let shaped = "The import of `Data.Char` is redundant\n  except perhaps to import instances from \
            `Data.Char`\nTo import instances alone, use: `import Data.Char()`";
        assert_eq!(message(raw), (shaped.into(), Vec::new()));
    }

    #[test]
    fn a_partial_function_heads_with_the_first_sentence_of_its_warning() {
        let raw = "In the use of ‘head’\n(imported from Prelude, but defined in GHC.List):\n\
            \"This is a partial function, it throws an error on empty lists. Use pattern matching or \
            Data.List.uncons instead.\"";
        let shaped = "This is a partial function, it throws an error on empty lists.\n\
            Use pattern matching or Data.List.uncons instead.";
        assert_eq!(message(raw), (shaped.into(), Vec::new()));
    }

    #[test]
    fn a_guess_at_the_name_that_was_meant_is_kept_as_a_note() {
        let raw = "• Not in scope: record field ‘cout’\n• Perhaps use record field of Item ‘count’ (line 10)";
        let shaped =
            "Not in scope: record field `cout`\nPerhaps use record field of Item `count` (line 10)";
        assert_eq!(message(raw), (shaped.into(), Vec::new()));
    }

    #[test]
    fn a_headline_that_says_where_it_is_is_kept_when_nothing_else_heads_the_message() {
        let raw = "In the expression: x\n  more";
        assert_eq!(message(raw), (raw.into(), Vec::new()));
    }
}
