//! The ways in which rust-analyzer differs from the protocol.

use ropey::Rope;
use ropey::iter::Chars;
use serde_json::Value;
use ui::code::{FootPart, Inlay, InlayKind, Severity};

use crate::drivers::rust::hints;
use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::{Dialect, RunnableReader, Tier};

/// The most chars after a hint that are read to learn whether the code already says the hint's type.
const AFTER: usize = 4096;

/// The dialect of rust-analyzer.
pub(crate) struct RustAnalyzer;

impl Dialect for RustAnalyzer {
    fn runnables(&self) -> Option<RunnableReader> {
        Some(super::served)
    }

    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, raw: &Value) {
        diagnostic.saved = raw["source"].as_str().is_some_and(saved);
        if diagnostic.saved {
            if let Some(code) = &mut diagnostic.code
                && let Some(lint_attribute) =
                    attribute(&code.text, &diagnostic.message, diagnostic.severity)
            {
                code.text = lint_attribute;
            }
            diagnostic.message = checked(raw["code"].as_str(), &diagnostic.message);
        }
        for related in &mut diagnostic.related {
            let (words, replacements) = suggested(&related.message);
            (related.message, related.replacements) = (words.to_string(), replacements);
        }
    }

    /// Shortens the type of a type hint and decides when the hint shows.
    ///
    /// - A callback's name before a closure says nothing.
    /// - A type that the code writes after the hint, or within [`hints::MAX_REPEAT_DISTANCE`] chars in the value, says nothing.
    /// - A type that the value says farther away only peeks.
    /// - The type of a name that is given a closure only peeks, since the closure says its parameters.
    /// - A chain that ends in a turbofish says its type, and a chain over two lines only peeks.
    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        if inlay.kind != InlayKind::Type {
            return hints::CLOSURES.hint(inlay, source, text);
        }
        inlay.label = hints::shortened(&inlay.label);
        let at = inlay.at.min(text.len_chars());
        let after = text.slice(at..(at + AFTER).min(text.len_chars())).to_string();
        let line = text.slice(text.line_to_char(text.char_to_line(at))..at).to_string();
        inlay.droppable = !hints::closure_parameter(&line, &after) && !hints::chain_step(&after);
        let ty = inlay.label.trim_start_matches(':').trim();
        if hints::annotated(&after) || hints::turbofish_chain(&line, &after) {
            return Tier::Never;
        }
        match hints::repetition(&after, ty) {
            Some(end) if hints::nearby(&after, end) => Tier::Never,
            Some(_) => Tier::Peek,
            None if hints::closure(&after) => Tier::Peek,
            None if hints::short_chain(&line, &after) => Tier::Peek,
            None => Tier::Always,
        }
    }

    fn element<'t>(&self, ty: &'t str) -> Option<&'t str> {
        hints::element(ty)
    }

    fn hover(&self, markdown: String) -> (String, Vec<FootPart>) {
        let (rest, footnotes) = hover(&markdown);
        let foot = footnotes.into_iter().map(|text| FootPart { text: text.into(), href: None });
        (rest, foot.collect())
    }

    fn checking(&self, title: &str) -> bool {
        checking(title)
    }

    fn defines<'t>(&self, token_type: &str, after: &dyn Fn() -> Chars<'t>) -> bool {
        defines(token_type, after)
    }
}

/// The separator that rust-analyzer sets between the sections of a hover.
const SECTION: &str = "\n\n---\n\n";

/// Splits rust-analyzer's hover into the Markdown of the card and the notes of its foot.
///
/// The module and the memory layout move to the foot, so that the declaration heads the card. A section of the layout
/// is one line that starts with `size = `.
pub(crate) fn hover(markdown: &str) -> (String, Vec<&str>) {
    let (module, text) = match module(markdown) {
        Some((module, rest)) => (Some(module), rest),
        None => (None, markdown),
    };
    let layout = |section: &&str| {
        let section = section.trim();
        section.starts_with("size = ") && !section.contains('\n')
    };
    let (layouts, sections): (Vec<&str>, Vec<&str>) = text.split(SECTION).partition(layout);
    let notes = module.into_iter().chain(layouts.into_iter().map(str::trim)).collect();
    (sections.join(SECTION), notes)
}

/// Splits the path of the module that opens rust-analyzer's hover from the rest.
///
/// rust-analyzer sets the path, such as `core::time`, in a fence of its own over the fence of the declaration. A hover
/// without such a path, such as that of a local, gives nothing.
fn module(markdown: &str) -> Option<(&str, &str)> {
    let rest = markdown.trim_start().strip_prefix("```rust\n")?;
    let (module, rest) = rest.split_once("\n```\n")?;
    let is_path = |path: &str| {
        let names = || path.split("::");
        !path.is_empty()
            && names().all(|name| {
                !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
    };
    let rest = rest.trim_start();
    (is_path(module) && rest.starts_with("```")).then_some((module, rest))
}

/// Names a lint of `cargo check` by the attribute that sets its level.
///
/// The level is the one in rustc's note that the lint is on by default, or else the one that the `severity` implies.
/// An error's code, such as `E0425`, does not name a lint, so it gives nothing.
pub(crate) fn attribute(code: &str, message: &str, severity: Severity) -> Option<String> {
    let digits = code
        .strip_prefix('E')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if code.is_empty() || digits {
        return None;
    }
    let noted = message.lines().find_map(|line| {
        let (level, rest) = line.trim().strip_prefix("`#[")?.split_once('(')?;
        rest.starts_with(&format!("{code})]`")).then_some(level)
    });
    let level = noted.unwrap_or(if severity == Severity::Error { "deny" } else { "warn" });
    Some(format!("#[{level}({code})]"))
}

/// The labels of a code's span that only repeat the code's headline.
const REPEATS: [(&str, &str); 1] = [("E0425", "not found in this scope")];

/// Cuts the lines of a `cargo check` message that repeat the card.
///
/// - A note that a lint is on by default, such as ``#[warn(unused_imports)]` on by default``, repeats the rule's code.
/// - A label in [`REPEATS`] repeats its headline.
pub(crate) fn checked(code: Option<&str>, message: &str) -> String {
    let repeats = |line: &str| REPEATS.iter().any(|&(c, label)| code == Some(c) && line == label);
    let lint = |line: &str| line.starts_with("`#[") && line.ends_with("on by default");
    let mut lines = message.lines();
    let headline = lines.next().unwrap_or_default();
    let notes = lines.filter(|line| !lint(line.trim()) && !repeats(line.trim()));
    std::iter::once(headline).chain(notes).collect::<Vec<_>>().join("\n")
}

/// Whether a diagnostic from `source` describes the file as last saved.
///
/// rust-analyzer stamps every diagnostic with the version that it was last told. Those of `cargo check` come from the
/// file on disk, so their source is `rustc` or a linter such as `clippy` rather than its own.
pub(crate) fn saved(source: &str) -> bool {
    source != "rust-analyzer"
}

/// Whether rust-analyzer's work under `title` checks the saved files.
pub(crate) fn checking(title: &str) -> bool {
    title.starts_with("cargo ")
}

/// Whether a declaration of `token_type` before `after` is where its name is defined.
///
/// rust-analyzer marks the name of every `mod` as its declaration. A `mod tests;` has its body in a separate file,
/// which the definition opens. Only a module with its body in place defines its name.
pub(crate) fn defines<'t>(token_type: &str, after: &dyn Fn() -> Chars<'t>) -> bool {
    token_type != "namespace" || after().find(|c| !c.is_whitespace()) != Some(';')
}

/// Splits a related `message` into words and suggested code.
///
/// A message that does not end in such a list is all words. Part of the list may itself contain a backtick or a comma.
pub(crate) fn suggested(message: &str) -> (&str, Vec<String>) {
    let ended = message.ends_with('`');
    let Some(at) = message.find(": `").filter(|&at| ended && at + 4 <= message.len()) else {
        return (message, Vec::new());
    };
    let list = &message[at + 3..message.len() - 1];
    (&message[..at], list.split("`, `").map(str::to_string).collect())
}

/// The server of Rust.
pub(crate) static RUST_ANALYZER: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "rust-analyzer",
    &["rust-analyzer"],
    crate::filetype::Install::Command("rustup component add rust-analyzer"),
    &RustAnalyzer,
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::lsp::lambdas::assert_hides;

    fn tier(text: &str, at: usize, label: &str) -> Tier {
        let mut inlay =
            Inlay { at, label: label.into(), kind: InlayKind::Type, droppable: true, peek: false };
        RustAnalyzer.hint(&mut inlay, None, &Rope::from_str(text))
    }

    #[test]
    fn a_type_hint_peeks_where_the_code_says_its_type_far_away_and_never_shows_close_by() {
        assert_eq!(tier("let n = x as u8;", 5, ": u8"), Tier::Never);
        let far = format!("let n = ({} as f32) as usize;", "row".repeat(20));
        assert_eq!(tier(&far, 5, ": usize"), Tier::Peek);
        assert_eq!(tier("let at =\n    Instant::now();", 6, ": Instant"), Tier::Peek);
        assert_eq!(tier("let (a, b): (u8, u8) = x;", 6, ": u8"), Tier::Never);
        assert_eq!(tier("let n = load();", 5, ": u8"), Tier::Always);
    }

    #[test]
    fn a_callbacks_name_is_hidden_before_a_closure() {
        let hidden = [
            "x.map_or(text.len(), ^|n| at + n);",
            "go(1, ^|| 1)",
            "go(1, ^async move |a, (b, c): (u8, u8)| a)",
            "go(1, ^|(A(x) | B(x)), y| x)",
        ];
        let shown = ["go(1, ^drop)", "go(1, ^move_it(|n| n))", "go(1, ^async { 1 })"];
        assert_hides(&RustAnalyzer, "f:", &hidden, &shown);
    }

    #[test]
    fn the_type_of_a_closure_peeks_and_that_of_a_call_given_one_shows() {
        let ty = ": impl Fn(Option<char>) -> …";
        assert_eq!(tier("let unit = |c: Option<char>| c.map_or(0, f);", 8, ty), Tier::Peek);
        assert_eq!(tier("let add = make_adder(1);", 7, ": impl Fn(u8) -> u8"), Tier::Always);
        let map = "let it = xs.iter().map(|x| x + 1);";
        assert_eq!(tier(map, 6, ": impl Iterator<Item = u8>"), Tier::Always);
        assert_eq!(tier("let n = xs.map(|x| x + 1);", 17, ": u8"), Tier::Always);
    }

    #[test]
    fn a_chain_over_two_lines_peeks_and_one_ending_in_a_turbofish_never_shows() {
        let two = "let w = xs.iter()\n    .count();\n";
        assert_eq!(tier(two, 17, ": Iter<u8>"), Tier::Peek);
        let fish = "let w = xs\n    .collect::<Vec<_>>()\n    .join(\",\");\n";
        assert_eq!(tier(fish, 35, ": Vec<String>"), Tier::Never);
    }

    #[test]
    fn a_suggestion_in_a_related_message_is_split_into_its_words_and_code() {
        assert_eq!(
            suggested("consider borrowing here: `&`"),
            ("consider borrowing here", vec!["&".into()])
        );
        let parts =
            "you might have meant to call it: `<_ as std::iter::Iterator>::cmp::<_>(`, `, `";
        let code = vec!["<_ as std::iter::Iterator>::cmp::<_>(".to_string(), ", ".into()];
        assert_eq!(suggested(parts), ("you might have meant to call it", code));
        let words = "consider using `static` or `const` instead of `let`: `static`";
        let static_ = "consider using `static` or `const` instead of `let`";
        assert_eq!(suggested(words), (static_, vec!["static".into()]));
        for whole in
            ["method defined here", "the `cmp` call is resolved here", "a: `", "ends in a tick `x`"]
        {
            assert_eq!(suggested(whole), (whole, Vec::new()));
        }
    }

    #[test]
    fn a_note_that_a_lint_is_on_by_default_is_cut_from_a_check() {
        let raw = "unused import: `std::collections::HashMap`\n\
            `#[warn(unused_imports)]` (part of `#[warn(unused)]`) on by default";
        assert_eq!(
            checked(Some("unused_imports"), raw),
            "unused import: `std::collections::HashMap`"
        );
    }

    #[test]
    fn a_label_that_repeats_its_headline_is_cut_and_one_that_adds_to_it_is_kept() {
        let undefined = "cannot find value `totl` in this scope\nnot found in this scope";
        assert_eq!(checked(Some("E0425"), undefined), "cannot find value `totl` in this scope");
        let moved = "borrow of moved value: `items`\nvalue borrowed here after move";
        assert_eq!(checked(Some("E0382"), moved), moved);
        let mismatch = "mismatched types\nexpected `String`, found `u32`";
        assert_eq!(checked(Some("E0308"), mismatch), mismatch);
    }

    #[test]
    fn a_lint_is_named_by_the_attribute_of_its_level_and_an_error_by_its_code() {
        let raw = "unused import: `std::collections::HashMap`\n\
            `#[warn(unused_imports)]` (part of `#[warn(unused)]`) on by default";
        assert_eq!(
            attribute("unused_imports", raw, Severity::Warning).as_deref(),
            Some("#[warn(unused_imports)]")
        );
        assert_eq!(
            attribute("dead_code", raw, Severity::Error).as_deref(),
            Some("#[deny(dead_code)]")
        );
        assert_eq!(
            attribute("clippy::needless_return", raw, Severity::Warning).as_deref(),
            Some("#[warn(clippy::needless_return)]")
        );
        assert_eq!(attribute("E0425", raw, Severity::Error), None);
    }

    #[test]
    fn a_lint_takes_its_level_from_the_note_of_rustc() {
        let raw = "unreachable code\n`#[forbid(unreachable_code)]` on by default";
        assert_eq!(
            attribute("unreachable_code", raw, Severity::Warning).as_deref(),
            Some("#[forbid(unreachable_code)]")
        );
    }

    #[test]
    fn a_hovers_module_moves_to_the_foot_and_its_declaration_heads_the_card() {
        let raw = "```rust\ncore::time\n```\n\n```rust\npub struct Duration { /* … */ }\n```\n\n---\n\nA span of time.";
        let (shaped, foot) = RustAnalyzer.hover(raw.to_string());
        assert_eq!(
            shaped,
            "```rust\npub struct Duration { /* … */ }\n```\n\n---\n\nA span of time."
        );
        assert_eq!(foot, [FootPart { text: "core::time".into(), href: None }]);
    }

    #[test]
    fn a_hovers_layout_joins_its_module_in_the_foot() {
        let layout = "size = 16 (0x10), align = 0x8, niches = 1, no Drop";
        let raw = format!(
            "```rust\ncore::time\n```\n\n```rust\npub struct Duration\n```\n\n---\n\n{layout}\n\n---\n\nA span."
        );
        let (shaped, foot) = hover(&raw);
        assert_eq!(shaped, "```rust\npub struct Duration\n```\n\n---\n\nA span.");
        assert_eq!(foot, ["core::time", layout]);
        let (shaped, foot) = hover("```rust\nlet total: u32\n```\n\n---\n\nsize = 4, align = 0x4");
        assert_eq!(
            (shaped.as_str(), foot),
            ("```rust\nlet total: u32\n```", vec!["size = 4, align = 0x4"])
        );
    }

    #[test]
    fn a_hover_without_a_module_or_a_layout_stays_as_it_is() {
        for raw in [
            "```rust\nlet total: u32\n```\n\n---\n\nThe size = 4 of it\nand more",
            "```rust\nfn main()\n```\n\nRuns the program.",
            "```rust\nVec<u8>\n```\n\n```rust\nfn f()\n```",
        ] {
            assert_eq!(RustAnalyzer.hover(raw.to_string()), (raw.to_string(), Vec::new()));
        }
    }

    #[test]
    fn a_label_is_cut_only_under_the_code_that_it_repeats() {
        let raw = "some other error\nnot found in this scope";
        assert_eq!(checked(Some("E0599"), raw), raw);
    }
}
