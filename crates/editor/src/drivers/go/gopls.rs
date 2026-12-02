//! The ways in which the server of Go differs from the protocol.

use ropey::Rope;
use serde_json::{Value, json};
use ui::code::Inlay;

use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::{Dialect, Tier};
use crate::features::lsp::lambdas::{Lambdas, word};

/// The function literals of Go.
static LAMBDAS: Lambdas = Lambdas {
    names: &["f", "fn", "callback", "lambda"],
    body: |text| word(text, "func").filter(|rest| rest.starts_with('(')),
};

/// The dialect of gopls.
pub(crate) struct Gopls;

impl Dialect for Gopls {
    /// Turns on the hints that gopls leaves off by default.
    fn initialization(&self) -> Option<Value> {
        let hints = json!({
            "assignVariableTypes": true,
            "functionTypeParameters": true,
            "parameterNames": true,
            "rangeVariableTypes": true,
        });
        Some(json!({"hints": hints}))
    }

    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        diagnostic.message = message(&diagnostic.message);
    }

    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        LAMBDAS.hint(inlay, source, text)
    }
}

/// The leads after which Go's compiler names the identifier that its error is about, bare at the end of the message.
const LEADS: [&str; 2] = ["undefined: ", "declared and not used: "];

/// Shapes an error of Go's compiler for the editor.
///
/// - The identifier at the end of an error such as `undefined: totl` is set between backticks.
/// - A selector that is not found is reported once, as `` `Item` has no field or method `cout` ``.
pub(crate) fn message(raw: &str) -> String {
    if let Some(shaped) = missing_member(raw) {
        return shaped;
    }
    let lead_and_name = LEADS.iter().find_map(|lead| Some((lead, raw.strip_prefix(lead)?)));
    match lead_and_name {
        Some((lead, name)) if is_identifier(name) => format!("{lead}`{name}`"),
        _ => raw.to_string(),
    }
}

/// Shortens `x.f undefined (type T has no field or method f…)`.
fn missing_member(raw: &str) -> Option<String> {
    let (selector, reason) = raw.split_once(" undefined (type ")?;
    let reason = reason.strip_suffix(')')?;
    let member = selector.rsplit_once('.')?.1;
    let kinds = ["field or method", "method", "field"];
    let (ty, kind, rest) = kinds.iter().find_map(|kind| {
        let (ty, rest) = reason.split_once(&format!(" has no {kind} {member}"))?;
        Some((ty, kind, rest))
    })?;
    let ends_word = rest.chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    (is_identifier(member) && ends_word).then(|| format!("`{ty}` has no {kind} `{member}`{rest}"))
}

/// Whether `name` is one identifier of Go, or one qualified by its package.
fn is_identifier(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

/// The server of Go.
pub(crate) static GOPLS: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "gopls",
    &["gopls"],
    crate::filetype::Install::Command("go install golang.org/x/tools/gopls@latest"),
    &Gopls,
);

#[cfg(test)]
mod tests {
    use super::{Gopls, message};
    use crate::features::lsp::lambdas::assert_hides;

    #[test]
    fn a_callbacks_name_is_hidden_before_a_function_literal() {
        let hidden = ["walk(root, ^func(a, b int) int { return a })"];
        assert_hides(&Gopls, "f:", &hidden, &["walk(root, ^visit)"]);
    }

    #[test]
    fn the_name_at_the_end_of_an_error_is_set_between_backticks() {
        assert_eq!(message("undefined: totl"), "undefined: `totl`");
        assert_eq!(message("declared and not used: unused"), "declared and not used: `unused`");
        assert_eq!(message("undefined: fmt.Printx"), "undefined: `fmt.Printx`");
    }

    #[test]
    fn a_missing_member_is_said_once() {
        let raw = "item.cout undefined (type Item has no field or method cout)";
        assert_eq!(message(raw), "`Item` has no field or method `cout`");
        let raw = "item.count undefined (type Item has no field or method count, but does have field Count)";
        assert_eq!(
            message(raw),
            "`Item` has no field or method `count`, but does have field Count"
        );
        let raw = "x.y undefined (type *pkg.T has no method y)";
        assert_eq!(message(raw), "`*pkg.T` has no method `y`");
    }

    #[test]
    fn an_error_that_does_not_end_in_one_name_is_kept() {
        let raw = "cannot use sum (variable of type int) as string value in variable declaration";
        assert_eq!(message(raw), raw);
        assert_eq!(
            message("\"strings\" imported and not used"),
            "\"strings\" imported and not used"
        );
    }
}
