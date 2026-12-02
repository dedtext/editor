//! Linked scrolling keeps a text's code and its render on the same top line.
//!
//! The input picks the view that leads, and only the leader's top line is sent across. The window draws the leader's
//! pane first and the follower's pane after [`LinkedScrolls::send`], so the two never differ by a frame.

use egui::{Rect, Ui};

use crate::document::Doc;
use crate::focus::ViewId;
use crate::views::{Aim, Scroll, Spot};
use crate::window::{Tab, Window};

/// The views of one text whose scrolls move together.
#[derive(Default)]
pub(crate) struct LinkedScrolls {
    link: Option<Link>,
}

/// The code and the rendered view of one text in the two panes.
struct Link {
    code: ViewId,
    render: ViewId,
    leader: ViewId,
    /// The leader's top and ends as last sent.
    sent: Option<Aim>,
}

impl LinkedScrolls {
    /// Picks the view that leads from this frame's input over `panes`.
    ///
    /// The wheel or a drag leads from the pane under the pointer, and the keys from the focused pane. Without such
    /// input the last leader keeps the lead. The code leads the first frame of a new link whatever the input is.
    pub(crate) fn lead(&mut self, ui: &Ui, window: &Window, panes: &[Rect]) -> Option<usize> {
        let Some((code, render)) = linked(window) else {
            self.link = None;
            return None;
        };
        if self.link.as_ref().is_none_or(|link| (link.code, link.render) != (code, render)) {
            self.link = Some(Link { code, render, leader: code, sent: None });
            return window.tabs.pane_of(code);
        }
        let link = self.link.as_mut()?;
        let (wheel, drag, keys, pointer) = ui.input(|i| {
            let turned = i.events.iter().any(|e| matches!(e, egui::Event::MouseWheel { .. }));
            let wheel = turned || i.smooth_scroll_delta != egui::Vec2::ZERO;
            let keys = i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }));
            (wheel, i.pointer.primary_down(), keys, i.pointer.hover_pos())
        });
        let under = pointer.and_then(|p| panes.iter().position(|pane| pane.contains(p)));
        let pane = if wheel || drag { under } else { keys.then(|| window.tabs.focused()) };
        let views = [code, render];
        let led =
            pane.and_then(|pane| views.into_iter().find(|&v| window.tabs.pane_of(v) == Some(pane)));
        if let Some(view) = led.filter(|&view| view != link.leader) {
            // A new leader starts from where it stands.
            (link.leader, link.sent) = (view, scroll(window, view).and_then(Scroll::aim));
        }
        window.tabs.pane_of(link.leader)
    }

    /// Sends the leader's top to the follower.
    pub(crate) fn send(&mut self, window: &mut Window) {
        let Some(link) = self.link.as_mut() else { return };
        let follower = if link.leader == link.code { link.render } else { link.code };
        let Some(now) = scroll(window, link.leader).and_then(Scroll::aim) else { return };
        if link.sent == Some(now) {
            return;
        }
        link.sent = Some(now);
        // A rendered view that does not know its lines, such as a TeX paper, takes the code's line as a part of the way.
        let lines = window.tabs.doc_in(link.code).map_or(1, |doc| doc.text().len_lines()).max(1);
        let spot = match (now.spot, scroll(window, follower).and_then(|s| s.at)) {
            (Spot::Line(line), Some(Spot::Part(_))) => Spot::Part(line / lines as f32),
            (spot, _) => spot,
        };
        if let Some(tab) = window.tabs.tab_mut(follower) {
            tab.views.scroll.target = Some(Aim { spot, ..now });
        }
    }
}

fn scroll(window: &Window, view: ViewId) -> Option<&Scroll> {
    window.tabs.tab_by_id(view).map(|tab| &tab.views.scroll)
}

/// Finds the code and the rendered view of one text that the two panes show.
fn linked(window: &Window) -> Option<(ViewId, ViewId)> {
    let tabs = &window.tabs;
    let [left, right] = [0, 1].map(|at| tabs.panes().get(at).and_then(|pane| pane.active_tab()));
    let (left, right) = (left?, right?);
    let doc = left.doc_id().filter(|&doc| right.doc_id() == Some(doc))?;
    let doc = tabs.documents.get(doc)?;
    match (codes(left, doc), renders(right, doc), renders(left, doc), codes(right, doc)) {
        (true, true, ..) => Some((left.id(), right.id())),
        (_, _, true, true) => Some((right.id(), left.id())),
        _ => None,
    }
}

/// Whether `tab` shows `doc` in a rendered view with its own scroll.
fn renders(tab: &Tab, doc: &Doc) -> bool {
    tab.views.text.shows(doc, tab.preview).is_some_and(|preview| preview.build.is_some())
}

/// Whether `tab` shows the code of `doc`.
fn codes(tab: &Tab, doc: &Doc) -> bool {
    tab.views.text.shows(doc, tab.preview).is_none()
}

#[cfg(test)]
mod tests;
