//! The ways in which sourcekit-lsp differs from the protocol.

use serde_json::Value;

use crate::drivers::c::quoted;
use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::Dialect;
use crate::filetype::markers::Marker;
use crate::filetype::{FILE, FormatterSpec, LANGUAGE_SERVER, NONE};

/// The dialect of sourcekit-lsp.
pub(crate) struct Sourcekit;

impl Dialect for Sourcekit {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        diagnostic.message = message(&diagnostic.message);
    }
}

/// Shapes a message of Swift's compiler for the editor.
///
/// - The advice after `; consider` moves to a line of its own under the headline, so that the headline fits a chip.
/// - Code in the compiler's quotes, as in `'Int'`, is set between backticks.
pub(crate) fn message(raw: &str) -> String {
    let (headline, notes) = raw.split_at(raw.find('\n').unwrap_or(raw.len()));
    let advice = headline.find("; consider ");
    let (headline, advice) = match advice {
        Some(at) => {
            (&headline[..at], format!("\nConsider {}", &headline[at + "; consider ".len()..]))
        }
        None => (headline, String::new()),
    };
    quoted(&format!("{headline}{advice}{notes}"))
}

/// The server of Swift that comes with its toolchain.
pub(crate) static SOURCEKIT: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "sourcekit-lsp",
    &["sourcekit-lsp"],
    crate::filetype::Install::Guide("https://www.swift.org/install/"),
    &Sourcekit,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&SOURCEKIT];

/// SwiftFormat finds the project's `.swiftformat` by the path of the file.
static SWIFTFORMAT: FormatterSpec = FormatterSpec::command(
    "swiftformat",
    &["swiftformat", "stdin", "--stdin-path", FILE, "--quiet"],
);

/// The formatters of Swift that format only where the project declares one or a person picks one.
pub(crate) const FORMATTERS: &[&FormatterSpec] = &[&NONE, &LANGUAGE_SERVER, &SWIFTFORMAT];

/// The files of a Swift project that imply its formatter.
pub(crate) const MARKERS: &[(&str, Marker)] = &[
    ("Language server", Marker::File(".swift-format")),
    ("swiftformat", Marker::File(".swiftformat")),
];

#[cfg(test)]
mod tests {
    use super::message;

    #[test]
    fn the_advice_after_a_headline_moves_under_it_and_its_code_is_set_between_backticks() {
        let raw = "Initialization of immutable value 'unused' was never used; consider replacing with assignment to \
            '_' or removing it";
        let shaped = "Initialization of immutable value `unused` was never used\nConsider replacing with assignment to \
            `_` or removing it";
        assert_eq!(message(raw), shaped);
        let raw = "Variable 'name' was never mutated; consider changing to 'let' constant";
        assert_eq!(
            message(raw),
            "Variable `name` was never mutated\nConsider changing to `let` constant"
        );
        let raw = "Cannot convert value of type 'Int' to specified type 'String'";
        assert_eq!(message(raw), "Cannot convert value of type `Int` to specified type `String`");
    }
}
