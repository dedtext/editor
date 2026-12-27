//! The emulator of a terminal.
//!
//! It reads what an app prints and keeps the screen, the modes and the replies.
//!
//! `vte` decodes the bytes, the grid of `avt` keeps the cells, and the screen keeps the rest of the protocol.

mod grid;
mod images;
mod osc;
#[cfg(test)]
mod replays;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine as _;
use vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, PrivateMode, Processor, Rgb, StandardCharset,
    TabulationClearMode, Timeout,
};

use grid::Grid;
pub(crate) use grid::{Anchor, Point};
use images::Images;
pub(crate) use images::{Encoded, Fit, PLACEHOLDER, Picture, Pixels};
use images::{Placed, Tile};
pub(crate) use osc::Mark;
use osc::{Found, Osc, Scanner};

/// The most links that a screen keeps, dropping the oldest first.
const LINKS: usize = 1024;

/// The most commands that a screen keeps, dropping the oldest first.
const COMMANDS: usize = 4096;

/// The deepest that an app may push titles or keyboard modes.
const STACK: usize = 16;

/// The colors that a screen gives an app that asks for them, as red, green and blue.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Colors {
    pub(crate) foreground: [u8; 3],
    pub(crate) background: [u8; 3],
    pub(crate) cursor: [u8; 3],
    /// The 16 colors that a terminal's palette names.
    pub(crate) palette: [[u8; 3]; 16],
}

/// The pointer's events that an app asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mouse {
    #[default]
    Off,
    /// Presses and releases (1000).
    Clicks,
    /// Presses, releases and moves with a button down (1002).
    Drags,
    /// Every event, moves included (1003).
    Motion,
}

/// The encoding of a pointer's event for the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// The bytes of X10. Each byte is a position plus 32.
    #[default]
    Plain,
    /// Each position as a character of UTF-8 (1005).
    Utf8,
    /// Decimal numbers (1006).
    Sgr,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Shape {
    #[default]
    Block,
    Bar,
    Underline,
}

/// The cursor that the app picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) shape: Shape,
    pub(crate) blinks: bool,
}

/// The modes of input that the app set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Modes {
    pub(crate) mouse: Mouse,
    pub(crate) encoding: Encoding,
    /// Whether the app hears when the pane gains and loses the keys (1004).
    pub(crate) focus: bool,
    /// Whether the keypad sends its application keys (DECKPAM).
    pub(crate) keypad: bool,
    /// Whether the wheel sends the cursor's keys on the alternate screen (1007).
    pub(crate) alternate_scroll: bool,
}

/// A command that the shell marked.
pub(crate) struct Command {
    /// Tells the command apart from every other command of the screen.
    pub(crate) id: u64,
    pub(crate) prompt: Anchor,
    /// Where the command line starts, after the prompt.
    pub(crate) input: Option<Anchor>,
    /// Where the output starts.
    pub(crate) output: Option<Anchor>,
    /// Where the output ends.
    pub(crate) end: Option<Anchor>,
    /// The command line as the shell showed it when the command was entered.
    pub(crate) text: Option<String>,
    pub(crate) started: Option<Instant>,
    pub(crate) ended: Option<Instant>,
    /// The exit status that the shell gave at the end.
    pub(crate) status: Option<i32>,
}

impl Command {
    /// Whether the command was entered and has not ended.
    pub(crate) fn running(&self) -> bool {
        self.started.is_some() && self.ended.is_none()
    }

    /// Measures the time that the command ran. A running command counts up to now.
    pub(crate) fn duration(&self) -> Option<Duration> {
        let started = self.started?;
        Some(self.ended.unwrap_or_else(Instant::now).duration_since(started))
    }
}

/// A run of text that the app linked to `uri` with OSC 8.
struct Link {
    start: Anchor,
    end: Anchor,
    uri: String,
    /// The text that the app printed, so that a write over the cells ends the link.
    text: String,
}

/// The link that the app opened, and the run of text that the app prints under the link now.
struct Open {
    uri: String,
    run: Option<(Anchor, String)>,
}

/// Starts a synchronized update's clock and leaves the length to [`Screen::release`].
#[derive(Default)]
struct Deadline(Option<Instant>);

impl Timeout for Deadline {
    fn set_timeout(&mut self, _: Duration) {
        self.0.get_or_insert_with(Instant::now);
    }

    fn clear_timeout(&mut self) {
        self.0 = None;
    }

    fn pending_timeout(&self) -> bool {
        self.0.is_some()
    }
}

pub(crate) struct Screen {
    processor: Processor<Deadline>,
    scanner: Scanner,
    state: State,
}

/// The state that the handler of `vte` changes.
struct State {
    grid: Grid,
    /// The bytes that answer the app's questions.
    replies: Vec<u8>,
    colors: Colors,
    /// The size of a cell in pixels, for an app that asks for the size of the screen in pixels.
    cell: (u16, u16),
    title: Option<String>,
    titles: Vec<Option<String>>,
    modes: Modes,
    cursor: Cursor,
    /// The DEC private modes that the app set and the screen does not keep elsewhere.
    private: BTreeMap<u16, bool>,
    /// The flags of the kitty keyboard protocol that the app pushed, for the main and the alternate screen.
    keyboard: [Vec<KeyboardModes>; 2],
    open: Option<Open>,
    links: VecDeque<Link>,
    commands: VecDeque<Command>,
    /// The id of the next command.
    next: u64,
    folder: Option<PathBuf>,
    bell: bool,
    /// The text that the app asked to copy with OSC 52.
    copy: Option<String>,
    /// Whether the app reset the terminal, so that the window clears what it keeps of the screen.
    reset: bool,
    images: Images,
}

impl Screen {
    pub(crate) fn new(cols: usize, rows: usize, scrollback: usize, colors: Colors) -> Screen {
        let state = State {
            grid: Grid::new(cols, rows, scrollback),
            replies: Vec::new(),
            colors,
            cell: (0, 0),
            title: None,
            titles: Vec::new(),
            modes: Modes::default(),
            cursor: Cursor::default(),
            private: BTreeMap::new(),
            keyboard: [Vec::new(), Vec::new()],
            open: None,
            links: VecDeque::new(),
            commands: VecDeque::new(),
            next: 0,
            folder: None,
            bell: false,
            copy: None,
            reset: false,
            images: Images::new(0),
        };
        Screen { processor: Processor::new(), scanner: Scanner::default(), state }
    }

    /// Reads what the app printed.
    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some((end, found)) = self.scanner.next(rest) {
            self.processor.advance(&mut self.state, &rest[..end]);
            match found {
                Found::Osc(osc) => self.state.command(osc),
                Found::Graphics(string) => {
                    let state = self.ready_for_image();
                    let reply = state.images.graphics(&mut state.grid, state.cell, &string);
                    if let Some(reply) = reply {
                        state.reply(reply);
                    }
                }
                Found::Sixel(string) => {
                    let state = self.ready_for_image();
                    state.images.sixel(&mut state.grid, state.cell, &string);
                }
                Found::Scheme => self.state.reply(scheme(&self.state.colors)),
            }
            rest = &rest[end..];
        }
        self.processor.advance(&mut self.state, rest);
        self.state.grid.flush();
    }

    /// Readies the state for an image at the cursor.
    ///
    /// An image goes where the cursor is after the bytes before it, so an update that waits is drawn first.
    fn ready_for_image(&mut self) -> &mut State {
        if self.processor.sync_timeout().0.is_some() {
            self.processor.stop_sync(&mut self.state);
        }
        self.state.end_run();
        self.state.images.interrupt();
        &mut self.state
    }

    /// Draws a synchronized update that has waited longer than `limit`.
    ///
    /// Returns the time when the update that waits now must be drawn, if one waits.
    pub(crate) fn release(&mut self, limit: Duration) -> Option<Instant> {
        let since = self.processor.sync_timeout().0?;
        if since.elapsed() < limit {
            return Some(since + limit);
        }
        self.processor.stop_sync(&mut self.state);
        self.state.grid.flush();
        None
    }

    /// Takes the replies that wait to be written to the app.
    pub(crate) fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.state.replies)
    }

    /// Takes whether the app rang the bell since the last call.
    pub(crate) fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.state.bell)
    }

    /// Takes the text that the app asked to copy since the last call.
    pub(crate) fn take_copy(&mut self) -> Option<String> {
        self.state.copy.take()
    }

    /// Takes whether the app reset the terminal since the last call.
    pub(crate) fn take_reset(&mut self) -> bool {
        std::mem::take(&mut self.state.reset)
    }

    /// Keeps at most `bytes` of the pixels of images.
    pub(crate) fn limit_images(&mut self, bytes: usize) {
        // The string of an image is base64 or Sixel, which takes more bytes than the pixels.
        self.scanner.limit_images(bytes.saturating_mul(2));
        self.state.images.set_limit(bytes);
    }

    /// Counts the bytes of the pixels of the screen's pictures.
    pub(crate) fn image_bytes(&self) -> usize {
        self.state.images.bytes()
    }

    /// Forgets the oldest pictures until `bytes` are freed, and returns the bytes that it freed.
    pub(crate) fn shed_images(&mut self, bytes: usize) -> usize {
        self.state.images.shed(bytes)
    }

    /// Lists the placements of images that show, lowest first.
    pub(crate) fn placed(&self) -> Vec<Placed<'_>> {
        self.state.images.placed(&self.state.grid)
    }

    /// Lists the cells of Unicode placeholders on the lines from `from` to `to`.
    pub(crate) fn tiles(&self, from: usize, to: usize) -> Vec<Tile<'_>> {
        self.state.images.tiles(&self.state.grid, from, to)
    }

    /// Takes the images to decode off the frame.
    pub(crate) fn take_undecoded(&mut self) -> Vec<(u64, Encoded)> {
        self.state.images.take_undecoded()
    }

    /// Fills the picture of `key` with the pixels decoded off the frame.
    ///
    /// The picture is forgotten where its pixels did not decode.
    pub(crate) fn deliver(&mut self, key: u64, pixels: Option<Pixels>) {
        self.state.images.deliver(key, pixels);
    }

    /// Whether the screen still keeps the picture of `key`.
    pub(crate) fn keeps_picture(&self, key: u64) -> bool {
        self.state.images.picture(key).is_some()
    }

    /// Resizes the screen to `cols` and `rows`. Each cell is `cell` pixels wide and high.
    pub(crate) fn resize(&mut self, cols: usize, rows: usize, cell: (u16, u16)) {
        self.state.grid.resize(cols, rows);
        self.state.cell = cell;
    }

    /// Sets the colors that an app reads.
    ///
    /// An app that set mode 2031 hears when the colors turn from dark to light or back.
    pub(crate) fn set_colors(&mut self, colors: Colors) {
        let state = &mut self.state;
        let turned = dark(&colors) != dark(&state.colors);
        state.colors = colors;
        if turned && state.private.get(&2031) == Some(&true) {
            state.reply(scheme(&colors));
        }
    }

    /// Measures the screen in columns and rows.
    pub(crate) fn size(&self) -> (usize, usize) {
        self.state.grid.size()
    }

    /// Whether a full-screen app shows the alternate screen.
    pub(crate) fn alternate(&self) -> bool {
        self.state.grid.alternate()
    }

    /// The lines that the scrollback keeps above the screen.
    pub(crate) fn history(&self) -> usize {
        self.state.grid.history()
    }

    /// Counts the lines that left the top of the scrollback since the screen began.
    pub(crate) fn evicted(&self) -> usize {
        self.state.grid.evicted()
    }

    /// Reads the rows from line `from` to line `to`.
    ///
    /// Lines count from the first line that the scrollback keeps.
    pub(crate) fn rows(&self, from: usize, to: usize) -> Vec<ui::terminal::Row> {
        self.state.grid.rows(from, to)
    }

    /// Reads every row of the main screen with its scrollback, even while the alternate screen shows.
    pub(crate) fn primary_rows(&self) -> Vec<ui::terminal::Row> {
        self.state.grid.primary_rows()
    }

    /// The cursor by its column and row from the top of the screen, even while it is hidden.
    pub(crate) fn cursor_at(&self) -> (usize, usize) {
        self.state.grid.cursor_at()
    }

    /// The DEC private modes that the app set and that the grid does not keep, such as the pointer's modes.
    pub(crate) fn private_modes(&self) -> impl Iterator<Item = (u16, bool)> + '_ {
        self.state.private.iter().map(|(&mode, &on)| (mode, on))
    }

    /// Lists the flags of the kitty keyboard protocol that the app pushed, for the main and the alternate screen.
    pub(crate) fn keyboard_stacks(&self) -> [&[KeyboardModes]; 2] {
        [&self.state.keyboard[0], &self.state.keyboard[1]]
    }

    /// The cursor by its column and row from the top of the screen, while it shows.
    pub(crate) fn cursor(&self) -> Option<(usize, usize)> {
        self.state.grid.cursor()
    }

    pub(crate) fn cursor_style(&self) -> Cursor {
        self.state.cursor
    }

    pub(crate) fn modes(&self) -> Modes {
        self.state.modes
    }

    /// Whether the cursor's keys send their application keys (DECCKM).
    pub(crate) fn cursor_keys(&self) -> bool {
        self.state.grid.cursor_keys()
    }

    pub(crate) fn bracketed_paste(&self) -> bool {
        self.state.grid.bracketed_paste()
    }

    /// Reads the flags of the kitty keyboard protocol for the screen that shows.
    pub(crate) fn keyboard(&self) -> KeyboardModes {
        let stack = &self.state.keyboard[usize::from(self.alternate())];
        stack.last().copied().unwrap_or(KeyboardModes::NO_MODE)
    }

    /// The title that the app set with OSC 0 or 2.
    pub(crate) fn title(&self) -> Option<&str> {
        self.state.title.as_deref().filter(|title| !title.is_empty())
    }

    /// The folder that the shell reported with OSC 7.
    pub(crate) fn folder(&self) -> Option<&std::path::Path> {
        self.state.folder.as_deref()
    }

    /// The commands that the shell marked. The oldest comes first.
    pub(crate) fn commands(&self) -> &VecDeque<Command> {
        &self.state.commands
    }

    /// Finds where the output of the command at `at` ends.
    ///
    /// A command that runs has no end. Where the shell erased the end's mark to draw the next prompt, the output ends
    /// at that prompt.
    pub(crate) fn output_end(&self, at: usize) -> Option<Point> {
        let commands = &self.state.commands;
        let command = commands.get(at).filter(|command| command.ended.is_some())?;
        // A resize makes the shell erase the next prompt and mark it again, so a later command can hold the mark.
        let next = || commands.iter().skip(at + 1).find_map(|next| self.resolve(&next.prompt));
        command.end.as_ref().and_then(|end| self.resolve(end)).or_else(next)
    }

    /// Lists the lines that the output of the ended command at `at` covers.
    ///
    /// Output that does not end with a new line ends on the line of the end's mark.
    pub(crate) fn output_lines(&self, at: usize) -> Option<std::ops::Range<usize>> {
        let output = self.resolve(self.state.commands.get(at)?.output.as_ref()?)?;
        let end = self.output_end(at)?;
        Some(output.line..if end.col == 0 { end.line } else { end.line + 1 })
    }

    /// Resolves `anchor` to a point.
    ///
    /// It is none where the anchor's cell is gone or sits on the hidden screen.
    pub(crate) fn resolve(&self, anchor: &Anchor) -> Option<Point> {
        self.state.grid.resolve(anchor)
    }

    /// Reads the text from `from` up to `to`.
    ///
    /// A line end parts two lines unless the first wraps to the second.
    pub(crate) fn text(&self, from: Point, to: Point) -> String {
        self.state.grid.text_between(from, to)
    }

    /// Lists the links that start or end on the lines from `from` to `to`.
    ///
    /// Each link gives the first cell, the cell after the last, and the address.
    /// A link counts only while its cells still show the text that the app linked.
    pub(crate) fn links(&self, from: usize, to: usize) -> Vec<(Point, Point, &str)> {
        let grid = &self.state.grid;
        (self.state.links.iter())
            .filter_map(|link| {
                let (start, end) = (grid.resolve(&link.start)?, grid.resolve(&link.end)?);
                let shown = start.line < to && end.line >= from;
                (shown && grid.text_between(start, end) == link.text).then_some((
                    start,
                    end,
                    link.uri.as_str(),
                ))
            })
            .collect()
    }
}

impl State {
    /// Ends the run of linked text and gives the grid.
    ///
    /// Every call that changes the grid, except a print, ends the run.
    fn grid(&mut self) -> &mut Grid {
        self.end_run();
        self.images.interrupt();
        &mut self.grid
    }

    fn end_run(&mut self) {
        let Some((start, text)) = self.open.as_mut().and_then(|open| open.run.take()) else {
            return;
        };
        let uri = self.open.as_ref().map(|open| open.uri.clone()).unwrap_or_default();
        let end = self.grid.anchor_at_cursor();
        if self.links.len() == LINKS {
            self.links.pop_front();
        }
        self.links.push_back(Link { start, end, uri, text });
    }

    fn reply(&mut self, reply: impl AsRef<[u8]>) {
        self.replies.extend_from_slice(reply.as_ref());
    }

    /// Handles a command that `vte` leaves out.
    fn command(&mut self, osc: Osc) {
        match osc {
            Osc::Folder(folder) => self.folder = Some(folder),
            Osc::Notify => self.bell = true,
            // A full-screen app has no prompts.
            Osc::Mark(_) if self.grid.alternate() => {}
            Osc::Mark(mark) => self.mark(mark),
        }
    }

    fn mark(&mut self, mark: Mark) {
        let at = self.grid.anchor_at_cursor();
        let last = self.commands.back_mut().filter(|c| c.ended.is_none());
        match (mark, last) {
            (Mark::Prompt, last) => {
                // A prompt after a command that did not end, such as after ⌃C in some shells, ends that command.
                if let Some(last) = last.filter(|last| last.started.is_some()) {
                    last.ended = Some(Instant::now());
                }
                if self.commands.len() == COMMANDS {
                    self.commands.pop_front();
                }
                self.next += 1;
                self.commands.push_back(Command {
                    id: self.next,
                    prompt: at,
                    input: None,
                    output: None,
                    end: None,
                    text: None,
                    started: None,
                    ended: None,
                    status: None,
                });
            }
            (Mark::Input, Some(last)) => last.input = Some(self.grid.anchor_before_cursor()),
            (Mark::Output, Some(last)) => {
                let grid = &self.grid;
                let from = last.input.as_ref().and_then(|input| grid.resolve(input));
                let to = grid.resolve(&at);
                let text = from.zip(to).map(|(from, to)| grid.text_between(from, to));
                last.text = text.map(|text| text.trim().to_string()).filter(|t| !t.is_empty());
                last.output = Some(at);
                last.started = Some(Instant::now());
            }
            (Mark::Done(status), Some(last)) if last.started.is_some() => {
                last.end = Some(at);
                last.ended = Some(Instant::now());
                last.status = status;
            }
            // A prompt that ends without a command, such as after an empty line, leaves only its prompt.
            (Mark::Done(_), Some(last)) => last.ended = Some(Instant::now()),
            (_, None) => {}
        }
    }

    /// Sets or resets the DEC private `mode`.
    fn private_mode(&mut self, mode: PrivateMode, on: bool) {
        let number = mode.raw();
        if self.grid().set_private_mode(number, on) {
            return;
        }
        self.private.insert(number, on);
        let modes = &mut self.modes;
        let mouse = |mode| if on { mode } else { Mouse::Off };
        match number {
            12 => self.cursor.blinks = on,
            1000 => modes.mouse = mouse(Mouse::Clicks),
            1002 => modes.mouse = mouse(Mouse::Drags),
            1003 => modes.mouse = mouse(Mouse::Motion),
            1004 => modes.focus = on,
            1005 if on => modes.encoding = Encoding::Utf8,
            1006 if on => modes.encoding = Encoding::Sgr,
            1005 | 1006 => modes.encoding = Encoding::Plain,
            1007 => modes.alternate_scroll = on,
            _ => {}
        }
    }

    /// Reports the DEC private `mode` for DECRPM.
    ///
    /// The report is 1 when set, 2 when reset and 0 when the mode is unknown.
    fn private_state(&self, mode: u16) -> u8 {
        let on = match mode {
            1 => Some(self.grid.cursor_keys()),
            25 => Some(self.grid.cursor().is_some()),
            47 | 1047 | 1049 => Some(self.grid.alternate()),
            2004 => Some(self.grid.bracketed_paste()),
            // Synchronized output is known, and reported reset, since an update is drawn once it ends.
            2026 => Some(false),
            6 | 7 | 12 | 1000 | 1002 | 1003 | 1004 | 1005 | 1006 | 1007 | 2031 => {
                Some(self.private.get(&mode).copied().unwrap_or(mode == 7))
            }
            _ => None,
        };
        match on {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        }
    }

    fn keyboard_stack(&mut self) -> &mut Vec<KeyboardModes> {
        let alternate = self.grid.alternate();
        &mut self.keyboard[usize::from(alternate)]
    }

    /// Looks up the color at `index` as red, green and blue.
    ///
    /// The indexes run through the 256 colors, then the foreground, the background and the cursor.
    fn color(&self, index: usize) -> Option<[u8; 3]> {
        let colors = &self.colors;
        match index {
            0..16 => Some(colors.palette[index]),
            16..256 => match lex::ansi::indexed(index as u8) {
                lex::ansi::Color::Rgb(r, g, b) => Some([r, g, b]),
                lex::ansi::Color::Ansi(index) => Some(colors.palette[usize::from(index)]),
            },
            256 => Some(colors.foreground),
            257 => Some(colors.background),
            258 => Some(colors.cursor),
            _ => None,
        }
    }
}

impl Handler for State {
    fn set_title(&mut self, title: Option<String>) {
        self.title = title;
    }

    fn set_cursor_style(&mut self, style: Option<CursorStyle>) {
        let Some(style) = style else {
            self.cursor = Cursor::default();
            return;
        };
        self.set_cursor_shape(style.shape);
        self.cursor.blinks = style.blinking;
    }

    fn set_cursor_shape(&mut self, shape: CursorShape) {
        self.cursor.shape = match shape {
            CursorShape::Beam => Shape::Bar,
            CursorShape::Underline => Shape::Underline,
            CursorShape::Block | CursorShape::HollowBlock | CursorShape::Hidden => Shape::Block,
        };
    }

    fn input(&mut self, c: char) {
        if self.images.mark(c) {
            return;
        }
        if c == images::PLACEHOLDER {
            self.images.placeholder(&mut self.grid);
        } else {
            self.images.interrupt();
        }
        if let Some(open) = &mut self.open {
            if open.run.is_none() {
                open.run = Some((self.grid.anchor_at_cursor(), String::new()));
            }
            if let Some((_, text)) = &mut open.run {
                text.push(c);
            }
        }
        self.grid.print(c);
    }

    fn goto(&mut self, line: i32, col: usize) {
        self.grid().goto(line, col);
    }

    fn goto_line(&mut self, line: i32) {
        self.grid().goto_line(line);
    }

    fn goto_col(&mut self, col: usize) {
        self.grid().goto_col(col);
    }

    fn insert_blank(&mut self, count: usize) {
        self.grid().insert_blank(count);
    }

    fn move_up(&mut self, count: usize) {
        self.grid().move_up(count);
    }

    fn move_down(&mut self, count: usize) {
        self.grid().move_down(count);
    }

    fn identify_terminal(&mut self, intermediate: Option<char>) {
        match intermediate {
            // A VT220 with Sixel (4) and color (22).
            None => self.reply("\x1b[?62;4;22c"),
            Some('>') => self.reply("\x1b[>0;0;0c"),
            Some(_) => {}
        }
    }

    fn device_status(&mut self, status: usize) {
        match status {
            5 => self.reply("\x1b[0n"),
            6 => {
                self.grid.flush();
                let (col, row) = self.grid.cursor_at();
                let (cols, _) = self.grid.size();
                let reply = format!("\x1b[{};{}R", row + 1, col.min(cols.saturating_sub(1)) + 1);
                self.reply(reply);
            }
            _ => {}
        }
    }

    fn move_forward(&mut self, count: usize) {
        self.grid().move_forward(count);
    }

    fn move_backward(&mut self, count: usize) {
        self.grid().move_backward(count);
    }

    fn move_down_and_cr(&mut self, count: usize) {
        self.grid().move_down_and_cr(count);
    }

    fn move_up_and_cr(&mut self, count: usize) {
        self.grid().move_up_and_cr(count);
    }

    fn put_tab(&mut self, count: u16) {
        self.grid().put_tab(count);
    }

    fn backspace(&mut self) {
        self.grid().backspace();
    }

    fn carriage_return(&mut self) {
        self.grid().carriage_return();
    }

    fn linefeed(&mut self) {
        self.grid().linefeed();
    }

    fn bell(&mut self) {
        self.bell = true;
    }

    fn newline(&mut self) {
        self.grid().newline();
    }

    fn set_horizontal_tabstop(&mut self) {
        self.grid().set_horizontal_tabstop();
    }

    fn scroll_up(&mut self, count: usize) {
        self.grid().scroll_up(count);
    }

    fn scroll_down(&mut self, count: usize) {
        self.grid().scroll_down(count);
    }

    fn insert_blank_lines(&mut self, count: usize) {
        self.grid().insert_blank_lines(count);
    }

    fn delete_lines(&mut self, count: usize) {
        self.grid().delete_lines(count);
    }

    fn erase_chars(&mut self, count: usize) {
        self.grid().erase_chars(count);
    }

    fn delete_chars(&mut self, count: usize) {
        self.grid().delete_chars(count);
    }

    fn move_backward_tabs(&mut self, count: u16) {
        self.grid().move_backward_tabs(count);
    }

    fn move_forward_tabs(&mut self, count: u16) {
        self.grid().move_forward_tabs(count);
    }

    fn save_cursor_position(&mut self) {
        self.grid().save_cursor_position();
    }

    fn restore_cursor_position(&mut self) {
        self.grid().restore_cursor_position();
    }

    fn clear_line(&mut self, mode: LineClearMode) {
        self.grid().clear_line(mode);
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        self.grid().clear_screen(mode);
    }

    fn clear_tabs(&mut self, mode: TabulationClearMode) {
        self.grid().clear_tabs(mode);
    }

    fn set_tabs(&mut self, interval: u16) {
        self.grid().set_tabs(interval);
    }

    fn reset_state(&mut self) {
        self.grid().reset_state();
        self.open = None;
        self.links.clear();
        self.commands.clear();
        self.title = None;
        self.modes = Modes::default();
        self.cursor = Cursor::default();
        self.private.clear();
        self.keyboard = [Vec::new(), Vec::new()];
        self.images.clear();
        self.reset = true;
    }

    fn reverse_index(&mut self) {
        self.grid().reverse_index();
    }

    fn terminal_attribute(&mut self, attr: Attr) {
        self.images.interrupt();
        self.grid.terminal_attribute(attr);
    }

    fn set_mode(&mut self, mode: Mode) {
        self.grid().set_mode(mode.raw(), true);
    }

    fn unset_mode(&mut self, mode: Mode) {
        self.grid().set_mode(mode.raw(), false);
    }

    fn report_mode(&mut self, mode: Mode) {
        // Only insert (4) and new line (20) are known, and the grid keeps them without a way to read them.
        let state = if matches!(mode.raw(), 4 | 20) { 2 } else { 0 };
        self.reply(format!("\x1b[{};{state}$y", mode.raw()));
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.private_mode(mode, true);
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.private_mode(mode, false);
    }

    fn report_private_mode(&mut self, mode: PrivateMode) {
        let state = self.private_state(mode.raw());
        self.reply(format!("\x1b[?{};{state}$y", mode.raw()));
    }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        self.grid().set_scrolling_region(top, bottom);
    }

    fn set_keypad_application_mode(&mut self) {
        self.modes.keypad = true;
    }

    fn unset_keypad_application_mode(&mut self) {
        self.modes.keypad = false;
    }

    fn set_active_charset(&mut self, index: CharsetIndex) {
        self.grid.set_active_charset(index == CharsetIndex::G1);
    }

    fn configure_charset(&mut self, index: CharsetIndex, charset: StandardCharset) {
        match index {
            CharsetIndex::G0 | CharsetIndex::G1 => {
                self.grid.configure_charset(index == CharsetIndex::G1, charset);
            }
            CharsetIndex::G2 | CharsetIndex::G3 => {}
        }
    }

    // A request to set a color is ignored, since the colors come from the theme.
    fn set_color(&mut self, _: usize, _: Rgb) {}

    fn dynamic_color_sequence(&mut self, prefix: String, index: usize, terminator: &str) {
        let Some([r, g, b]) = self.color(index) else { return };
        self.reply(format!(
            "\x1b]{prefix};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}{terminator}"
        ));
    }

    fn reset_color(&mut self, _: usize) {}

    fn clipboard_store(&mut self, clipboard: u8, base64: &[u8]) {
        // Only the clipboard and the primary selection are kept, and macOS has only the clipboard.
        if !matches!(clipboard, b'c' | b'p' | b's') {
            return;
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(base64);
        self.copy = bytes.ok().and_then(|bytes| String::from_utf8(bytes).ok());
    }

    // An app may not read the clipboard, since any app in the terminal could then read what was copied elsewhere.
    fn clipboard_load(&mut self, _: u8, _: &str) {}

    fn decaln(&mut self) {
        self.grid().decaln();
    }

    fn push_title(&mut self) {
        if self.titles.len() < STACK {
            self.titles.push(self.title.clone());
        }
    }

    fn pop_title(&mut self) {
        if let Some(title) = self.titles.pop() {
            self.title = title;
        }
    }

    fn text_area_size_pixels(&mut self) {
        let (cols, rows) = self.grid.size();
        let (width, height) = (usize::from(self.cell.0) * cols, usize::from(self.cell.1) * rows);
        self.reply(format!("\x1b[4;{height};{width}t"));
    }

    fn text_area_size_chars(&mut self) {
        let (cols, rows) = self.grid.size();
        self.reply(format!("\x1b[8;{rows};{cols}t"));
    }

    fn set_hyperlink(&mut self, link: Option<Hyperlink>) {
        self.end_run();
        self.open = link.map(|link| Open { uri: link.uri, run: None });
    }

    fn report_keyboard_mode(&mut self) {
        let flags = self.keyboard_stack().last().copied().unwrap_or(KeyboardModes::NO_MODE);
        self.reply(format!("\x1b[?{}u", flags.bits()));
    }

    fn push_keyboard_mode(&mut self, mode: KeyboardModes) {
        let stack = self.keyboard_stack();
        if stack.len() == STACK {
            stack.remove(0);
        }
        stack.push(mode);
    }

    fn pop_keyboard_modes(&mut self, count: u16) {
        let stack = self.keyboard_stack();
        let keep = stack.len().saturating_sub(usize::from(count));
        stack.truncate(keep);
    }

    fn set_keyboard_mode(&mut self, mode: KeyboardModes, behavior: KeyboardModesApplyBehavior) {
        let stack = self.keyboard_stack();
        if stack.is_empty() {
            stack.push(KeyboardModes::NO_MODE);
        }
        if let Some(top) = stack.last_mut() {
            *top = match behavior {
                KeyboardModesApplyBehavior::Replace => mode,
                KeyboardModesApplyBehavior::Union => *top | mode,
                KeyboardModesApplyBehavior::Difference => *top & !mode,
            };
        }
    }
}

/// Whether the background of `colors` is dark.
fn dark(colors: &Colors) -> bool {
    let [r, g, b] = colors.background.map(u32::from);
    r * 299 + g * 587 + b * 114 < 128_000
}

/// Writes the report of whether the colors are dark (1) or light (2).
fn scheme(colors: &Colors) -> String {
    format!("\x1b[?997;{}n", if dark(colors) { 1 } else { 2 })
}
