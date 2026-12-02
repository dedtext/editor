//! The hints of a server that are drawn between chars.
//!
//! The editor requests them for the lines on screen and a screen either side, once typing pauses. Each has a [`Tier`],
//! and a hint of the tier `Peek` shows only while Option is pressed. They move with each edit until the server gives the
//! hints of the new text.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ropey::Rope;
use serde_json::Value;
use ui::code::{Inlay, InlayKind};

use super::dialect::{Dialect, Plain, Tier};
use super::servers::TOKENS_PAUSE;
use super::signature::{arguments, call};
use super::{Position, position};
use crate::document::{Doc, DocId, doc};
use crate::features::lsp::LanguageServers;
use crate::window::Window;

/// The text that a server gives for an unknown type.
const PLACEHOLDER: &str = "Unknown";

/// A hint as the server gives it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hint {
    pub(crate) at: Position,
    pub(crate) label: String,
    pub(crate) kind: InlayKind,
    /// The file where the first part of the label that links to a definition is defined.
    pub(crate) source: Option<String>,
}

/// Reads the hints of `result`, without those whose label is empty.
pub(super) fn hints(result: &Value) -> Vec<Hint> {
    let hints = result.as_array().into_iter().flatten();
    let hints = hints.filter_map(|hint| {
        let label = match &hint["label"] {
            Value::String(label) => label.clone(),
            Value::Array(parts) => parts.iter().filter_map(|p| p["value"].as_str()).collect(),
            _ => return None,
        };
        let words = label.trim().trim_start_matches(':').trim();
        if words.is_empty() {
            return None;
        }
        let kind = match hint["kind"].as_u64() {
            Some(1) => InlayKind::Type,
            Some(2) => InlayKind::Parameter,
            _ => InlayKind::Other,
        };
        let parts = hint["label"].as_array().into_iter().flatten();
        let source = parts.filter_map(|p| p["location"]["uri"].as_str()).next().map(String::from);
        Some(Hint { at: position(&hint["position"]), label, kind, source })
    });
    hints.collect()
}

/// The ways of borrowing or pointing to a value.
const ADDRESSES: [&str; 5] = ["&mut ", "&", "*const ", "*mut ", "mut "];

/// Whether the type hint `label` repeats `name`.
///
/// A borrow or a pointer before the type, as in `why: &Explanation`, does not count. Case, underscores and the module
/// of the type
/// are not compared either. A type with parameters, such as `Vec<Row>`, says more than the name and does not echo it.
pub(super) fn echoes(label: &str, name: &str) -> bool {
    let base = bare(label);
    let last = base.rsplit([':', '.']).next().unwrap_or(base);
    let plain = |c: char| c.is_alphanumeric() || c == '_' || c == ':' || c == '.';
    let words =
        |s: &str| s.chars().filter(|c| *c != '_').flat_map(char::to_lowercase).collect::<String>();
    !name.is_empty() && base.chars().all(plain) && words(last) == words(name)
}

/// Strips the colon, the spaces and the borrows and pointers from the type hint `label`.
pub(crate) fn bare(label: &str) -> &str {
    let mut base = label.trim().trim_start_matches(':').trim_start();
    while let Some(rest) = ADDRESSES.iter().find_map(|a| base.strip_prefix(a)) {
        base = rest;
    }
    base
}

/// Strips the spaces and the `:` or `=` from the parameter hint `label`.
fn parameter(label: &str) -> &str {
    label.trim().trim_end_matches([':', '=']).trim_end()
}

/// Unwraps `ty` to its first type argument where `ty` is one of `names` with its arguments.
///
/// For example, `u8` is the argument of `Vec<u8>`. `brackets` enclose the arguments, such as `<` and `>`. A lifetime is not a type argument.
pub(crate) fn argument<'t>(ty: &'t str, names: &[&str], brackets: [char; 2]) -> Option<&'t str> {
    let (name, rest) = ty.trim().split_once(brackets[0])?;
    let arguments = rest.strip_suffix(brackets[1]).filter(|_| names.contains(&name))?;
    let mut depth = 0usize;
    let mut start = 0;
    let mut types = Vec::new();
    for (at, c) in arguments.char_indices() {
        match c {
            '(' | '[' | '<' | '{' => depth += 1,
            ')' | ']' | '>' | '}' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                types.push(arguments[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    types.push(arguments[start..].trim());
    types.into_iter().find(|t| !t.is_empty() && !t.starts_with('\''))
}

/// Marks each type hint of `inlays` that another hint of the same list of names says again.
///
/// The names of a list are separated by commas only, as in `|a, b|` and `a, b = pair`. Where a hint follows its name,
/// the list keeps the hint of its last name, as in `|a, b: u8|`. Where a hint leads its name, the list keeps the hint
/// of its first name, as in `(int a, b)`. Both hints must show without Option.
pub(super) fn runs(text: &Rope, inlays: &[Inlay]) -> Vec<bool> {
    let mut quiet = vec![false; inlays.len()];
    let in_name = |c: char| c.is_alphanumeric() || c == '_';
    let pattern =
        |s: &str| s.chars().all(|c| in_name(c) || c.is_whitespace() || matches!(c, '&' | '*'));
    let typed = |i: &Inlay| i.kind == InlayKind::Type && !i.peek;
    for (first, pair) in inlays.windows(2).enumerate() {
        let [a, b] = pair else { continue };
        if !typed(a) || !typed(b) || a.at >= b.at || bare(&a.label) != bare(&b.label) {
            continue;
        }
        let between: String = text.slice(a.at..b.at.min(text.len_chars())).chars().collect();
        let Some((lead, trail)) = between.split_once(',') else { continue };
        if !pattern(lead) || !pattern(trail) {
            continue;
        }
        let follows = a.at > 0 && text.get_char(a.at - 1).is_some_and(in_name);
        if follows && lead.trim().is_empty() && trail.trim_end().ends_with(in_name) {
            quiet[first] = true;
        } else if !follows && trail.trim().is_empty() && lead.trim().starts_with(in_name) {
            quiet[first + 1] = true;
        }
    }
    quiet
}

/// Marks each type hint of `inlays` whose type is the item of a collection that a shown hint before it says.
///
/// The hint before it is on the same line, or on a line of the same chain, whose steps are lines that start with `.`.
/// `element` gives the type of each item of a collection type, as `u8` is of `Vec<u8>`.
pub(super) fn items(
    text: &Rope,
    inlays: &[Inlay],
    element: &dyn for<'t> Fn(&'t str) -> Option<&'t str>,
) -> Vec<bool> {
    let step = |line: usize| text.line(line).chars().find(|c| !c.is_whitespace()) == Some('.');
    let head = |at: usize| {
        let mut line = text.char_to_line(at.min(text.len_chars()));
        while line > 0 && step(line) {
            line -= 1;
        }
        line
    };
    let mut collections: Vec<(usize, &str)> = Vec::new();
    let quiet = inlays.iter().map(|inlay| {
        if inlay.kind != InlayKind::Type || inlay.peek {
            return false;
        }
        let chain = head(inlay.at);
        let ty = bare(&inlay.label);
        if collections.iter().any(|&(c, item)| c == chain && bare(item) == ty) {
            return true;
        }
        if let Some(item) = element(inlay.label.trim().trim_start_matches(':').trim()) {
            collections.push((chain, item));
        }
        false
    });
    quiet.collect()
}

/// Whether the argument at char `at` of `text` is a path through a type that the parameter hint `label` echoes.
///
/// The type is the part of the path before its last, as `Modifiers` is in `Modifiers::NONE` or `Color.rgb(0)`. A part
/// before a `.` is a type only where it starts with a capital, because `color.red` is a field of a variable.
pub(super) fn names(text: &Rope, at: usize, label: &str) -> bool {
    let at = at.min(text.len_chars());
    let path_char = |c: &char| c.is_alphanumeric() || matches!(c, '_' | ':' | '.');
    let path: String = text.chars_at(at).take_while(path_char).collect();
    let parts: Vec<&str> = path.split([':', '.']).filter(|p| !p.is_empty()).collect();
    let parameter = parameter(label);
    let [.., ty, last] = parts[..] else { return false };
    let field = path.trim_end_matches(['.', ':']).trim_end_matches(last).ends_with('.');
    (!field || ty.starts_with(char::is_uppercase)) && echoes(ty, parameter)
}

/// The most chars of an argument that are read to compare it with the name of its parameter.
const ARGUMENT: usize = 256;

/// Whether the argument or field at char `at` of `text` ends in the name that the hint `label` gives.
///
/// The argument is a variable or a field, perhaps with its address taken or dereferenced, as in `&h` or `&mut self.h`.
/// Case is compared, because `h` and `H` may be different things. Underscores around a name are not.
pub(crate) fn passes(text: &Rope, at: usize, label: &str) -> bool {
    let after = text.chars_at(at.min(text.len_chars())).take(ARGUMENT).collect::<String>();
    let Some(end) = after.find([',', ')', '}']) else { return false };
    let argument = after[..end].trim().trim_start_matches(['&', '*']);
    let path = argument.strip_prefix("mut ").unwrap_or(argument).trim().replace("->", ".");
    let path_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | ':' | '.');
    let last = path.rsplit([':', '.']).next().unwrap_or_default().trim_matches('_');
    let parameter = parameter(label).trim_matches('_');
    !last.is_empty() && path.chars().all(path_char) && last == parameter
}

/// Marks each parameter hint of `inlays` that only counts the arguments of its call, as in `f(a: 1, b: 2)`.
///
/// The parameters count from `a` at the first argument, and at least to `b`. The marks end at the first parameter that
/// is not the next letter, such as `m` in `f(a: 1, b: 2, m: 3)`. A server may omit the hint of an argument that
/// [`passes`] a variable of the parameter's name, so that argument counts too.
pub(super) fn letters(text: &Rope, inlays: &[Inlay]) -> Vec<bool> {
    let mut calls: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
    for (index, inlay) in inlays.iter().enumerate() {
        let name = parameter(&inlay.label);
        if inlay.kind != InlayKind::Parameter || name.len() != 1 {
            continue;
        }
        if let Some(call) = call(text, inlay.at) {
            calls.entry(call.open).or_default().insert(call.argument, index);
        }
    }
    let mut quiet = vec![false; inlays.len()];
    for (open, hints) in calls {
        let starts = arguments(text, open).unwrap_or_default();
        let counted = starts.iter().zip('a'..='z').map_while(|(start, letter)| {
            let letter = letter.to_string();
            match hints.get(start) {
                Some(&index) => {
                    let name = parameter(&inlays[index].label);
                    (name == letter).then_some(Some(index))
                }
                None => passes(text, *start, &letter).then_some(None),
            }
        });
        let counted: Vec<Option<usize>> = counted.collect();
        if counted.len() >= 2 {
            counted.into_iter().flatten().for_each(|index| quiet[index] = true);
        }
    }
    quiet
}

/// Marks each type hint of `inlays` that ends a chain's step with the type that ends the step before.
///
/// A step is a line that starts with `.`, and the step before is the line above it.
pub(super) fn repeats(text: &Rope, inlays: &[Inlay]) -> Vec<bool> {
    let ending = |inlay: &Inlay| {
        let at = inlay.at.min(text.len_chars());
        let rest = text.chars_at(at).take_while(|&c| c != '\n');
        (inlay.kind == InlayKind::Type && rest.into_iter().all(char::is_whitespace))
            .then(|| text.char_to_line(at))
    };
    let mut ends: HashMap<usize, &str> = HashMap::new();
    for inlay in inlays {
        if let Some(line) = ending(inlay) {
            ends.insert(line, &inlay.label);
        }
    }
    let step = |line: usize| text.line(line).chars().find(|c| !c.is_whitespace()) == Some('.');
    let repeated = |inlay: &Inlay| {
        let line = ending(inlay).filter(|&line| line > 0 && step(line))?;
        Some(ends.get(&(line - 1))? == &inlay.label.as_str())
    };
    inlays.iter().map(|inlay| repeated(inlay).unwrap_or(false)).collect()
}

/// The hints of an open file.
#[derive(Default)]
pub(crate) struct Hints {
    /// The version of the text whose chars `inlays` are at.
    version: i32,
    /// Every hint that shows while Option is pressed.
    inlays: Arc<Vec<Inlay>>,
    /// The hints of `inlays` that are not peeks. Their labels are the ones that show without Option.
    quiet: Arc<Vec<Inlay>>,
    /// The version and the lines that the last request covered.
    request: Option<(i32, Range<usize>)>,
}

impl LanguageServers {
    /// Requests the hints of the lines around those on screen.
    ///
    /// The editor requests the hints of a file again once typing pauses after its text changed, or once its screen
    /// leaves the lines that the editor requested. Hints already given move through the edits since.
    pub(crate) fn ask_hints(&mut self, ctx: &egui::Context, window: &Window) {
        let mut screens: HashMap<DocId, Range<usize>> = HashMap::new();
        for tab in window.tabs.iter() {
            let Some(doc) = window.tabs.doc_of(tab) else { continue };
            let lines = tab.views.text.lines_on_screen.clone();
            let union = screens.entry(doc.id()).or_insert(lines.clone());
            *union = union.start.min(lines.start)..union.end.max(lines.end);
        }
        let now = ctx.input(|i| i.time);
        for (id, lines) in screens {
            let Some(doc) = window.tabs.documents.get(id) else { continue };
            let hints = self.hints.entry(id).or_default();
            if hints.version != doc.version() {
                let moved = |inlays: &[Inlay]| -> Arc<Vec<Inlay>> {
                    let mut places: Vec<usize> = inlays.iter().map(|i| i.at).collect();
                    let moved = doc.moved_since(hints.version, &mut places);
                    let inlays = inlays.iter().zip(places).filter(|_| moved);
                    Arc::new(inlays.map(|(i, at)| Inlay { at, ..i.clone() }).collect())
                };
                (hints.inlays, hints.quiet) = (moved(&hints.inlays), moved(&hints.quiet));
                hints.version = doc.version();
            }
            let request = hints.request.as_ref();
            if request.is_some_and(|(v, r)| {
                *v == doc.version() && r.start <= lines.start && lines.end <= r.end
            }) || !self.synced(&window.tabs, doc.path())
            {
                continue;
            }
            let changed = self.changed(id);
            let pause = changed.map_or(0.0, |at| at + TOKENS_PAUSE - now);
            if pause > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(pause));
                continue;
            }
            let Some((doc, server)) = self.served_mut(window, doc.path()) else {
                continue;
            };
            if !server.ready {
                continue;
            }
            let (text, screen) = (doc.text(), lines.len().max(1));
            let wanted = lines.start.saturating_sub(screen)..lines.end + screen;
            let place = |line: usize| match line < text.len_lines() {
                true => (line, 0),
                false => doc::position(text, text.len_chars(), server.utf16),
            };
            server.hints(doc.path(), doc.version(), (place(wanted.start), place(wanted.end)));
            let version = doc.version();
            if let Some(hints) = self.hints.get_mut(&id) {
                hints.request = Some((version, wanted));
            }
        }
    }

    /// Stores `hints` as those of the version `version` of the file `path`.
    ///
    /// The server's dialect refines each hint and gives its tier. Some hints then only peek:
    ///
    /// - the type that the server does not know, which it gives as [`PLACEHOLDER`];
    /// - a parameter's name, where its call has one argument;
    /// - the names of parameters that are only [`letters`] in order from `a`;
    /// - a type that [`echoes`] the name before it;
    /// - a type that a list of names [`runs`] on, which another name of the list shows;
    /// - a type that is one of the [`items`] of a collection that a hint before it shows.
    ///
    /// Others never show:
    ///
    /// - a parameter's name where the path of its argument [`names`] a type of the same name;
    /// - a parameter's name where its argument [`passes`] a variable or a field of the same name;
    /// - a type at the end of a chain's step where the step above [`repeats`] the same type.
    pub(super) fn hinted(&mut self, window: &Window, path: &str, version: i32, hints: Vec<Hint>) {
        let Some(doc) = window.tabs.doc(path) else { return };
        let utf16 = self.utf16(window, path);
        let spans = hints.into_iter().map(|h| (h.at, h.at, (h.label, h.kind, h.source)));
        let text = doc.text();
        let lone = |at: usize| {
            call(text, at).and_then(|c| arguments(text, c.open)).is_some_and(|a| a.len() == 1)
        };
        let dialect =
            self.server_of(window, path).map_or(&Plain as &dyn Dialect, |s| s.spec().dialect);
        let mut full_labels: HashMap<usize, String> = HashMap::new();
        let inlays = doc.regions(version, spans, utf16).into_iter();
        let inlays = inlays.filter_map(|(range, (label, kind, source))| {
            let droppable = kind == InlayKind::Type;
            if let Some(full) = dialect.full_label(&label).filter(|_| droppable) {
                full_labels.insert(range.start, full);
            }
            let mut inlay = Inlay { at: range.start, label, kind, droppable, peek: false };
            let unknown = inlay.label.trim().trim_start_matches(':').trim() == PLACEHOLDER;
            let mut tier = match unknown || kind == InlayKind::Parameter && lone(inlay.at) {
                true => Tier::Peek,
                false => Tier::Always,
            };
            tier = tier.min(dialect.hint(&mut inlay, source.as_deref(), text));
            let redundant = |i: &Inlay| names(text, i.at, &i.label) || passes(text, i.at, &i.label);
            if inlay.kind == InlayKind::Parameter && redundant(&inlay) {
                tier = Tier::Never;
            }
            if inlay.kind == InlayKind::Type {
                let before = text.chars_at(inlay.at.min(text.len_chars())).reversed();
                let name: String =
                    before.take_while(|&c| c.is_alphanumeric() || c == '_').collect();
                let name: String = name.chars().rev().collect();
                if echoes(&inlay.label, &name) {
                    tier = tier.min(Tier::Peek);
                }
            }
            inlay.peek = tier == Tier::Peek;
            (tier != Tier::Never && !inlay.label.trim().is_empty()).then_some(inlay)
        });
        let mut inlays: Vec<Inlay> = inlays.collect();
        inlays.sort_by_key(|inlay| inlay.at);
        let mut tiers = dialect.tiers(&inlays, text).into_iter();
        inlays.retain_mut(|inlay| {
            let tier = tiers.next().unwrap_or(Tier::Always);
            inlay.peek |= tier == Tier::Peek;
            tier != Tier::Never
        });
        let lettered = letters(text, &inlays);
        for (inlay, quiet) in inlays.iter_mut().zip(lettered) {
            inlay.peek |= quiet;
        }
        let in_lists = runs(text, &inlays);
        for (inlay, quiet) in inlays.iter_mut().zip(in_lists) {
            inlay.peek |= quiet;
        }
        let collected = items(text, &inlays, &|ty| dialect.element(ty));
        for (inlay, quiet) in inlays.iter_mut().zip(collected) {
            inlay.peek |= quiet;
        }
        let repeated = repeats(text, &inlays);
        let inlays = inlays.into_iter().zip(repeated).filter(|(_, r)| !r).map(|(i, _)| i);
        let mut inlays: Vec<Inlay> = inlays.collect();
        let quiet = inlays.iter().filter(|i| !i.peek).cloned().collect();
        for inlay in inlays.iter_mut().filter(|i| i.kind == InlayKind::Type) {
            if let Some(full) = full_labels.remove(&inlay.at) {
                inlay.label = full;
            }
        }
        let hints = self.hints.entry(doc.id()).or_default();
        (hints.inlays, hints.quiet) = (Arc::new(inlays), Arc::new(quiet));
        hints.version = doc.version();
    }

    /// Refreshes the hints of every file.
    pub(super) fn forget_hints(&mut self) {
        self.hints.values_mut().for_each(|hints| hints.request = None);
    }

    /// Fetches the hints of `doc` with the peeks if `peeking` is set.
    pub(crate) fn inlays(&self, doc: &Doc, peeking: bool) -> Arc<Vec<Inlay>> {
        let hints = self.hints.get(&doc.id()).filter(|h| h.version == doc.version());
        let shown = |h: &Hints| match peeking {
            true => Arc::clone(&h.inlays),
            false => Arc::clone(&h.quiet),
        };
        hints.map(shown).unwrap_or_default()
    }
}
