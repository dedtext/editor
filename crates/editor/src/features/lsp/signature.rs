//! The signature of the call at the caret.
//!
//! The editor requests it by itself as a call is typed, from a trigger char of the server, and again at each edit while
//! a signature is shown. No card opens for it, and the hover of the call is the usual hover.

use std::ops::{Range, RangeInclusive};

use ropey::Rope;
use serde_json::{Value, json};
use ui::code::{CompletionCause, Ghost};

use crate::document::{Doc, doc};
use crate::features::lsp::LanguageServers;
use crate::window::Window;
use crate::workspace::FilePath;

/// The lines above a place that are read for the call around the place.
const CALL_LINES: usize = 40;

/// The most chars after a place that are read for the end of the call around the place.
const CALL_CHARS: usize = 4096;

/// Declares the client's signature help capability.
pub(super) fn capability() -> Value {
    json!({
        "signatureInformation": {
            "documentationFormat": ["markdown", "plaintext"],
            "parameterInformation": {"labelOffsetSupport": true},
            "activeParameterSupport": true,
        },
        "contextSupport": true,
    })
}

/// The chars that ask a server for a signature.
pub(crate) struct Options {
    triggers: Vec<char>,
    /// The chars that ask again while a signature is shown.
    retriggers: Vec<char>,
}

impl Options {
    /// Reads the chars of `provider`, or none where the server does not give signatures.
    pub(super) fn from_provider(provider: &Value) -> Option<Options> {
        if !provider.is_object() && provider.as_bool() != Some(true) {
            return None;
        }
        let chars = |key: &str| {
            let strings = provider[key].as_array().into_iter().flatten().filter_map(Value::as_str);
            strings.filter_map(|s| s.chars().next()).collect()
        };
        Some(Options {
            triggers: chars("triggerCharacters"),
            retriggers: chars("retriggerCharacters"),
        })
    }
}

/// A signature of a call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Signature {
    pub(crate) label: String,
    pub(crate) parameters: Vec<Range<usize>>,
    /// The parameter of the argument being typed.
    pub(crate) active: Option<usize>,
}

impl Signature {
    /// Slices the text of the parameters still to come.
    pub(crate) fn remaining(&self, typed: bool) -> String {
        let (Some(active), Some(last)) = (self.active, self.parameters.last()) else {
            return String::new();
        };
        let Some(range) = self.parameters.get(active) else { return String::new() };
        let from = if typed { range.end } else { range.start };
        self.label.chars().skip(from).take(last.end.saturating_sub(from)).collect()
    }
}

/// Reads the signature that `result` gives.
pub(super) fn read(result: &Value, utf16: bool) -> Option<Signature> {
    let signatures = result["signatures"].as_array()?;
    let at = result["activeSignature"].as_u64().unwrap_or(0) as usize;
    let signature = signatures.get(at).or(signatures.first())?;
    let label = signature["label"].as_str()?.to_string();
    let chars = |unit: u64| -> usize {
        let unit = unit as usize;
        match utf16 {
            true => {
                let mut units = 0;
                let within = |c: &char| {
                    units += c.len_utf16();
                    units <= unit
                };
                label.chars().take_while(within).count()
            }
            false => unit.min(label.chars().count()),
        }
    };
    let mut after = 0;
    let parameters = signature["parameters"].as_array().into_iter().flatten();
    let parameters = parameters.filter_map(|parameter| {
        let range = match &parameter["label"] {
            Value::String(name) => {
                let tail: String = label.chars().skip(after).collect();
                let start = after + tail[..tail.find(name.as_str())?].chars().count();
                start..start + name.chars().count()
            }
            Value::Array(offsets) => {
                chars(offsets.first()?.as_u64()?)..chars(offsets.get(1)?.as_u64()?)
            }
            _ => return None,
        };
        after = range.end;
        Some(range)
    });
    let parameters: Vec<Range<usize>> = parameters.collect();
    let active = signature["activeParameter"].as_u64().or(result["activeParameter"].as_u64());
    let active = active.unwrap_or(0) as usize;
    let active = (active < parameters.len()).then_some(active);
    Some(Signature { label, parameters, active })
}

/// A call around a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Call {
    pub(super) open: usize,
    pub(super) argument: usize,
}

/// Lists the chars of `text` from `from` before `to`, and whether each is code.
///
/// A quote opens a string up to the same quote, or the end of the line. A `'` before a name that no `'` closes is a
/// lifetime of Rust, which opens no string.
fn code(text: &Rope, from: usize, to: usize) -> Vec<(char, bool)> {
    let chars: Vec<char> = text.slice(from..to).chars().collect();
    let (mut quote, mut escaped) = (None, false);
    let name = |c: char| c.is_alphanumeric() || c == '_';
    let mut marked = Vec::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        let inside = quote.is_some();
        match quote {
            Some(_) if c == '\n' => quote = None,
            Some(_) if escaped => escaped = false,
            Some(_) if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' => quote = Some(c),
            None if c == '\'' => {
                let run = chars[i + 1..].iter().take_while(|c| name(**c)).count();
                let lifetime = run > 0 && chars.get(i + 1 + run) != Some(&'\'');
                if !lifetime {
                    quote = Some(c);
                }
            }
            None => {}
        }
        marked.push((c, !inside && quote.is_none()));
    }
    marked
}

/// Finds the call whose parentheses enclose char `at` of `text`.
pub(super) fn call(text: &Rope, at: usize) -> Option<Call> {
    let at = at.min(text.len_chars());
    let from = text.line_to_char(text.char_to_line(at).saturating_sub(CALL_LINES));
    // Each bracket open before the place, with the char after its last comma.
    let mut open: Vec<(char, usize, usize)> = Vec::new();
    for (i, (c, code)) in self::code(text, from, at).into_iter().enumerate() {
        match (c, code) {
            ('(' | '[' | '{', true) => open.push((c, from + i, from + i + 1)),
            (')' | ']' | '}', true) => _ = open.pop(),
            (',', true) => open.last_mut().into_iter().for_each(|o| o.2 = from + i + 1),
            _ => {}
        }
    }
    let &(bracket, at, argument) = open.last()?;
    (bracket == '(').then_some(Call { open: at, argument })
}

/// The words that may come before the bars of a closure.
const CLOSURE_MODIFIERS: [&str; 3] = ["move", "async", "static"];

/// Lists the arguments between the `(` at char `open` of `text` and its `)` when one is near.
///
/// Each is given by the char after the `(` or the comma before it, as [`Call::argument`] is.
///
/// The commas between the bars of a closure, as in `|a, b|`, do not separate arguments. A bar opens a closure only where
/// nothing but the words of [`CLOSURE_MODIFIERS`] comes before it in its argument, so `A | B` stays one argument.
pub(super) fn arguments(text: &Rope, open: usize) -> Option<Vec<usize>> {
    let to = (open + CALL_CHARS).min(text.len_chars());
    let (mut depth, mut starts, mut bars) = (0usize, vec![open + 1], false);
    let mut argument = String::new();
    let closure_head =
        |argument: &str| argument.split_whitespace().all(|word| CLOSURE_MODIFIERS.contains(&word));
    for (i, (c, code)) in code(text, open + 1, to).into_iter().enumerate() {
        match (c, code) {
            ('|', true) if depth == 0 && (bars || closure_head(&argument)) => bars = !bars,
            (',', true) if bars => {}
            (')' | ']' | '}', true) if depth == 0 => {
                if argument.trim().is_empty() {
                    starts.pop();
                }
                return Some(starts);
            }
            ('(' | '[' | '{', true) => depth += 1,
            (')' | ']' | '}', true) => depth -= 1,
            (',', true) if depth == 0 => {
                starts.push(open + 1 + i + 1);
                argument.clear();
                continue;
            }
            _ => {}
        }
        argument.push(c);
    }
    None
}

/// The signature at the caret of a file.
pub(crate) struct Signing {
    path: FilePath,
    /// The `(` of the call and the text of the line before the `(`.
    open: usize,
    before: String,
    /// The caret and the context of a request that waits for the server to have the text typed.
    deferred: Option<(usize, Value)>,
    /// The version of the file that the last request was sent for.
    version: i32,
    help: Option<Signature>,
}

/// Copies the text of the line of `text` before the char `at`.
fn line_before(text: &Rope, at: usize) -> String {
    String::from(text.slice(text.line_to_char(text.char_to_line(at))..at))
}

impl Signing {
    /// Whether the call still opens at the same char of `text`.
    fn still_at(&self, text: &Rope, call: Call) -> bool {
        call.open == self.open && line_before(text, self.open) == self.before
    }
}

impl LanguageServers {
    /// Requests or drops signatures as the typing at the char `caret` of `path` asks.
    ///
    /// A trigger char of the server asks. While a signature is shown, any edit asks again, and an edit that leaves
    /// every call drops the signature.
    pub(crate) fn request_signature(
        &mut self,
        window: &Window,
        path: &str,
        caret: usize,
        cause: CompletionCause,
    ) {
        let Some(doc) = window.tabs.doc(path) else { return };
        let server = self.server_of(window, path);
        let options =
            server.and_then(|s| Options::from_provider(&s.capabilities["signatureHelpProvider"]));
        let Some(options) = options else { return };
        let shown = self.signing.as_ref().filter(|s| s.path == path);
        let context = |kind: u8, c: Option<char>| {
            let mut context = json!({"triggerKind": kind, "isRetrigger": shown.is_some()});
            if let Some(c) = c {
                context["triggerCharacter"] = c.to_string().into();
            }
            context
        };
        let context = match cause {
            CompletionCause::Typed(c) if options.triggers.contains(&c) => context(2, Some(c)),
            CompletionCause::Typed(c) if shown.is_some() && options.retriggers.contains(&c) => {
                context(2, Some(c))
            }
            CompletionCause::Typed(_) | CompletionCause::Deleted if shown.is_some() => {
                context(3, None)
            }
            _ => return,
        };
        let text = doc.text();
        let Some(call) = call(text, caret) else {
            self.signing = None;
            return;
        };
        let help = shown.filter(|s| s.still_at(text, call)).and_then(|s| s.help.clone());
        let (open, before) = (call.open, line_before(text, call.open));
        let deferred = Some((caret, context));
        self.signing =
            Some(Signing { path: doc.path().clone(), open, before, deferred, version: 0, help });
    }

    /// Sends the request of a signature that waits.
    pub(super) fn send_signature(&mut self, window: &Window) {
        let Some(signing) = self.signing.as_ref() else { return };
        let Some((caret, context)) = signing.deferred.clone() else { return };
        let path = signing.path.clone();
        let synced = self.synced(&window.tabs, &path);
        let served = self.served_mut(window, &path).filter(|(_, s)| synced && s.ready);
        let Some((doc, server)) = served else { return };
        let (version, text) = (doc.version(), doc.text());
        let at = doc::position(text, caret.min(text.len_chars()), server.utf16);
        server.signature(&path, version, at, context);
        if let Some(signing) = self.signing.as_mut() {
            (signing.deferred, signing.version) = (None, version);
        }
    }

    /// Stores `help` as the signature at the caret of the version `version` of `path`.
    pub(super) fn signed(&mut self, path: &str, version: i32, help: Option<Signature>) {
        let Some(signing) = self.signing.as_mut() else { return };
        if signing.path != path || signing.version != version || signing.deferred.is_some() {
            return;
        }
        match help {
            Some(help) => signing.help = Some(help),
            None => self.signing = None,
        }
    }

    /// The parameters still to come of the call at the caret.
    ///
    /// The chars from the call's `(` through the caret come with it. Their hints are left out, since the ghost already
    /// names the parameter that is being typed.
    pub(crate) fn signature_ghost(
        &self,
        doc: &Doc,
        selection: (usize, usize),
    ) -> Option<(Ghost, RangeInclusive<usize>)> {
        let signing = self.signing.as_ref().filter(|s| s.path == doc.path())?;
        let (help, text, caret) = (signing.help.as_ref()?, doc.text(), selection.1);
        if selection.0 != caret || caret > text.len_chars() {
            return None;
        }
        let call = call(text, caret).filter(|&call| signing.still_at(text, call))?;
        let blank = text.chars_at(call.argument).take(caret - call.argument);
        let start = call.argument + blank.take_while(|c| c.is_whitespace()).count();
        let typed = start < caret;
        // Parameters right after a comma read as the call's own text would, a space after it.
        let spaced = !typed && caret > 0 && text.char(caret - 1) == ',';
        let text = format!("{}{}", if spaced { " " } else { "" }, help.remaining(typed));
        let active = typed.then_some(start..caret);
        let shown = !text.trim().is_empty() || active.is_some();
        shown.then_some((Ghost { at: caret, text, active }, call.open..=caret))
    }
}

/// Whether the argument around char `at` of `text` is the last of its call.
///
/// An argument that runs on for [`CALL_CHARS`] counts as the last, as a long callback at the end of a call does.
pub(super) fn last_argument(text: &Rope, at: usize) -> bool {
    let to = (at + CALL_CHARS).min(text.len_chars());
    let (mut depth, mut ended) = (0usize, false);
    for (c, code) in code(text, at, to) {
        match (c, code) {
            (')' | ']' | '}', true) if depth == 0 => return true,
            (c, _) if ended && !c.is_whitespace() => return false,
            ('(' | '[' | '{', true) => depth += 1,
            (')' | ']' | '}', true) => depth -= 1,
            (',', true) if depth == 0 => ended = true,
            _ => {}
        }
    }
    true
}
