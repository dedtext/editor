//! The server and formatters of JavaScript and TypeScript, and the ways in which tsgo differs from the protocol.

use std::path::Path;

use ropey::Rope;
use serde_json::{Value, json};
use ui::code::Inlay;

use crate::features::lsp::dialect::{Dialect, Tier};
use crate::features::lsp::inlay::argument;
use crate::features::lsp::lambdas::{Lambdas, arrow, enclosed, modified, past, word};
use crate::filetype::{AUTOMATIC, FILE, FormatterSpec, LANGUAGE_SERVER, Marker};
use crate::workspace::project::Ancestors;

/// The lambdas of JavaScript and TypeScript.
static LAMBDAS: Lambdas =
    Lambdas { names: &["f", "fn", "func", "callback", "callbackfn", "lambda"], body: lambda };

/// The dialect of tsgo.
pub(crate) struct Tsgo;

impl Dialect for Tsgo {
    /// Turns on the hints that tsgo reads only from the configuration.
    fn configuration(&self) -> Option<Value> {
        let hints = json!({
            "parameterNames": {"enabled": "all"},
            "parameterTypes": {"enabled": true},
            "variableTypes": {"enabled": true},
        });
        Some(json!({"js/ts": {"inlayHints": hints}}))
    }

    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        LAMBDAS.hint(inlay, source, text)
    }

    fn element<'t>(&self, ty: &'t str) -> Option<&'t str> {
        element(ty)
    }
}

/// The collections and iterators whose type argument is the type of each item.
const COLLECTIONS: [&str; 8] = [
    "Array",
    "ReadonlyArray",
    "Set",
    "ReadonlySet",
    "Iterable",
    "IterableIterator",
    "ArrayIterator",
    "SetIterator",
];

/// Unwraps an array, set or iterator type `ty` to the type of its items.
///
/// The item of a union, such as `A | B[]`, is unknown unless brackets enclose the union.
fn element(ty: &str) -> Option<&str> {
    let ty = ty.trim().trim_start_matches(':').trim_start();
    let ty = ty.strip_prefix("readonly ").unwrap_or(ty);
    let Some(item) = ty.strip_suffix("[]") else {
        return argument(ty, &COLLECTIONS, ['<', '>']);
    };
    match item.strip_prefix('(').and_then(|i| i.strip_suffix(')')) {
        Some(union) => (!union.contains(['(', ')'])).then_some(union),
        None => (!item.contains([' ', '|', '&', '('])).then_some(item),
    }
}

/// Reads an arrow function or a `function`.
fn lambda(text: &str) -> Option<&str> {
    let text = modified(text, &["async"]);
    if let Some(rest) = word(text, "function") {
        return Some(rest);
    }
    let parameters = match text.starts_with('<') {
        true => &text[text.find(">(")? + 1..],
        false => text,
    };
    arrow(parameters, "=>").or_else(|| {
        let result = enclosed(parameters)?.trim_start().strip_prefix(':')?;
        past(result, "=>")
    })
}

/// The server of JavaScript and TypeScript, written in Go.
pub(crate) static TSGO: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "tsgo",
    &["tsgo", "--lsp", "--stdio"],
    crate::filetype::Install::Command("npm install -g @typescript/native-preview"),
    &Tsgo,
);

/// Prettier, the formatter.
pub(crate) static PRETTIER: FormatterSpec =
    FormatterSpec::command("prettier", &["prettier", "--stdin-filepath", FILE]);
/// Biome's formatter.
pub(crate) static BIOME: FormatterSpec =
    FormatterSpec::command("biome", &["biome", "format", "--stdin-file-path=${file}"]);
/// The formatters of JavaScript and TypeScript.
pub(crate) const FORMATTERS: &[&FormatterSpec] = &[&AUTOMATIC, &LANGUAGE_SERVER, &PRETTIER, &BIOME];

/// The files of a JavaScript or TypeScript project that imply its formatter.
pub(crate) const MARKERS: &[(&str, Marker)] = &[
    ("biome", Marker::Json("biome.json", formats)),
    ("biome", Marker::Json("biome.jsonc", formats)),
    ("prettier", Marker::File(".prettierrc")),
    ("prettier", Marker::File(".prettierrc.json")),
    ("prettier", Marker::File(".prettierrc.yaml")),
    ("prettier", Marker::File(".prettierrc.yml")),
    ("prettier", Marker::File(".prettierrc.toml")),
    ("prettier", Marker::File(".prettierrc.js")),
    ("prettier", Marker::File(".prettierrc.cjs")),
    ("prettier", Marker::File(".prettierrc.mjs")),
    ("prettier", Marker::File("prettier.config.js")),
    ("prettier", Marker::File("prettier.config.cjs")),
    ("prettier", Marker::File("prettier.config.mjs")),
    ("prettier", Marker::File("prettier.config.ts")),
    ("prettier", Marker::File(".prettierrc.json5")),
    ("prettier", Marker::File(".prettierrc.ts")),
    ("prettier", Marker::File(".prettierrc.mts")),
    ("prettier", Marker::File(".prettierrc.cts")),
    ("prettier", Marker::File("prettier.config.mts")),
    ("prettier", Marker::File("prettier.config.cts")),
    ("prettier", Marker::Key("package.json", "prettier")),
    ("biome", Marker::Key("package.json", "devDependencies.@biomejs/biome")),
    ("prettier", Marker::Key("package.json", "devDependencies.prettier")),
];

/// Whether the Biome configuration `json` formats.
fn formats(json: &serde_json::Value) -> bool {
    json.pointer("/formatter/enabled") != Some(&serde_json::Value::Bool(false))
}

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&TSGO];

/// Picks the folder that the project of a JavaScript or TypeScript file starts at.
///
/// It is the folder of a `tsconfig.json` or a `jsconfig.json`, or else the folder of its `package.json`.
pub(crate) fn project<'a>(a: &Ancestors<'a>) -> Option<&'a Path> {
    a.nearest(&["tsconfig.json", "jsconfig.json"]).or_else(|| a.nearest(&["package.json"]))
}

#[cfg(test)]
mod tests {
    use super::{LAMBDAS, element};
    use crate::features::lsp::lambdas::assert_hides;

    #[test]
    fn a_lambda_is_an_arrow_or_a_function() {
        let hidden = [
            "go(1, ^x => x)",
            "go(1, ^async (a, b) => a)",
            "go(1, ^({ a, b }, [c]) => a)",
            "go(1, ^(a): Map<A, B> => a)",
            "go(1, ^<T, U>(a: T): (() => U) => a)",
            "go(1, ^function (a, b) {})",
            "go(1, ^async function go(a) {})",
        ];
        let shown =
            ["go(1, ^f)", "go(1, ^(a, b), x => x)", "go(1, ^h(x => x))", "go(1, ^<b>(x)</b>)"];
        assert_hides(&LAMBDAS, "fn:", &hidden, &shown);
        assert_hides(
            &LAMBDAS,
            "callbackfn:",
            &["names.map(^(name) => name)"],
            &["names.map(^upper)"],
        );
    }

    #[test]
    fn an_element_is_the_item_of_an_array_a_set_or_an_iterator() {
        assert_eq!(element(": Command[]"), Some("Command"));
        assert_eq!(element(": readonly Command[]"), Some("Command"));
        assert_eq!(element(": (A | B)[]"), Some("A | B"));
        assert_eq!(element(": Array<[number, Command]>"), Some("[number, Command]"));
        assert_eq!(element(": Set<string>"), Some("string"));
        assert_eq!(element(": A | B[]"), None);
        assert_eq!(element(": Map<string, Command>"), None);
    }
}
