//! The status line and its item of a language server.
//!
//! The item shows the server's name and state, or the newest task of a server at work. The popover offers what the state
//! allows, and names the server only where the item does not.

use crate::copyable::Offer;
use crate::popover::framed;
use crate::theme::{HINT, SMALL, Theme};
use crate::window_corner::{Corner, in_corner};
use crate::{glyph, layout, link, markup, spinner, text, theme};

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, FontId, Layout, Popup, PopupCloseBehavior, Rect, Response, Sense, Stroke, Ui,
    Vec2, pos2, vec2,
};

/// The width of the server's part of the status line where no sidebar stands over it.
pub const SERVER_ROOM: f32 = 240.0;

/// Draws the status line under a hairline.
///
/// Where `server` draws something, `left` starts under the left side of the editor at the x of `edge`, or past
/// [`SERVER_ROOM`] without a sidebar. Where `server` draws nothing, `left` starts at the line's own start.
///
/// The outermost control at each end follows that bottom corner of the window. The parts take `state`, so that
/// each may borrow the caller's state in turn.
pub fn line<T>(
    ui: &mut Ui,
    state: &mut T,
    edge: Option<f32>,
    right: impl FnOnce(&mut Ui, &mut T),
    server: impl FnOnce(&mut Ui, &mut T),
    left: impl FnOnce(&mut Ui, &mut T),
) {
    let (t, panel) = (theme(ui), ui.clip_rect());
    ui.painter().hline(panel.x_range(), panel.top() + 0.5, Stroke::new(1.0, t.line));
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(CORNER_ROOM);
        in_corner(ui, Corner::BottomRight, |ui| right(ui, state));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(CORNER_ROOM);
            in_corner(ui, Corner::BottomLeft, |ui| {
                let end = edge.unwrap_or(panel.left() + SERVER_ROOM);
                let mut room = ui.available_rect_before_wrap();
                room.max.x = end.clamp(room.min.x, room.max.x.max(room.min.x));
                let layout = Layout::left_to_right(Align::Center);
                let mut item = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout));
                server(&mut item, state);
                if item.min_rect().width() > 0.0 {
                    // An item's face reaches half a gap left of its content, and it is the face that meets the edge.
                    let start = end + (t.gap * 0.5).round();
                    ui.add_space((start - ui.cursor().left()).max(0.0));
                }
                left(ui, state);
            });
        });
    });
}

/// The extra inset of each end of the line beyond the panel's margin.
///
/// A window's corner cuts across the whole outer end of a control's face, which brings the curve nearer its content.
/// The face still reaches out to the corner, so only the content moves in.
const CORNER_ROOM: f32 = 1.0;

/// The state of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State<'a> {
    /// From the launch until the answer to `initialize`, or until a restart.
    Starting,
    Ready,
    /// At the work of its tasks.
    Working,
    /// Stopped, for the reason given where it failed.
    Stopped {
        why: Option<&'a str>,
    },
    /// Its program is not installed.
    Missing {
        program: &'a str,
        /// Whether its install runs now.
        installing: bool,
        /// The last line that the install printed.
        line: Option<&'a str>,
        /// The command or the address of a guide that installs it.
        install: Option<(&'a str, Offer<()>)>,
    },
}

/// A piece of work that a server reports as under way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Task<'a> {
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub percentage: Option<u8>,
    /// Whether the server takes a cancel of the task.
    pub cancellable: bool,
}

/// A server in the status line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Server<'a> {
    pub name: &'a str,
    /// The version that the server gives of itself.
    pub version: Option<&'a str>,
    pub state: State<'a>,
    /// The open tasks that show, the oldest first.
    pub tasks: &'a [Task<'a>],
    /// Whether the item shows only its dot or ring.
    pub collapsed: bool,
}

/// The request that a click in the popover of a server makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Cancel the task at this index of the server's tasks.
    Cancel(usize),
    Restart,
    Stop,
    OpenLog,
    Install,
    /// Pick another server in its place.
    Switch,
    Edit,
}

/// The width of a busy item's spinner.
const RING: f32 = 10.0;

/// Shows the item of `server` and its popover and gives what was picked.
///
/// The item leads with a dot in the color of its state, or with a ring while the server starts or works. The newest task
/// takes the place of the name. Its percentage fills the ring, and a line across the top of the server's part of the
/// status line. Words past the end of the room are cut, and run on in place under the pointer.
pub fn server(ui: &mut Ui, id_salt: &str, server: &Server) -> Option<Pick> {
    if let Some(percentage) = percentage(server) {
        let (left, top) = (ui.clip_rect().left(), ui.clip_rect().top());
        let done = (ui.max_rect().right() - left) * f32::from(percentage) / 100.0;
        // A line rather than a rect, so that the corner of the window shapes the item's face and not this.
        ui.painter().hline(left..=left + done, top + 1.0, Stroke::new(2.0, theme(ui).accent));
    }
    let response = ui.push_id(id_salt, |ui| server_item(ui, server)).inner;
    let t = theme(ui);
    // A popover of tasks is as wide as a bar of progress needs, and another as its head needs, between the two widths.
    let wide = (t.row * 14.5).round();
    let head = ui.painter().layout_job(head(&t, server)).size().x + t.gap * 4.0;
    let width = if server.tasks.is_empty() { head.clamp(t.row * 10.0, wide) } else { wide };
    // The copyable of an install never wraps, so the popover is as wide as its band.
    let width = match server.state {
        State::Missing { install: Some((text, offer)), .. } => {
            missing_width(ui, text, offer.keys())
        }
        _ => width,
    };
    opened(ui, &response, (width, 0.0), |_| true, |ui| popover(ui, server))
}

/// A row of a card that picks one choice, such as an indent or a context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardRow<'a> {
    pub name: &'a str,
    /// The words at the row's right end.
    pub detail: &'a str,
    /// Whether the choice is the one in use.
    pub current: bool,
    /// Whether the choice is gone.
    pub gone: bool,
}

/// Draws `row` of a card, and says whether it was clicked.
fn card_row(ui: &mut Ui, row: &CardRow) -> bool {
    let t = theme(ui);
    let (rect, response) = layout::allocate_row(ui, Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, t.radius, t.raised_hover());
    }
    let cell = t.cell();
    let check = layout::square(rect.left() + t.gap, rect.center().y, cell);
    if row.current {
        glyph::glyph(ui, check, crate::icon::CHECK, SMALL, t.accent);
    }
    let color = if row.gone { t.subtle } else { t.text };
    let mut format = TextFormat::simple(FontId::proportional(HINT), color);
    if row.gone {
        format.strikethrough = Stroke::new(1.0, t.subtle);
    }
    let mut name = LayoutJob::default();
    name.append(row.name, 0.0, format);
    let galley = ui.painter().layout_job(name);
    let at = text::left_center(check.right() + t.gap, rect.center().y, &galley);
    ui.painter().galley(at, galley, color);
    if !row.detail.is_empty() {
        let detail_color = if row.gone { t.subtle } else { t.muted };
        let right = pos2(rect.right() - t.gap, rect.center().y);
        let font = FontId::proportional(HINT);
        ui.painter().text(right, egui::Align2::RIGHT_CENTER, row.detail, font, detail_color);
    }
    response.clicked()
}

/// Shows what `add` draws in a card that a click on `response` opens.
///
/// The card closes on a pick that `closes` accepts.
fn opened<T>(
    ui: &Ui,
    response: &Response,
    (width, margin): (f32, f32),
    closes: impl FnOnce(&T) -> bool,
    add: impl FnOnce(&mut Ui) -> Option<T>,
) -> Option<T> {
    let frame = framed(&ui.ctx().global_style(), theme(ui).card_radius, margin);
    let popup = crate::button::placed(ui, Popup::menu(response), response)
        .width(width)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(frame);
    let card = popup.show(|ui| {
        ui.set_width(width - margin * 2.0);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let picked = add(ui);
        if picked.as_ref().is_some_and(closes) {
            ui.close();
        }
        picked
    });
    card?.inner
}

/// Picks the task that the item shows in place of the name.
fn newest<'a>(server: &Server<'a>) -> Option<&'a Task<'a>> {
    server.tasks.last().filter(|_| server.state == State::Working)
}

/// How much of the newest task of `server` is done.
fn percentage(server: &Server) -> Option<u8> {
    newest(server).and_then(|task| task.percentage).map(|percentage| percentage.min(100))
}

/// Lays out the words of the item of `server`.
fn words(t: &Theme, server: &Server) -> LayoutJob {
    let format = |color| TextFormat::simple(FontId::proportional(HINT), color);
    if let Some(task) = newest(server) {
        let message = task.message.map(|message| format!(" {message}")).unwrap_or_default();
        return LayoutJob::single_section(format!("{}{message}", task.title), format(t.muted));
    }
    let state = match server.state {
        State::Starting => " starting",
        State::Ready | State::Working => "",
        State::Stopped { .. } => " stopped",
        State::Missing { installing: true, .. } => " installing",
        State::Missing { .. } => " not installed",
    };
    let mut job = LayoutJob::single_section(server.name.to_string(), format(t.muted));
    job.append(state, 0.0, format(t.subtle));
    job
}

/// Whether `state` shows a ring rather than a dot.
fn busy(state: State) -> bool {
    matches!(state, State::Starting | State::Working | State::Missing { installing: true, .. })
}

/// Picks the color of the dot of `state`.
fn dot_color(t: &Theme, state: State) -> Color32 {
    match state {
        State::Stopped { .. } => t.danger,
        State::Missing { .. } => t.subtle,
        _ => t.success,
    }
}

/// Draws the item of `server`.
///
/// The item of a working server is as wide as its room, so that it does not change with each message.
fn server_item(ui: &mut Ui, server: &Server) -> Response {
    let t = theme(ui);
    let words = ui.painter().layout_job(words(&t, server));
    let lead = match busy(server.state) {
        true => Lead::Ring(percentage(server)),
        false => Lead::Dot(dot_color(&t, server.state)),
    };
    if server.collapsed {
        return item(ui, lead, Vec::new(), false);
    }
    item(ui, lead, vec![(words, 0.0)], newest(server).is_some())
}

/// The state of a session, such as a notebook's Python.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    /// Starting or running, which shows a ring.
    Busy,
    Ready,
    /// Ended without a fault.
    Ended,
    /// Ended with a fault.
    Failed,
}

/// Shows the item of a session as the item of a server is shown, and gives its response.
///
/// The words are muted before and after `name`, which is set in semibold. A `collapsed` item shows only its mark.
pub fn session(
    ui: &mut Ui,
    (before, name, after): (&str, &str, &str),
    state: SessionState,
    collapsed: bool,
) -> Response {
    let t = theme(ui);
    let muted = if state == SessionState::Failed { t.danger } else { t.muted };
    let mut job = LayoutJob::default();
    let font = |family| FontId::new(HINT, family);
    for (text, family, color) in [
        (before, egui::FontFamily::Proportional, muted),
        (name, theme::semibold(), t.text),
        (after, egui::FontFamily::Proportional, muted),
    ] {
        job.append(text, 0.0, TextFormat::simple(font(family), color));
    }
    let words = ui.painter().layout_job(job);
    let lead = match state {
        SessionState::Busy => Lead::Ring(None),
        SessionState::Ready => Lead::Dot(t.success),
        SessionState::Ended => Lead::Dot(t.subtle),
        SessionState::Failed => Lead::Dot(t.danger),
    };
    let parts = if collapsed { Vec::new() } else { vec![(words, 0.0)] };
    item(ui, lead, parts, false)
}

/// The mark that leads an [`item`] of the status line, in a cell as wide as a ring.
pub(crate) enum Lead<'a> {
    Glyph(&'a str, Color32),
    /// A ring that turns and fills as far as the percentage where one is known.
    Ring(Option<u8>),
    Dot(Color32),
    /// No mark and no cell, for an item that belongs to the item before it.
    Nothing,
}

/// Draws an item of the status line and gives its response.
///
/// The item is as wide as its parts, or the room left where it `fills`. Its face reaches half a gap past its parts,
/// so that they stand where text without a face would. The face shows under the pointer and while its popup is open.
/// Parts cut at the item's end run on in place under the pointer.
pub(crate) fn item(
    ui: &mut Ui,
    lead: Lead,
    parts: Vec<(std::sync::Arc<egui::Galley>, f32)>,
    fills: bool,
) -> Response {
    let t = theme(ui);
    let pad = (t.gap * 0.5).round();
    ui.add_space(-pad);
    let room = (ui.available_width() - t.gap).max(0.0);
    let words: f32 = parts.iter().map(|(galley, before)| before + galley.size().x).sum();
    let cell_width = if matches!(lead, Lead::Nothing) { 0.0 } else { RING + pad };
    let width = if fills { room } else { (cell_width + words + pad * 2.0).min(room) };
    let (rect, response) = ui.allocate_exact_size(vec2(width, t.cell()), Sense::click());
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
    if response.hovered() || open {
        ui.painter().rect_filled(rect, t.radius, t.raised_hover());
    }
    let mid = rect.center().y;
    // The lead stands in a cell as wide as the ring, so that the words stay in place as one mark takes another's.
    let cell = layout::square(rect.left() + pad, mid, RING);
    match lead {
        Lead::Glyph(glyph, color) => _ = glyph::glyph(ui, cell, glyph, HINT, color),
        Lead::Ring(percentage) => spinner::ring(ui, cell, t.accent, percentage),
        Lead::Dot(color) => _ = ui.painter().circle_filled(cell.center(), 3.0, color),
        Lead::Nothing => {}
    }
    let mut x = rect.left() + pad + cell_width;
    for (k, (galley, before)) in parts.into_iter().enumerate() {
        x += before;
        let (at, width) = (text::left_center(x, mid, &galley), galley.size().x);
        let row = (rect, rect.right() - pad);
        let line = (at, galley, t.muted);
        text::run_on(ui, response.id.with(k), response.hovered(), line, row, t.raised_hover());
        x += width;
    }
    ui.add_space(-pad);
    response.on_hover_cursor(theme::key_cursor())
}

/// Paints a track across `bar` in `line` and fills it from its left in `accent` as far as `percentage` says.
fn progress(ui: &Ui, bar: Rect, percentage: u8) {
    let t = theme(ui);
    ui.painter().rect_filled(bar, 2.0, t.line);
    let done = bar.with_max_x(bar.left() + bar.width() * f32::from(percentage.min(100)) / 100.0);
    ui.painter().rect_filled(done, 2.0, t.accent);
}

/// Returns a word for `server`'s state in the head of its popover.
fn head_word(server: &Server) -> &'static str {
    match server.state {
        State::Starting => "starting",
        State::Ready => "ready",
        State::Working => "working",
        State::Stopped { .. } => "stopped",
        State::Missing { installing: true, .. } => "installing",
        State::Missing { .. } => "not installed",
    }
}

/// Lays out the head of `server`'s popover.
///
/// The name comes first while a task has its place in the item, or while the item is collapsed. A missing server's head names the program not found.
fn head(t: &Theme, server: &Server) -> LayoutJob {
    let mut job = LayoutJob::default();
    if server.collapsed || newest(server).is_some() {
        let name = format!("{} ", server.name);
        job.append(&name, 0.0, TextFormat::simple(FontId::proportional(HINT), t.text));
    }
    if let Some(version) = server.version {
        job.append(version, 0.0, TextFormat::simple(FontId::monospace(HINT), t.text));
        job.append(" · ", 0.0, TextFormat::simple(FontId::proportional(HINT), t.muted));
    }
    let font = FontId::proportional(HINT);
    match server.state {
        State::Missing { program, installing: false, .. } => {
            job = markup::message(&format!("No `{program}` found on path"), font, t.muted, t);
        }
        _ => job.append(head_word(server), 0.0, TextFormat::simple(font, t.muted)),
    }
    job
}

/// Draws the popover of `server` and gives what was picked in it.
///
/// - Its head reads the server's version and state.
/// - Its body lists the open tasks, or says why the server stopped.
/// - Its foot has the links that the state offers.
///
/// A missing server that can be installed has only [`missing`] instead.
fn popover(ui: &mut Ui, server: &Server) -> Option<Pick> {
    if let State::Missing { line, install: Some(install), .. } = server.state {
        return missing(ui, line, install);
    }
    let t = theme(ui);
    let Vec2 { x: across, y: down } = word_padding(&t);
    let mut picked = None;
    let job = head(&t, server);
    inset(ui, (across, down, down), |ui| _ = ui.add(egui::Label::new(job).wrap()));
    let body = match server.state {
        State::Working => !server.tasks.is_empty(),
        State::Stopped { why } => why.is_some(),
        State::Missing { line, .. } => line.is_some(),
        _ => false,
    };
    if body {
        inset(ui, (across, 0.0, down), |ui| match server.state {
            State::Stopped { why: Some(why) } => muted(ui, why, FontId::proportional(HINT)),
            State::Missing { line: Some(line), .. } => muted(ui, line, FontId::monospace(SMALL)),
            _ => {
                for (at, task) in server.tasks.iter().enumerate() {
                    if at > 0 {
                        ui.add_space(t.gap);
                    }
                    if self::task(ui, task) {
                        picked = Some(Pick::Cancel(at));
                    }
                }
            }
        });
    }
    let mut links: Vec<(&str, Pick)> = match server.state {
        State::Missing { .. } => vec![("Edit…", Pick::Edit)],
        State::Stopped { .. } => vec![("Restart", Pick::Restart), ("Open log", Pick::OpenLog)],
        _ => vec![("Restart", Pick::Restart), ("Stop", Pick::Stop), ("Open log", Pick::OpenLog)],
    };
    links.push(("Switch…", Pick::Switch));
    foot(ui, |ui| {
        for &(text, pick) in &links {
            if link::action_link(ui, text).clicked() {
                picked = Some(pick);
            }
        }
    });
    picked
}

/// Measures the padding of a card's words.
///
/// They start where a menu row's words do, inside the menu's inset and the row's padding.
fn word_padding(t: &Theme) -> Vec2 {
    crate::button::row_padding(t) + Vec2::splat((t.gap * 0.5).round())
}

/// Draws a rule and the row of links that `add` draws under it.
fn foot(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let t = theme(ui);
    let Vec2 { x: across, y: down } = word_padding(&t);
    rule(ui, &t);
    inset(ui, (across, down, down), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = (t.gap * 7.0 / 3.0).round();
            add(ui);
        });
    });
}

/// Measures the margin of a flush band.
///
/// A key's glyph is centered in a cell a row tall, so the band's right and its height give back the cell's room.
fn band_margin(t: &Theme) -> egui::Margin {
    let room = crate::copyable::key_room(t);
    let across = word_padding(t).x;
    let down = (across - room).max(0.0);
    egui::Margin { left: across as i8, right: down as i8, top: down as i8, bottom: down as i8 }
}

/// Measures the width of a missing server's popover.
fn missing_width(ui: &Ui, text: &str, keys: usize) -> f32 {
    crate::copyable::copyable_width_in(ui, text, keys, band_margin(&theme(ui))).ceil()
}

/// Draws the popover of a missing server.
fn missing(ui: &mut Ui, line: Option<&str>, (text, offer): (&str, Offer<()>)) -> Option<Pick> {
    let t = theme(ui);
    // The band lies inside the popover's stroke, so its corners round one point less.
    let r = t.card_radius.saturating_sub(1);
    let mut radius = egui::CornerRadius::same(r);
    if let Some(line) = line {
        let down = (crate::button::row_padding(&t).y + t.gap * 0.5).round();
        inset(ui, (word_padding(&t).x, down, down), |ui| muted(ui, line, FontId::monospace(SMALL)));
        rule(ui, &t);
        (radius.nw, radius.ne) = (0, 0);
    }
    ui.scope(|ui| {
        ui.set_width(ui.available_width());
        crate::copyable::copyable_in(ui, text, offer, radius, band_margin(&t), true)
    })
    .inner
    .map(|()| Pick::Install)
}

/// Draws `task` and tells whether Cancel was clicked.
///
/// The percentage stands at the right of the title, and Cancel at the right of the message. A task without a
/// percentage has neither the figure nor the bar, and its Cancel stands at the right of the title.
fn task(ui: &mut Ui, task: &Task) -> bool {
    let t = theme(ui);
    let mut cancelled = false;
    let mut cancel = |ui: &mut Ui| cancelled |= link::action_link(ui, "Cancel").clicked();
    let width = ui.available_width();
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::left_to_right(Align::Center), |ui| {
        ui.label(egui::RichText::new(task.title).size(HINT).color(t.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match task.percentage {
            Some(percentage) => _ = text::hint(ui, &format!("{percentage}%")),
            None if task.cancellable => cancel(ui),
            None => {}
        });
    });
    if let Some(percentage) = task.percentage {
        ui.add_space(t.gap * 0.5);
        let (bar, _) = ui.allocate_exact_size(vec2(width, 3.0), Sense::hover());
        progress(ui, bar, percentage);
        ui.add_space(t.gap * 0.5);
    }
    if task.message.is_none() && !(task.cancellable && task.percentage.is_some()) {
        return cancelled;
    }
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::left_to_right(Align::Center), |ui| {
        if let Some(message) = task.message {
            ui.label(egui::RichText::new(message).font(FontId::monospace(SMALL)).color(t.muted));
        }
        if task.cancellable && task.percentage.is_some() {
            ui.with_layout(Layout::right_to_left(Align::Center), cancel);
        }
    });
    cancelled
}

/// Draws a rule across the popover at the cursor, above its foot.
fn rule(ui: &Ui, t: &Theme) {
    let x = ui.max_rect().x_range();
    ui.painter().hline(x, ui.cursor().top(), Stroke::new(1.0, t.line));
}

/// Draws a hairline in a gap of its own, out to the edges of a card whose margin is half a gap.
fn divider(ui: &mut Ui) {
    let t = theme(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), t.gap + 1.0), Sense::hover());
    let x = rect.x_range().expand(t.gap * 0.5);
    ui.painter().hline(x, rect.center().y.round() + 0.5, Stroke::new(1.0, t.line));
}

/// Draws `text` muted in `font`, wrapping at the popover's edge.
fn muted(ui: &mut Ui, text: &str, font: FontId) {
    let color = theme(ui).muted;
    ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).wrap());
}

/// Draws `add` set in by `across` at each side, `top` from above and `bottom` from below.
fn inset(ui: &mut Ui, (across, top, bottom): (f32, f32, f32), add: impl FnOnce(&mut Ui)) {
    let margin = egui::Margin {
        left: across as i8,
        right: across as i8,
        top: top as i8,
        bottom: bottom as i8,
    };
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // A menu's layout justifies, which would spread the words of a wrapped line.
        ui.with_layout(Layout::top_down(Align::Min), add)
    });
}

pub mod context;
pub mod git;
pub mod indent;

#[cfg(test)]
mod tests;
