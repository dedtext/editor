//! Completions of the word at the caret.
//!
//! [`LanguageServers::update_completion`] decides whether a list still serves, and
//! [`LanguageServers::send_completion`] sends a request once the server has the typed text.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use ropey::Rope;
use serde_json::Value;
use ui::code::{Completion, CompletionCause, Completions, in_name};

use crate::document::{Doc, doc};
use crate::features::lsp::LanguageServers;
use crate::filetype::complete;
use crate::focus::ViewId;
use crate::system::work::Work;
use crate::window::{Tabs, Window};
use crate::workspace::FilePath;

mod item;

pub use item::{Item, Options, Trigger, items, resolved};

/// The list for the word that starts at `start` in `path`.
#[derive(Default)]
pub(crate) struct List {
    path: FilePath,
    start: usize,
    /// The caret of the last request.
    at: usize,
    /// The line before the word, so that an edit there drops the list.
    before: String,
    pending: Option<Pending>,
    /// The file's version at the last request.
    version: i32,
    /// The items, once the first answer has come.
    items: Option<Arc<Vec<Completion>>>,
    /// The chars besides those of [`in_name`] that a name may have in this file.
    name_chars: &'static str,
    /// Each item's edits elsewhere in the file, in chars, such as an import.
    extra_edits: Vec<Vec<(Range<usize>, String)>>,
    /// Each item as sent.
    raw: Vec<Option<Value>>,
    /// Whether the server said the list is incomplete, so that typing requests it again.
    incomplete: bool,
    /// The items whose docs have been requested.
    resolving: HashSet<usize>,
    /// The item whose docs are pending.
    asked: Option<usize>,
}

enum Pending {
    /// A request at a caret, sent once the server has the typed text.
    Request(usize, Trigger),
    /// A completer at work off the frame.
    Completer(Work<Vec<Completion>>),
}

/// Walks back from `caret` over a name to where the name starts.
fn word_start(text: &Rope, caret: usize, name_chars: &str) -> usize {
    let is_name = |c: &char| in_name(*c) || name_chars.contains(*c);
    let before = text.chars_at(caret).reversed().take_while(is_name).count();
    caret - before
}

/// Copies the text of the line before `start`.
fn line_before(text: &Rope, start: usize) -> String {
    let start = start.min(text.len_chars());
    String::from(text.slice(text.line_to_char(text.char_to_line(start))..start))
}

impl List {
    /// Whether nothing before its word has changed.
    fn still_at(&self, text: &Rope) -> bool {
        self.start <= text.len_chars() && line_before(text, self.start) == self.before
    }
}

impl LanguageServers {
    /// Keeps, requests again or drops the list after `cause` at `caret`.
    ///
    /// - Ctrl+Space and a trigger char request a list.
    /// - A name's char keeps the list, unless it is incomplete.
    /// - A move or a delete left of the last request requests again, since a server may narrow its list to the word.
    /// - Such a move to the word's start drops the list, but a delete back to a trigger char requests for that char.
    /// - Any other char drops the list.
    pub(crate) fn update_completion(
        &mut self,
        window: &Window,
        path: &str,
        caret: usize,
        cause: CompletionCause,
    ) {
        self.request_signature(window, path, caret, cause);
        let Some(doc) = window.tabs.doc(path) else { return };
        let Some(server) = self.server_of(window, path) else {
            return self.offer(&window.ctx, doc, caret, cause);
        };
        let Some(options) = Options::from_provider(&server.capabilities["completionProvider"])
        else {
            return;
        };
        let text = doc.text();
        let start = word_start(text, caret.min(text.len_chars()), "");
        let current = self.completion.as_ref().filter(|c| c.path == path && c.still_at(text));
        let covered = current.filter(|c| c.start == start);
        let incomplete = covered.is_some_and(|c| c.incomplete);
        let starts_number = text.get_char(start).is_some_and(|c| c.is_ascii_digit());
        let left = covered.is_some_and(|c| caret < c.at);
        let before = caret.checked_sub(1).and_then(|at| text.get_char(at));
        let trigger = match cause {
            CompletionCause::Deleted | CompletionCause::Moved if left && caret == start => {
                match before {
                    Some(c)
                        if cause == CompletionCause::Deleted && options.triggers.contains(&c) =>
                    {
                        Some(Trigger::Char(c))
                    }
                    _ => {
                        self.completion = None;
                        return;
                    }
                }
            }
            CompletionCause::Deleted | CompletionCause::Moved if left => Some(Trigger::Invoked),
            CompletionCause::Moved if covered.is_none() => {
                self.completion = None;
                return;
            }
            CompletionCause::Moved => incomplete.then_some(Trigger::Incomplete),
            CompletionCause::Invoked => Some(Trigger::Invoked),
            CompletionCause::Typed(c) if options.triggers.contains(&c) => Some(Trigger::Char(c)),
            CompletionCause::Typed(c) if in_name(c) && !starts_number => match covered {
                Some(_) if incomplete => Some(Trigger::Incomplete),
                Some(_) => None,
                None => Some(Trigger::Invoked),
            },
            CompletionCause::Deleted if incomplete => Some(Trigger::Incomplete),
            CompletionCause::Deleted if covered.is_some() => None,
            CompletionCause::Typed(_) | CompletionCause::Deleted => {
                self.completion = None;
                return;
            }
        };
        let Some(trigger) = trigger else { return };
        let before = line_before(text, start);
        // The old items show until the server answers.
        let previous = self.completion.take().filter(|c| c.path == path && c.start == start);
        self.completion = Some(List {
            pending: Some(Pending::Request(caret, trigger)),
            at: caret,
            before,
            ..previous.unwrap_or_else(|| List {
                path: doc.path().clone(),
                start,
                ..List::default()
            })
        });
    }

    /// Runs the completer of a file without a server.
    fn offer(&mut self, ctx: &egui::Context, doc: &Doc, caret: usize, cause: CompletionCause) {
        let text = doc.text();
        let caret = caret.min(text.len_chars());
        let completer = doc.kind().and_then(|kind| kind.filetype().complete);
        let code = doc.kind().filter(|kind| !kind.filetype().prose).and_then(|kind| kind.lang());
        let name_chars = completer.map_or("", |completer| completer.name_chars);
        let in_name = |c: char| in_name(c) || name_chars.contains(c);
        let start = word_start(text, caret, name_chars);
        let current = self.completion.as_ref().filter(|c| c.path == doc.path() && c.still_at(text));
        let covered = current.is_some_and(|c| c.start == start);
        let left = covered && current.is_some_and(|c| caret < c.at);
        let starts_number = text.get_char(start).is_some_and(|c| c.is_ascii_digit());
        // The words of a file without a completer mostly miss in prose and after a quote, so there only Ctrl+Space
        // asks for them.
        let after_quote = start.checked_sub(1).and_then(|at| text.get_char(at));
        let after_quote = after_quote.is_some_and(|c| matches!(c, '"' | '\'' | '`'));
        let quiet = completer.is_none() && (code.is_none() || after_quote);
        match cause {
            CompletionCause::Deleted | CompletionCause::Moved if left && caret == start => {
                self.completion = None;
                return;
            }
            CompletionCause::Typed(c) if covered && in_name(c) => return,
            // A shorter typed part may match more than the list that a longer one was offered.
            CompletionCause::Deleted | CompletionCause::Moved if left => {}
            CompletionCause::Deleted | CompletionCause::Moved if covered => return,
            CompletionCause::Moved => {
                self.completion = None;
                return;
            }
            CompletionCause::Invoked => {}
            // A completer may complete a word that starts with a number, such as a CSS length with its unit.
            CompletionCause::Typed(c)
                if in_name(c) && (!starts_number || completer.is_some()) && !quiet => {}
            CompletionCause::Typed(_) | CompletionCause::Deleted => {
                self.completion = None;
                return;
            }
        }
        let (text, path) = (text.clone(), doc.path().clone());
        let (rope, file) = (text.clone(), path.clone());
        let work = Work::start(ctx, None, move |job| {
            _ = job.send(match completer {
                Some(completer) => (completer.offer)(&file, &rope, caret),
                None => complete::words(code, &rope, caret),
            });
            Ok(())
        });
        // The old items show until the completer answers.
        let previous = self.completion.take().filter(|c| c.path == path && c.start == start);
        self.completion = Some(List {
            path,
            start,
            before: line_before(&text, start),
            pending: Some(Pending::Completer(work)),
            at: caret,
            version: doc.version(),
            name_chars,
            items: previous.and_then(|c| c.items),
            ..List::default()
        });
    }

    /// Sends the waiting requests once the server has the typed text, and takes a completer's result.
    pub(crate) fn send_completion(&mut self, window: &Window) {
        self.send_signature(window);
        let Some(list) = self.completion.as_mut() else { return };
        let (caret, trigger) = match &mut list.pending {
            Some(Pending::Request(caret, trigger)) => (*caret, *trigger),
            Some(Pending::Completer(work)) => {
                if let Some(items) = work.take().pop() {
                    (list.items, list.pending) = (Some(Arc::new(items)), None);
                }
                return;
            }
            None => return,
        };
        let path = list.path.clone();
        let synced = self.synced(&window.tabs, &path);
        let served = self.served_mut(window, &path).filter(|(_, s)| synced && s.ready);
        let Some((doc, server)) = served else { return };
        let at = doc::position(doc.text(), caret, server.utf16);
        server.complete(&path, doc.version(), at, trigger);
        let version = doc.version();
        if let Some(list) = self.completion.as_mut() {
            (list.version, list.pending) = (version, None);
        }
    }

    /// Stores the server's `items`, if they answer the last request.
    pub(super) fn completed(
        &mut self,
        window: &Window,
        path: &str,
        version: i32,
        items: Vec<Item>,
        incomplete: bool,
    ) {
        let utf16 = self.utf16(window, path);
        let Some(open) = window.tabs.doc(path) else { return };
        let (text, kind) = (open.text().clone(), open.kind());
        let Some(list) = self.completion.as_mut() else { return };
        if list.path != path || list.version != version || list.pending.is_some() {
            return;
        }
        let text = &text;
        let start = list.start;
        let char_at = |at| doc::char_at(text, at, utf16);
        let mut extra_edits = Vec::with_capacity(items.len());
        let mut raw = Vec::with_capacity(items.len());
        let items = items.into_iter().map(|item| {
            let from = item.from.map_or(start, char_at).min(start);
            let edits = item
                .extra_edits
                .into_iter()
                .map(|(from, to, put)| (char_at(from)..char_at(to), put));
            extra_edits.push(edits.filter(|(r, _)| r.start <= r.end && r.end <= from).collect());
            raw.push(item.raw);
            Completion {
                kind: item.kind,
                label: item.label,
                label_detail: item.label_detail,
                detail: item.detail,
                deprecated: item.deprecated,
                filter: item.filter,
                insert: item.insert,
                before: start - from,
                doc: match kind {
                    Some(kind) => kind.docs(&item.doc),
                    None => item.doc,
                },
                resolving: false,
            }
        });
        list.items = Some(Arc::new(items.collect()));
        (list.extra_edits, list.raw) = (extra_edits, raw);
        (list.incomplete, list.resolving) = (incomplete, HashSet::new());
        list.asked = None;
    }

    /// Fills in the resolved `detail` and `doc` of item `index`.
    pub(super) fn resolved(
        &mut self,
        path: &str,
        version: i32,
        index: usize,
        detail: String,
        doc: String,
    ) {
        let Some(list) = self.completion.as_mut() else { return };
        if list.path != path || list.version != version {
            return;
        }
        if list.asked == Some(index) {
            list.asked = None;
        }
        let Some(item) = list.items.as_mut().and_then(|items| Arc::make_mut(items).get_mut(index))
        else {
            return;
        };
        item.resolving = false;
        if !detail.is_empty() {
            item.detail = detail;
        }
        if !doc.is_empty() {
            item.doc = doc;
        }
    }

    /// The list for `doc`, while nothing before its word has changed.
    pub(crate) fn completions(&self, doc: &Doc) -> Option<Completions> {
        let list = self.completion.as_ref().filter(|c| c.path == doc.path())?;
        let items = list.items.as_ref().filter(|_| list.still_at(doc.text()))?;
        let (start, name_chars) = (list.start, list.name_chars);
        Some(Completions { start, items: Arc::clone(items), name_chars })
    }

    /// Applies the edits that the picked item `k` makes outside the word, such as an import.
    pub(crate) fn apply_extra_edits(&mut self, window: &mut Window, view: ViewId, k: usize) {
        let Some(list) =
            self.completion.as_ref().filter(|c| Some(&c.path) == window.tabs.path(view))
        else {
            return;
        };
        let mut edits = list.extra_edits.get(k).cloned().unwrap_or_default();
        edit_elsewhere(&mut window.tabs, view, &mut edits);
    }

    /// Requests the docs of the chosen item `k` if the server resolves items and `k` has none yet.
    pub(crate) fn resolve_completion(&mut self, window: &Window, view: ViewId, k: usize) {
        let Some(list) =
            self.completion.as_mut().filter(|c| Some(&c.path) == window.tabs.path(view))
        else {
            return;
        };
        let undocumented =
            list.items.as_ref().and_then(|items| items.get(k)).is_some_and(|i| i.doc.is_empty());
        let Some(raw) = list.raw.get(k).cloned().flatten().filter(|_| undocumented) else {
            return;
        };
        if !list.resolving.insert(k) {
            return;
        }
        let items = list.items.as_mut().map(Arc::make_mut);
        if let Some(items) = items {
            // The previous request is cancelled, so its item may be requested again.
            if let Some(cancelled) = list.asked.and_then(|k| items.get_mut(k)) {
                cancelled.resolving = false;
            }
            if let Some(last) = list.asked {
                list.resolving.remove(&last);
            }
            items[k].resolving = true;
        }
        list.asked = Some(k);
        let (version, path) = (list.version, list.path.clone());
        if let Some((_, server)) = self.served_mut(window, &path) {
            server.resolve(&path, version, k, raw);
        }
    }
}

/// Makes `edits` in chars and moves the selection with them.
fn edit_elsewhere(tabs: &mut Tabs, view: ViewId, edits: &mut [(Range<usize>, String)]) {
    let Some(mut doc) = tabs.text_mut(view) else { return };
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, put) in edits.iter() {
        let len = doc.text().len_chars();
        let range = range.start.min(len)..range.end.min(len);
        let bytes = doc.text().char_to_byte(range.start)..doc.text().char_to_byte(range.end);
        let shift = put.chars().count() as isize - range.len() as isize;
        let moved = |at: usize| if at >= range.end { at.saturating_add_signed(shift) } else { at };
        let selection = (moved(doc.selection().0), moved(doc.selection().1));
        doc.splice(bytes, put);
        doc.set_selection(selection);
    }
    if !edits.is_empty() {
        tabs.typed(view);
    }
}
