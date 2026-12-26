//! A context menu opened by right-click (two-finger click).

use egui::{Align, Atom, Button, Frame, Layout, Margin, Popup, Response, RichText, Ui, Vec2};

use crate::theme::{self, HINT, SMALL, theme};

/// One action a [`context`] menu offers, shown in a context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action<'a, T> {
    pub value: T,
    /// The leading glyph of a common edit.
    pub glyph: Option<&'a str>,
    pub label: &'a str,
    /// Whether the action cannot be done here.
    pub muted: bool,
    /// Whether it waits on work that is still going on.
    pub waiting: bool,
    /// The keys that also do it, such as `⇧⏎`.
    pub shortcut: Option<&'a str>,
}

impl<'a, T> Action<'a, T> {
    pub fn new(value: T, label: &'a str) -> Action<'a, T> {
        Action { value, glyph: None, label, muted: false, waiting: false, shortcut: None }
    }

    /// A common edit led by `glyph`, such as Copy or Paste.
    pub fn edit(value: T, glyph: &'a str, label: &'a str) -> Action<'a, T> {
        Action { glyph: Some(glyph), ..Action::new(value, label) }
    }

    pub fn muted(self, muted: bool) -> Action<'a, T> {
        Action { muted, ..self }
    }

    /// The action with the keys `shortcut` that do it too.
    pub fn shortcut(self, shortcut: Option<&'a str>) -> Action<'a, T> {
        Action { shortcut, ..self }
    }

    /// The action muted while `waiting`.
    pub fn waiting(self, waiting: bool) -> Action<'a, T> {
        Action { waiting, muted: self.muted || waiting, ..self }
    }
}

/// An action that a menu reports by place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    pub shortcut: Option<String>,
    pub muted: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, muted: bool) -> MenuItem {
        MenuItem { label: label.into(), shortcut: None, muted }
    }
}

/// Pairs the items of `groups` in order with `values` and leaves out the items past the last value.
pub fn item_actions<'a, T>(
    groups: &'a [Vec<MenuItem>],
    values: impl IntoIterator<Item = T>,
) -> Vec<Vec<Action<'a, T>>> {
    let mut values = values.into_iter();
    let action = |(item, value): (&'a MenuItem, T)| {
        let shortcut = item.shortcut.as_deref();
        Action::new(value, &item.label).shortcut(shortcut).muted(item.muted)
    };
    groups.iter().map(|group| group.iter().zip(&mut values).map(action).collect()).collect()
}

/// Whether [`context`] shows the menu of `response` this frame.
pub fn context_open(response: &Response) -> bool {
    response.secondary_clicked() || Popup::context_menu(response).is_open()
}

/// Shows the context menu of `response` and returns the value of the action clicked.
///
/// Separators divide `groups`, of which an empty one is left out. A column of glyphs leads the rows only where an
/// action has a glyph. Escape or a click elsewhere closes it and returns `None`.
pub fn context<'a, T: Copy>(
    response: &Response,
    groups: &[impl AsRef<[Action<'a, T>]>],
) -> Option<T> {
    actions(Popup::context_menu(response), groups)
}

/// Shows the context menu of `response` and opens it where `open`.
///
/// A key that offers its menu on a left click opens the menu so, a frame after the click.
pub(crate) fn context_opening<'a, T: Copy>(
    response: &Response,
    open: bool,
    groups: &[impl AsRef<[Action<'a, T>]>],
) -> Option<T> {
    let popup = Popup::context_menu(response);
    let popup = match open {
        true => popup.open_memory(Some(egui::SetOpenCommand::Bool(true))),
        false => popup,
    };
    actions(popup, groups)
}

/// Shows the context menu of `area` and gives the action clicked.
///
/// It is for an area whose own widgets take the click, such as a block of text.
pub fn context_in<'a, T: Copy>(
    ui: &Ui,
    area: egui::Rect,
    id: egui::Id,
    groups: &[impl AsRef<[Action<'a, T>]>],
) -> Option<T> {
    let open = ui.input(|i| i.pointer.secondary_clicked().then(|| i.pointer.interact_pos()));
    let open = open.flatten().is_some_and(|at| {
        area.intersect(ui.clip_rect()).contains(at)
            && ui.ctx().layer_id_at(at) == Some(ui.layer_id())
    });
    context_at(ui, id, open, groups)
}

/// Shows the menu of `id` at the pointer's place when the menu opened.
///
/// The menu opens where `open`.
pub fn context_at<'a, T: Copy>(
    ui: &Ui,
    id: egui::Id,
    open: bool,
    groups: &[impl AsRef<[Action<'a, T>]>],
) -> Option<T> {
    let anchor = egui::PopupAnchor::PointerFixed;
    let popup = Popup::new(id, ui.ctx().clone(), anchor, ui.layer_id())
        .kind(egui::PopupKind::Menu)
        .layout(Layout::top_down_justified(Align::Min))
        .style(egui::containers::menu::menu_style)
        .gap(0.0)
        .open_memory(open.then_some(egui::SetOpenCommand::Bool(true)));
    actions(popup, groups)
}

/// Shows the menu that a click on `button` opens, and gives the action clicked.
pub(crate) fn under<'a, T: Copy>(
    ui: &Ui,
    button: &Response,
    groups: &[impl AsRef<[Action<'a, T>]>],
) -> Option<T> {
    let popup = Popup::menu(button).layout(Layout::top_down_justified(Align::Min));
    actions(crate::button::placed(ui, popup, button), groups)
}

/// The row that the arrows chose in an open menu, and the pass that last drew the menu.
#[derive(Clone, Copy, Default)]
struct Cursor {
    at: Option<usize>,
    pass: u64,
}

fn actions<'a, T: Copy>(popup: Popup, groups: &[impl AsRef<[Action<'a, T>]>]) -> Option<T> {
    let ui_style = popup.ctx().global_style();
    let frame = Frame::popup(&ui_style).inner_margin(Margin::symmetric(0, 3));
    let mut picked = None;
    popup.frame(frame).show(|ui| {
        let t = theme(ui);
        ui.set_min_width((t.row * 9.0).round());
        // A menu's rows are not buttons, so they keep the arrow.
        ui.visuals_mut().interact_cursor = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        let glyphed = groups.iter().flat_map(AsRef::as_ref).any(|a| a.glyph.is_some());
        let groups: Vec<&[Action<T>]> =
            groups.iter().map(AsRef::as_ref).filter(|g| !g.is_empty()).collect();
        let live: Vec<usize> = (groups.iter().flat_map(|g| g.iter()).enumerate())
            .filter(|(_, action)| !action.muted)
            .map(|(at, _)| at)
            .collect();
        let (mut cursor, enter) = steer(ui, &live);
        let moving = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
        let mut at = 0;
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            for (i, group) in groups.iter().enumerate() {
                if i > 0 {
                    ui.add_space(t.gap * 0.5);
                    ui.separator();
                    ui.add_space(t.gap * 0.5);
                }
                for action in group.iter() {
                    let chosen = cursor.at == Some(at);
                    let response = row(ui, action, glyphed, chosen);
                    if moving && response.hovered() && !action.muted && !chosen {
                        cursor.at = Some(at);
                        ui.ctx().request_repaint();
                    }
                    if response.clicked() || (enter && chosen && !action.muted) {
                        picked = Some(action.value);
                        ui.close();
                    }
                    at += 1;
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(ui.scope_id().with(CURSOR), cursor));
        crate::frame_mark::mark(ui.ctx(), DRAWN);
    });
    picked
}

const CURSOR: &str = "menu cursor";

/// The mark of a frame that drew a menu.
const DRAWN: &str = "menu drawn";

/// Whether a menu is open in this window and takes the keys from the view under it.
///
/// A view draws before the menu over it, so this goes by the menu of the previous frame.
pub fn takes_keys(ctx: &egui::Context) -> bool {
    crate::frame_mark::marked(ctx, DRAWN)
}

/// Moves the menu's cursor by Up and Down through the rows `live`, which take a pick, and tells whether Enter picks.
///
/// A menu opens with no row chosen. Down then chooses the first row and Up the last.
fn steer(ui: &mut Ui, live: &[usize]) -> (Cursor, bool) {
    let id = ui.scope_id().with(CURSOR);
    let pass = ui.ctx().cumulative_pass_nr();
    let mut cursor = ui.data(|d| d.get_temp::<Cursor>(id)).unwrap_or_default();
    if cursor.pass + 1 != pass {
        cursor.at = None;
    }
    cursor.pass = pass;
    let none = egui::Modifiers::NONE;
    let (down, up, enter) = ui.input_mut(|i| {
        let down = i.consume_key(none, egui::Key::ArrowDown);
        let up = i.consume_key(none, egui::Key::ArrowUp);
        (down, up, i.consume_key(none, egui::Key::Enter))
    });
    let place = cursor.at.and_then(|at| live.iter().position(|&row| row == at));
    let place = match (down, up, place) {
        (true, _, None) => Some(0),
        (_, true, None) => live.len().checked_sub(1),
        (true, _, Some(place)) => Some((place + 1).min(live.len() - 1)),
        (_, true, Some(place)) => Some(place.saturating_sub(1)),
        (false, false, place) => place,
    };
    if down || up {
        cursor.at = place.and_then(|place| live.get(place).copied());
    }
    (cursor, enter)
}

/// Draws the row of `action` on a band where `chosen`.
fn row<T>(ui: &mut Ui, action: &Action<T>, glyphed: bool, chosen: bool) -> Response {
    let t = theme(ui);
    ui.scope(|ui| {
        theme::flatten(ui);
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            state.corner_radius = egui::CornerRadius::ZERO;
        }
        let spacing = ui.spacing_mut();
        spacing.button_padding = Vec2::new(t.gap * 1.5, t.gap * 0.25);
        let (cell, spinner) = (egui::IdSalt::new("glyph"), egui::IdSalt::new("spinner"));
        let label = RichText::new(action.label).size(HINT);
        let button = match glyphed {
            true => Button::new((Atom::custom(cell, Vec2::splat(HINT)), label)),
            false => Button::new(label),
        };
        // A waiting row shows a ring where its shortcut would be.
        let button = match (action.waiting, action.shortcut) {
            (true, _) => button.shortcut_text(Atom::custom(spinner, Vec2::splat(SMALL))),
            (false, Some(keys)) => {
                button.shortcut_text(RichText::new(keys).size(HINT).color(t.muted))
            }
            (false, None) => button,
        };
        let button = button.frame_when_inactive(false).min_size(Vec2::new(0.0, t.row));
        let band = ui.painter().add(egui::Shape::Noop);
        let atoms = ui.add_enabled_ui(!action.muted, |ui| button.atom_ui(ui)).inner;
        if chosen {
            let fill = ui.visuals().selection.bg_fill;
            ui.painter().set(band, egui::epaint::RectShape::filled(atoms.response.rect, 0.0, fill));
        }
        if let Some(rect) = atoms.rect(spinner) {
            crate::spinner::ring(ui, rect, t.muted, None);
        }
        if let (Some(glyph), Some(rect)) = (action.glyph, atoms.rect(cell)) {
            let color = ui.style().interact(&atoms.response).text_color();
            let color = if action.muted { ui.visuals().weak_text_color() } else { color };
            crate::glyph::glyph(ui, rect, glyph, HINT, color);
        }
        atoms.response
    })
    .inner
}

#[cfg(test)]
mod tests {
    use egui::Event;

    use crate::fixtures::WINDOW;
    use crate::testing::{Screen, Screenshot};
    use crate::*;

    #[test]
    fn a_muted_menu_action_takes_no_click() {
        let screen = Screen::new(WINDOW);
        let actions = [menu::Action::new(0, "Rename…"), menu::Action::new(1, "Delete").muted(true)];
        let draw = |events: Vec<Event>, picked: &mut Option<usize>| {
            screen.draw(events, |ui| {
                let row = ui.label("row");
                *picked = picked.or(menu::context(&row, &[&actions]));
            })
        };
        let mut picked = None;
        let at = |shot: &Screenshot, text: &str| shot.find(text).rect.center();
        let row = at(&draw(Vec::new(), &mut picked), "row");
        draw(testing::right_click(row), &mut picked);
        let shot = draw(Vec::new(), &mut picked);
        draw(testing::click(at(&shot, "Delete")), &mut picked);
        assert_eq!(picked, None, "a muted action takes no click");
    }

    #[test]
    fn a_menu_that_closed_in_an_older_window_leaves_the_keys_of_a_newer_window() {
        // An editor that dropped the keys of its newer window had drawn this many passes in each.
        const OLDER_PASSES: u64 = 112_455;
        const NEWER_PASSES: u64 = 1_911;
        let ctx = testing::context();
        let (older, newer) = (egui::ViewportId::ROOT, egui::ViewportId::from_hash_of("newer"));
        let takes_keys = |viewport| {
            let mut takes = false;
            testing::draw(&ctx, testing::input_in(viewport, WINDOW, Vec::new()), |ui| {
                takes = menu::takes_keys(ui.ctx());
            });
            takes
        };
        while ctx.cumulative_pass_nr_for(older) < OLDER_PASSES {
            takes_keys(older);
        }
        let menu = |events| {
            let input = testing::input_in(older, WINDOW, events);
            Screenshot::new(testing::draw(&ctx, input, |ui| {
                menu::context(&ui.label("row"), &[&[menu::Action::new(0, "Copy")]]);
            }))
        };
        let row = menu(Vec::new()).at("row");
        menu(testing::right_click(row));
        assert!(menu(Vec::new()).has("Copy"), "the menu is open");
        assert!(takes_keys(older), "the menu drew on the last pass");
        assert!(!takes_keys(older), "the menu closed");
        for pass in 0..=NEWER_PASSES {
            assert!(!takes_keys(newer), "the newer window has its keys on pass {pass}");
        }
    }

    #[test]
    fn a_waiting_menu_action_takes_no_click_and_shows_a_muted_ring_in_place_of_its_shortcut() {
        let screen = Screen::new(WINDOW);
        let actions = [
            menu::Action::new(0, "Rename Symbol…").shortcut(Some("F2")).waiting(true),
            menu::Action::new(1, "Copy").shortcut(Some("⌘C")),
        ];
        let mut picked = None;
        let mut draw = |events: Vec<Event>| {
            screen.draw(events, |ui| {
                picked = picked.or(menu::context(&ui.label("row"), &[&actions]));
            })
        };
        let row = draw(Vec::new()).find("row").rect.center();
        draw(testing::right_click(row));
        let shot = draw(Vec::new());
        assert!(!shot.has("F2") && shot.has("⌘C"), "a waiting row hides its shortcut");
        let label = shot.find("Rename Symbol…").rect;
        // The menu fades in, so the ring is found by its place.
        let after_label =
            |p: &egui::Pos2| p.x > label.right() && (p.y - label.center().y).abs() < 8.0;
        assert!(
            shot.paths().any(|path| path.points.iter().all(after_label)),
            "a ring after the label"
        );
        draw(testing::click(label.center()));
        assert_eq!(picked, None, "a waiting action takes no click");
    }

    #[test]
    fn a_menu_leads_its_rows_with_a_column_of_glyphs_only_where_an_action_has_one() {
        let opened = |actions: &[menu::Action<()>]| {
            let screen = Screen::new(WINDOW);
            let draw = |events: Vec<Event>| {
                screen.draw(events, |ui| _ = menu::context(&ui.label("row"), &[actions]))
            };
            draw(testing::right_click(draw(Vec::new()).find("row").rect.center()));
            draw(Vec::new())
        };
        let glyphless = opened(&[menu::Action::new((), "Cut"), menu::Action::new((), "Rename…")]);
        let edits =
            opened(&[menu::Action::new((), "Cut"), menu::Action::edit((), icon::COPY, "Copy")]);
        let (bare, led) = (glyphless.find("Cut").rect.left(), edits.find("Cut").rect.left());
        let cell = "a glyph's cell before every name where one has a glyph";
        assert!(led > bare + 5.0, "{cell}: {bare} {led}");
        assert!((edits.find("Copy").rect.left() - led).abs() < 1.0, "names lined up");
        assert_eq!(glyphless.count(icon::COPY), 0);
    }

    #[test]
    fn the_arrows_choose_a_row_past_the_muted_ones_and_enter_picks_it() {
        let screen = Screen::new(WINDOW);
        let actions = [
            menu::Action::new(0, "Cut"),
            menu::Action::new(1, "Copy").muted(true),
            menu::Action::new(2, "Paste"),
        ];
        let picked = std::cell::Cell::new(None);
        let draw = |events: Vec<Event>| {
            screen.draw(events, |ui| {
                picked.set(picked.get().or(menu::context(&ui.label("row"), &[&actions])))
            })
        };
        draw(testing::right_click(draw(Vec::new()).find("row").rect.center()));
        draw(vec![testing::press(egui::Key::Enter)]);
        assert!(draw(Vec::new()).has("Paste"), "Enter without a chosen row leaves the menu open");
        let down = testing::press(egui::Key::ArrowDown);
        draw(vec![down.clone()]);
        draw(vec![down.clone()]);
        draw(vec![down]);
        draw(vec![testing::press(egui::Key::Enter)]);
        assert_eq!(picked.get(), Some(2));
        assert!(!draw(Vec::new()).has("Paste"), "the pick closes the menu");
    }

    #[test]
    fn up_in_a_menu_that_just_opened_chooses_its_last_row_and_bands_it() {
        let screen = Screen::new(WINDOW);
        let actions = [menu::Action::new(0, "Cut"), menu::Action::new(1, "Paste")];
        let picked = std::cell::Cell::new(None);
        let draw = |events: Vec<Event>| {
            screen.draw(events, |ui| {
                picked.set(picked.get().or(menu::context(&ui.label("row"), &[&actions])))
            })
        };
        draw(testing::right_click(draw(Vec::new()).find("row").rect.center()));
        // The popup fades in, so the band is a filled rect of one row's height rather than one exact color.
        let banded = |shot: &Screenshot, text: &str| {
            let row = shot.find(text).rect;
            let band = |r: &&egui::epaint::RectShape| r.rect.height() < row.height() * 3.0;
            shot.rects().filter(band).any(|r| r.fill.a() > 0 && r.rect.contains(row.center()))
        };
        assert!(!banded(&draw(Vec::new()), "Paste"));
        let shot = draw(vec![testing::press(egui::Key::ArrowUp)]);
        assert!(banded(&shot, "Paste") && !banded(&shot, "Cut"));
        draw(vec![testing::press(egui::Key::Enter)]);
        assert_eq!(picked.get(), Some(1));
    }
}
