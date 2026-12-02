//! The documentation of the word under the pointer.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ui::code::HoverDoc;

use super::{HoverParts, Position, Server};
use crate::document::{Doc, doc};
use crate::features::lsp::LanguageServers;
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::window::Window;

/// Seconds that the pointer rests on a word before the editor requests its hover.
///
/// The hover does not show before then, and a spinner takes its place from then until the answer.
const HOVER_WAIT: f64 = 0.300;

#[derive(Default)]
pub(super) struct Hover {
    target: Option<Target>,
    /// The documentation of a span in a view.
    shown: Option<(ViewId, i32, Range<usize>, Arc<HoverDoc>)>,
}

/// The word under the pointer in a view of a file.
struct Target {
    view: ViewId,
    path: String,
    range: Range<usize>,
    /// Since when on egui's clock the pointer has rested on the word.
    since: f64,
    /// Whether the editor has requested the hover of the word.
    requested: bool,
    /// The selection of the view when Describe Symbol requested the word at its caret.
    ///
    /// The card stays while the selection does, wherever the pointer is.
    described_at: Option<(usize, usize)>,
}

impl LanguageServers {
    /// Requests the hover of the word under the pointer in `view` from the server of `path`.
    pub(crate) fn point(
        &mut self,
        ctx: &egui::Context,
        window: &Window,
        (view, path): (ViewId, &str),
        word: Option<Range<usize>>,
    ) {
        let (now, word) = (ctx.input(|i| i.time), word.filter(|w| !w.is_empty()));
        // A card that Describe Symbol opened gives way only to another word under the pointer.
        let moved = |t: &Target| {
            (t.view != view || Some(&t.range) != word.as_ref())
                && (t.described_at.is_none() || word.is_some())
        };
        if self.hover.target.as_ref().is_none_or(moved) {
            let path = path.to_string();
            self.hover.target = word.map(|range| Target {
                view,
                path,
                range,
                since: now,
                requested: false,
                described_at: None,
            });
        }
        let Some(target) = self.hover.target.as_mut().filter(|t| !t.requested) else { return };
        let wait = HOVER_WAIT - (now - target.since);
        if wait > 0.0 {
            return ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
        (target.requested, self.hover.shown) = (true, None);
        let start = target.range.start;
        if let Some((doc, server)) = self.served_mut(window, path) {
            server.hover(doc.path(), doc::position(doc.text(), start, server.utf16));
        }
    }

    /// Requests the hover of the word at the caret of `view` and keeps its card up until the selection changes.
    pub(crate) fn describe(&mut self, ctx: &egui::Context, window: &Window, view: ViewId) {
        let Some(tab) = window.tabs.tab_by_id(view) else { return };
        let Some(doc) = window.tabs.doc_of(tab) else { return };
        let selection = tab.views.text.selection;
        let range = caret_word(doc, selection.1);
        let (path, start) = (tab.path().to_string(), range.start);
        let since = ctx.input(|i| i.time);
        let target =
            Target { view, path, range, since, requested: true, described_at: Some(selection) };
        (self.hover.target, self.hover.shown) = (Some(target), None);
        if let Some((doc, server)) = self.served_mut(window, tab.path()) {
            server.hover(doc.path(), doc::position(doc.text(), start, server.utf16));
        }
    }

    /// The word whose card Describe Symbol keeps up in `view`, while the view's selection is `selection`.
    pub(crate) fn described(
        &self,
        view: ViewId,
        selection: (usize, usize),
    ) -> Option<Range<usize>> {
        let target = self.hover.target.as_ref()?;
        (target.view == view && target.described_at == Some(selection))
            .then(|| target.range.clone())
    }

    /// Closes the card that Describe Symbol keeps up.
    pub(crate) fn let_go(&mut self) {
        if self.hover.target.as_ref().is_some_and(|t| t.described_at.is_some()) {
            (self.hover.target, self.hover.shown) = (None, None);
        }
    }

    /// Whether the server of `path` answers a hover.
    pub(crate) fn offers_hover(&self, window: &Window, path: &str) -> bool {
        self.server_of(window, path).is_some_and(Server::hovers)
    }

    /// Stores `hover` as the hover of the word under the pointer in `path`.
    ///
    /// The head is colored in the language of its fence, or of the file where the fence names none.
    pub(super) fn hovered(
        &mut self,
        window: &Window,
        path: &str,
        range: Option<(Position, Position)>,
        hover: HoverParts,
    ) {
        let target = self.hover.target.as_ref().filter(|t| t.path == path);
        let (Some(target), Some(doc)) = (target, window.tabs.doc(path)) else { return };
        let char_at = |at| self.char_at(window, doc, at);
        let span = range.map_or_else(|| target.range.clone(), |(s, e)| char_at(s)..char_at(e));
        let (header, info) = hover.head.unwrap_or_default();
        let lang = match info.trim() {
            "" => doc.kind().and_then(Kind::lang),
            info => crate::filetype::FENCES.lang(info),
        };
        let body = match doc.kind() {
            Some(kind) => kind.docs(&hover.body),
            None => hover.body,
        };
        let documented =
            HoverDoc { header, lang, doc: body, foot: hover.foot, ..HoverDoc::default() };
        self.hover.shown = Some((target.view, doc.version(), span, Arc::new(documented)));
    }

    /// The word under the pointer in `view` whose hover the editor has requested and not yet received.
    pub(crate) fn hovering(&self, window: &Window, view: ViewId) -> Option<Range<usize>> {
        let target = self.hover.target.as_ref().filter(|t| t.view == view && t.requested)?;
        let has_hover = self.hover.shown.as_ref().is_some_and(|(v, ..)| *v == view);
        let hover_pending = self.server_of(window, &target.path).is_some_and(Server::hover_pending);
        (hover_pending && !has_hover).then(|| target.range.clone())
    }

    /// The word that the pointer has rested on in `view` long enough for its card.
    pub(crate) fn rested(&self, view: ViewId) -> Option<&Range<usize>> {
        let target = self.hover.target.as_ref().filter(|t| t.view == view && t.requested)?;
        Some(&target.range)
    }

    /// Finds where the hover in `view` of `doc` points and its documentation.
    pub(crate) fn hover_of(
        &self,
        view: ViewId,
        doc: &Doc,
    ) -> Option<(&Range<usize>, &Arc<HoverDoc>)> {
        let hover = self
            .hover
            .shown
            .as_ref()
            .filter(|(v, version, ..)| *v == view && *version == doc.version());
        hover.map(|(_, _, range, documented)| (range, documented))
    }
}

/// Finds the word at the char `caret` of `doc`.
pub(crate) fn caret_word(doc: &Doc, caret: usize) -> Range<usize> {
    super::rename::word(doc.text(), caret)
}
