//! The cells of a terminal, kept by `avt`.
//!
//! This is the only module that imports `avt`, so an upgrade of `avt` changes only this module.

use std::borrow::Cow;

use avt::ansi::{AnsiMode, CtcOp, DecMode, EdScope, ElScope, Function, SgrOp, TbcScope};
use avt::{Charset, Color, Observation, Observer, ScreenKind};
use lex::ansi::Style;
use ui::terminal::{Cell, Row};
use vte::ansi::{Attr, ClearMode, LineClearMode, StandardCharset, TabulationClearMode};

/// A place in the grid that moves with its cell through scrolling, edits and reflow.
///
/// It no longer resolves once its cell is erased or leaves the scrollback.
pub(crate) struct Anchor {
    cell: avt::Anchor,
    /// Whether the anchor resolves to the cell right of `cell`.
    next: bool,
}

/// A cell by line and column.
///
/// The line counts from the first line that the scrollback keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Point {
    pub(crate) line: usize,
    pub(crate) col: usize,
}

pub(crate) struct Grid {
    terminal: avt::Terminal,
    /// The text that the app printed since the last call that was not a print.
    printing: String,
    /// The count of lines that left the top of the scrollback since the grid began.
    evicted: usize,
    /// Counts the calls that changed the grid, so that a point resolved from an anchor can be kept until the next.
    changes: u64,
}

/// Counts the rows that leave the scrollback.
struct Evictions<'a>(&'a mut usize);

impl Observer for Evictions<'_> {
    type Output = ();

    fn evicted(&mut self, _context: &mut Observation<'_>, _row: &avt::Row) {
        *self.0 += 1;
    }

    fn end(&mut self, _context: &mut Observation<'_>) {}
}

impl Grid {
    /// Creates a grid of `cols` and `rows` that keeps `scrollback` lines above the screen.
    pub(crate) fn new(cols: usize, rows: usize, scrollback: usize) -> Grid {
        let terminal = avt::Terminal::with_scrollback(cols.max(1), rows.max(1), Some(scrollback));
        #[expect(clippy::unreachable, reason = "avt refuses only a size of zero")]
        let terminal = terminal.unwrap_or_else(|_| unreachable!("the size is at least one"));
        Grid { terminal, printing: String::new(), evicted: 0, changes: 0 }
    }

    pub(crate) fn print(&mut self, c: char) {
        self.printing.push(c);
    }

    /// Writes the text that waits to be printed.
    pub(crate) fn flush(&mut self) {
        if !self.printing.is_empty() {
            let text = std::mem::take(&mut self.printing);
            self.execute(Function::Print(Cow::Owned(text)));
        }
    }

    fn execute(&mut self, function: Function<'_>) {
        if !self.printing.is_empty() && !matches!(function, Function::Print(_)) {
            self.flush();
        }
        self.changes += 1;
        self.terminal.execute_with(function, Evictions(&mut self.evicted));
    }

    pub(crate) fn resize(&mut self, cols: usize, rows: usize) {
        self.flush();
        self.changes += 1;
        self.terminal.resize_with(cols.max(1), rows.max(1), Evictions(&mut self.evicted));
    }

    pub(crate) fn changes(&self) -> u64 {
        self.changes
    }

    /// Measures the screen in columns and rows.
    pub(crate) fn size(&self) -> (usize, usize) {
        self.terminal.size()
    }

    /// Whether the alternate screen of a full-screen app shows.
    pub(crate) fn alternate(&self) -> bool {
        self.terminal.active_screen_kind() == ScreenKind::Alternate
    }

    /// The lines that the scrollback keeps above the screen.
    pub(crate) fn history(&self) -> usize {
        let all = self.terminal.screen().all_rows().size_hint().0;
        all.saturating_sub(self.size().1)
    }

    /// Counts the lines that left the top of the scrollback since the grid began.
    ///
    /// A [`Point`] counts from the first line kept, so a point kept across a frame moves up by the lines evicted.
    pub(crate) fn evicted(&self) -> usize {
        self.evicted
    }

    /// Locates the cursor by column and row while the cursor shows.
    pub(crate) fn cursor(&self) -> Option<(usize, usize)> {
        let cursor = self.terminal.cursor();
        let (cols, _) = self.size();
        cursor.visible.then_some((cursor.col.min(cols.saturating_sub(1)), cursor.row))
    }

    /// Locates the cursor by column and row, even while the cursor is hidden.
    pub(crate) fn cursor_at(&self) -> (usize, usize) {
        let cursor = self.terminal.cursor();
        (cursor.col, cursor.row)
    }

    /// Reads the rows of the lines from `from` to `to`.
    pub(crate) fn rows(&self, from: usize, to: usize) -> Vec<Row> {
        let all = self.terminal.screen().all_rows();
        all.skip(from).take(to.saturating_sub(from)).map(row).collect()
    }

    /// Reads every row of the main screen with its scrollback, even while the alternate screen shows.
    pub(crate) fn primary_rows(&self) -> Vec<Row> {
        self.terminal.primary_screen().all_rows().map(row).collect()
    }

    /// Reads the text from `from` up to `to`.
    ///
    /// A line end parts two lines unless the first wraps to the second.
    /// The spaces at the end of a line that does not wrap are left out, since they are the line's blank cells.
    pub(crate) fn text_between(&self, from: Point, to: Point) -> String {
        let mut text = String::new();
        if to < from {
            return text;
        }
        let rows = self.terminal.screen().all_rows().skip(from.line);
        for (line, row) in (from.line..=to.line).zip(rows) {
            let start = if line == from.line { from.col } else { 0 };
            let end = if line == to.line { to.col } else { usize::MAX };
            let cells = row.cells().iter().take(end).skip(start);
            // A cell of an image reads as a blank.
            let char = |cell: &avt::Cell| match cell.char() {
                super::images::PLACEHOLDER => ' ',
                c => c,
            };
            let segment: String = cells.filter(|cell| cell.width() > 0).map(char).collect();
            let wraps = row.wraps_to_next();
            text.push_str(if wraps || line == to.line { &segment } else { segment.trim_end() });
            if line < to.line && !wraps {
                text.push('\n');
            }
        }
        text
    }

    pub(crate) fn anchor_at_cursor(&mut self) -> Anchor {
        self.flush();
        Anchor { cell: self.terminal.anchor_at_cursor(), next: false }
    }

    /// Anchors the cursor through the cell before it.
    ///
    /// A line editor erases from the cursor as it redraws, which would drop an anchor on the cursor's own cell.
    pub(crate) fn anchor_before_cursor(&mut self) -> Anchor {
        self.flush();
        let mut position = self.terminal.cursor_position();
        if position.col == 0 {
            return self.anchor_at_cursor();
        }
        position.col -= 1;
        match self.terminal.anchor_at(position) {
            Some(cell) => Anchor { cell, next: true },
            None => self.anchor_at_cursor(),
        }
    }

    /// Anchors the cell at `col` on the cursor's row.
    pub(crate) fn anchor_at_col(&mut self, col: usize) -> Anchor {
        let (_, row) = self.cursor_at();
        self.anchor_at(col, row).unwrap_or_else(|| self.anchor_at_cursor())
    }

    /// Anchors the cell at `col` and `row` of the screen.
    ///
    /// It is none where the screen does not have that cell.
    pub(crate) fn anchor_at(&mut self, col: usize, row: usize) -> Option<Anchor> {
        self.flush();
        let screen = self.terminal.active_screen_kind();
        let row = isize::try_from(row).ok()?;
        let cell = self.terminal.anchor_at(avt::Position { screen, col, row })?;
        Some(Anchor { cell, next: false })
    }

    /// Whether either screen still keeps the cell of `anchor`.
    pub(crate) fn alive(&self, anchor: &Anchor) -> bool {
        self.terminal.resolve(&anchor.cell).is_some()
    }

    /// Lists the cells of Unicode placeholders on the lines from `from` to `to`, in order.
    ///
    /// Each cell gives the image id in its foreground color, as an index of the 256 colors or as 24 bits of red, green
    /// and blue. A cell without a foreground color is left out.
    pub(crate) fn placeholders(&self, from: usize, to: usize) -> Vec<(Point, u32)> {
        let rows = self.terminal.screen().all_rows().skip(from).take(to.saturating_sub(from));
        let mut cells = Vec::new();
        for (line, row) in (from..).zip(rows) {
            for (col, cell) in row.cells().iter().enumerate() {
                if cell.char() != super::images::PLACEHOLDER {
                    continue;
                }
                let id = match cell.pen().foreground() {
                    Some(Color::Indexed(index)) => u32::from(index),
                    Some(Color::RGB(rgb)) => u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b]),
                    None => continue,
                };
                cells.push((Point { line, col }, id));
            }
        }
        cells
    }

    /// Resolves `anchor` to a point.
    ///
    /// It is none where the anchor's cell is gone or sits on the hidden screen.
    pub(crate) fn resolve(&self, anchor: &Anchor) -> Option<Point> {
        let position = self.terminal.resolve(&anchor.cell)?;
        if position.screen != self.terminal.active_screen_kind() {
            return None;
        }
        let line = position.row + self.history() as isize;
        Some(Point {
            line: usize::try_from(line).ok()?,
            col: position.col + usize::from(anchor.next),
        })
    }

    /// Whether the app set the cursor keys' application mode (DECCKM).
    pub(crate) fn cursor_keys(&self) -> bool {
        self.terminal.cursor_key_app_mode()
    }

    pub(crate) fn bracketed_paste(&self) -> bool {
        self.terminal.bracketed_paste_mode()
    }

    // The calls of `vte::ansi::Handler` that change the screen, in the order that the handler lists them.

    pub(crate) fn goto(&mut self, line: i32, col: usize) {
        self.execute(Function::Cup(one_based(line.max(0) as usize), one_based(col)));
    }

    pub(crate) fn goto_line(&mut self, line: i32) {
        self.execute(Function::Vpa(one_based(line.max(0) as usize)));
    }

    pub(crate) fn goto_col(&mut self, col: usize) {
        self.execute(Function::Cha(one_based(col)));
    }

    pub(crate) fn insert_blank(&mut self, count: usize) {
        self.execute(Function::Ich(at_least_one(count)));
    }

    pub(crate) fn move_up(&mut self, count: usize) {
        self.execute(Function::Cuu(at_least_one(count)));
    }

    pub(crate) fn move_down(&mut self, count: usize) {
        self.execute(Function::Cud(at_least_one(count)));
    }

    pub(crate) fn move_forward(&mut self, count: usize) {
        self.execute(Function::Cuf(at_least_one(count)));
    }

    pub(crate) fn move_backward(&mut self, count: usize) {
        self.execute(Function::Cub(at_least_one(count)));
    }

    pub(crate) fn move_down_and_cr(&mut self, count: usize) {
        self.execute(Function::Cnl(at_least_one(count)));
    }

    pub(crate) fn move_up_and_cr(&mut self, count: usize) {
        self.execute(Function::Cpl(at_least_one(count)));
    }

    pub(crate) fn put_tab(&mut self, count: u16) {
        self.execute(if count == 1 { Function::Ht } else { Function::Cht(count) });
    }

    pub(crate) fn backspace(&mut self) {
        self.execute(Function::Bs);
    }

    pub(crate) fn carriage_return(&mut self) {
        self.execute(Function::Cr);
    }

    pub(crate) fn linefeed(&mut self) {
        self.execute(Function::Lf);
    }

    pub(crate) fn newline(&mut self) {
        self.execute(Function::Nel);
    }

    pub(crate) fn set_horizontal_tabstop(&mut self) {
        self.execute(Function::Hts);
    }

    pub(crate) fn scroll_up(&mut self, count: usize) {
        self.execute(Function::Su(at_least_one(count)));
    }

    pub(crate) fn scroll_down(&mut self, count: usize) {
        self.execute(Function::Sd(at_least_one(count)));
    }

    pub(crate) fn insert_blank_lines(&mut self, count: usize) {
        self.execute(Function::Il(at_least_one(count)));
    }

    pub(crate) fn delete_lines(&mut self, count: usize) {
        self.execute(Function::Dl(at_least_one(count)));
    }

    pub(crate) fn erase_chars(&mut self, count: usize) {
        self.execute(Function::Ech(at_least_one(count)));
    }

    pub(crate) fn delete_chars(&mut self, count: usize) {
        self.execute(Function::Dch(at_least_one(count)));
    }

    pub(crate) fn move_backward_tabs(&mut self, count: u16) {
        self.execute(Function::Cbt(count));
    }

    pub(crate) fn move_forward_tabs(&mut self, count: u16) {
        self.execute(Function::Cht(count));
    }

    pub(crate) fn save_cursor_position(&mut self) {
        self.execute(Function::Decsc);
    }

    pub(crate) fn restore_cursor_position(&mut self) {
        self.execute(Function::Decrc);
    }

    pub(crate) fn clear_line(&mut self, mode: LineClearMode) {
        self.execute(Function::El(match mode {
            LineClearMode::Right => ElScope::ToRight,
            LineClearMode::Left => ElScope::ToLeft,
            LineClearMode::All => ElScope::All,
        }));
    }

    pub(crate) fn clear_screen(&mut self, mode: ClearMode) {
        self.execute(Function::Ed(match mode {
            ClearMode::Below => EdScope::Below,
            ClearMode::Above => EdScope::Above,
            ClearMode::All => EdScope::All,
            ClearMode::Saved => EdScope::SavedLines,
        }));
    }

    pub(crate) fn clear_tabs(&mut self, mode: TabulationClearMode) {
        self.execute(Function::Tbc(match mode {
            TabulationClearMode::Current => TbcScope::CurrentColumn,
            TabulationClearMode::All => TbcScope::All,
        }));
    }

    pub(crate) fn set_tabs(&mut self, interval: u16) {
        if interval == 8 {
            self.execute(Function::Decst8c);
        } else {
            self.execute(Function::Ctc(CtcOp::Set));
        }
    }

    pub(crate) fn reset_state(&mut self) {
        self.execute(Function::Ris);
    }

    pub(crate) fn reverse_index(&mut self) {
        self.execute(Function::Ri);
    }

    pub(crate) fn terminal_attribute(&mut self, attr: Attr) {
        let op = match attr {
            Attr::Reset => SgrOp::Reset,
            Attr::Bold => SgrOp::SetBoldIntensity,
            Attr::Dim => SgrOp::SetFaintIntensity,
            Attr::Italic => SgrOp::SetItalic,
            Attr::Underline
            | Attr::DoubleUnderline
            | Attr::Undercurl
            | Attr::DottedUnderline
            | Attr::DashedUnderline => SgrOp::SetUnderline,
            Attr::BlinkSlow | Attr::BlinkFast => SgrOp::SetBlink,
            Attr::Reverse => SgrOp::SetInverse,
            Attr::Strike => SgrOp::SetStrikethrough,
            Attr::CancelBold | Attr::CancelBoldDim => SgrOp::ResetIntensity,
            Attr::CancelItalic => SgrOp::ResetItalic,
            Attr::CancelUnderline => SgrOp::ResetUnderline,
            Attr::CancelBlink => SgrOp::ResetBlink,
            Attr::CancelReverse => SgrOp::ResetInverse,
            Attr::CancelStrike => SgrOp::ResetStrikethrough,
            Attr::Foreground(color) => match avt_color(color) {
                Some(color) => SgrOp::SetForegroundColor(color),
                None => SgrOp::ResetForegroundColor,
            },
            Attr::Background(color) => match avt_color(color) {
                Some(color) => SgrOp::SetBackgroundColor(color),
                None => SgrOp::ResetBackgroundColor,
            },
            // A cell of `avt` keeps neither hidden text nor the color of an underline.
            Attr::Hidden | Attr::CancelHidden | Attr::UnderlineColor(_) => return,
        };
        self.execute(Function::Sgr(vec![op].into()));
    }

    /// Sets the ANSI mode `mode`.
    ///
    /// Only insert (4) and new line (20) change the grid.
    pub(crate) fn set_mode(&mut self, mode: u16, on: bool) {
        let mode = match mode {
            4 => AnsiMode::Insert,
            20 => AnsiMode::NewLine,
            _ => return,
        };
        let modes = vec![mode].into();
        self.execute(if on { Function::Sm(modes) } else { Function::Rm(modes) });
    }

    /// Sets the DEC private mode `mode`, and returns whether the grid keeps that mode.
    pub(crate) fn set_private_mode(&mut self, mode: u16, on: bool) -> bool {
        let mode = match mode {
            1 => DecMode::CursorKeys,
            6 => DecMode::Origin,
            7 => DecMode::AutoWrap,
            25 => DecMode::TextCursorEnable,
            47 | 1047 => DecMode::AltScreenBuffer,
            1048 => DecMode::SaveCursor,
            1049 => DecMode::SaveCursorAltScreenBuffer,
            2004 => DecMode::BracketedPaste,
            _ => return false,
        };
        let modes = vec![mode].into();
        self.execute(if on { Function::Decset(modes) } else { Function::Decrst(modes) });
        true
    }

    /// Sets the scrolling region from the line `top` to the line `bottom`.
    ///
    /// Both lines count from 1.
    pub(crate) fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        let bottom = bottom.map_or(0, one_based_count);
        self.execute(Function::Decstbm(one_based_count(top), bottom));
    }

    /// Picks the set of G0 or G1 for printing.
    pub(crate) fn set_active_charset(&mut self, g1: bool) {
        self.execute(if g1 { Function::So } else { Function::Si });
    }

    /// Sets the character set of G0 or G1 to `charset`.
    pub(crate) fn configure_charset(&mut self, g1: bool, charset: StandardCharset) {
        let charset = match charset {
            StandardCharset::Ascii => Charset::Ascii,
            StandardCharset::SpecialCharacterAndLineDrawing => Charset::Drawing,
        };
        self.execute(if g1 { Function::G1d4(charset) } else { Function::Gzd4(charset) });
    }

    pub(crate) fn decaln(&mut self) {
        self.execute(Function::Decaln);
    }
}

/// Converts the 0-based `index` to a 1-based number.
fn one_based(index: usize) -> u16 {
    u16::try_from(index + 1).unwrap_or(u16::MAX)
}

fn one_based_count(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// Raises `count` to at least one.
///
/// A count of 0 means 1 in each of these calls.
fn at_least_one(count: usize) -> u16 {
    u16::try_from(count.max(1)).unwrap_or(u16::MAX)
}

/// Converts `color` to a color of `avt`, or none for the default foreground or background.
fn avt_color(color: vte::ansi::Color) -> Option<Color> {
    match color {
        vte::ansi::Color::Named(base) if (base as usize) < 16 => Some(Color::Indexed(base as u8)),
        vte::ansi::Color::Named(_) => None,
        vte::ansi::Color::Indexed(index) => Some(Color::Indexed(index)),
        vte::ansi::Color::Spec(rgb) => Some(Color::rgb(rgb.r, rgb.g, rgb.b)),
    }
}

fn row(row: &avt::Row) -> Row {
    // The second cell of a wide character has no width and draws nothing of its own.
    let cells = row.cells().iter().filter(|cell| cell.width() > 0);
    let cells = cells.map(|c| Cell { ch: c.char(), style: style(c.pen()), wide: c.width() == 2 });
    Row { cells: cells.collect(), wraps: row.wraps_to_next() }
}

fn style(pen: &avt::Pen) -> Style {
    Style {
        fg: pen.foreground().map(lex_color),
        bg: pen.background().map(lex_color),
        bold: pen.is_bold(),
        dim: pen.is_faint(),
        italic: pen.is_italic(),
        underline: pen.is_underline(),
        strike: pen.is_strikethrough(),
        inverse: pen.is_inverse(),
    }
}

fn lex_color(color: Color) -> lex::ansi::Color {
    match color {
        Color::Indexed(index) => lex::ansi::indexed(index),
        Color::RGB(rgb) => lex::ansi::Color::Rgb(rgb.r, rgb.g, rgb.b),
    }
}
