//! The rule that hides the name of a callback before a lambda literal.
//!
//! A language's driver gives the names and the literals in a [`Lambdas`], which the dialects of its servers ask.
//! A server without other departures from the protocol takes the [`Lambdas`] as its dialect.

use ropey::Rope;
use ui::code::{Inlay, InlayKind};

use super::dialect::{Dialect, Tier};
use super::signature::{call, last_argument};

/// The most chars after a hint that are read for the parameters of a lambda.
const HEAD: usize = 256;

/// The lambda literals of a language.
pub(crate) struct Lambdas {
    /// The names of a parameter that say only that it takes a function.
    pub(crate) names: &'static [&'static str],
    /// Gives the text after the parameters of the lambda that a text starts with.
    ///
    /// The text given may start before the parameters where brackets enclose all of their commas.
    pub(crate) body: fn(&str) -> Option<&str>,
}

impl Dialect for Lambdas {
    /// Hides the name of a callback before a lambda that is the first or the last argument of its call.
    fn hint(&self, inlay: &mut Inlay, _source: Option<&str>, text: &Rope) -> Tier {
        let name = inlay.label.trim().trim_end_matches([':', '=']).trim_end();
        let callback = inlay.kind == InlayKind::Parameter && self.names.contains(&name);
        match callback && self.at_an_end(text, inlay.at) {
            true => Tier::Never,
            false => Tier::Always,
        }
    }
}

impl Lambdas {
    /// Whether a lambda starts at char `at` of `text` and is the first or the last argument of its call.
    fn at_an_end(&self, text: &Rope, at: usize) -> bool {
        let at = at.min(text.len_chars());
        let after = text.slice(at..(at + HEAD).min(text.len_chars())).to_string();
        let Some(body) = (self.body)(after.trim_start()) else { return false };
        let Some(call) = call(text, at) else { return false };
        let first = call.argument == call.open + 1;
        first || last_argument(text, at + after.chars().count() - body.chars().count())
    }
}

/// The text after `name` and the spaces that follow it.
pub(crate) fn word<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let rest = text.strip_prefix(name)?;
    (!rest.starts_with(in_name)).then(|| rest.trim_start())
}

/// The text after the words of `modifiers` that it starts with.
pub(crate) fn modified<'t>(mut text: &'t str, modifiers: &[&str]) -> &'t str {
    while let Some(rest) = modifiers.iter().find_map(|modifier| word(text, modifier)) {
        text = rest;
    }
    text
}

/// The text after the parameters and `mark` that `text` starts with.
pub(crate) fn arrow<'t>(text: &'t str, mark: &str) -> Option<&'t str> {
    let rest = match text.starts_with('(') {
        true => enclosed(text)?,
        false => Some(text.trim_start_matches(in_name)).filter(|rest| rest.len() < text.len())?,
    };
    rest.trim_start().strip_prefix(mark)
}

/// The text after the bracket that closes the `(` or `[` that `text` starts with.
pub(crate) fn enclosed(text: &str) -> Option<&str> {
    let close = match text.chars().next()? {
        '(' => ")",
        '[' => "]",
        _ => return None,
    };
    past(&text[1..], close)
}

/// The text after the first `mark` of `text` that is outside brackets.
pub(crate) fn past<'t>(text: &'t str, mark: &str) -> Option<&'t str> {
    from(text, mark).map(|rest| &rest[mark.len()..])
}

/// The text from the first `mark` of `text` outside brackets.
pub(crate) fn from<'t>(text: &'t str, mark: &str) -> Option<&'t str> {
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        if depth == 0 && text[at..].starts_with(mark) {
            return Some(&text[at..]);
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    None
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Asserts that a hint of `name` is hidden at the `^` in every text of `hidden`, and shows at the one in `shown`.
#[cfg(test)]
pub(crate) fn assert_hides(dialect: &dyn Dialect, name: &str, hidden: &[&str], shown: &[&str]) {
    let tier = |marked: &str| {
        let at = marked.chars().position(|c| c == '^').unwrap();
        let text = Rope::from(marked.replacen('^', "", 1));
        let (label, kind) = (name.to_string(), InlayKind::Parameter);
        dialect.hint(&mut Inlay { at, label, kind, droppable: false, peek: false }, None, &text)
    };
    hidden.iter().for_each(|text| assert_eq!(tier(text), Tier::Never, "{text}"));
    shown.iter().for_each(|text| assert_eq!(tier(text), Tier::Always, "{text}"));
}

#[cfg(test)]
mod tests {
    use super::{Lambdas, assert_hides, past};

    const BARS: Lambdas =
        Lambdas { names: &["f", "block"], body: |text| past(text.strip_prefix('|')?, "|") };

    #[test]
    fn a_callbacks_name_is_hidden_before_a_lambda_that_is_the_first_or_last_argument() {
        let hidden = [
            "x.map_or(text.len(), ^|n| at + n);",
            "x.fold(0, ^|sum, n| sum + n)",
            "go(\n    0,\n    ^|a, b| {\n        a(b, 1)\n    },\n)",
            "go(^|a| a, 1, 2)",
        ];
        let shown = ["go(0, ^|a, b| a, 2)", "x.map_or(0, ^double)", "|n| n + ^1"];
        for name in ["f:", "f=", "block:"] {
            assert_hides(&BARS, name, &hidden, &shown);
        }
        assert_hides(&BARS, "op:", &[], &hidden);
    }

    #[test]
    fn a_lambda_whose_body_runs_on_is_the_last_argument() {
        let long = format!("test(1, ^|| {{\n{}}})", "    go(1, 2);\n".repeat(1000));
        assert_hides(&BARS, "f:", &[&long], &[]);
    }
}
