//! The ways in which racket-langserver differs from the protocol.

use serde_json::Value;

use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::Dialect;

/// The dialect of racket-langserver.
pub(crate) struct RacketLangserver;

impl Dialect for RacketLangserver {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        diagnostic.message = message(&diagnostic.message);
    }
}

/// Shapes an error of Racket's expander, such as `shelf.rkt:17:45: totl: unbound identifier\n  in: totl`.
///
/// - The file, line and column before the error are cut, because the span is marked in the text.
/// - The name that the error is about is set between backticks.
/// - The `in:` line is cut where it repeats only that name.
pub(crate) fn message(raw: &str) -> String {
    let (first, rest) = raw.split_once('\n').unwrap_or((raw, ""));
    let first = placed(first).unwrap_or(first);
    let Some((name, error)) = first.split_once(": ").filter(|(name, _)| !name.contains(' ')) else {
        return format!("{first}{}", if rest.is_empty() { "" } else { "\n" }) + rest;
    };
    let notes: Vec<&str> =
        rest.lines().filter(|line| line.trim().strip_prefix("in: ") != Some(name)).collect();
    let headline = format!("`{name}`: {error}");
    if notes.is_empty() { headline } else { format!("{headline}\n{}", notes.join("\n")) }
}

/// Cuts the `file:line:column: ` that Racket puts before an error from `line`.
fn placed(line: &str) -> Option<&str> {
    let (place, rest) = line.split_once(": ")?;
    let mut parts = place.rsplitn(3, ':');
    let numbers = [parts.next()?, parts.next()?];
    let file = parts.next()?;
    let digits = numbers.iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (digits && !file.is_empty() && !file.contains(' ')).then_some(rest)
}

/// The server of Racket.
pub(crate) static RACKET_LANGSERVER: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "racket-langserver",
    &["racket", "-l", "racket-langserver"],
    crate::filetype::Install::Command("raco pkg install racket-langserver"),
    &RacketLangserver,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&RACKET_LANGSERVER];

#[cfg(test)]
mod tests {
    use super::message;

    #[test]
    fn an_unbound_identifier_is_cut_to_its_name_and_error() {
        let raw = "shelf.rkt:17:45: totl: unbound identifier\n  in: totl";
        assert_eq!(message(raw), "`totl`: unbound identifier");
    }

    #[test]
    fn a_message_without_a_place_or_a_name_is_kept() {
        assert_eq!(message("unused variable"), "unused variable");
        assert_eq!(message("unused require"), "unused require");
    }

    #[test]
    fn an_in_line_that_says_more_than_the_name_is_kept() {
        let raw = "a.rkt:3:1: define: bad syntax\n  in: (define)";
        assert_eq!(message(raw), "`define`: bad syntax\n  in: (define)");
    }
}
