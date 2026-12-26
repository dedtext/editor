//! The files and the lines of a diff.
//!
//! The marks in the gutter say which changes are staged, as they do in code. Nothing sits on the code.

use std::ops::Range;

use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{Color32, FontId, Pos2, Rect, Stroke, Ui, Vec2, pos2};
use lex::Token;

use crate::change_mark::{self, Look};
use crate::heading;
use crate::theme::{CODE, HINT, theme};
use crate::tree::Tag;
use crate::{icon, multifile};

/// The heading of a file of a diff.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heading<'a> {
    pub path: &'a str,
    pub tag: Option<Tag>,
    pub added: usize,
    pub removed: usize,
    /// Whether git does not track the file. A word then takes the place of the counts.
    pub untracked: bool,
    /// Whether the lines of the file are hidden.
    pub hidden: bool,
    /// Whether the diff has other files, so that it can narrow to this one.
    pub narrows: bool,
}

/// The request of a press on a [`heading`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Hide or show the lines of the file.
    Toggle,
    /// Widen the diff to the folder of the file.
    Widen,
    /// Narrow the diff to the file.
    Narrow,
}

/// Draws the heading of a file over the lines that scroll under it.
///
/// A click on the folder widens the diff, and a click elsewhere hides or shows the file. A hidden file shows a caret.
pub fn heading(ui: &mut Ui, file: &Heading) -> Option<Press> {
    let t = theme(ui);
    let words = |text: String, before: f32, color| {
        (text, before, TextFormat::simple(FontId::proportional(HINT), color))
    };
    let mut counts = Vec::new();
    if file.untracked {
        counts.push(words("Untracked".into(), t.gap * 2.0, t.subtle));
    } else {
        counts.extend(self::counts(file.added, file.removed).into_iter().map(|(text, gain)| {
            let color = if gain { t.success } else { t.danger };
            let first = gain || file.added == 0;
            words(text, if first { t.gap * 2.0 } else { t.gap * 0.5 }, color)
        }));
    }
    let toggle = match file.hidden {
        true => (icon::ARROWS_OUT_LINE_VERTICAL, "Show", Press::Toggle),
        false => (icon::ARROWS_IN_LINE_VERTICAL, "Hide", Press::Toggle),
    };
    let keys = [toggle, (icon::FUNNEL_SIMPLE, "Show Only This File", Press::Narrow)];
    heading::draw(
        ui,
        &heading::Heading {
            path: file.path,
            tag: file.tag,
            struck: false,
            folded: file.hidden,
            words: counts,
            keys: if file.narrows { &keys } else { &keys[..1] },
            folder: Some(("Show the diff of this folder", Press::Widen)),
            press: Press::Toggle,
        },
    )
}

/// Words the counts of lines added and removed that are not zero, and whether each is of lines added.
pub(crate) fn counts(added: usize, removed: usize) -> Vec<(String, bool)> {
    let added = (added > 0).then(|| (format!("+{added}"), true));
    let removed = (removed > 0).then(|| (format!("−{removed}"), false));
    added.into_iter().chain(removed).collect()
}

/// The side of a change that a line is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Same,
    Removed,
    Added,
    /// The other side has a line here and this side does not.
    Blank,
}

/// One line of a diff.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line<'a> {
    /// The line's index in its text, from 0.
    pub number: Option<usize>,
    pub text: &'a str,
    /// The tokens of the text by its bytes.
    pub tokens: &'a [(Range<usize>, Token)],
    pub kind: Kind,
    pub staged: bool,
    /// Whether the line is the first of its run of removed or added lines, and whether it is the last.
    pub ends: (bool, bool),
    /// The selected chars.
    pub selected: Option<Range<usize>>,
}

/// The lines of a diff as drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Drawn {
    /// The width of the widest line drawn.
    pub widest: f32,
    /// The line and the char that the pointer is nearest to, within the lines.
    pub at: Option<(usize, usize)>,
}

/// Draws `lines` from the top of `rect` and moves their code left by `scroll` points.
pub fn lines(
    ui: &Ui,
    (rect, gutter): (Rect, f32),
    scroll: f32,
    lines: &[Line],
    pointer: Option<Pos2>,
) -> Drawn {
    let t = theme(ui);
    let height = multifile::line_height(ui);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let code = rect.with_min_x(rect.left() + gutter);
    let code_painter = painter.with_clip_rect(code.intersect(painter.clip_rect()));
    let mut drawn = Drawn::default();
    for (k, line) in lines.iter().enumerate() {
        let top = rect.top() + k as f32 * height;
        let band = Rect::from_x_y_ranges(rect.x_range(), top..=top + height);
        let (ground, mark) = match line.kind {
            Kind::Same => (None, None),
            Kind::Removed => (Some(t.old_line()), Some(t.danger)),
            Kind::Added => (Some(t.new_line()), Some(t.success)),
            Kind::Blank => (Some(t.syntax.ground.lerp_to_gamma(t.text, 0.03)), None),
        };
        if let Some(ground) = ground {
            painter.rect_filled(band, 0.0, ground);
        }
        if let Some(color) = mark {
            let look = Look::new(line.staged, line.ends);
            let x = rect.left() + gutter - t.gap * 0.5;
            change_mark::bar(&painter, (x, band.y_range()), true, t.change_mark(color), look);
        }
        if let Some(number) = line.number {
            let color = if line.kind == Kind::Same { t.subtle } else { t.muted };
            multifile::number(ui, &painter, (band, gutter), number, color);
        }
        if line.kind == Kind::Blank {
            continue;
        }
        let galley = ui.fonts_mut(|f| f.layout_job(colored(&t, line)));
        let at = pos2(code.left() - scroll, top);
        drawn.widest = drawn.widest.max(galley.size().x);
        if let Some(chars) = &line.selected {
            let x = |at: usize| galley.pos_from_cursor(CCursor::new(at)).left();
            // A selected line without text shows that it is selected all the same.
            let to = x(chars.end).max(x(chars.start) + t.gap * 0.5);
            let span = Rect::from_x_y_ranges(at.x + x(chars.start)..=at.x + to, band.y_range());
            code_painter.rect_filled(span, 0.0, t.selected_code());
        }
        if let Some(pointer) = pointer.filter(|p| band.y_range().contains(p.y)) {
            let local = Vec2::new(pointer.x - at.x, height * 0.5);
            drawn.at = Some((k, galley.cursor_from_pos(local).index.0));
        }
        code_painter.galley(at, galley, t.text);
    }
    drawn
}

/// Looks up the line and the char nearest to `at` where [`lines`] drew them.
pub fn lines_at(
    ui: &Ui,
    (rect, gutter): (Rect, f32),
    scroll: f32,
    lines: &[Line],
    at: Pos2,
) -> Option<(usize, usize)> {
    let height = multifile::line_height(ui);
    let row = ((at.y - rect.top()) / height).floor();
    let (row, line) = lines.iter().enumerate().nth(row.max(0.0) as usize)?;
    let galley = ui.fonts_mut(|f| f.layout_job(colored(&theme(ui), line)));
    let x = at.x - (rect.left() + gutter - scroll);
    Some((row, galley.cursor_from_pos(Vec2::new(x, height * 0.5)).index.0))
}

/// The most bytes of a line that are drawn, because the line of a minified file would slow the frame.
const WIDEST: usize = 4_000;

/// Lays out the text of `line` in the colors of its tokens.
fn colored(t: &crate::Theme, line: &Line) -> LayoutJob {
    let text = &line.text[..line.text.floor_char_boundary(WIDEST)];
    let line = &Line { text, ..line.clone() };
    let plain = TextFormat::simple(FontId::monospace(CODE), t.text);
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut at = 0;
    for (bytes, token) in line.tokens {
        let whole =
            line.text.is_char_boundary(bytes.start) && line.text.is_char_boundary(bytes.end);
        if bytes.start < at || bytes.end > line.text.len() || !whole {
            continue;
        }
        job.append(&line.text[at..bytes.start], 0.0, plain.clone());
        job.append(&line.text[bytes.clone()], 0.0, crate::code::token_format(t, *token, &plain));
        at = bytes.end;
    }
    job.append(&line.text[at..], 0.0, plain);
    job
}

/// Draws the line between the two sides of a diff.
pub fn divider(ui: &Ui, x: f32, y: egui::Rangef) {
    ui.painter().vline(x, y, Stroke::new(1.0, theme(ui).line));
}

/// Draws the reason that a file has no lines to show.
pub fn note(ui: &Ui, (rect, gutter): (Rect, f32), words: &str) {
    let t = theme(ui);
    let galley = ui.painter().layout_no_wrap(words.to_owned(), FontId::proportional(HINT), t.muted);
    let at = crate::text::left_center(rect.left() + gutter, rect.center().y, &galley);
    ui.painter().galley(at, galley, Color32::PLACEHOLDER);
}

/// Fills `rect` with the ground of code.
pub fn ground(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, theme(ui).syntax.ground);
}

#[cfg(test)]
mod tests {
    use egui::{Event, vec2};

    use super::*;
    use crate::Theme;
    use crate::testing::{Screen, Screenshot, click_frames};

    const FILE: Heading = Heading {
        path: "features/git/mod.rs",
        tag: None,
        added: 5,
        removed: 2,
        untracked: false,
        hidden: false,
        narrows: true,
    };

    /// Presses the heading `file` where `at` says while the pointer is on it.
    fn press(file: Heading, at: impl Fn(&Screenshot) -> Pos2) -> Option<Press> {
        let screen = Screen::new(vec2(500.0, 22.0));
        let mut pressed = None;
        let mut draw = |events| {
            screen.draw(events, |ui| pressed = pressed.or(heading(ui, &file)));
        };
        draw(vec![Event::PointerMoved(pos2(300.0, 11.0))]);
        let shot = screen.draw(Vec::new(), |ui| _ = heading(ui, &file));
        click_frames(at(&shot)).into_iter().for_each(&mut draw);
        pressed
    }

    #[test]
    fn a_click_on_the_folder_widens_and_the_funnel_narrows_and_the_rest_of_the_heading_hides() {
        let start = |shot: &Screenshot| {
            let name = shot.texts.iter().find(|t| t.text.starts_with("mod.rs"));
            name.expect("the heading").rect.left_center()
        };
        assert_eq!(press(FILE, |shot| start(shot) + vec2(10.0, 0.0)), Some(Press::Toggle));
        assert_eq!(press(FILE, |shot| start(shot) + vec2(70.0, 0.0)), Some(Press::Widen));
        let funnel = |shot: &Screenshot| shot.find(icon::FUNNEL_SIMPLE).rect.center();
        assert_eq!(press(FILE, funnel), Some(Press::Narrow));
    }

    #[test]
    fn a_heading_shows_its_counts_or_that_git_does_not_track_the_file() {
        let screen = Screen::new(vec2(500.0, 22.0));
        let shot = screen.draw(Vec::new(), |ui| _ = heading(ui, &FILE));
        assert!(shot.has("mod.rsfeatures/git+5−2"), "{shot:?}");
        assert!(!shot.has(icon::FUNNEL_SIMPLE), "the keys wait for the pointer: {shot:?}");
        let new = Heading { untracked: true, ..FILE };
        let shot = screen.draw(Vec::new(), |ui| _ = heading(ui, &new));
        assert!(shot.has("mod.rsfeatures/gitUntracked"), "{shot:?}");
    }

    #[test]
    fn the_heading_of_a_hidden_file_shows_a_caret_and_keeps_its_counts() {
        let screen = Screen::new(vec2(500.0, 22.0));
        let shot = screen.draw(Vec::new(), |ui| _ = heading(ui, &FILE));
        assert!(!shot.has(icon::CARET_RIGHT), "{shot:?}");
        let hidden = Heading { hidden: true, ..FILE };
        let shot = screen.draw(Vec::new(), |ui| _ = heading(ui, &hidden));
        assert!(shot.has(icon::CARET_RIGHT) && shot.has("mod.rsfeatures/git+5−2"), "{shot:?}");
    }

    #[test]
    fn a_line_is_washed_and_marked_by_its_kind_and_the_pointer_finds_its_char() {
        let screen = Screen::new(vec2(300.0, 60.0));
        let t = Theme::dark();
        let line = |kind, staged| Line { kind, staged, text: "abcdef", ..Line::default() };
        let rows = [line(Kind::Same, false), line(Kind::Removed, false), line(Kind::Added, true)];
        let mut found = None;
        let shot = screen.draw(Vec::new(), |ui| {
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 60.0));
            found = lines(ui, (rect, 30.0), 0.0, &rows, Some(pos2(30.0 + 7.2 * 3.0, 24.0))).at;
        });
        assert_eq!(found, Some((1, 3)));
        let filled = |color: Color32| {
            let rects = shot.rects().filter(|r| r.fill == color);
            rects.map(|r| r.rect.width()).collect::<Vec<_>>()
        };
        assert_eq!(filled(t.old_line()), [300.0]);
        assert_eq!(filled(t.new_line()), [300.0]);
        assert_eq!(filled(t.change_mark(t.danger)), [5.0]);
        assert_eq!(filled(t.change_mark(t.success)), [1.0, 1.0]);
    }
}
