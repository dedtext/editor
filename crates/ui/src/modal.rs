//! Modals over the page that take every key and click until they are answered or closed.

use crate::tree;
use std::ops::Range;

use egui::text::LayoutJob;
use egui::{
    Align, FontId, Frame, Key, Label, Layout, Margin, Modal, Response, RichText, Stroke, Ui, Vec2,
};

use crate::button;
use crate::markup::{self, BacktickLabel};
use crate::text::toned;
use crate::theme::{self, BODY, HINT, TITLE, theme};
use crate::tree::{Check, Entry};

/// Shows a modal with `title` over muted `detail` while `open`.
///
/// The action is drawn in `danger`, with Cancel below. Its header is centered.
pub fn confirm(ui: &mut Ui, open: &mut bool, title: &str, detail: &str, action: &str) -> bool {
    let action = (action, button::destructive);
    question(ui, (open, title), (title, detail), action, None, |_| {}) == Some(true)
}

/// Shows a modal with `title` over muted `detail` and two actions.
///
/// It gives true for `action`, which Enter presses too, and false for `other`. The action is tinted with the accent,
/// and `other` and then Cancel go under it.
///
/// Any `checks` are listed between the header and the actions, each in a row that a click toggles. The action applies
/// to the checked subjects, as "Save Checked" says.
pub fn choice(
    ui: &mut Ui,
    open: &mut bool,
    (title, detail): (&str, &str),
    (action, other): (&str, &str),
    checks: &mut [Check],
) -> Option<bool> {
    // A list's title counts its checks, so the modal is known by its action, which stays as the checks change.
    let salt = if checks.is_empty() { title } else { action };
    question(ui, (open, salt), (title, detail), (action, button::primary), Some(other), |ui| {
        if !checks.is_empty() {
            checked(ui, checks);
        }
    })
}

/// Shows a modal with `title` over muted `detail` and one action.
///
/// It gives true for `action`, which Enter presses too. The action is tinted with the accent, and Cancel goes under it.
/// A box named `check` stands above the action, and a click on its row toggles `checked`.
pub fn with_check(
    ui: &mut Ui,
    open: &mut bool,
    (title, detail): (&str, &str),
    action: &str,
    (check, checked): (&str, &mut bool),
) -> bool {
    question(ui, (open, title), (title, detail), (action, button::primary), None, |ui| {
        let mut row = Check { name: check, checked: Some(*checked), entry: None };
        tree::check(ui, &mut row);
        *checked = row.checked == Some(true);
    }) == Some(true)
}

/// Shows a question and returns true for `action` or false for `other`.
fn question(
    ui: &mut Ui,
    known: (&mut bool, &str),
    words: (&str, &str),
    (action, button): (&str, impl Fn(&mut Ui, &str) -> Response),
    other: Option<&str>,
    add: impl FnOnce(&mut Ui),
) -> Option<bool> {
    let mut declined = false;
    let acted = present(ui, known, words, (Header::Centered, true), |ui| {
        add(ui);
        let acted = footer(ui, |ui| button(ui, action), None);
        ui.with_layout(Layout::top_down_justified(Align::Center), |ui| {
            declined = other.is_some_and(|other| ui.button(other).clicked());
            (acted, ui.button("Cancel").clicked() || declined)
        })
        .inner
    });
    (acted || declined).then_some(acted)
}

/// Draws a [`tree::check`] row of `checks` for each subject in a [`choices`] well.
///
/// Up and Down move the focus to the row before or after the focused one, and scroll it into view. Left and Right
/// close and open a focused folder. Each arrow cancels egui's own move, which skips the rows that the well hides.
fn checked(ui: &mut Ui, checks: &mut [Check]) {
    choices(ui, |ui| {
        let rows: Vec<Response> = checks.iter_mut().map(|check| tree::check(ui, check)).collect();
        let Some(at) = rows.iter().position(Response::has_focus) else { return };
        let [down, up, left, right] =
            [Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight]
                .map(|key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)));
        if let Some((_, Entry::Folder { open: Some(open) })) = &mut checks[at].entry {
            *open = (*open || right) && !left;
        }
        let next = match (down, up) {
            (true, false) => rows.get(at + 1),
            (false, true) => at.checked_sub(1).and_then(|before| rows.get(before)),
            _ => None,
        };
        if down || up || left || right {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if let Some(next) = next {
            next.request_focus();
            next.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
        }
    });
}

/// Shows a modal with `title` over `add`'s fields while `open`.
///
/// The action is disabled while `blocker` gives the title and detail of the reason, and then Enter does nothing.
pub fn form(
    ui: &mut Ui,
    open: &mut bool,
    title: (&str, &str),
    (action, blocker): (&str, Option<(&str, &str)>),
    add: impl FnOnce(&mut Ui),
) -> bool {
    present(ui, (open, title.0), title, (Header::Ruled, blocker.is_none()), |ui| {
        add(ui);
        (footer(ui, |ui| button::primary(ui, action), blocker), false)
    })
}

/// Edits a name in a box as wide as the form.
///
/// The box takes the focus back after Enter, and while `focus` is given, when it selects the chars of `focus`.
pub fn name(ui: &mut Ui, value: &mut String, focus: Option<Range<usize>>) {
    let edit = crate::face::edit(ui, value, "Name", ui.available_width());
    field(ui, edit, focus);
}

/// Edits a command in a box as [`name`] does, in the code's font.
pub fn command(ui: &mut Ui, value: &mut String, placeholder: &str, focus: Option<Range<usize>>) {
    let edit = crate::face::edit(ui, value, placeholder, ui.available_width());
    field(ui, edit.font(FontId::monospace(HINT)), focus);
}

pub enum Note<'a> {
    Path(&'a str),
    Hint(&'a str),
    /// A problem that does not block the form.
    Warning(&'a str),
}

/// Draws `note` on a line under the box above.
pub fn note(ui: &mut Ui, note: Note) {
    let t = theme(ui);
    let label = match note {
        Note::Path(path) => {
            let job = LayoutJob::simple_singleline(path.into(), FontId::monospace(HINT), t.muted);
            BacktickLabel::from_job(job)
        }
        Note::Hint(text) => toned(text, t.muted),
        Note::Warning(text) => toned(text, t.warn),
    };
    let margin = Margin { left: crate::inset(ui).left, ..Margin::ZERO };
    ui.add_space(-t.gap * 0.5);
    Frame::new().inner_margin(margin).show(ui, |ui| ui.add(label.wrap()));
}

fn field(ui: &mut Ui, edit: egui::TextEdit, focus: Option<Range<usize>>) {
    let response = ui.add(edit);
    let entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if let Some(chars) = focus {
        response.request_focus();
        crate::face::select_chars(ui.ctx(), response.id, (chars.start, chars.end));
    } else if entered {
        response.request_focus();
    }
}

/// Shows the folder that a form creates its entry in.
pub fn parent(ui: &mut Ui, folder: &str) {
    let t = theme(ui);
    ui.scope(|ui| {
        // As tall as its words rather than a row.
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal(|ui| {
            // Inset as a box's text is.
            ui.add_space(f32::from(crate::inset(ui).left));
            let label = ui.cursor().left();
            crate::hint(ui, "Parent");
            ui.add_space((label + t.row * 4.0 - ui.cursor().left()).max(0.0));
            crate::mono(ui, &format!("{folder}/"));
        });
    });
}

/// Scrolls the rows of a choice list in a well.
///
/// A row bands across the well. A well that scrolls cuts its last row in half under the scroll's fade.
pub fn choices(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let t = theme(ui);
    let rows = (ui.ctx().content_rect().height() * 0.4 / t.row).floor().clamp(1.0, 8.0) + 0.5;
    let height = t.row * rows;
    let well = Frame::new().fill(t.sunken).stroke(Stroke::new(1.0, t.line)).corner_radius(t.radius);
    let ends = (t.gap * 0.5).round() as i8;
    well.inner_margin(Margin { left: 1, right: 1, top: ends, bottom: ends }).show(ui, |ui| {
        ui.set_clip_rect(ui.max_rect());
        crate::scrolled(ui).max_height(height).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui);
        });
    });
}

/// Draws the shared header and closes on Escape, a click outside or an action.
///
/// Enter acts while `enterable`, unless a widget other than a text box has the focus. So Enter on a focused Cancel
/// cancels. Enter is ignored on the frame where the modal opens.
///
/// The card's margin is the same on every side, and every block below the title is one gap from the next.
///
/// The modal is known across frames by `salt`.
fn present(
    ui: &mut Ui,
    (open, salt): (&mut bool, &str),
    (title, detail): (&str, &str),
    (place, enterable): (Header, bool),
    add: impl FnOnce(&mut Ui) -> (bool, bool),
) -> bool {
    if !*open {
        return false;
    }
    let t = theme(ui);
    let rows = match place {
        Header::Centered => 12.0,
        Header::Ruled => 16.0,
    };
    let frame = crate::popover::framed(ui.style(), t.card_radius, margin(&t));
    let id = ui.scope_id().with(("modal", salt));
    // Shown at once rather than faded in.
    let area = Modal::default_area(id).fade_in(false);
    let modal = Modal::new(id).area(area).frame(frame).backdrop_color(t.scrim());
    let ctx = ui.ctx().clone();
    // The frames are counted for each viewport, so each window counts its own.
    let (key, now) = (id.with("frames").with(ctx.viewport_id()), ctx.cumulative_frame_nr());
    let keyed = ctx.memory(|m| m.focused().is_none()) || ctx.text_edit_focused();
    let frames = ctx.data(|d| d.get_temp::<Frames>(key));
    let first = frames.filter(|f| f.last + 1 >= now).map_or(now, |f| f.first);
    ctx.data_mut(|d| d.insert_temp(key, Frames { first, last: now }));
    let inner = modal.show(&ctx, |ui| {
        ui.set_width((t.row * rows).round());
        ui.spacing_mut().item_spacing = Vec2::new(t.gap, t.gap);
        header(ui, title, detail, place);
        add(ui)
    });
    let (acted, cancelled) = inner.inner;
    let enter = || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
    let ready = enterable && keyed && first < now && inner.is_top_modal && !cancelled;
    let acted = acted || (ready && enter());
    if acted || cancelled || inner.should_close() {
        *open = false;
    }
    acted
}

/// The margin inside a modal's card.
fn margin(t: &theme::Theme) -> f32 {
    t.gap * 2.0
}

/// The first and last frames of the run of frames where a modal has been drawn.
#[derive(Debug, Clone, Copy)]
struct Frames {
    first: u64,
    last: u64,
}

/// The place of a modal's header across the card.
#[derive(Debug, Clone, Copy)]
enum Header {
    Centered,
    /// Set in a hairline across the card, starting where a box's text starts.
    Ruled,
}

/// Draws the title above the optional detail.
fn header(ui: &mut Ui, title: &str, detail: &str, place: Header) {
    let t = theme(ui);
    let detail = (!detail.is_empty()).then(|| toned(detail, t.muted));
    match place {
        Header::Ruled => ruled(ui, title, detail),
        Header::Centered => {
            let title = RichText::new(title).size(TITLE).family(theme::semibold()).color(t.text);
            ui.vertical_centered(|ui| {
                ui.add(Label::new(title).wrap());
                if let Some(detail) = detail {
                    ui.add_space(-t.gap * 0.5);
                    ui.add(detail.wrap());
                }
            });
        }
    }
}

/// Draws `title` in a hairline that runs across the card and `detail` under it.
fn ruled(ui: &mut Ui, title: &str, detail: Option<BacktickLabel>) {
    let t = theme(ui);
    let inset = f32::from(crate::inset(ui).left);
    let font = FontId::new(BODY, theme::semibold());
    let galley = ui.painter().layout_job(markup::message(title, font, t.text, &t));
    let size = Vec2::new(ui.available_width(), galley.size().y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let (x, y) = (rect.left() + inset, rect.center().y.round() + 0.5);
    let (left, right) = (rect.left() - margin(&t), rect.right() + margin(&t));
    let line = Stroke::new(1.0, t.line);
    let painter = ui.painter();
    painter.hline(left..=x - t.gap * 0.5, y, line);
    painter.hline(x + galley.size().x + t.gap * 0.5..=right, y, line);
    painter.galley(egui::pos2(x, rect.top()), galley, t.text);
    if let Some(detail) = detail {
        let indent = Margin { left: crate::inset(ui).left, ..Margin::ZERO };
        Frame::new().inner_margin(indent).show(ui, |ui| ui.add(detail.wrap()));
    }
}

/// Draws the action across the footer and returns whether it was pressed.
fn footer(
    ui: &mut Ui,
    action: impl FnOnce(&mut Ui) -> Response,
    blocker: Option<(&str, &str)>,
) -> bool {
    ui.with_layout(Layout::top_down_justified(Align::Center), |ui| {
        let acted = ui.add_enabled_ui(blocker.is_none(), action).inner;
        match blocker {
            Some((title, detail)) => crate::disabled(acted, title, detail),
            None => acted,
        }
        .clicked()
    })
    .inner
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers, pos2};

    use crate::fixtures::{WINDOW, drawn_theme};
    use crate::testing::{Screen, Screenshot, key as chord};
    use crate::tree::Check;
    use crate::*;

    fn flat<'a>(names: &[&'a str]) -> Vec<Check<'a>> {
        names.iter().map(|&name| Check { name, checked: Some(true), entry: None }).collect()
    }

    #[test]
    fn a_confirmation_dismisses_from_its_cancel_escape_or_a_click_outside_without_acting() {
        let screen = Screen::new(WINDOW);
        let t = drawn_theme(&screen.ctx);
        let draw = |events: Vec<Event>, open: &mut bool| {
            let mut acted = false;
            let shot = screen.draw(events, |ui| {
                let (title, detail) = ("Discard the branch?", "What was typed in it is lost.");
                acted = modal::confirm(ui, open, title, detail, "Discard it");
            });
            (shot, acted)
        };
        // Opened, then drawn again once egui has measured it, where a click lands.
        let opened = |open: &mut bool| {
            *open = true;
            draw(Vec::new(), open);
            draw(Vec::new(), open).0
        };
        let at = |shot: Screenshot, text: &str| shot.find(text).rect.center();
        let mut open = false;
        assert!(draw(Vec::new(), &mut open).0.shapes.is_empty(), "drawn shut");

        let shot = opened(&mut open);
        assert!(
            shot.rects().any(|r| r.fill == t.tint(t.danger)),
            "the destructive action is in danger"
        );
        let (title, detail) = (
            shot.find("Discard the branch?").rect,
            shot.find("What was typed in it is lost.").rect,
        );
        assert!((title.center().x - detail.center().x).abs() < 1.0, "the header is centered");
        let (action, cancel) = (shot.find("Discard it").rect, shot.find("Cancel").rect);
        assert!(action.top() > detail.bottom(), "the action is below the detail");
        assert!(cancel.top() > action.bottom(), "Cancel is under the action");
        assert!(!draw(testing::click(cancel.center()), &mut open).1);
        assert!(!open, "The cancel key dismisses the confirmation");

        opened(&mut open);
        assert!(!draw(vec![chord(Key::Escape, Modifiers::NONE)], &mut open).1);
        assert!(!open, "Escape closes it");

        opened(&mut open);
        assert!(!draw(testing::click(pos2(4.0, 4.0)), &mut open).1);
        assert!(!open, "a click outside closes it");

        let shot = opened(&mut open);
        assert!(draw(testing::click(at(shot, "Discard it")), &mut open).1, "the action acts");
        assert!(!open, "the action closes it");
    }

    #[test]
    fn enter_accepts_a_confirmation_unless_it_opened_on_that_frame_or_a_button_has_the_focus() {
        let screen = Screen::new(WINDOW);
        let enter = || vec![chord(Key::Enter, Modifiers::NONE)];
        let draw = |events: Vec<Event>, open: &mut bool| {
            let mut acted = false;
            screen.draw(events, |ui| acted = modal::confirm(ui, open, "Discard?", "", "Discard"));
            acted
        };
        let mut open = true;
        assert!(!draw(enter(), &mut open) && open, "the Enter that opened it does not accept it");
        assert!(draw(enter(), &mut open), "Enter accepts it");
        assert!(!open, "Enter closes it");

        open = true;
        draw(Vec::new(), &mut open);
        draw(vec![chord(Key::Tab, Modifiers::NONE)], &mut open);
        draw(vec![chord(Key::Tab, Modifiers::NONE)], &mut open);
        assert!(!draw(enter(), &mut open), "Enter on the focused Cancel does not accept it");
        assert!(!open, "Enter on the focused Cancel cancels it");
    }

    #[test]
    fn enter_submits_a_form_while_a_name_is_typed_even_after_the_box_loses_the_focus() {
        let screen = Screen::new(WINDOW);
        let enter = || vec![chord(Key::Enter, Modifiers::NONE)];
        let (mut open, mut name, mut focus) = (true, String::new(), Some(0..0));
        let mut draw = |events: Vec<Event>| {
            let mut acted = false;
            let shot = screen.draw(events, |ui| {
                let blocker = name.is_empty().then_some(("Enter a name", ""));
                acted =
                    modal::form(ui, &mut open, ("New File", ""), ("Create File", blocker), |ui| {
                        modal::name(ui, &mut name, focus.take());
                    });
            });
            (shot, acted)
        };
        draw(Vec::new());
        let shot = draw(Vec::new()).0;
        assert!(!draw(enter()).1, "Enter does nothing without a name");
        draw(vec![Event::Text("a.py".into())]);
        draw(testing::click(shot.find("New File").rect.center()));
        assert!(draw(enter()).1, "Enter submits the name typed");
        assert!(!open, "Enter closes it");
    }

    #[test]
    fn a_form_starts_its_title_where_its_fields_start_their_words() {
        let screen = Screen::new(WINDOW);
        let (mut open, mut name) = (true, String::new());
        let mut draw = || {
            screen.draw(Vec::new(), |ui| {
                modal::form(ui, &mut open, ("New Folder", ""), ("Create Folder", None), |ui| {
                    modal::name(ui, &mut name, None);
                    modal::parent(ui, "src");
                });
            })
        };
        draw();
        let shot = draw();
        let title = shot.find("New Folder").rect.left();
        for words in ["Name", "Parent"] {
            let left = shot.find(words).rect.left();
            assert!((title - left).abs() < 1.0, "{words:?} starts at {left}, the title at {title}");
        }
    }

    #[test]
    fn a_choice_gives_true_for_its_action_false_for_the_other_and_none_for_cancel() {
        let screen = Screen::new(WINDOW);
        let draw = |events: Vec<Event>, open: &mut bool| {
            let mut chosen = None;
            let shot = screen.draw(events, |ui| {
                let words =
                    (("Undo the rename?", "It changed 3 files."), ("In 3 files", "Only here"));
                chosen = modal::choice(ui, open, words.0, words.1, &mut []);
            });
            (shot, chosen)
        };
        let opened = |open: &mut bool| {
            *open = true;
            draw(Vec::new(), open);
            draw(Vec::new(), open).0
        };
        let mut open = false;
        let shot = opened(&mut open);
        let (action, other, cancel) =
            (shot.find("In 3 files").rect, shot.find("Only here").rect, shot.find("Cancel").rect);
        assert!(other.top() > action.bottom() && cancel.top() > other.bottom(), "{shot:?}");
        assert_eq!(draw(testing::click(action.center()), &mut open).1, Some(true));
        assert!(!open);
        opened(&mut open);
        assert_eq!(draw(testing::click(other.center()), &mut open).1, Some(false));
        assert!(!open);
        opened(&mut open);
        assert_eq!(draw(testing::click(cancel.center()), &mut open).1, None);
        assert!(!open);
    }

    #[test]
    fn a_choice_among_checks_lists_them_above_its_actions_and_a_click_unchecks_one() {
        let screen = Screen::new(WINDOW);
        let mut checks = flat(&["a.rs", "b.rs"]);
        let mut draw = |events: Vec<Event>, open: &mut bool| {
            let mut chosen = None;
            let shot = screen.draw(events, |ui| {
                let header = ("Save changes to 2 tabs?", "");
                let actions = ("Save Checked", "Don't Save");
                chosen = modal::choice(ui, open, header, actions, &mut checks);
            });
            (shot, chosen)
        };
        let mut open = true;
        draw(Vec::new(), &mut open);
        let (shot, _) = draw(Vec::new(), &mut open);
        let (a, b, save) =
            (shot.find("a.rs").rect, shot.find("b.rs").rect, shot.find("Save Checked").rect);
        assert!(
            a.bottom() <= b.top() && b.bottom() < save.top(),
            "the checks are listed above the action"
        );
        draw(testing::click(b.center()), &mut open);
        let (shot, _) = draw(Vec::new(), &mut open);
        assert_eq!(
            draw(testing::click(shot.find("Save Checked").rect.center()), &mut open).1,
            Some(true)
        );
        assert!(!open, "the action closes it");
        assert_eq!(
            checks,
            [flat(&["a.rs"])[0], Check { checked: Some(false), ..flat(&["b.rs"])[0] }]
        );
    }

    #[test]
    fn a_click_at_the_far_end_of_a_checked_row_toggles_its_box() {
        let screen = Screen::new(WINDOW);
        let mut checks = flat(&["a.rs", "b.rs"]);
        let mut draw = |events: Vec<Event>| {
            let mut open = true;
            screen.draw(events, |ui| {
                let header = ("Save changes to 2 tabs?", "");
                _ = modal::choice(
                    ui,
                    &mut open,
                    header,
                    ("Save Checked", "Don't Save"),
                    &mut checks,
                );
            })
        };
        draw(Vec::new());
        let shot = draw(Vec::new());
        let (b, save) = (shot.find("b.rs").rect, shot.find("Save Checked").rect);
        draw(testing::click(pos2(save.right() - 4.0, b.center().y)));
        draw(Vec::new());
        assert_eq!(
            checks,
            [flat(&["a.rs"])[0], Check { checked: Some(false), ..flat(&["b.rs"])[0] }]
        );
    }

    #[test]
    fn space_toggles_the_focused_check_and_the_arrows_move_between_them() {
        let screen = Screen::new(WINDOW);
        let names: Vec<String> = (0..20).map(|n| format!("file{n}.rs")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut checks = flat(&names);
        let mut draw = |events: Vec<Event>| {
            let mut open = true;
            screen.draw(events, |ui| {
                let header = ("Save changes to 20 tabs?", "");
                _ = modal::choice(
                    ui,
                    &mut open,
                    header,
                    ("Save Checked", "Don't Save"),
                    &mut checks,
                );
            })
        };
        draw(Vec::new());
        draw(Vec::new());
        draw(vec![chord(Key::Tab, Modifiers::NONE)]);
        draw(vec![chord(Key::Space, Modifiers::NONE)]);
        for _ in 0..12 {
            draw(vec![chord(Key::ArrowDown, Modifiers::NONE)]);
        }
        draw(vec![chord(Key::Space, Modifiers::NONE)]);
        draw(vec![chord(Key::ArrowUp, Modifiers::NONE)]);
        draw(vec![chord(Key::Space, Modifiers::NONE)]);
        let shot = draw(Vec::new());
        let unchecked: Vec<usize> = (checks.iter().enumerate())
            .filter_map(|(at, check)| (check.checked == Some(false)).then_some(at))
            .collect();
        assert_eq!(unchecked, [0, 11, 12]);
        let (row, save) = (shot.find("file12.rs").rect, shot.find("Save Checked").rect);
        assert!(row.bottom() < save.top(), "the focused row scrolls into the well");
    }
}
