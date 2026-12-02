//! A page of files below each other, such as the matches of a search or the changes of a folder.
//!
//! A [`Multifile`] lays each file out as a heading over its parts, and draws only those in view. The view that
//! owns the page lists the parts and draws them.

use egui::{Color32, FontId, Painter, Rect, Ui, UiBuilder, vec2};

use crate::text::left_center;
use crate::theme::{CODE, GUTTER, theme};

/// The heights that a page is laid out with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub heading: f32,
    pub line: f32,
    pub gap: f32,
}

impl Sizes {
    pub fn from_ui(ui: &Ui) -> Self {
        let t = theme(ui);
        Self { heading: t.row, line: line_height(ui), gap: t.gap }
    }
}

/// The look of a page. The spaces are in gaps of the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    /// The space over a heading.
    pub above: f32,
    /// The space between a heading and its parts.
    pub under: f32,
    /// The space after a file.
    pub below: f32,
    /// Whether a heading stays at the top while its file scrolls.
    pub pins: bool,
    /// Whether the last file can scroll to the top as any other can.
    pub spare: bool,
}

/// A file of a [`Multifile`].
#[derive(Debug)]
pub struct File<F, P> {
    pub file: F,
    top: f32,
    bottom: f32,
    /// The parts by their tops and their heights.
    parts: Vec<(f32, f32, P)>,
}

impl<F, P> File<F, P> {
    pub fn parts(&self) -> impl Iterator<Item = &P> {
        self.parts.iter().map(|(.., part)| part)
    }
}

/// The files of a page as laid out.
#[derive(Debug)]
pub struct Multifile<F, P> {
    pub files: Vec<File<F, P>>,
    sizes: Sizes,
    style: Style,
    height: f32,
}

impl<F, P> Multifile<F, P> {
    pub fn new(sizes: Sizes, style: Style) -> Self {
        Self { files: Vec::new(), sizes, style, height: 0.0 }
    }

    pub fn sizes(&self) -> Sizes {
        self.sizes
    }

    /// Puts `file` under the others. Each of its `parts` comes after its height in lines.
    pub fn push(&mut self, file: F, parts: impl IntoIterator<Item = (usize, P)>) {
        let Sizes { heading, line, gap } = self.sizes;
        let top = self.height + gap * self.style.above;
        let start = top + heading + gap * self.style.under;
        let mut at = start;
        let place = |(lines, part)| {
            let (top, tall) = (at, lines as f32 * line);
            at += tall;
            (top, tall, part)
        };
        let parts: Vec<_> = parts.into_iter().map(place).collect();
        let end = if parts.is_empty() { top + heading } else { at };
        self.height = end + gap * self.style.below;
        self.files.push(File { file, top, bottom: self.height, parts });
    }

    /// Measures how far the page scrolls to bring the heading of `file` to the top.
    pub fn heading_top(&self, file: &File<F, P>) -> f32 {
        file.top - self.sizes.gap * self.style.above
    }

    /// Measures how far down the page a line of `file` is.
    ///
    /// `line` finds the index of the line in the part that has it.
    pub fn line_top(&self, file: &File<F, P>, line: impl Fn(&P) -> Option<usize>) -> Option<f32> {
        let mut parts = file.parts.iter();
        parts.find_map(|(top, _, part)| Some(top + line(part)? as f32 * self.sizes.line))
    }

    /// Finds the file at the top of the page scrolled to `offset`, and its parts under the heading.
    ///
    /// Each part comes with the index of its first line that shows.
    pub fn first(&self, offset: f32) -> Option<(&F, impl Iterator<Item = (&P, usize)>)> {
        let file = self.files.iter().find(|file| file.bottom >= offset)?;
        let from = offset + self.sizes.heading;
        let parts = file.parts.iter().filter(move |(top, tall, _)| top + tall > from);
        let line = self.sizes.line;
        let first = move |top: f32| ((from - top).max(0.0) / line) as usize;
        Some((&file.file, parts.map(move |(top, _, part)| (part, first(*top)))))
    }

    /// Draws the page scrolled to `offset` where it is some, and gives the offset that the page ends up at.
    ///
    /// `draw` gets the room of each heading and part in view. The part is none for a heading.
    pub fn show(
        &self,
        ui: &mut Ui,
        salt: &str,
        offset: Option<f32>,
        mut draw: impl FnMut(&mut Ui, &F, Option<&P>),
    ) -> f32 {
        let last = self.files.last().map_or(0.0, |file| file.bottom - self.heading_top(file));
        let spare = if self.style.spare { (ui.available_height() - last).max(0.0) } else { 0.0 };
        let mut area = crate::scrolled(ui).id_salt(salt).auto_shrink(false);
        if let Some(offset) = offset {
            area = area.vertical_scroll_offset(offset.max(0.0));
        }
        let output = area.show_viewport(ui, |ui, viewport| {
            let (origin, width) = (ui.max_rect().min, ui.available_width());
            ui.set_height(self.height + spare);
            let seen =
                |top: f32, tall: f32| top + tall >= viewport.top() && top <= viewport.bottom();
            let mut room = |top: f32, tall: f32, salt: (usize, usize)| {
                let rect = Rect::from_min_size(origin + vec2(0.0, top), vec2(width, tall));
                ui.new_child(UiBuilder::new().max_rect(rect).id_salt(salt))
            };
            let files = || {
                let files = self.files.iter().enumerate();
                files.filter(|(_, file)| seen(file.top, file.bottom - file.top))
            };
            for (at, file) in files() {
                for (k, (top, tall, part)) in file.parts.iter().enumerate() {
                    if seen(*top, *tall) {
                        draw(&mut room(*top, *tall, (at, k + 1)), &file.file, Some(part));
                    }
                }
            }
            // The headings are drawn last, so that the parts scroll under the one that stays at the top.
            for (at, file) in files() {
                let heading = self.sizes.heading;
                let pinned = viewport.top().min(file.bottom - heading);
                let top = if self.style.pins { file.top.max(pinned) } else { file.top };
                let mut ui = room(top, heading, (at, 0));
                if self.style.pins {
                    ui.painter().rect_filled(ui.max_rect(), 0.0, theme(&ui).syntax.ground);
                }
                draw(&mut ui, &file.file, None);
            }
            viewport.top()
        });
        output.inner
    }
}

/// Measures the height of a line of code.
pub fn line_height(ui: &Ui) -> f32 {
    ui.fonts_mut(|f| f.row_height(&FontId::monospace(CODE)))
}

/// Measures the gutter of line numbers of up to `digits` digits.
pub fn gutter(ui: &Ui, digits: usize) -> f32 {
    let font = FontId::monospace(GUTTER);
    let digit = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
    (digits as f32 * digit + theme(ui).gap * 2.0).round()
}

/// Draws the number of the line at `index` in the `gutter` of `band`.
pub(crate) fn number(
    ui: &Ui,
    painter: &Painter,
    (band, gutter): (Rect, f32),
    index: usize,
    color: Color32,
) {
    let font = FontId::monospace(GUTTER);
    let number = painter.layout_no_wrap((index + 1).to_string(), font, color);
    let right = band.left() + gutter - theme(ui).gap;
    painter.galley(left_center(right - number.size().x, band.center().y, &number), number, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Screen;

    const SIZES: Sizes = Sizes { heading: 20.0, line: 10.0, gap: 4.0 };

    /// Stacks files of `lines` lines each.
    fn multifile(style: Style, lines: &[usize]) -> Multifile<usize, usize> {
        let mut multifile = Multifile::new(SIZES, style);
        for (at, &count) in lines.iter().enumerate() {
            multifile.push(at, (count > 0).then_some((count, count)));
        }
        multifile
    }

    /// Lists the tops of the headings and the parts that a page of 100 points draws at `offset`.
    fn drawn(multifile: &Multifile<usize, usize>, offset: f32) -> Vec<(usize, bool, f32)> {
        let screen = Screen::new(vec2(200.0, 100.0));
        let mut found = Vec::new();
        // An offset past the end is clamped on the frame after it.
        for offset in [Some(offset), None] {
            screen.draw(Vec::new(), |ui| {
                found.clear();
                multifile.show(ui, "multifile", offset, |ui, &file, part| {
                    found.push((file, part.is_none(), ui.max_rect().top()));
                });
            });
        }
        found
    }

    #[test]
    fn a_file_without_parts_leaves_out_the_space_under_its_heading() {
        let style = Style { above: 1.0, under: 2.0, below: 3.0, ..Style::default() };
        let multifile = multifile(style, &[2, 0, 1]);
        let tops: Vec<f32> = multifile.files.iter().map(|file| file.top).collect();
        assert_eq!(tops, [4.0, 68.0, 104.0]);
        assert_eq!(multifile.files[0].parts, [(32.0, 20.0, 2)]);
        assert_eq!(multifile.height, 154.0);
    }

    #[test]
    fn only_the_files_in_view_are_drawn_and_a_pinned_heading_stays_at_the_top() {
        let files = [30, 30, 30];
        let loose = drawn(&multifile(Style::default(), &files), 100.0);
        assert_eq!(loose, [(0, false, -80.0), (0, true, -100.0)]);
        let pinned = drawn(&multifile(Style { pins: true, ..Style::default() }, &files), 100.0);
        assert_eq!(pinned, [(0, false, -80.0), (0, true, 0.0)]);
        let pushed = drawn(&multifile(Style { pins: true, ..Style::default() }, &files), 310.0);
        assert_eq!(pushed[2..], [(0, true, -10.0), (1, true, 10.0)], "the next heading pushes it");
    }

    #[test]
    fn the_last_file_reaches_the_top_only_with_spare_room() {
        let top = |spare| {
            let multifile = multifile(Style { spare, ..Style::default() }, &[30, 1]);
            drawn(&multifile, multifile.heading_top(&multifile.files[1])).last().unwrap().2
        };
        assert_eq!((top(true), top(false)), (0.0, 70.0));
    }

    #[test]
    fn a_line_is_found_from_its_part_and_from_the_offset_of_the_page() {
        let multifile = multifile(Style::default(), &[5, 5]);
        let top = multifile.line_top(&multifile.files[1], |_| Some(3));
        assert_eq!(top, Some(120.0));
        let (file, mut parts) = multifile.first(100.0).unwrap();
        assert_eq!((*file, parts.next()), (1, Some((&5, 3))));
    }
}
