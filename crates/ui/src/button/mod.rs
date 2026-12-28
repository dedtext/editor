//! Buttons, keys, toggles, status words and segmented switches.

use crate::theme::{HINT, KEY_GLYPH, SMALL};
use crate::{icon, theme};
use egui::{
    Align2, Atom, Button, Color32, CornerRadius, FontId, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, pos2,
};

/// The one button on a screen for the action that the screen is for, in the hue of a [`crate::tint`] or else the accent.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let mark = theme(ui).mark;
    tinted(ui, None, text, mark, 0.0)
}

/// A [`primary`] in `danger`, for an irreversible action in a [`crate::modal::confirm`] or one that stops a run.
pub(crate) fn destructive(ui: &mut Ui, text: &str) -> Response {
    let danger = theme(ui).danger;
    tinted(ui, None, text, danger, 0.0)
}

/// A [`primary`] key named `run` that turns to a Stop while `running`.
///
/// Both faces are as wide as the wider. A run of a whole, such as every test or every cell, takes
/// [`icon::FAST_FORWARD`], and a run of one thing takes [`icon::PLAY`].
pub fn run_or_stop(ui: &mut Ui, glyph: &str, run: &str, running: bool) -> Response {
    let t = theme(ui);
    let face = |ui: &mut Ui, stop: bool, width: f32| match stop {
        true => tinted(ui, Some(icon::STOP), "Stop", t.danger, width),
        false => tinted(ui, Some(glyph), run, t.mark, width),
    };
    let mut hidden = ui.new_child(UiBuilder::new().invisible());
    hidden.set_clip_rect(Rect::NOTHING);
    let width = face(&mut hidden, !running, 0.0).rect.width();
    face(ui, running, width)
}

/// A button at least `width` wide, in `face` on a tint of it.
fn tinted(ui: &mut Ui, glyph: Option<&str>, text: &str, face: Color32, width: f32) -> Response {
    let t = theme(ui);
    let label = RichText::new(text).family(theme::semibold()).color(face);
    // The state visuals rather than `Button::fill` and `Button::stroke`, which replace the
    // hover effects and leave the button inert under the pointer.
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            state.bg_stroke = Stroke::NONE;
        }
        widgets.inactive.weak_bg_fill = t.tint(face);
        widgets.hovered.weak_bg_fill = t.tint_hover(face);
        widgets.active.weak_bg_fill = t.tint_hover(face);
        match glyph {
            Some(glyph) => led(ui, glyph, label, width, |_, _| face),
            None => ui.add(Button::new(label).min_size(Vec2::new(width, t.row))),
        }
    })
    .inner
}

/// A button placed by its ink in a square cell.
fn led(
    ui: &mut Ui,
    glyph: &str,
    label: RichText,
    width: f32,
    color: impl FnOnce(&Ui, &Response) -> Color32,
) -> Response {
    let t = theme(ui);
    let cell = egui::IdSalt::new("glyph");
    let button = Button::new((Atom::custom(cell, Vec2::splat(HINT)), label));
    let atoms = button.min_size(Vec2::new(width, t.row)).atom_ui(ui);
    if let Some(rect) = atoms.rect(cell) {
        crate::glyph::glyph(ui, rect, glyph, HINT, color(ui, &atoms.response));
    }
    atoms.response
}

/// Draws an ordinary button of `glyph` before `text`.
pub fn glyphed(ui: &mut Ui, glyph: &str, text: &str, note: Option<&str>) -> Response {
    let response = led(ui, glyph, RichText::new(text), 0.0, |ui, response| {
        ui.style().interact(response).text_color()
    });
    match note {
        Some(note) => crate::note(response, note),
        None => response,
    }
}

/// Draws a square key of `glyph` with an ordinary button's face.
///
/// The key is a row high and as wide, and the glyph is centered by its ink. An empty `key` shows only the note.
pub fn square_key(ui: &mut Ui, glyph: &str, note: &str, key: &str) -> Response {
    crate::popover::note_with_key(glyph_key(ui, glyph, KEY_GLYPH), note, key)
}

/// The state that a key of the tab band shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KeyState {
    /// Whether the key is the chosen segment of a [`tool_switch`].
    pub on: bool,
    /// Whether the key is a segment of a [`tool_switch`] rather than a key of its own.
    pub segment: bool,
    /// Whether a click opens a menu. A caret after the glyph shows the menu.
    pub menu: bool,
    /// The glyph that shows in place of the key's own, such as the shape that the key picked last.
    pub glyph: Option<&'static str>,
    /// The picture that shows in place of any glyph, such as the color that the key picks.
    pub face: Option<KeyFace>,
}

/// A picture that a key draws in place of a glyph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyFace {
    /// Lines that grow thicker downward, for a key that picks the width of a line.
    Widths,
    /// A square outlined in a line's color.
    Outline(Color32),
    /// A square filled with a color, or struck through where the color is none.
    Fill(Option<Color32>),
}

/// The side of the square of a [`KeyFace`].
const FACE: f32 = 12.0;

impl KeyFace {
    /// Paints the picture in the middle of `square`.
    ///
    /// Its lines are in `ink`, and its colors fade where `faded`.
    fn paint(self, ui: &Ui, square: Rect, ink: Color32, faded: bool) {
        use egui::emath::GuiRounding as _;
        let t = theme(ui);
        let painter = ui.painter();
        let fade = |color: Color32| match faded {
            true => color.gamma_multiply(ui.visuals().disabled_alpha()),
            false => color,
        };
        let ppp = painter.pixels_per_point();
        let rect = Rect::from_center_size(square.center(), Vec2::splat(FACE)).round_to_pixels(ppp);
        let corners = t.radius.saturating_sub(1);
        match self {
            KeyFace::Widths => {
                const LINES: [f32; 3] = [1.0, 2.0, 3.0];
                const GAP: f32 = 2.5;
                let height = LINES.iter().sum::<f32>() + GAP * (LINES.len() - 1) as f32;
                let mut top = square.center().y - height / 2.0;
                for line in LINES {
                    let bar = Rect::from_min_size(pos2(rect.left(), top), Vec2::new(FACE, line));
                    painter.rect_filled(bar.round_to_pixels(ppp), 0.5, ink);
                    top += line + GAP;
                }
            }
            KeyFace::Outline(color) => {
                let hairline = Stroke::new(1.0, t.line);
                painter.rect_stroke(rect, corners, hairline, StrokeKind::Outside);
                painter.rect_stroke(
                    rect,
                    corners,
                    Stroke::new(2.0, fade(color)),
                    StrokeKind::Inside,
                );
            }
            KeyFace::Fill(color) => {
                crate::sketch::chip(painter, &t, (rect, corners), color.map(fade), ink)
            }
        }
    }
}

/// Draws the face of a key in `square`, which is its picture, or else its glyph in `ink`.
fn key_face(ui: &Ui, square: Rect, glyph: &str, state: KeyState, (ink, faded): (Color32, bool)) {
    match state.face {
        Some(face) => face.paint(ui, square, ink, faded),
        None => _ = crate::glyph::glyph(ui, square, state.glyph.unwrap_or(glyph), KEY_GLYPH, ink),
    }
}

/// Measures the caret after the glyph of a key that opens a menu.
fn caret_width(ui: &Ui) -> f32 {
    (theme(ui).gap * 1.75).round()
}

/// Notes that a click on the key at `key` opens its menu, for [`opened_menu`].
fn opens_menu(ui: &Ui, key: Rect) {
    let anchor = (ui.ctx().cumulative_pass_nr(), menu_anchor(ui, key));
    let id = crate::frame_mark::id(ui.ctx(), OPENED_MENU);
    ui.ctx().data_mut(|d| d.insert_temp(id, anchor));
}

/// Places a menu that a key's command opens on the key's [`menu_anchor`], in the pass of the click.
pub fn opened_menu(ctx: &egui::Context) -> Option<Rect> {
    let id = crate::frame_mark::id(ctx, OPENED_MENU);
    let (pass, anchor) = ctx.data(|d| d.get_temp::<(u64, Rect)>(id))?;
    (pass == ctx.cumulative_pass_nr()).then_some(anchor)
}

/// The name of the menu that a key of the window opened last.
const OPENED_MENU: &str = "ui::button::opened_menu";

/// Draws the caret of a key that opens a menu at the right of `place`.
fn menu_caret(ui: &Ui, place: Rect, color: Color32) {
    let width = caret_width(ui);
    let at = Rect::from_min_max(pos2(place.right() - width - 2.0, place.top()), place.max);
    crate::glyph::glyph(ui, at, crate::icon::CARET_DOWN, KEY_GLYPH * 0.6, color);
}

/// Draws a [`square_key`] that shows `state`.
pub fn square_key_with_state(
    ui: &mut Ui,
    glyph: &str,
    note: &str,
    key: &str,
    state: KeyState,
) -> Response {
    if state == KeyState::default() {
        return square_key(ui, glyph, note, key);
    }
    let t = theme(ui);
    let side = t.row;
    let width = side + if state.menu { caret_width(ui) } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, side), Sense::click());
    let response = response.on_hover_cursor(theme::key_cursor());
    let visuals = ui.style().interact(&response);
    ui.painter().rect(rect, t.radius, visuals.weak_bg_fill, visuals.bg_stroke, StrokeKind::Inside);
    let text = visuals.text_color();
    let square = Rect::from_min_size(rect.min, Vec2::splat(side));
    key_face(ui, square, glyph, state, (text, false));
    if state.menu {
        menu_caret(ui, rect, text);
        if response.clicked() {
            opens_menu(ui, rect);
        }
    }
    crate::popover::note_with_key(response, note, key)
}

/// Draws a key a row high and as wide.
fn glyph_key(ui: &mut Ui, glyph: &str, size: f32) -> Response {
    let side = theme(ui).row;
    ink_key(ui, glyph, (size, side), None)
}

/// Draws a square key `side` wide with `glyph` centered by its ink.
///
/// The glyph takes the text color of the key's state, or `color` in every state where one is given.
pub(crate) fn ink_key(
    ui: &mut Ui,
    glyph: &str,
    (size, side): (f32, f32),
    color: Option<Color32>,
) -> Response {
    let cell = egui::IdSalt::new("glyph");
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::ZERO;
        let button = Button::new(Atom::custom(cell, Vec2::splat(side)));
        let atoms = button.min_size(Vec2::splat(side)).atom_ui(ui);
        if let Some(rect) = atoms.rect(cell) {
            let color = color.unwrap_or_else(|| ui.style().interact(&atoms.response).text_color());
            crate::glyph::glyph(ui, rect, glyph, size, color);
        }
        atoms.response
    })
    .inner
}

/// A key of a [`key_group`].
pub struct GroupKey<'a> {
    pub glyph: &'a str,
    /// The note under the pointer.
    pub note: &'a str,
    /// The shortcut of the key's command.
    pub key: &'a str,
    pub enabled: bool,
    pub state: KeyState,
}

/// Square keys of related actions joined in one frame.
///
/// A key that is not enabled shows its glyph in `subtle` and takes no click. A hovered key lifts as a button does,
/// within the frame's corners.
pub fn key_group(ui: &mut Ui, id_salt: &str, keys: &[GroupKey]) -> Option<usize> {
    let t = theme(ui);
    let side = t.row;
    let widths: Vec<f32> =
        keys.iter().map(|key| side + if key.state.menu { caret_width(ui) } else { 0.0 }).collect();
    let size = Vec2::new(widths.iter().sum(), side);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.scope_id().with(id_salt);
    let painter = ui.painter().clone();
    let widgets = ui.visuals().widgets.clone();
    let corners = CornerRadius::same(t.radius);
    painter.rect_filled(rect, corners, widgets.inactive.weak_bg_fill);
    let mut clicked = None;
    let mut left = rect.left();
    for (k, key) in keys.iter().enumerate() {
        let place = Rect::from_min_size(pos2(left, rect.top()), Vec2::new(widths[k], side));
        left += widths[k];
        let sense = if key.enabled { Sense::click() } else { Sense::hover() };
        let response = ui.interact(place, id.with(k), sense);
        let response = crate::popover::note_with_key(
            response.on_hover_cursor(theme::key_cursor()),
            key.note,
            key.key,
        );
        if key.enabled && response.hovered() {
            // Only the outer corners of the end keys are round.
            let (first, last) = (k == 0, k + 1 == keys.len());
            let round = |outer: bool| if outer { t.radius } else { 0 };
            let corners = CornerRadius {
                nw: round(first),
                sw: round(first),
                ne: round(last),
                se: round(last),
            };
            let fill = if response.is_pointer_button_down_on() {
                widgets.active.weak_bg_fill
            } else {
                widgets.hovered.weak_bg_fill
            };
            painter.rect_filled(place, corners, fill);
        }
        let text = match key.enabled {
            true => ui.style().interact(&response).text_color(),
            false => t.subtle,
        };
        let square = Rect::from_min_size(place.min, Vec2::splat(side));
        key_face(ui, square, key.glyph, key.state, (text, !key.enabled));
        if key.state.menu {
            menu_caret(ui, place, text);
        }
        if k > 0 {
            let x = place.left().round() + 0.5;
            let rule = egui::Rangef::new(place.top() + t.gap, place.bottom() - t.gap);
            painter.vline(x, rule, Stroke::new(1.0, t.subtle.gamma_multiply(0.5)));
        }
        if key.enabled && response.clicked() {
            clicked = Some(k);
            if key.state.menu {
                opens_menu(ui, place);
            }
        }
    }
    painter.rect_stroke(rect, corners, widgets.inactive.bg_stroke, StrokeKind::Inside);
    clicked
}

/// Draws a square key with only `glyph`, faceless until hovered.
pub fn glyph(ui: &mut Ui, glyph: &str, note: &str) -> Response {
    crate::note(crate::face::faceless(ui, glyph), note)
}

/// A [`glyph`] key with no outline, under the pointer too, and `note` under the pointer.
pub fn bare(ui: &mut Ui, glyph: &str, note: &str) -> Response {
    let key = ui.scope(|ui| (crate::theme::flatten(ui), crate::face::faceless(ui, glyph)).1).inner;
    crate::note(key, note)
}

/// Draws a key that shows or hides the pane at the window's left.
///
/// It shows `note` and the shortcut `key` under the pointer. Its glyph is larger than a [`square_key`]'s, since the key
/// stands alone in a strip.
pub fn sidebar(ui: &mut Ui, note: &str, key: &str) -> Response {
    const GLYPH: f32 = 16.0;
    ui.scope(|ui| {
        crate::theme::flatten(ui);
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        crate::popover::note_with_key(glyph_key(ui, crate::icon::SIDEBAR, GLYPH), note, key)
    })
    .inner
}

/// The trees that the sidebar can show while a diff is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sidebar {
    Files,
    Diff,
}

/// The state of the key of a sidebar while a diff is open.
#[derive(Clone, Copy, Debug)]
pub struct SidebarMenu<'a> {
    pub tree: Sidebar,
    /// Whether the sidebar is hidden.
    pub hidden: bool,
    /// The shortcut that hides or shows the sidebar.
    pub key: &'a str,
    /// The seconds since the sidebar switched to the diff, or none where the caret shows without motion.
    pub switched: Option<f32>,
}

/// The request of a press in the menu of the sidebar's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarPick {
    Show(Sidebar),
    /// Hide or show the sidebar.
    Toggle,
}

/// Draws the [`sidebar`] key with a caret at its bottom right, and the menu that a click opens.
///
/// The caret pops in and flashes once as the sidebar switches, in the color of the line over the shown tab. The gap
/// that is cut out of the glyph around the caret stays still.
pub fn sidebar_menu(ui: &mut Ui, menu: &SidebarMenu) -> (Response, Option<SidebarPick>) {
    let t = theme(ui);
    let key = sidebar(ui, "Sidebar", "");
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&key));
    let panel = ui.visuals().panel_fill;
    let ground = match open || key.hovered() {
        true => panel.blend(ui.visuals().widgets.hovered.weak_bg_fill),
        false => panel,
    };
    let center = key.rect.min + key.rect.size() * Vec2::new(17.0 / 22.0, 16.0 / 22.0);
    ui.painter().circle_filled(center, 5.0, ground);
    let motion = menu.switched.filter(|at| (0.0..FLASH).contains(at));
    if motion.is_some() {
        ui.ctx().request_repaint();
    }
    let (scale, lit) = motion.map_or((1.0, 0.0), |at| (popped(at), flashed(at)));
    let color = t.text.lerp_to_gamma(t.mark, lit);
    let at = |x: f32, y: f32| center + Vec2::new(x, y) * scale;
    let caret = vec![at(-2.4, -0.9), at(0.0, 1.5), at(2.4, -0.9)];
    ui.painter().add(egui::Shape::line(caret, Stroke::new(1.3 * scale, color)));
    let row = |tree, name| crate::menu::Action {
        glyph: (tree == menu.tree).then_some(crate::icon::CHECK),
        ..crate::menu::Action::new(SidebarPick::Show(tree), name)
    };
    let toggle = if menu.hidden { "Show Sidebar" } else { "Hide Sidebar" };
    let toggle = crate::menu::Action::new(SidebarPick::Toggle, toggle).shortcut(Some(menu.key));
    let trees = vec![row(Sidebar::Files, "Files"), row(Sidebar::Diff, "Diff")];
    let picked = crate::menu::under(ui, &key, &[trees, vec![toggle]]);
    (key, picked)
}

/// The seconds that the caret of a [`sidebar_menu`] takes to pop in and to flash.
const POP: f32 = 0.32;
const FLASH: f32 = 0.8;

/// Slows `part` of a motion toward its end.
fn eased(part: f32) -> f32 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(2)
}

/// Scales the caret `at` seconds into its motion.
fn popped(at: f32) -> f32 {
    const PEAK: f32 = 0.6;
    match at / POP {
        part if part < PEAK => 1.2 * eased(part / PEAK),
        part => 1.2 - 0.2 * eased((part - PEAK) / (1.0 - PEAK)),
    }
}

/// How far the caret is lit `at` seconds into its motion.
fn flashed(at: f32) -> f32 {
    match at / FLASH {
        part if part < 0.2 => eased(part / 0.2),
        part if part < 0.5 => 1.0,
        part => 1.0 - eased((part - 0.5) / 0.5),
    }
}

/// A switch for a choice that is on or off.
///
/// Its knob slides along a sunken track that is framed as a segmented control's track is. On, the knob is the accent at
/// the right; off, it is `subtle` at the left. A disabled switch fades and takes no click.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let t = theme(ui);
    let size = Vec2::new((t.row * 1.25).round(), t.cell() - 1.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let fade = if ui.is_enabled() { 1.0 } else { 0.5 };
    let (track, frame) = (ui.visuals().extreme_bg_color, ui.visuals().widgets.inactive.bg_stroke);
    let frame = Stroke::new(frame.width, frame.color.gamma_multiply(fade));
    let corner = CornerRadius::same((size.y * 0.5) as u8);
    let painter = ui.painter();
    painter.rect(rect, corner, track.gamma_multiply(fade), frame, StrokeKind::Inside);
    let radius = size.y * 0.5 - 2.0;
    let travel = ui.ctx().animate_bool(response.id, *on);
    let (left, right) = (rect.left() + 2.0 + radius, rect.right() - 2.0 - radius);
    let center = pos2(left + (right - left) * travel, rect.center().y);
    let knob = if *on { t.accent } else { t.subtle };
    let shade = Color32::from_black_alpha(t.thumb_shade).gamma_multiply(fade);
    painter.circle_filled(center + Vec2::new(0.0, 1.0), radius, shade);
    painter.circle_filled(center, radius, knob.gamma_multiply(fade));
    let checked = *on;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), checked, "")
    });
    response.on_hover_cursor(theme::key_cursor())
}

/// Muted words in the status line that take a click.
pub fn status(ui: &mut Ui, text: &str) -> Response {
    let muted = theme(ui).muted;
    quiet(ui, text, Button::new(RichText::new(text).size(HINT).color(muted)))
}

/// A [`status`] button with `glyph` after its words.
pub fn status_glyphed(ui: &mut Ui, text: &str, glyph: &str) -> Response {
    let muted = theme(ui).muted;
    let words = RichText::new(text).size(HINT).color(muted);
    let glyph = RichText::new(glyph).size(HINT).family(theme::icons()).color(muted);
    quiet(ui, text, Button::new((words, glyph)))
}

/// A status line's [`faceless`] key.
///
/// The face reaches half a gap past the content, as far as the parts are apart. The spacing around the key shrinks by
/// as much, so that the content stands where text without a face would.
pub(crate) fn quiet(ui: &mut Ui, id_salt: &str, button: Button) -> Response {
    let side = theme(ui).cell();
    quiet_sized(ui, id_salt, button, side)
}

/// A [`quiet`] button `side` tall.
fn quiet_sized(ui: &mut Ui, id_salt: &str, button: Button, side: f32) -> Response {
    let t = theme(ui);
    let pad = (t.gap * 0.5).round();
    ui.add_space(-pad);
    let response = ui
        .scope(|ui| {
            // The spacing has the last word over `min_size`, which alone leaves a lozenge.
            let small = ui.spacing_mut();
            small.button_padding = Vec2::new(pad, 0.0);
            small.interact_size = Vec2::new(0.0, side);
            faceless(ui, id_salt, button.gap(pad).min_size(Vec2::new(0.0, side)))
        })
        .inner;
    ui.add_space(-pad);
    response
}

/// Adds `button` under `id_salt` with the resting face cleared, not the frame dropped, to keep the size on hover.
fn faceless(ui: &mut Ui, id_salt: &str, button: Button) -> Response {
    ui.push_id(id_salt, |ui| {
        theme::flatten(ui);
        clear_at_rest(ui, button)
    })
    .inner
}

/// Adds `button` framed in every state with its fill and outline clear at rest.
pub(crate) fn clear_at_rest(ui: &mut Ui, button: Button) -> Response {
    ui.scope(|ui| {
        let rest = &mut ui.visuals_mut().widgets.inactive;
        (rest.weak_bg_fill, rest.bg_stroke.color) = (Color32::TRANSPARENT, Color32::TRANSPARENT);
        ui.add(button)
    })
    .inner
}

/// A segmented switch whose segments are the glyphs and names in `segments`.
///
/// A segment with its name sets the name after the glyph. A segment without it names itself in a note.
pub fn segmented_with_names(
    ui: &mut Ui,
    id_salt: &str,
    selected: &mut usize,
    segments: &[(&str, &str)],
    with_names: bool,
) -> Response {
    let segments: Vec<Segment> = (segments.iter())
        .map(|&(glyph, name)| Segment {
            glyph: Some(glyph),
            word: with_names.then_some(name),
            note: (!with_names).then_some(name),
            key: "",
            caret: false,
        })
        .collect();
    segmented(ui, id_salt, selected, &segments)
}

/// Draws a segmented switch of tools with the glyphs of `keys` as its segments, and returns the key clicked.
///
/// The key whose state is on is the chosen segment. A click on the chosen segment counts too, so that a segment with a
/// menu opens the menu. A segment names itself and its shortcut in a note.
pub fn tool_switch(ui: &mut Ui, id_salt: &str, keys: &[GroupKey]) -> Option<usize> {
    let segments: Vec<Segment> = (keys.iter())
        .map(|key| Segment {
            glyph: Some(key.state.glyph.unwrap_or(key.glyph)),
            word: None,
            note: Some(key.note),
            key: key.key,
            caret: key.state.menu,
        })
        .collect();
    let mut chosen = keys.iter().position(|key| key.state.on).unwrap_or(usize::MAX);
    segmented_clicked(ui, id_salt, &mut chosen, &segments).1
}

/// A segmented switch whose segments are the short words `words`.
///
/// The switch fills its width, which the segments share evenly unless one needs more. A `selected` past the segments
/// chooses none of them.
pub fn segmented_words(
    ui: &mut Ui,
    id_salt: &str,
    selected: &mut usize,
    words: &[&str],
) -> Response {
    let segments: Vec<Segment> = words
        .iter()
        .map(|&word| Segment { glyph: None, word: Some(word), note: None, key: "", caret: false })
        .collect();
    segmented(ui, id_salt, selected, &segments)
}

/// A segment of a segmented switch, which has a glyph, a word or both.
struct Segment<'a> {
    glyph: Option<&'a str>,
    word: Option<&'a str>,
    /// The name that a note shows over a segment whose word is hidden.
    note: Option<&'a str>,
    /// The shortcut that the note shows after the name.
    key: &'a str,
    /// Whether a caret after the glyph shows that a click opens a menu.
    caret: bool,
}

/// Draws a segmented switch of `segments`.
///
/// The chosen segment is a key as tall as the track, raised by a shadow and framed by a hairline over the track's.
/// Segments of plain words share the width that the switch is given.
fn segmented(ui: &mut Ui, id_salt: &str, selected: &mut usize, segments: &[Segment]) -> Response {
    segmented_clicked(ui, id_salt, selected, segments).0
}

/// Draws a [`segmented`] switch and returns the segment clicked.
///
/// A click on the chosen segment counts too.
fn segmented_clicked(
    ui: &mut Ui,
    id_salt: &str,
    selected: &mut usize,
    segments: &[Segment],
) -> (Response, Option<usize>) {
    let t = theme(ui);
    let mut clicked = None;
    let height = t.row;
    let glyph_font = FontId::new(SMALL, theme::icons());
    let word_font = FontId::proportional(SMALL);
    let layout = |text: &str, font: &FontId| {
        ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x
    };
    // A glyph before a word stands in a cell as wide as the glyph's font is tall.
    let cell = SMALL;
    let mut widths: Vec<f32> = (segments.iter())
        .map(|segment| {
            let inner = match (segment.glyph, segment.word) {
                (Some(glyph), None) => layout(glyph, &glyph_font),
                (glyph, Some(word)) => {
                    glyph.map_or(0.0, |_| cell + t.gap * 0.75) + layout(word, &word_font)
                }
                (None, None) => 0.0,
            };
            (inner + 2.0 * t.gap).round() + if segment.caret { caret_width(ui) } else { 0.0 }
        })
        .collect();
    // Words share the width evenly, so that each segment is as wide as the widest and the switch reaches the edge.
    let words = segments.iter().all(|segment| segment.glyph.is_none());
    let even = ui.available_width() / segments.len().max(1) as f32;
    if words && widths.iter().all(|width| *width <= even) {
        widths.fill(even);
    }
    let total = widths.iter().sum::<f32>();
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(total, height), Sense::hover());
    let id = ui.scope_id().with(id_salt);
    let painter = ui.painter().clone();
    // The track reads only the theme, so that every switch draws the same track wherever it stands.
    let corners = CornerRadius::same(t.radius + 1);
    painter.rect(rect, corners, t.bg, Stroke::new(1.0, t.line), StrokeKind::Inside);
    let mut x = rect.left();
    for (i, (segment, width)) in segments.iter().zip(widths).enumerate() {
        let key = Rect::from_min_size(pos2(x, rect.top()), Vec2::new(width, height));
        x += width;
        let mut pressed = ui.interact(key, id.with(i), Sense::click());
        if let Some(note) = segment.note {
            pressed = crate::popover::note_with_key(pressed, note, segment.key);
        }
        if pressed.clicked() {
            clicked = Some(i);
            if segment.caret {
                opens_menu(ui, key);
            }
        }
        if pressed.clicked() && i != *selected {
            *selected = i;
            response.mark_changed();
        }
        let chosen = i == *selected;
        if chosen {
            // The thumb covers the track's hairline with its own, as faint as the rule between the keys of a group.
            let shade = Color32::from_black_alpha(t.thumb_shade);
            let edge = Stroke::new(1.0, t.subtle.gamma_multiply(0.5));
            painter.rect_filled(key.translate(Vec2::new(0.0, 1.0)), corners, shade);
            painter.rect(key, corners, t.thumb, edge, StrokeKind::Inside);
        }
        let color = if chosen || pressed.hovered() { t.text } else { t.muted };
        if segment.caret {
            menu_caret(ui, key, color);
        }
        let key = if segment.caret { key.with_max_x(key.right() - caret_width(ui)) } else { key };
        match (segment.glyph, segment.word) {
            (Some(glyph), None) => _ = crate::glyph::glyph(ui, key, glyph, SMALL, color),
            (None, Some(word)) => {
                _ = painter.text(
                    key.center(),
                    Align2::CENTER_CENTER,
                    word,
                    word_font.clone(),
                    color,
                )
            }
            (Some(glyph), Some(word)) => {
                let left = key.left() + t.gap;
                let place =
                    Rect::from_min_size(pos2(left, key.top()), Vec2::new(cell, key.height()));
                crate::glyph::glyph(ui, place, glyph, SMALL, color);
                let at = pos2(place.right() + t.gap * 0.75, key.center().y);
                painter.text(at, Align2::LEFT_CENTER, word, word_font.clone(), color);
            }
            (None, None) => {}
        }
    }
    (response, clicked)
}

mod picker;
mod tally;

pub use picker::*;
pub use tally::*;

#[cfg(test)]
mod tests;
