//! The grid of a terminal, which draws the cells, the images, the cursor, the selection and the marks of the prompts.

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use crate::theme::{self, CODE, Theme};

mod lines;

/// One cell of the grid as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub ch: char,
    pub style: lex::ansi::Style,
    /// Whether the character takes two columns, so that the cell after it draws nothing.
    pub wide: bool,
}

/// One row of the grid.
///
/// The row leaves out the second cell of each wide character.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// Whether the line wraps into the next row.
    pub wraps: bool,
}

/// The shape of the cursor that the app picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Block,
    Bar,
    Underline,
}

/// The cursor's place in the rows drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: usize,
    pub row: usize,
    pub shape: Shape,
    /// Whether the keys go elsewhere, so that the cursor is drawn hollow.
    pub hollow: bool,
}

/// The mark of a prompt in the gutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A faint dot for every prompt whose command did not fail.
    Dot,
    Failed,
}

/// The layer of a grid that a part of an image draws in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Under the colored grounds of cells.
    Grounds,
    /// Over the grounds and under the text.
    Text,
    /// Over the text.
    Top,
}

/// A part of an image that draws in one row of the grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    pub texture: egui::TextureId,
    /// The cell that the part is placed from.
    ///
    /// The cell is a row among the rows drawn and a column.
    pub cell: (usize, usize),
    /// The part's rect in points.
    ///
    /// The rect is measured from the top left of the cell.
    pub rect: Rect,
    /// The part of the texture that shows.
    pub uv: Rect,
    pub layer: Layer,
}

/// The character of a cell of a Unicode placeholder.
///
/// The character draws nothing because an image draws over it.
const PLACEHOLDER: char = '\u{10EEEE}';

/// A span of cells from a start up to an end.
///
/// Each end is a row among the rows drawn and a column.
pub type Span = ((usize, usize), (usize, usize));

/// The contents of a [`grid`].
pub struct Grid<'a> {
    pub id: egui::Id,
    pub rows: &'a [Row],
    pub cursor: Option<Cursor>,
    pub selection: Option<Span>,
    /// The matches of a find, and whether each is the current one.
    pub found: &'a [(Span, bool)],
    /// The links that underline while ⌘ is down.
    pub links: &'a [Span],
    /// The paths that strike through while ⌘ is down because their files or folders are gone.
    pub gone: &'a [Span],
    /// The width of the gutter of prompt marks at the left of the cells.
    pub gutter: f32,
    /// The marks of the prompts.
    ///
    /// Each mark goes with a row among the rows drawn.
    pub marks: &'a [(usize, Mark)],
    /// The row of the mark under the pointer.
    ///
    /// The prompt's row lights while the pointer is on its mark.
    pub lit: Option<usize>,
    /// Whether the grid recedes because its shell is not running.
    pub faded: bool,
    /// The parts of images, lowest first.
    pub pictures: &'a [Picture],
}

/// Measures the gutter of prompt marks.
pub fn gutter(ui: &Ui) -> f32 {
    cell(ui).x * 2.0
}

/// Where the mark of the prompt at `row` among the rows drawn sits, in a grid drawn in `rect` with a gutter.
pub fn mark_rect(ui: &Ui, rect: Rect, row: usize) -> Rect {
    let (cell, origin) = (cell(ui), origin(ui, rect, gutter(ui)));
    let top = origin.y + row as f32 * cell.y;
    Rect::from_min_max(
        Pos2::new(rect.left() + inset(ui) / 2.0, top),
        Pos2::new(origin.x - inset(ui) / 2.0, top + cell.y),
    )
}

/// Draws the [`skip::row`](crate::skip::row) of `lines` hidden lines on `row` of a grid in `rect`.
pub fn hidden(
    ui: &mut Ui,
    id: egui::Id,
    (rect, gutter): (Rect, f32),
    row: usize,
    (lines, shown): (usize, crate::skip::Extent),
) -> Option<crate::skip::Pick> {
    let at = row_rect(ui, rect, row);
    crate::skip::row(ui, id, (at, origin(ui, rect, gutter).x - rect.left()), lines, shown)
}

/// Where the row `row` of a grid in `rect` is, across the whole of the grid.
pub fn row_rect(ui: &Ui, rect: Rect, row: usize) -> Rect {
    let (cell, top) = (cell(ui), origin(ui, rect, 0.0).y);
    let y = |row: usize| top + row as f32 * cell.y;
    Rect::from_x_y_ranges(rect.x_range(), y(row)..=y(row + 1))
}

/// The time of the newest command that a shell started, drawn by [`timer`].
pub struct Timer<'a> {
    /// The row that the timer has to itself among the rows drawn.
    pub row: usize,
    pub state: crate::run_state::RunState,
    /// Whether the glyph of an ended command's state shows.
    pub glyph: bool,
    /// Whether an hourglass takes the place of the spinner, because the command waits for a person or runs long.
    pub waits: bool,
    /// The words before the time, such as `exit 2 · `.
    pub lead: &'a str,
    pub time: &'a str,
}

/// Draws `timer` at the right of its row of a grid drawn in `rect` with a gutter, like a notebook cell's status.
///
/// The row has no ground, since no cells run under it. The timer senses clicks and shows a face under the pointer.
pub fn timer(ui: &mut Ui, id: egui::Id, (rect, gutter): (Rect, f32), timer: &Timer) -> Response {
    let t = theme::theme(ui);
    let (face, parts) = timer_parts(ui, (rect, gutter), timer);
    let response = ui.interact(face, id, Sense::click()).on_hover_cursor(theme::key_cursor());
    if response.hovered() {
        ui.painter().rect_filled(face, f32::from(t.radius), t.surface);
    }
    for (at, galley, color, text) in parts {
        if timer.waits && text == crate::icon::CIRCLE_NOTCH {
            crate::glyph::glyph(ui, at, crate::icon::HOURGLASS, theme::SMALL, color);
        } else {
            ui.painter().add(crate::glyph::glyph_shape(ui, text, at.min, galley, color));
        }
    }
    response
}

/// Whether `timer` fits after `cols` columns of text at the right of its row of a grid drawn in `rect`.
pub fn timer_fits(ui: &Ui, (rect, gutter): (Rect, f32), cols: usize, timer: &Timer) -> bool {
    let reach = origin(ui, rect, gutter).x + cols as f32 * cell(ui).x;
    reach + theme::theme(ui).gap * 0.5 <= timer_parts(ui, (rect, gutter), timer).0.left()
}

/// A part of a timer, as a rect, a galley, a color and the text drawn.
type TimerPart<'a> = (Rect, std::sync::Arc<egui::Galley>, egui::Color32, &'a str);

/// Lays out the parts of `timer` leftward from the right of its row, and the face that they stand on.
fn timer_parts<'a>(
    ui: &Ui,
    (rect, gutter): (Rect, f32),
    timer: &Timer<'a>,
) -> (Rect, Vec<TimerPart<'a>>) {
    let t = theme::theme(ui);
    let (cell, origin) = (cell(ui), origin(ui, rect, gutter));
    let middle = origin.y + (timer.row as f32 + 0.5) * cell.y;
    let pad = t.gap * 0.75;
    let mut right = Pos2::new(rect.right() - inset(ui) - pad, middle);
    let words = [
        (timer.time, FontId::monospace(theme::HINT)),
        (timer.lead, FontId::proportional(theme::HINT)),
    ];
    let words: Vec<_> = words.into_iter().filter(|(text, _)| !text.is_empty()).collect();
    let count = words.len();
    let mut parts = crate::run_state::status(ui, &mut right, (timer.state, false), words);
    // The glyph is the last part, after the words.
    if !timer.glyph && timer.state != crate::run_state::RunState::Running {
        parts.truncate(count);
    }
    let covered = parts.iter().fold(Rect::NOTHING, |covered, (at, ..)| covered.union(*at));
    let height = cell.y - 2.0;
    let face = Rect::from_min_max(
        Pos2::new(covered.left() - pad, middle - height / 2.0),
        Pos2::new(covered.right() + pad, middle + height / 2.0),
    );
    (face, parts)
}

/// Measures a cell of the code view's font in points.
pub fn cell(ui: &Ui) -> Vec2 {
    let font = FontId::monospace(CODE);
    ui.fonts_mut(|f| Vec2::new(f.glyph_width(&font, ' '), f.row_height(&font)))
}

/// The columns and rows that fit in `size` after a gutter of `gutter`.
pub fn fits(ui: &Ui, size: Vec2, gutter: f32) -> (usize, usize) {
    let cell = cell(ui);
    let cols = ((size.x - gutter - inset(ui)) / cell.x).floor().max(2.0);
    let rows = ((size.y - inset(ui)) / cell.y).floor().max(1.0);
    (cols as usize, rows as usize)
}

/// The room around the cells.
fn inset(ui: &Ui) -> f32 {
    theme::theme(ui).gap
}

/// Where the cells of a grid drawn in `rect` start.
pub fn origin(ui: &Ui, rect: Rect, gutter: f32) -> Pos2 {
    let inset = inset(ui);
    Pos2::new(rect.left() + gutter + inset, rect.top() + inset / 2.0)
}

/// Finds the row and the column of the cell under `pos` in a grid drawn in `rect`.
///
/// The row counts among the rows drawn. Where `round` is set, a point past the middle of a cell gives the next column,
/// because a selection's edge goes between cells.
pub fn cell_at(ui: &Ui, rect: Rect, gutter: f32, pos: Pos2, round: bool) -> (isize, usize) {
    let (cell, origin) = (cell(ui), origin(ui, rect, gutter));
    let x = (pos.x - origin.x) / cell.x;
    let col = if round { x.round() } else { x.floor() }.max(0.0) as usize;
    let row = ((pos.y - origin.y) / cell.y).floor() as isize;
    (row, col)
}

/// Draws `grid` over the whole of `ui` on the code view's ground.
///
/// The grid senses clicks and drags and can take the keys.
pub fn grid(ui: &mut Ui, grid: &Grid) -> Response {
    let t = theme::theme(ui);
    let rect = ui.available_rect_before_wrap();
    let response = ui.interact(rect, grid.id, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, t.syntax.ground);
    let (cell, origin) = (cell(ui), origin(ui, rect, grid.gutter));
    let at = |row: usize, col: usize| origin + Vec2::new(col as f32 * cell.x, row as f32 * cell.y);
    let span_rects = |((from_row, from_col), (to_row, to_col)): Span| {
        let ends = grid.rows.len();
        (from_row..=to_row.min(ends.saturating_sub(1))).filter_map(move |row| {
            let start = if row == from_row { from_col } else { 0 };
            let end = if row == to_row { to_col } else { width(&grid.rows[row]) };
            (end > start).then(|| Rect::from_min_max(at(row, start), at(row + 1, end)))
        })
    };
    let pictures = |layer: Layer| {
        for picture in grid.pictures.iter().filter(|picture| picture.layer == layer) {
            let rect = picture.rect.translate(at(picture.cell.0, picture.cell.1).to_vec2());
            painter.image(picture.texture, rect, picture.uv, Color32::WHITE);
        }
    };
    pictures(Layer::Grounds);
    for (row, cells) in grid.rows.iter().enumerate() {
        grounds(&painter, &t, cells, |col| (at(row, col), at(row + 1, col)));
    }
    pictures(Layer::Text);
    if let Some(row) = grid.lit.filter(|&row| row < grid.rows.len()) {
        let band = Rect::from_min_max(
            Pos2::new(rect.left(), at(row, 0).y),
            Pos2::new(rect.right(), at(row + 1, 0).y),
        );
        painter.rect_filled(band, 0.0, t.hover_wash());
    }
    for &(row, mark) in grid.marks {
        let middle = mark_rect(ui, rect, row).center();
        match mark {
            Mark::Dot => _ = painter.circle_filled(middle, 1.5, t.subtle),
            Mark::Failed => _ = painter.circle_filled(middle, 3.0, t.danger),
        }
    }
    if let Some(selection) = grid.selection {
        for rect in span_rects(selection) {
            painter.rect_filled(rect, 0.0, t.selected_code());
        }
    }
    for &(span, current) in grid.found {
        let fill = if current { t.found_current } else { t.found() };
        for rect in span_rects(span) {
            painter.rect_filled(rect, 0.0, fill);
        }
    }
    for (row, cells) in grid.rows.iter().enumerate() {
        text(&painter, &t, cells, |col| (at(row, col), at(row + 1, col)), cell);
    }
    pictures(Layer::Top);
    for &span in grid.links {
        for rect in span_rects(span) {
            painter.hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, t.accent));
        }
    }
    for &span in grid.gone {
        for rect in span_rects(span) {
            painter.hline(rect.x_range(), rect.center().y, Stroke::new(1.0, t.muted));
        }
    }
    if let Some(cursor) = grid.cursor.filter(|c| c.row < grid.rows.len()) {
        let cells = &grid.rows[cursor.row].cells;
        let (shown, wide) = column(cells, cursor.col);
        let width = if wide { cell.x * 2.0 } else { cell.x };
        let rect = Rect::from_min_size(at(cursor.row, cursor.col), Vec2::new(width, cell.y));
        match (cursor.shape, cursor.hollow) {
            (_, true) => {
                _ = painter.rect_stroke(
                    rect.shrink(0.5),
                    0.0,
                    Stroke::new(1.0, t.text),
                    egui::StrokeKind::Inside,
                )
            }
            (Shape::Block, false) => {
                painter.rect_filled(rect, 0.0, t.text);
                if let Some(c) = shown.filter(|c| !c.ch.is_whitespace()) {
                    let end = at(cursor.row + 1, cursor.col + if wide { 2 } else { 1 });
                    let cell = Rect::from_min_max(rect.min, end);
                    if !figure(&painter, c.ch, cell, t.syntax.ground) {
                        let galley = painter.layout_no_wrap(
                            c.ch.into(),
                            font(c.style.bold),
                            t.syntax.ground,
                        );
                        painter.galley(rect.min, galley, t.syntax.ground);
                    }
                }
            }
            (Shape::Bar, false) => {
                painter.rect_filled(rect.with_max_x(rect.left() + 2.0), 0.0, t.text);
            }
            (Shape::Underline, false) => {
                painter.rect_filled(rect.with_min_y(rect.bottom() - 2.0), 0.0, t.text);
            }
        }
    }
    if grid.faded {
        painter.rect_filled(rect, 0.0, t.syntax.ground.gamma_multiply(0.4));
    }
    response
}

/// The columns that `row` takes.
fn width(row: &Row) -> usize {
    row.cells.iter().map(|cell| if cell.wide { 2 } else { 1 }).sum()
}

/// The cell that starts at column `col` of `cells`, and whether it is wide.
fn column(cells: &[Cell], col: usize) -> (Option<&Cell>, bool) {
    let mut at = 0;
    for cell in cells {
        if at == col {
            return (Some(cell), cell.wide);
        }
        at += if cell.wide { 2 } else { 1 };
        if at > col {
            break;
        }
    }
    (None, false)
}

fn font(bold: bool) -> FontId {
    let family = if bold { theme::terminal_bold() } else { theme::terminal() };
    FontId::new(CODE, family)
}

/// Picks the text and ground colors of `style`.
///
/// The ground is none where the grid's own ground shows.
fn colors(t: &Theme, style: &lex::ansi::Style) -> (Color32, Option<Color32>) {
    let fg = style.fg.map_or(t.text, |c| t.ansi(c));
    let bg = style.bg.map(|c| t.ansi_ground(c));
    let (fg, bg) = match style.inverse {
        true => (bg.unwrap_or(t.syntax.ground), Some(fg)),
        false => (fg, bg),
    };
    let fg = if style.dim { fg.lerp_to_gamma(bg.unwrap_or(t.syntax.ground), 0.5) } else { fg };
    (fg, bg)
}

/// Fills the ground of each cell of `row` that has a color of its own.
///
/// `at` gives the top left of the cell at a column, and the top left of the cell under it.
fn grounds(painter: &egui::Painter, t: &Theme, row: &Row, at: impl Fn(usize) -> (Pos2, Pos2)) {
    let mut col = 0;
    for c in &row.cells {
        let span = if c.wide { 2 } else { 1 };
        if let (_, Some(bg)) = colors(t, &c.style) {
            painter.rect_filled(Rect::from_min_max(at(col).0, at(col + span).1), 0.0, bg);
        }
        col += span;
    }
}

/// Draws the characters of `row`.
///
/// A run of plain characters of one style is laid out as one text. Any other character is laid out alone at its own
/// column, so that a glyph from a fallback font of another width cannot move the characters after it.
///
/// `at` gives the top left of the cell at a column, and the top left of the cell under it.
fn text(
    painter: &egui::Painter,
    t: &Theme,
    row: &Row,
    at: impl Fn(usize) -> (Pos2, Pos2),
    cell: Vec2,
) {
    let mut col = 0;
    let mut run: Option<(usize, lex::ansi::Style, String)> = None;
    let flush = |run: &mut Option<(usize, lex::ansi::Style, String)>| {
        let Some((start, style, text)) = run.take() else { return };
        if text.trim().is_empty() && !style.underline && !style.strike {
            return;
        }
        let (fg, _) = colors(t, &style);
        let format = TextFormat {
            font_id: font(style.bold),
            color: fg,
            italics: style.italic,
            underline: if style.underline { Stroke::new(1.0, fg) } else { Stroke::NONE },
            strikethrough: if style.strike { Stroke::new(1.0, fg) } else { Stroke::NONE },
            ..Default::default()
        };
        let mut job = LayoutJob::single_section(text, format);
        job.wrap.max_width = f32::INFINITY;
        let galley = painter.layout_job(job);
        painter.galley(at(start).0, galley, fg);
    };
    for c in &row.cells {
        let plain = c.ch.is_ascii() && !c.wide;
        let span = if c.wide { 2 } else { 1 };
        match &mut run {
            Some((_, style, text)) if plain && *style == c.style => text.push(c.ch),
            _ if plain => {
                flush(&mut run);
                run = Some((col, c.style, c.ch.to_string()));
            }
            _ if c.ch == PLACEHOLDER => flush(&mut run),
            _ => {
                flush(&mut run);
                let (fg, _) = colors(t, &c.style);
                let bounds = Rect::from_min_max(at(col).0, at(col + span).1);
                if !figure(painter, c.ch, bounds, fg) {
                    // A wide character is centred over its two columns.
                    let galley = painter.layout_no_wrap(c.ch.into(), font(c.style.bold), fg);
                    let left = (cell.x * span as f32 - galley.size().x) / 2.0;
                    painter.galley(bounds.min + Vec2::new(left, 0.0), galley, fg);
                }
            }
        }
        col += span;
    }
    flush(&mut run);
}

/// Draws `ch` in `cell` from the cell's edges rather than from a font, and whether it is a character drawn so.
///
/// A block, a line or a piece of a tall bracket is drawn so that it meets the one in the next cell without a seam.
fn figure(painter: &egui::Painter, ch: char, cell: Rect, color: Color32) -> bool {
    block(painter, ch, cell, color) || lines::draw(painter, ch, cell, color)
}

/// Fills the parts of `cell` that the block element `ch` covers, and whether `ch` is one.
///
/// A block is drawn from the edges of its cell rather than from a font, so that two blocks meet without a seam.
fn block(painter: &egui::Painter, ch: char, cell: Rect, color: Color32) -> bool {
    // Each part is a rect in eighths of the cell, as its left, top, right and bottom.
    let quadrants = |mask: u8| {
        let parts = [(0, 0, 4, 4), (4, 0, 8, 4), (0, 4, 4, 8), (4, 4, 8, 8)];
        (0..4).filter(move |bit| mask & (1 << bit) != 0).map(move |bit| parts[bit])
    };
    let code = ch as u32;
    let (parts, alpha): (Vec<(u32, u32, u32, u32)>, f32) = match ch {
        '\u{2580}' => (vec![(0, 0, 8, 4)], 1.0),
        '\u{2581}'..='\u{2588}' => (vec![(0, 0x2588 - code, 8, 8)], 1.0),
        '\u{2589}'..='\u{258F}' => (vec![(0, 0, 0x2590 - code, 8)], 1.0),
        '\u{2590}' => (vec![(4, 0, 8, 8)], 1.0),
        '\u{2591}'..='\u{2593}' => (vec![(0, 0, 8, 8)], (code - 0x2590) as f32 / 4.0),
        '\u{2594}' => (vec![(0, 0, 8, 1)], 1.0),
        '\u{2595}' => (vec![(7, 0, 8, 8)], 1.0),
        // Each mask has a bit for the upper left, the upper right, the lower left and the lower right.
        '\u{2596}'..='\u{259F}' => {
            const MASKS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            (quadrants(MASKS[(code - 0x2596) as usize]).collect(), 1.0)
        }
        _ => return false,
    };
    let color = color.gamma_multiply(alpha);
    // The ends of a lerp are exact, so a part that reaches the cell's edge lands where the next cell starts.
    let point = |x: u32, y: u32| {
        Pos2::new(
            egui::lerp(cell.x_range(), x as f32 / 8.0),
            egui::lerp(cell.y_range(), y as f32 / 8.0),
        )
    };
    for (left, top, right, bottom) in parts {
        painter.rect_filled(Rect::from_min_max(point(left, top), point(right, bottom)), 0.0, color);
    }
    true
}

/// The colors that a terminal reports to an app as red, green and blue.
///
/// The colors are the text, the ground, the cursor and the 16 colors of the palette.
pub fn answers(ui: &Ui) -> ([u8; 3], [u8; 3], [u8; 3], [[u8; 3]; 16]) {
    let t = theme::theme(ui);
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    let palette = std::array::from_fn(|i| rgb(t.ansi(lex::ansi::Color::Ansi(i as u8))));
    (rgb(t.text), rgb(t.syntax.ground), rgb(t.text), palette)
}

/// Measures the row under a grid that reports the shell's end.
pub fn ended_height(ui: &Ui) -> f32 {
    let t = theme::theme(ui);
    t.row + t.gap
}

/// Draws the row in `rect` that reports how the shell ended.
///
/// The row uses the danger color where `danger` is set, and has a Restart key.
///
/// Returns whether Restart was pressed.
pub fn ended(ui: &mut Ui, rect: Rect, words: &str, danger: bool) -> bool {
    let t = theme::theme(ui);
    ui.painter().rect_filled(rect, 0.0, t.syntax.ground);
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, t.line));
    let inner = rect.shrink2(Vec2::new(t.gap * 2.0, 0.0));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(layout));
    row.spacing_mut().item_spacing.x = t.gap;
    let color = if danger { t.danger } else { t.muted };
    row.label(egui::RichText::new(words).size(theme::HINT).color(color));
    crate::link::action_link(&mut row, "Restart").clicked()
}

#[cfg(test)]
mod tests {
    use egui::epaint::Shape;

    use super::*;
    use crate::testing;

    fn row(text: &str, style: lex::ansi::Style) -> Row {
        let cells = text.chars().map(|ch| Cell { ch, style, wide: false }).collect();
        Row { cells, wraps: false }
    }

    /// Draws `rows` in red, and gives the shapes that were drawn and the red that fills them.
    fn drawn(rows: &[Row]) -> (Vec<egui::epaint::ClippedShape>, Color32) {
        let fill = theme::Theme::dark().ansi(lex::ansi::Color::Ansi(1));
        let (_, shapes) = testing::frame(Vec2::new(400.0, 200.0), |ui| {
            let id = egui::Id::unique("grid");
            let found = [];
            let contents = Grid {
                id,
                rows,
                cursor: None,
                selection: None,
                found: &found,
                links: &[],
                gone: &[],
                gutter: 0.0,
                marks: &[],
                lit: None,
                faded: false,
                pictures: &[],
            };
            grid(ui, &contents);
        });
        (shapes, fill)
    }

    fn red() -> lex::ansi::Style {
        lex::ansi::Style { fg: Some(lex::ansi::Color::Ansi(1)), ..Default::default() }
    }

    /// The rects that `shapes` fill with `fill`.
    fn filled(shapes: &[egui::epaint::ClippedShape], fill: Color32) -> Vec<Rect> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_blocks_of_a_picture_fill_their_cells_and_meet_without_a_seam() {
        let (shapes, fill) = drawn(&[row(" ▐▛███▜▌", red()), row("▝▜█████▛▘", red())]);
        assert!(testing::texts(&shapes).iter().all(|text| text.text.trim().is_empty()));
        let blocks = filled(&shapes, fill);
        let fulls: Vec<Rect> = blocks.iter().copied().filter(|r| r.height() > 10.0).collect();
        // The full blocks of the upper row are side by side, each taking up where the last ends.
        assert!(fulls[1..4].windows(2).all(|pair| pair[0].right() == pair[1].left()), "{fulls:?}");
        // The lower row starts where the upper ends.
        let upper = fulls[2];
        let lower = fulls.iter().find(|r| r.top() > upper.top()).copied();
        assert_eq!(lower.map(|r| r.top()), Some(upper.bottom()));
    }

    #[test]
    fn the_lines_of_a_box_and_a_tall_bracket_meet_across_cells_without_a_seam() {
        let (shapes, fill) = drawn(&[row("┌──", red()), row("│⎛", red()), row("│⎝", red())]);
        assert!(testing::texts(&shapes).iter().all(|text| text.text.trim().is_empty()));
        let lines = filled(&shapes, fill);
        let mut runs: Vec<Rect> =
            lines.iter().copied().filter(|r| r.width() > r.height()).collect();
        runs.sort_by(|a, b| a.left().total_cmp(&b.left()));
        // The run along the top takes up in each cell where the last one ends.
        assert!(runs.windows(2).all(|pair| pair[0].right() == pair[1].left()), "{runs:?}");
        // Each stem starts where the one above it ends.
        let mut stems: Vec<Rect> =
            lines.iter().copied().filter(|r| r.height() > r.width()).collect();
        stems.sort_by(|a, b| a.left().total_cmp(&b.left()).then(a.top().total_cmp(&b.top())));
        let columns: Vec<&[Rect]> = stems.chunk_by(|a, b| a.left() == b.left()).collect();
        assert_eq!(columns.len(), 2, "{stems:?}");
        for column in columns {
            assert!(column.windows(2).all(|pair| pair[0].bottom() == pair[1].top()), "{column:?}");
        }
    }

    /// Draws `timer` in a grid without a gutter, and gives the shapes that were drawn.
    fn timed(timer: &Timer) -> Vec<egui::epaint::ClippedShape> {
        testing::frame(Vec2::new(400.0, 200.0), |ui| {
            let rect = ui.available_rect_before_wrap();
            super::timer(ui, egui::Id::unique("timer"), (rect, 0.0), timer);
        })
        .1
    }

    #[test]
    fn a_timer_draws_on_its_own_row_without_a_ground() {
        let t = theme::Theme::dark();
        let timer = |row| Timer {
            row,
            state: crate::run_state::RunState::Running,
            glyph: true,
            waits: false,
            lead: "",
            time: "12s",
        };
        let at = |row| {
            let shapes = timed(&timer(row));
            assert!(filled(&shapes, t.sunken).is_empty() && filled(&shapes, t.surface).is_empty());
            testing::texts(&shapes)
                .into_iter()
                .find(|text| text.text == "12s")
                .expect("the time")
                .rect
        };
        let (first, second, third) = (at(0).top(), at(1).top(), at(2).top());
        assert!(
            second > first && (third - second - (second - first)).abs() < 0.01,
            "{first} {second} {third}"
        );
    }

    #[test]
    fn an_ended_timer_hides_its_glyph_and_keeps_its_words() {
        let timer = |glyph| Timer {
            row: 0,
            state: crate::run_state::RunState::Failed,
            glyph,
            waits: false,
            lead: "exit 2 · ",
            time: "3.1s",
        };
        let texts = |glyph| {
            let shapes = timed(&timer(glyph));
            testing::texts(&shapes).into_iter().map(|text| text.text).collect::<Vec<_>>()
        };
        assert!(texts(true).iter().any(|text| text == crate::icon::X_CIRCLE));
        let hidden = texts(false);
        assert!(!hidden.iter().any(|text| text == crate::icon::X_CIRCLE), "{hidden:?}");
        assert!(
            hidden.iter().any(|text| text == "3.1s")
                && hidden.iter().any(|text| text == "exit 2 · ")
        );
    }
}
