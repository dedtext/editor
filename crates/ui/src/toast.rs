//! The toasts stacked at the window's foot.
//!
//! An outcome fades once it has been shown for [`LINGER_SECONDS`] seconds, counted again from when the pointer
//! leaves the toast. A failure stays until closed, and an offer of an action stays until taken or closed.
//! A wait stays until taken back or closed.

use crate::copyable::Offer;
use crate::icon;
use crate::markup::{BacktickLabel, coded, message};
use crate::theme::{BODY, HINT, Theme, semibold, theme};
use egui::{Align, Align2, FontId, Id, Layout, Margin, Order, ScrollArea, Sense, Ui, Vec2};

/// The time in seconds that an outcome is shown while the pointer is not over it.
const LINGER_SECONDS: f64 = 5.0;

/// The time in seconds that an outcome takes to fade out at the end of [`LINGER_SECONDS`].
const FADE: f64 = 0.3;

/// The most times its usual width that a message is given to stay on one line.
const STRETCH: f32 = 1.25;

/// The most toasts shown at once.
const STACKED: usize = 3;

/// A key of a toast that was pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastKey {
    /// The id of a link offered by [`Toasts::push_actions`].
    Action(String),
    /// The run key of a command offered by [`Toasts::push_copyable`].
    Run(String),
}

/// An action that a toast offers as a link under its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// The words of its link.
    pub label: String,
    /// The id that [`Toasts::show`] gives back as [`ToastKey::Action`] when its link is clicked.
    pub id: String,
}

/// The toasts of a window, oldest first.
#[derive(Debug, Default)]
pub struct Toasts {
    toasts: Vec<Toast>,
    /// The number of toasts ever said.
    count: u64,
}

#[derive(Debug)]
struct Toast {
    /// An outcome as `Ok`, a failure as `Err`.
    message: Result<String, String>,
    /// A command or an address under the message, shown as [`crate::copyable()`] with what it offers.
    copyable: Option<(String, Offer<()>)>,
    /// The links under the message.
    actions: Vec<Action>,
    /// Whether an outcome is a warning.
    warning: bool,
    /// Whether an outcome stays until it is taken back.
    lasts: bool,
    key: u64,
    /// The time that an outcome's [`LINGER_SECONDS`] counts from once the toast is drawn.
    since: Option<f64>,
}

impl Toasts {
    /// Shows `message` newest, an outcome as `Ok` and a failure as `Err`, taking back the same toast shown before.
    pub fn push(&mut self, message: Result<String, String>) {
        self.push_copyable(message, None);
    }

    /// Shows `message` as [`Toasts::push`] does, over `copyable`.
    pub fn push_copyable(
        &mut self,
        message: Result<String, String>,
        copyable: Option<(&str, Offer<()>)>,
    ) {
        self.add(message, copyable.map(|(text, offer)| (text.to_owned(), offer)), Vec::new());
    }

    /// Takes back each toast over the command `text`, such as one that offers to run the command once the command runs.
    pub fn take_back_copyable(&mut self, text: &str) {
        self.toasts
            .retain(|toast| toast.copyable.as_ref().is_none_or(|(copyable, _)| copyable != text));
    }

    /// Offers `actions` as links under `message`.
    pub fn push_actions(&mut self, message: String, actions: Vec<Action>) {
        self.add(Ok(message), None, actions);
    }

    /// Offers `actions` under `message` as a warning.
    pub fn push_warning(&mut self, message: String, actions: Vec<Action>) {
        self.add(Ok(message), None, actions);
        if let Some(toast) = self.toasts.last_mut() {
            toast.warning = true;
        }
    }

    /// Offers `actions` under the failure `message`, such as a link to the file that is at fault.
    pub fn push_failure(&mut self, message: String, actions: Vec<Action>) {
        self.add(Err(message), None, actions);
    }

    /// Takes back each toast that offers the action `id`, such as one whose offer no longer stands.
    pub fn take_back_action(&mut self, id: &str) {
        self.toasts.retain(|toast| toast.actions.iter().all(|action| action.id != id));
    }

    /// Whether a toast that offers the action `id` is shown.
    pub fn has_action(&self, id: &str) -> bool {
        self.toasts.iter().any(|toast| toast.actions.iter().any(|action| action.id == id))
    }

    /// Whether the outcome or the failure `message` is shown.
    pub fn has_message(&self, message: &str) -> bool {
        self.toasts.iter().any(|toast| {
            let (Ok(text) | Err(text)) = &toast.message;
            text == message
        })
    }

    /// Takes back each toast that offers an action whose id `stale` picks, such as an offer about a file that is settled.
    pub fn take_back_actions(&mut self, stale: impl Fn(&str) -> bool) {
        self.toasts.retain(|toast| !toast.actions.iter().any(|action| stale(&action.id)));
    }

    fn add(
        &mut self,
        message: Result<String, String>,
        copyable: Option<(String, Offer<()>)>,
        actions: Vec<Action>,
    ) {
        self.take_back(|toast| *toast == message);
        self.count += 1;
        self.toasts.push(Toast {
            message,
            copyable,
            actions,
            warning: false,
            lasts: false,
            key: self.count,
            since: None,
        });
        if self.toasts.len() > STACKED {
            // An offer gives way only to other offers, because nothing says it again.
            let older = &self.toasts[..STACKED];
            let oldest = older.iter().position(|toast| toast.actions.is_empty()).unwrap_or(0);
            self.toasts.remove(oldest);
        }
    }

    /// Shows `message` until [`Toasts::take_back_message`], such as for a wait whose end is not known.
    pub fn push_lasting(&mut self, message: &str) {
        self.push(Ok(message.to_owned()));
        if let Some(toast) = self.toasts.last_mut() {
            toast.lasts = true;
        }
    }

    /// Takes back the outcome or the failure `message`.
    pub fn take_back_message(&mut self, message: &str) {
        self.take_back(|toast| {
            let (Ok(text) | Err(text)) = toast;
            text == message
        });
    }

    /// Takes back each toast whose message `which` picks, such as a failure that has since ended.
    fn take_back(&mut self, which: impl Fn(&Result<String, String>) -> bool) {
        self.toasts.retain(|toast| !which(&toast.message));
    }

    /// The newest toast shown, an outcome as `Ok` and a failure as `Err`.
    #[cfg(test)]
    pub(crate) fn last(&self) -> Option<Result<&str, &str>> {
        let message = &self.toasts.last()?.message;
        Some(message.as_ref().map(String::as_str).map_err(String::as_str))
    }

    /// Draws the toasts `foot` above the bottom right and closes one whose key is pressed.
    pub fn show(&mut self, ui: &Ui, foot: f32) -> Option<ToastKey> {
        let t = theme(ui);
        let room = ui.ctx().content_rect().width();
        self.stack(ui, Vec2::new(-t.gap * 2.0, -(foot + t.gap * 2.0)), room)
    }

    /// Draws the toasts in a borderless window of their own.
    ///
    /// A native view in the window, such as a webview, covers whatever egui draws there but not another window.
    /// The toasts stay in the window where the platform does not say where the window is, as on Wayland.
    pub fn show_above(&mut self, ui: &Ui, foot: f32) -> Option<ToastKey> {
        if self.toasts.is_empty() {
            return None;
        }
        let t = theme(ui);
        let window = ui.ctx().content_rect();
        // The stack's corner sits where it would in the window.
        let corner = window.max - Vec2::new(t.gap * 2.0, foot + t.gap * 2.0);
        let overlay = crate::overlay::Overlay {
            id: Id::unique("toasts above"),
            area: Id::unique("toasts"),
            corner,
            pivot: Align2::RIGHT_BOTTOM,
            focus: false,
        };
        let room = window.width();
        let shown = crate::overlay::show(ui, overlay, |ui, corner| {
            let offset = corner - ui.ctx().content_rect().right_bottom();
            self.stack(ui, offset, room)
        });
        let Some(pressed) = shown else { return self.show(ui, foot) };
        // A click on a toast gives the keys back to the window, which the toast's own window took.
        if pressed.is_some() {
            crate::overlay::give_back_keys(ui.ctx());
        }
        pressed
    }

    /// Draws the stack at `offset` from the bottom right of the viewport of `ui`.
    fn stack(&mut self, ui: &Ui, offset: Vec2, room: f32) -> Option<ToastKey> {
        if self.toasts.is_empty() {
            return None;
        }
        let (t, ctx) = (theme(ui), ui.ctx());
        let now = ctx.input(|i| i.time);
        let style = ctx.global_style();
        // A command under a message is never wrapped where the window has room for it, so the stack widens to it.
        let words = (self.toasts.iter().filter_map(|toast| toast.copyable.as_ref()))
            .map(|(text, offer)| crate::copyable::copyable_width(ui, text, offer.keys()));
        // The glyph, the close key and the gaps around a card's words.
        let chrome = HINT + t.row + t.gap * 4.0 + 1.0;
        let room = room - t.gap * 4.0;
        // A message that would still wrap in a wider card leaves the card at its usual width.
        let widest = ((t.card_width() - chrome) * STRETCH).min(room - chrome);
        let lines = (self.toasts.iter())
            .map(|toast| toast.headline_width(ui, &t))
            .filter(|line| *line <= widest);
        let card = words.chain(lines).map(|w| w + chrome).fold(t.card_width(), f32::max);
        let width = card.min(room).max(t.row);
        let (mut closed, mut pressed) = (Vec::new(), None);
        egui::Area::new(Id::unique("toasts"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, offset)
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = t.gap;
                for toast in &mut self.toasts {
                    let age = toast.since.map_or(0.0, |since| now - since);
                    if toast.fades() {
                        ui.set_opacity(((LINGER_SECONDS - age) / FADE).clamp(0.0, 1.0) as f32);
                    }
                    // A gap down and a popover's inset across, the close key's own inset standing for the right one.
                    let (across, down) = ((t.gap * 1.5) as i8, t.gap as i8);
                    let margin =
                        Margin { left: across, right: across - down, top: down, bottom: down };
                    let frame =
                        crate::popover::framed(&style, t.card_radius, 0.0).inner_margin(margin);
                    let drawn = frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = t.gap;
                            let (glyph, tone, text, color) = match &toast.message {
                                Ok(text) if toast.warning => (icon::WARNING, t.warn, text, t.text),
                                Ok(text) if toast.lasts => (icon::HOURGLASS, t.muted, text, t.text),
                                Ok(text) => (icon::CHECK_CIRCLE, t.accent, text, t.text),
                                Err(text) => (icon::X_CIRCLE, t.danger, text, t.text),
                            };
                            // The glyph, the words' first line and the close key share a row's middle.
                            let (cell, _) =
                                ui.allocate_exact_size(Vec2::new(HINT, t.row), Sense::hover());
                            crate::glyph::glyph(ui, cell, glyph, HINT, tone);
                            let font = FontId::proportional(BODY);
                            let line = ui.fonts_mut(|fonts| fonts.row_height(&font));
                            let words = Vec2::new(ui.available_width() - t.row - t.gap, 0.0);
                            let down = Layout::top_down(Align::Min);
                            ui.allocate_ui_with_layout(words, down, |ui| {
                                ui.set_min_width(words.x);
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add_space(((t.row - line) / 2.0).max(0.0));
                                // A failure may run to many lines, such as a library's every import.
                                ScrollArea::vertical()
                                    .id_salt(toast.key)
                                    .max_height(t.row * 6.0)
                                    .show(ui, |ui| match text.split_once('\n') {
                                        // A toast of more than one line is a title on one line over its muted detail.
                                        Some((title, detail)) => {
                                            let semibold = FontId::new(BODY, semibold());
                                            let job = message(title, semibold, color, &t);
                                            ui.add(egui::Label::new(job).selectable(false).wrap());
                                            ui.add_space(t.gap * 0.5);
                                            ui.add(
                                                BacktickLabel::new(detail, font, t.muted).wrap(),
                                            );
                                        }
                                        None => {
                                            _ = ui.add(BacktickLabel::new(text, font, color).wrap())
                                        }
                                    });
                                if let Some((text, offer)) = &toast.copyable {
                                    ui.add_space(t.gap * 0.5);
                                    if crate::copyable(ui, text, *offer).is_some() {
                                        pressed = Some(ToastKey::Run(text.clone()));
                                        closed.push(toast.key);
                                    }
                                }
                                if let Some(id) = links(ui, &toast.actions) {
                                    pressed = Some(ToastKey::Action(id));
                                    closed.push(toast.key);
                                }
                                ui.add_space(((t.row - line) / 2.0).max(0.0));
                            });
                            if crate::button::bare(ui, icon::X, "Close").clicked() {
                                closed.push(toast.key);
                            }
                        });
                    });
                    ui.set_opacity(1.0);
                    if toast.fades() {
                        let hovered = ui.rect_contains_pointer(drawn.response.rect);
                        if hovered || toast.since.is_none() {
                            toast.since = Some(now);
                        }
                    }
                }
            });
        self.toasts.retain(|toast| {
            let fresh =
                !toast.fades() || toast.since.is_none_or(|since| now - since < LINGER_SECONDS);
            fresh && !closed.contains(&toast.key)
        });
        // The next frame is asked for when the next outcome starts to fade, and every frame while it does.
        let fading = self.toasts.iter().filter(|toast| toast.fades()).filter_map(|t| t.since);
        if let Some(since) = fading.min_by(f64::total_cmp) {
            let wait = (LINGER_SECONDS - FADE - (now - since)).max(0.0);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        pressed
    }
}

impl Toast {
    /// Whether the toast fades after [`LINGER_SECONDS`].
    fn fades(&self) -> bool {
        self.message.is_ok() && self.actions.is_empty() && !self.lasts
    }

    /// Measures the message on one line, or only its title where a detail follows.
    fn headline_width(&self, ui: &Ui, t: &Theme) -> f32 {
        let (Ok(text) | Err(text)) = &self.message;
        let (headline, font) = match text.split_once('\n') {
            Some((title, _)) => (title, FontId::new(BODY, semibold())),
            None => (text.as_str(), FontId::proportional(BODY)),
        };
        let job = coded(headline, font, t.text);
        ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x.ceil()
    }
}

/// Draws `actions` as links under a toast's message and gives the clicked one's id.
///
/// They lie on one line where all of them fit, two gaps apart, and otherwise
/// each on a line of its own.
fn links(ui: &mut Ui, actions: &[Action]) -> Option<String> {
    if actions.is_empty() {
        return None;
    }
    let t = theme(ui);
    ui.add_space(t.gap * 0.5);
    let widths = actions.iter().map(|action| crate::link::link_width(ui, &action.label));
    let across = widths.sum::<f32>() + t.gap * 2.0 * (actions.len() - 1) as f32;
    let mut clicked = None;
    let mut draw = |ui: &mut Ui| {
        for action in actions {
            if crate::link(ui, &action.label).clicked() {
                clicked = Some(action.id.clone());
            }
        }
    };
    if across <= ui.available_width() {
        // A link with code in it is taller, so each link sits as low as the row needs for one baseline across them.
        let baselines: Vec<f32> =
            actions.iter().map(|action| crate::link::link_baseline(ui, &action.label)).collect();
        let lowest = baselines.iter().copied().fold(0.0, f32::max);
        ui.scope(|ui| {
            // A row of links is as high as a link, because egui's own row is as high as a key and pads the links.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = t.gap * 2.0;
                for (action, baseline) in actions.iter().zip(baselines) {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add_space(lowest - baseline);
                        if crate::link(ui, &action.label).clicked() {
                            clicked = Some(action.id.clone());
                        }
                    });
                }
            });
        });
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = t.gap * 0.5;
            draw(ui);
        });
    }
    clicked
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Event};

    use crate::fixtures::{WINDOW, drawn_theme};
    use crate::testing::{Screen, Screenshot};
    use crate::*;

    fn actions(labels: &[&str]) -> Vec<Action> {
        labels.iter().map(|label| Action { label: (*label).into(), id: (*label).into() }).collect()
    }

    #[test]
    fn a_toasts_links_lie_on_one_line_two_gaps_apart_where_they_all_fit() {
        let mut toasts = Toasts::default();
        toasts.push_actions("Remote".into(), actions(&["Trust", "Hide"]));
        let (screen, shot) = appeared(&mut toasts);
        let (trust, hide) = (shot.find("Trust").rect, shot.find("Hide").rect);
        assert_eq!(trust.top(), hide.top());
        let gap = drawn_theme(&screen.ctx).gap;
        assert!((hide.left() - trust.right() - gap * 2.0).abs() < 1.0, "{trust:?} {hide:?}");
    }

    #[test]
    fn a_toasts_links_lie_one_per_line_where_they_do_not_all_fit_on_one() {
        let mut toasts = Toasts::default();
        let long =
            ["Trust every remote asset of this file", "Trust every one of the folder", "Hide"];
        toasts.push_actions("Remote".into(), actions(&long));
        let (_, shot) = appeared(&mut toasts);
        let tops: Vec<f32> = long.iter().map(|label| shot.find(label).rect.top()).collect();
        assert!(tops.windows(2).all(|pair| pair[1] > pair[0]), "{tops:?}");
        let lefts: Vec<f32> = long.iter().map(|label| shot.find(label).rect.left()).collect();
        assert!(lefts.windows(2).all(|pair| pair[0] == pair[1]), "{lefts:?}");
    }

    #[test]
    fn a_link_with_code_in_it_shares_one_baseline_with_the_plain_links_beside_it() {
        let mut toasts = Toasts::default();
        toasts
            .push_actions("Remote".into(), actions(&["Allow file", "Allow `site/`", "Don't ask"]));
        let (_, shot) = appeared(&mut toasts);
        let baseline = |text: &str| {
            let shape = shot.text_shape(text);
            let row = &shape.galley.rows[0];
            shape.pos.y + row.pos.y + row.glyphs[0].pos.y
        };
        let plain = baseline("Allow file");
        assert!((baseline("Allow `site/`") - plain).abs() < 0.5, "{plain}");
        assert!((baseline("Don't ask") - plain).abs() < 0.5, "{plain}");
    }

    #[test]
    fn a_links_backticks_are_subtle_and_its_folder_is_in_the_links_color() {
        let mut toasts = Toasts::default();
        toasts.push_actions("Remote".into(), actions(&["Trust `site/`"]));
        let (screen, shot) = appeared(&mut toasts);
        let t = drawn_theme(&screen.ctx);
        let link = shot.text_shape("Trust `site/`");
        let color = |part: &str| {
            let mut sections = testing::sections(&link.galley.job);
            let color = sections.find(|(text, _)| *text == part).unwrap().1.color;
            if color == Color32::PLACEHOLDER { link.fallback_color } else { color }
        };
        // The toast fades in, so its link is in the accent at the toast's opacity.
        assert_eq!(color("`"), t.subtle);
        assert_eq!(color("site/"), color("Trust "));
        assert_ne!(color("site/"), t.subtle);
    }

    #[test]
    fn a_warning_is_marked_by_the_warning_glyph_in_its_tone_and_an_offer_by_the_check() {
        let mut toasts = Toasts::default();
        toasts.push_warning("Remote".into(), actions(&["Trust"]));
        toasts.push_actions("Updated".into(), actions(&["Restart"]));
        let (screen, shot) = appeared(&mut toasts);
        assert!(shot.has(icon::WARNING) && shot.has(icon::CHECK_CIRCLE), "{shot:?}");
        assert_eq!(
            shot.find(icon::WARNING).color.to_opaque(),
            drawn_theme(&screen.ctx).warn.to_opaque()
        );
    }

    /// Draws `toasts` on `screen` at `time` seconds with `events`, returning what the frame painted.
    fn toasts_at(
        screen: &Screen,
        toasts: &mut Toasts,
        time: f64,
        events: Vec<Event>,
    ) -> Screenshot {
        screen.draw_at(time, events, |ui| _ = toasts.show(ui, 0.0))
    }

    /// Draws `toasts` at no time and then a tenth of a second later, and returns the screen and its second frame.
    fn appeared(toasts: &mut Toasts) -> (Screen, Screenshot) {
        let screen = Screen::new(WINDOW);
        toasts_at(&screen, toasts, 0.0, Vec::new());
        let shot = toasts_at(&screen, toasts, 0.1, Vec::new());
        (screen, shot)
    }

    #[test]
    fn an_offer_stays_past_an_outcomes_time_and_its_link_returns_its_actions_id_and_closes_it() {
        let screen = Screen::new(WINDOW);
        let mut toasts = Toasts::default();
        let restart = Action { label: "Restart".into(), id: "restart".into() };
        toasts.push_actions("Editor was updated".into(), vec![restart]);
        toasts_at(&screen, &mut toasts, 0.0, Vec::new());
        let shot = toasts_at(&screen, &mut toasts, 60.0, Vec::new());
        assert!(shot.has("Editor was updated"), "{shot:?}");
        let key = shot.find("Restart").rect.center();
        let mut pressed = Vec::new();
        for (at, events) in testing::click_frames(key).into_iter().enumerate() {
            screen
                .draw_at(60.1 + at as f64 * 0.1, events, |ui| pressed.extend(toasts.show(ui, 0.0)));
        }
        assert_eq!(pressed, [ToastKey::Action("restart".into())]);
        assert_eq!(toasts.last(), None);
    }

    #[test]
    fn an_outcome_fades_after_its_time_and_a_failure_stays_until_closed() {
        let screen = Screen::new(WINDOW);
        let mut toasts = Toasts::default();
        toasts.push(Ok("Branch created".into()));
        toasts.push(Err("Could not load branches".into()));
        for time in [0.0, 1.0, 4.0] {
            let shot = toasts_at(&screen, &mut toasts, time, Vec::new());
            assert!(shot.has("Branch created") || time == 0.0, "{shot:?}");
        }
        toasts_at(&screen, &mut toasts, 6.0, Vec::new());
        // An anchored area is placed by its size in the frame before, so the stack settles a frame after it shrinks.
        toasts_at(&screen, &mut toasts, 59.9, Vec::new());
        let shot = toasts_at(&screen, &mut toasts, 60.0, Vec::new());
        assert!(!shot.has("Branch created") && shot.has("Could not load branches"), "{shot:?}");
        let close = shot.find(icon::X).rect.center();
        for (at, events) in testing::click_frames(close).into_iter().enumerate() {
            toasts_at(&screen, &mut toasts, 60.1 + at as f64 * 0.1, events);
        }
        assert_eq!(toasts.last(), None);
    }

    #[test]
    fn an_outcome_under_the_pointer_stays_until_the_pointer_leaves_it() {
        let screen = Screen::new(WINDOW);
        let mut toasts = Toasts::default();
        toasts.push(Ok("Branch created".into()));
        toasts_at(&screen, &mut toasts, 0.0, Vec::new());
        let over =
            toasts_at(&screen, &mut toasts, 0.1, Vec::new()).find("Branch created").rect.center();
        for time in [1.0, 4.0, 8.0, 12.0] {
            toasts_at(&screen, &mut toasts, time, vec![Event::PointerMoved(over)]);
        }
        assert!(
            toasts_at(&screen, &mut toasts, 12.1, vec![Event::PointerGone]).has("Branch created")
        );
        toasts_at(&screen, &mut toasts, 18.0, Vec::new());
        assert_eq!(toasts.last(), None);
    }

    #[test]
    fn an_offer_stays_when_newer_outcomes_fill_the_stack() {
        let mut toasts = Toasts::default();
        toasts.push_actions("Updated".into(), actions(&["Restart"]));
        for outcome in ["One", "Two", "Three"] {
            toasts.push(Ok(outcome.into()));
        }
        let (_, shot) = appeared(&mut toasts);
        assert!(shot.has("Updated") && shot.has("Three") && !shot.has("One"), "{shot:?}");
    }

    #[test]
    fn a_toast_said_again_appears_once_and_the_oldest_gives_way_to_a_fourth() {
        let mut toasts = Toasts::default();
        for text in ["Saved a.", "Saved b.", "Saved a.", "Saved c.", "Saved d."] {
            toasts.push(Ok(text.into()));
        }
        let (_, shot) = appeared(&mut toasts);
        let counts = ["Saved a.", "Saved b.", "Saved c.", "Saved d."].map(|text| shot.count(text));
        assert_eq!(counts, [1, 0, 1, 1], "{shot:?}");
    }

    #[test]
    fn a_toast_widens_to_keep_its_command_on_one_line_beside_its_copy_key() {
        let mut toasts = Toasts::default();
        let command = "rustup component add rust-analyzer";
        toasts.push_copyable(
            Err("`rust-analyzer` is not installed".into()),
            Some((command, Offer::Copy)),
        );
        let (_, shot) = appeared(&mut toasts);
        let (text, key) = (shot.find(command).rect, shot.find(icon::COPY).rect);
        let line = shot.find("`rust-analyzer` is not installed").rect.height();
        assert!(text.height() < line * 1.5, "{command:?} wraps: {text:?}");
        assert!((text.center().y - key.center().y).abs() < 1.5, "{text:?} {key:?}");
        assert!(key.left() > text.right(), "{text:?} {key:?}");
    }

    /// Counts the lines of the text that starts with `start` and measures the card between its glyph and close key.
    fn line_count_and_width(
        message: Result<&str, &str>,
        start: &str,
        window: egui::Vec2,
    ) -> (usize, f32) {
        let mut toasts = Toasts::default();
        toasts.push(message.map(String::from).map_err(String::from));
        let screen = Screen::new(window);
        toasts_at(&screen, &mut toasts, 0.0, Vec::new());
        let shot = toasts_at(&screen, &mut toasts, 0.1, Vec::new());
        let glyph = if message.is_ok() { icon::CHECK_CIRCLE } else { icon::X_CIRCLE };
        let width = shot.find(icon::X).rect.right() - shot.find(glyph).rect.left();
        (shot.text_starting(start).galley.rows.len(), width)
    }

    #[test]
    fn a_toast_widens_only_where_that_keeps_its_message_on_one_line() {
        let (_, usual) = line_count_and_width(Ok("Saved"), "Saved", WINDOW);
        let message = "Moved `rust-toolchain.toml` to the Trash";
        let (lines, width) = line_count_and_width(Ok(message), "Moved", WINDOW);
        assert!(lines == 1 && width > usual + 1.0, "{lines} {width} {usual}");
        let long_message = "Moved `a-much-longer-name-of-a-file.toml` to the Trash";
        let (lines, width) = line_count_and_width(Ok(long_message), "Moved", WINDOW);
        assert!(lines > 1 && (width - usual).abs() < 0.5, "{lines} {width} {usual}");
    }

    #[test]
    fn a_toast_keeps_its_usual_width_over_a_long_detail() {
        let (_, usual) = line_count_and_width(Err("Failed"), "Failed", WINDOW);
        let message = "Could not rename\nThe folder has another file named `rust.toml`";
        let (lines, width) = line_count_and_width(Err(message), "The folder", WINDOW);
        assert!(lines > 1 && (width - usual).abs() < 0.5, "{lines} {width} {usual}");
    }

    #[test]
    fn a_toast_keeps_its_usual_width_where_the_window_has_no_room_for_its_message_on_one_line() {
        let message = "Moved `rust-toolchain.toml` to the Trash";
        let (_, wide) = line_count_and_width(Ok(message), "Moved", WINDOW);
        let (_, usual) = line_count_and_width(Ok("Saved"), "Saved", WINDOW);
        let screen = Screen::new(WINDOW);
        toasts_at(&screen, &mut Toasts::default(), 0.0, Vec::new());
        let t = drawn_theme(&screen.ctx);
        let narrow = egui::vec2(t.card_width() + t.gap * 4.0 + (wide - usual) / 2.0, WINDOW.y);
        let (lines, width) = line_count_and_width(Ok(message), "Moved", narrow);
        assert!(lines > 1 && (width - usual).abs() < 0.5, "{lines} {width} {usual}");
    }

    #[test]
    fn a_toasts_run_key_returns_its_command_and_closes_it() {
        let mut toasts = Toasts::default();
        let command = "gem install ruby-lsp";
        let offer = Offer::Run { value: (), running: false };
        toasts.push_copyable(Err("`ruby-lsp` is not installed".into()), Some((command, offer)));
        let (screen, shot) = appeared(&mut toasts);
        let key = shot.find(icon::PLAY).rect.center();
        let mut pressed = Vec::new();
        for (at, events) in testing::click_frames(key).into_iter().enumerate() {
            screen
                .draw_at(0.2 + at as f64 * 0.1, events, |ui| pressed.extend(toasts.show(ui, 0.0)));
        }
        assert_eq!(pressed, [ToastKey::Run(command.into())]);
        assert_eq!(toasts.last(), None);
    }

    #[test]
    fn a_toast_over_a_command_is_taken_back_once_the_command_runs() {
        let mut toasts = Toasts::default();
        let offer = Offer::Run { value: (), running: false };
        toasts.push(Err("Could not load branches".into()));
        toasts.push_copyable(Err("`gopls` is not installed".into()), Some(("go install", offer)));
        toasts.take_back_copyable("go install");
        assert_eq!(toasts.last(), Some(Err("Could not load branches")));
    }
}
