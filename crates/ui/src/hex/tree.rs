//! The tree of a file's fields in a tab next to its bytes.

use std::collections::HashSet;

use dissect::Field;
use egui::{Color32, FontId, Key, Modifiers, Sense, TextStyle, Ui};

use super::looks;
use super::marks::Marks;
use crate::theme::{self, HINT, SMALL};
use crate::tree::{caret, level_left};

/// The open rows and the selection of a [`tree`] between frames.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    /// The paths of the open rows.
    opened: HashSet<Vec<usize>>,
    /// The path of the field selected when last drawn.
    focus: Option<Vec<usize>>,
}

impl Tree {
    /// Whether `path` is that of an open row with rows inside it.
    fn is_open(&self, root: &Field, path: &[usize]) -> bool {
        !root.at(path).children.is_empty() && self.opened.contains(path)
    }

    /// Whether the row of `field` can open.
    fn can_open(field: &Field) -> bool {
        !field.children.is_empty() || field.is_unread()
    }

    /// Opens a closed row at `path`, or closes an open row.
    fn toggle(&mut self, path: &[usize]) {
        if !self.opened.remove(path) {
            self.opened.insert(path.to_vec());
        }
    }

    /// Finds the row drawn after the one at `path`.
    fn next_row(&self, root: &Field, path: &[usize]) -> Option<Vec<usize>> {
        if self.is_open(root, path) {
            return Some([path, &[0]].concat());
        }
        (0..path.len()).rev().find_map(|depth| {
            let next = path[depth] + 1;
            let parent = root.at(&path[..depth]);
            (next < parent.children.len()).then(|| [&path[..depth], &[next]].concat())
        })
    }

    /// Finds the row drawn before the one at `path`.
    fn previous_row(&self, root: &Field, path: &[usize]) -> Option<Vec<usize>> {
        let (&last, parent) = path.split_last()?;
        let Some(before) = last.checked_sub(1) else { return Some(parent.to_vec()) };
        let mut previous = [parent, &[before]].concat();
        while self.is_open(root, &previous) {
            previous.push(root.at(&previous).children.len() - 1);
        }
        Some(previous)
    }

    /// Moves from the row at `path` by the keys that the tree of files takes, and returns the path of another row reached.
    fn step(&mut self, ui: &Ui, root: &Field, path: &[usize]) -> Option<Vec<usize>> {
        let mut at = path.to_vec();
        let pressed = |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key));
        for _ in 0..pressed(Key::ArrowDown) {
            at = self.next_row(root, &at).unwrap_or(at);
        }
        for _ in 0..pressed(Key::ArrowUp) {
            at = self.previous_row(root, &at).unwrap_or(at);
        }
        for _ in 0..pressed(Key::ArrowLeft) {
            if !self.opened.remove(&at) {
                at.pop();
            }
        }
        for _ in 0..pressed(Key::ArrowRight) {
            if self.is_open(root, &at) {
                at.push(0);
            } else if Tree::can_open(root.at(&at)) {
                self.opened.insert(at.clone());
            }
        }
        if pressed(Key::Enter) + pressed(Key::Space) > 0 && Tree::can_open(root.at(&at)) {
            self.toggle(&at);
        }
        (at != path).then_some(at)
    }
}

/// The paths of the fields that a [`tree`] asks for.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Answer {
    /// The field that a click or a key picked.
    pub picked: Option<Vec<usize>>,
    /// An open field in view that is still to be read.
    pub unread: Option<Vec<usize>>,
}

/// The state of one frame of a [`tree`].
struct Drawing<'a> {
    tree: &'a mut Tree,
    focus: &'a [usize],
    look: &'a dyn looks::Look,
    /// Whether the selected row scrolls into view.
    reveal: bool,
    delay: std::time::Duration,
    answer: Answer,
    /// The height of the rows out of view since the last row in view.
    skipped: f32,
}

/// Draws the fields of `root` as a tree.
///
/// The tree takes the look that [`crate::Decorations`] sets. The field at `focus` is selected, and `head` is the cursor.
/// A new `focus` opens the rows above it and scrolls its row into view.
///
///   - A click on a row picks the field and opens the row. A click on an open selected row closes the row.
///   - A click on a caret opens or closes the row and picks nothing.
///   - Where `keys` is set, the arrows, Enter and Space act on the selected row.
///
/// An open row whose field is unread shows a load after `delay`.
pub fn tree(
    ui: &mut Ui,
    root: &Field,
    focus: &[usize],
    head: u64,
    tree: &mut Tree,
    delay: std::time::Duration,
    keys: bool,
) -> Answer {
    if tree.focus.is_none() {
        tree.opened.insert(Vec::new());
    }
    let reveal = tree.focus.as_deref() != Some(focus);
    if reveal {
        tree.opened.extend((0..focus.len()).map(|n| focus[..n].to_vec()));
        tree.focus = Some(focus.to_vec());
    }
    let stepped_to = if keys { tree.step(ui, root, focus) } else { None };
    let marks = Marks::new(root, focus, head);
    let look = looks::look(crate::decorations(ui.ctx()).structure, marks);
    let mut drawing = Drawing {
        tree,
        focus,
        look: look.as_ref(),
        reveal,
        delay,
        answer: Answer { picked: stepped_to, unread: None },
        skipped: 0.0,
    };
    crate::scrolled(ui).auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        drawing.rows(ui, root, &mut Vec::new());
        drawing.pass_over(ui);
    });
    drawing.answer
}

impl Drawing<'_> {
    /// Draws the row of `field` at `path` and the rows of its open children.
    fn rows(&mut self, ui: &mut Ui, field: &Field, path: &mut Vec<usize>) {
        let open = Tree::can_open(field).then(|| self.tree.opened.contains(path));
        if self.is_in_view(ui, path) {
            self.pass_over(ui);
        } else {
            self.skipped += theme::theme(ui).row;
        }
        if self.skipped == 0.0 && self.row(ui, field, path, open) {
            self.tree.toggle(path);
        }
        if open != Some(true) {
            return;
        }
        if field.is_unread() {
            if self.is_in_view(ui, path) {
                self.pass_over(ui);
                crate::tree::branch_loading(ui, path.len() + 1, "Reading…", self.delay);
                self.answer.unread = Some(path.clone());
            } else {
                self.skipped += theme::theme(ui).row;
            }
            return;
        }
        for (k, child) in field.children.iter().enumerate() {
            path.push(k);
            self.rows(ui, child, path);
            path.pop();
        }
    }

    /// Whether the next row is in view, or is the row of the focus at `path` that scrolls into view.
    fn is_in_view(&self, ui: &Ui, path: &[usize]) -> bool {
        let top = ui.cursor().top() + self.skipped;
        let clip = ui.clip_rect();
        let visible = top <= clip.bottom() && top + theme::theme(ui).row >= clip.top();
        visible || (self.reveal && path == self.focus)
    }

    /// Leaves the room of the rows that were skipped.
    fn pass_over(&mut self, ui: &mut Ui) {
        if self.skipped > 0.0 {
            ui.allocate_space(egui::vec2(ui.available_width(), self.skipped));
            self.skipped = 0.0;
        }
    }

    /// Draws the row of `field` and returns whether a click opens or closes it.
    ///
    /// The row has the height, the caret and the band of a row of the file tree. The field's value is at its right in
    /// the code's font.
    fn row(&mut self, ui: &mut Ui, field: &Field, path: &[usize], open: Option<bool>) -> bool {
        let t = theme::theme(ui);
        let selected = path == self.focus;
        let (rect, response) = crate::layout::allocate_row(ui, Sense::click());
        let visuals = ui.style().interact_selectable(&response, selected);
        let ground = match () {
            () if selected || response.hovered() => Some(visuals.weak_bg_fill),
            () if self.look.bands(field) => Some(t.stripe()),
            () => None,
        };
        crate::layout::ground_row(ui, rect, ground);
        let (name_color, value_color) = match () {
            () if selected => (visuals.text_color(), visuals.text_color()),
            () if self.look.recedes(field) => (t.subtle, t.subtle),
            () => (t.text, t.muted),
        };
        let cell = t.cell();
        let x = level_left(&t, rect.left(), path.len());
        let square = crate::layout::square(x, rect.center().y, cell);
        if let Some(open) = open {
            crate::glyph::glyph(ui, square, caret(open), SMALL, t.muted);
        }
        let value =
            ui.painter().layout_no_wrap(field.value.clone(), FontId::monospace(HINT), value_color);
        let right = rect.right() - t.gap;
        let value_left = right - value.size().x;
        let at = crate::text::left_center(value_left, rect.center().y, &value);
        ui.painter().galley(at, value, value_color);
        // The name stands where a file tree's glyph would, since a field has no glyph.
        let name_left = square.right() + t.gap * 0.25;
        let font = TextStyle::Body.resolve(ui.style());
        let mut job = egui::text::LayoutJob::simple_singleline(
            field.title().to_string(),
            font.clone(),
            name_color,
        );
        if !field.label.is_empty() && !field.label.eq_ignore_ascii_case(&field.name) {
            let format = egui::TextFormat::simple(font, t.subtle);
            job.append(&field.name, t.gap * 0.5, format);
        }
        job.wrap =
            egui::text::TextWrapping::truncate_at_width((value_left - name_left - t.gap).max(0.0));
        let name = ui.painter().layout_job(job);
        let at = crate::text::left_center(name_left, rect.center().y, &name);
        ui.painter().galley(at, name, Color32::PLACEHOLDER);
        if selected && self.reveal {
            // A row at the edge scrolls just into view, and one farther away scrolls to the middle.
            let is_at_edge =
                ui.clip_rect().expand2(egui::vec2(0.0, rect.height())).contains(rect.center());
            response.scroll_to_me((!is_at_edge).then_some(egui::Align::Center));
        }
        let on_caret = response.interact_pointer_pos().is_some_and(|pos| pos.x < square.right());
        if !response.clicked() {
            return false;
        }
        if open.is_some() && on_caret {
            return true;
        }
        self.answer.picked = Some(path.to_vec());
        open.is_some_and(|open| !open || selected)
    }
}

/// Draws the names of the fields on `trail` in the status line, in muted words as its other parts are.
pub fn trail(ui: &mut Ui, trail: &[&Field]) {
    let names: Vec<&str> = trail.iter().map(|field| field.title()).collect();
    crate::hint(ui, &names.join(" › "));
}
