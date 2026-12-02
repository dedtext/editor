//! The page of a terminal's tab, which draws the grid, sends the keys and the pointer, and says when the shell ended.

use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, Rect, Ui};

use super::fold::{self, Layout, RowContent};
use super::input::{self, Button, Chord, Keys, Pointer};
use super::screen::{Colors, Encoding, Mouse, Point, Screen, Shape};
use super::session::Session;
use crate::focus::ViewId;
use crate::system::Limits;
use crate::system::preferences::published;
use crate::system::pty::Size;
use crate::views::output::{ended_label, running_label};
use crate::window::{Choice, Choices, Command, Confirmation, Effect, Subject, Window};
use crate::workspace::FilePath;

/// How long the pane keeps a size before the pty takes it, so that a drag sends the app one change.
const SETTLE: Duration = Duration::from_millis(120);

/// How long the cursor shows and hides when it blinks.
const BLINK: Duration = Duration::from_millis(530);

/// The lines that a notch of the wheel scrolls.
const NOTCH: f32 = 3.0;

/// Derives the grid's id from the window and the tab's `path`.
///
/// The grid has the keys while the terminal does.
pub(super) fn grid_id(window: &Window, path: &str) -> egui::Id {
    window.id.of(("terminal", path))
}

/// Picks the colors from the theme of `ui` that the screen answers an app with.
fn colors(ui: &Ui) -> Colors {
    let (foreground, background, cursor, palette) = ui::terminal::answers(ui);
    Colors { foreground, background, cursor, palette }
}

pub(super) fn draw(
    ui: &mut Ui,
    window: &mut Window,
    (view, path): (ViewId, &str),
    session: &mut Session,
    menu: &[Vec<(Command, (&'static str, String))>],
) -> Vec<Effect> {
    let mut effects = opening(window);
    let id = grid_id(window, path);
    let choices = published().terminal.clone();
    // A tab drawn in the window in front is seen, which clears its mark.
    if ui.input(|i| i.focused) {
        (session.bell, session.outcome) = (false, None);
    }
    let area = ui.available_rect_before_wrap();
    let ended = session.exited.is_some() || session.failed.is_some();
    let foot = if ended { ui::terminal::ended_height(ui) } else { 0.0 };
    let grid = area.with_max_y(area.bottom() - foot);
    let cell = ui::terminal::cell(ui);
    let ppp = ui.pixels_per_point();
    // The gutter holds the marks of the prompts, so it shows where the shell marks them and hides while a full-screen
    // app takes the screen.
    let marked = choices.shell_integration
        && crate::drivers::shell::integration::Shell::from_program(&session.shell).is_some()
        && !session.screen.as_ref().is_some_and(Screen::alternate);
    let gutter = if marked { ui::terminal::gutter(ui) } else { 0.0 };
    let (cols, rows) = ui::terminal::fits(ui, grid.size(), gutter);
    let size = Size {
        cols: u16::try_from(cols).unwrap_or(u16::MAX),
        rows: u16::try_from(rows).unwrap_or(u16::MAX),
        cell: ((cell.x * ppp).round() as u16, (cell.y * ppp).round() as u16),
    };
    if session.screen.is_none() && session.restored.is_some() {
        session.show_restored(size, colors(ui), &choices);
    } else if session.screen.is_none() || (session.pty.is_none() && !ended) {
        session.start(ui.ctx(), size, colors(ui), &choices);
    }
    if let Some(screen) = &mut session.screen {
        screen.set_colors(colors(ui));
    }
    resize(ui, session, size);
    if window.focus.takes(ui.ctx(), view) {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let focused = ui.memory(|m| m.has_focus(id));
    if focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
        session.find.page.find();
    }
    if focused {
        let filter = egui::EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        // An open menu takes the arrows and Enter.
        if !ui::menu::takes_keys(ui.ctx()) {
            keys(ui, session, &choices);
        }
    }
    drop(ui, session, area);
    let Some(screen) = &session.screen else { return effects };
    let hover = ui.input(|i| i.pointer.hover_pos());
    let (cols, screen_rows) = screen.size();
    let history = screen.history();
    // A command that left the scrollback, or whose lines all show again, no longer hides any.
    let commands = screen.commands();
    session.hidden.retain(|id, shown| {
        let at = commands.iter().position(|command| command.id == *id);
        let lines = at.and_then(|at| screen.output_lines(at));
        at.is_some() && lines.is_none_or(|lines| lines.len() > *shown)
    });
    let folds = fold::folds(screen, &session.hidden);
    let timed = timed(screen, session, &window.shared.limits).filter(|_| marked);
    // While the pane waits to settle at a new size, the rows that fit keep the bottom of the screen in view.
    let row_count = screen_rows.min(usize::from(size.rows));
    let lines = history + screen_rows;
    let plain = Layout::new(&folds, lines - session.scroll.min(history), lines, row_count);
    // A timer sits at the right of its prompt where the prompt shows with room for it, and on a row of its own
    // otherwise.
    let at_prompt = timed.as_ref().and_then(|timed| {
        let line = timed.prompt?;
        let drawn = timed.drawn(0, true);
        let fits = ui::terminal::timer_fits(ui, (grid, gutter), text_cols(screen, line), &drawn);
        plain.row_showing(line).filter(|_| fits)
    });
    let footer = timed.as_ref().filter(|_| at_prompt.is_none()).map(|_| footer_line(screen));
    // A timer without a blank row under the cursor adds a line after the screen.
    let footed = footer.is_some_and(|line| line == lines);
    session.footed = footed;
    session.scroll = session.scroll.min(history + usize::from(footed));
    let total = lines + usize::from(footed);
    let layout = match footed {
        true => Layout::new(&folds, total - session.scroll, total, row_count),
        false => plain,
    };
    let shown = layout.grid_rows(screen);
    let style = screen.cursor_style();
    let blink = style.blinks && focused;
    let visible =
        !blink || (session.since.elapsed().as_millis() / BLINK.as_millis()).is_multiple_of(2);
    if blink {
        let left = BLINK.as_millis() - session.since.elapsed().as_millis() % BLINK.as_millis();
        ui.ctx().request_repaint_after(Duration::from_millis(left as u64));
    }
    let cursor = (screen.cursor())
        .filter(|_| visible && session.running())
        .and_then(|(col, row)| Some((col, layout.row_showing(history + row)?)))
        .map(|(col, row)| ui::terminal::Cursor {
            col,
            row,
            shape: match style.shape {
                Shape::Block => ui::terminal::Shape::Block,
                Shape::Bar => ui::terminal::Shape::Bar,
                Shape::Underline => ui::terminal::Shape::Underline,
            },
            hollow: !focused,
        });
    let evicted = screen.evicted();
    let selection = session.selection.and_then(|(from, to, at)| {
        let shift = evicted.saturating_sub(at);
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        let moved = |p: Point| Point { line: p.line.saturating_sub(shift), ..p };
        layout.span(moved(from), moved(to), cols)
    });
    let found = session.find.visible_spans(screen, &layout);
    // With ⌘ held, the link under the pointer underlines and a click follows it. A path that is gone is struck through.
    let command_held = ui.input(|i| i.modifiers.command);
    let under = (hover.filter(|p| grid.contains(*p) && command_held)).and_then(|p| {
        let (row, col) = ui::terminal::cell_at(ui, grid, gutter, p, false);
        let line = layout.line_at(usize::try_from(row).ok()?)?;
        link_at(screen, session.folder_now(), Point { line, col })
    });
    let spans = |gone: bool| -> Vec<ui::terminal::Span> {
        (under.iter())
            .filter(|(_, _, target)| matches!(target, Target::Gone) == gone)
            .filter_map(|(from, to, _)| layout.span(*from, *to, cols))
            .collect()
    };
    let (links, gone) = (spans(false), spans(true));
    let commands = marks(screen, &layout);
    let marks: Vec<(usize, ui::terminal::Mark)> = if marked {
        commands.iter().map(|&(row, _, mark)| (row, mark)).collect()
    } else {
        Vec::new()
    };
    let lit = (marks.iter())
        .find(|&&(row, _)| {
            hover.is_some_and(|p| ui::terminal::mark_rect(ui, grid, row).contains(p))
        })
        .map(|&(row, _)| row);
    let pictures = super::pictures::pictures(ui, &mut session.textures, screen, &layout);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(grid));
    let drawn = ui::terminal::Grid {
        id,
        rows: &shown,
        cursor,
        selection: selection.filter(|((a, b), (c, d))| (a, b) != (c, d)),
        found: &found,
        links: &links,
        gone: &gone,
        gutter,
        marks: &marks,
        lit,
        faded: ended,
        pictures: &pictures,
    };
    let response = ui::terminal::grid(&mut child, &drawn);
    let hidden: Vec<(usize, u64, usize)> = (layout.rows.iter().enumerate())
        .filter_map(|(row, shown)| match shown {
            RowContent::Fold { id, lines } => Some((row, *id, lines.len())),
            RowContent::Line(_) => None,
        })
        .collect();
    for (row, command, lines) in hidden {
        let shown = match session.hidden.get(&command) {
            Some(1..) => ui::skip::Extent::Some,
            _ => ui::skip::Extent::None,
        };
        let at = (grid, gutter);
        let row_id = id.with(("hidden", command));
        let picked = ui::terminal::hidden(&mut child, row_id, at, row, (lines, shown));
        match picked {
            Some(ui::skip::Pick::More) => {
                *session.hidden.entry(command).or_default() += ui::skip::STEP;
            }
            Some(ui::skip::Pick::All) => _ = session.hidden.remove(&command),
            Some(ui::skip::Pick::Hide) => _ = session.hidden.insert(command, 0),
            None => continue,
        }
        ui.memory_mut(|m| m.request_focus(id));
    }
    let footing = at_prompt.or_else(|| footer.and_then(|line| layout.row_showing(line)));
    let timer = timed.zip(footing).map(|(timed, row)| {
        let glyph =
            timed.ended.is_some_and(|ended| session.keyed.is_none_or(|keyed| keyed < ended));
        let drawn = timed.drawn(row, glyph);
        // The hourglass steps more slowly than the time, which counts each second.
        if timed.waits {
            let left = 1000 - u64::from(timed.elapsed.subsec_millis());
            ui.ctx().request_repaint_after(Duration::from_millis(left));
        }
        let at = (grid, gutter);
        let response = ui::terminal::timer(&mut child, id.with(("timer", timed.id)), at, &drawn);
        let response = match &timed.text {
            Some(text) => ui::note(response, text),
            None => response,
        };
        (response, timed.text.is_some().then_some(timed.id))
    });
    // The prompt of a command whose whole output shows has a button that hides the output, before any timer.
    if let Some(screen) = session.screen.as_ref().filter(|_| marked) {
        let whole = |at: &usize| {
            let command = &screen.commands()[*at];
            command.ended.is_some()
                && !folds.iter().any(|(id, _)| *id == command.id)
                && screen.output_lines(*at).is_some_and(|lines| !lines.is_empty())
        };
        for (row, at) in commands.iter().map(|(row, at, _)| (*row, *at)).filter(|(_, at)| whole(at))
        {
            let command = screen.commands()[at].id;
            let line = ui::terminal::row_rect(&child, grid, row);
            let timer = timer.as_ref().map(|(response, _)| response.rect);
            let right = timer.filter(|timer| line.contains(timer.center()));
            let right = right.map_or(line.right(), |timer| timer.left());
            if ui::skip::hide(&mut child, id.with(("hide", command)), line, right) {
                session.hidden.insert(command, 0);
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }
    if let Some(screen) = &session.screen
        && let Some(line) = session.find.show(
            ui,
            id.with("find"),
            screen,
            (session.since, window.shared.limits.refresh),
        )
    {
        // A step shows the output that hides its match, and shows the match a third of the way down the screen, unless
        // the match is on the screen already.
        if let Some((fold, _)) = folds.iter().find(|(_, lines)| lines.contains(&line)) {
            session.hidden.remove(fold);
        }
        if layout.row_showing(line).is_none() {
            let want = line + screen_rows - screen_rows / 3;
            session.scroll =
                total.saturating_sub(want.min(total)).min(history + usize::from(footed));
        }
        ui.ctx().request_repaint();
    }
    let at = (grid, gutter, marked);
    let pane = window.tabs.pane_of(view).unwrap_or(0);
    let pressed = context_menu(
        &mut child,
        session,
        (id, pane, at),
        (&response, &layout),
        (&commands, timer),
        menu,
    );
    effects.extend(pressed);
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    if let Some((_, _, target)) = under.filter(|(_, _, target)| !matches!(target, Target::Gone)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            match target {
                Target::Url(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
                Target::File(path, None) => effects.push(Effect::Open { path, pinned: true }),
                Target::File(path, Some(at)) => effects.push(Effect::OpenAt { path, at }),
                Target::Gone => {}
                Target::Paths(paths) if paths.len() <= MAX_OPENED_AT_ONCE => effects
                    .extend(paths.into_iter().map(|path| Effect::Open { path, pinned: true })),
                Target::Paths(paths) => ask_open(window, paths),
            }
            return effects;
        }
    }
    pointer(ui, session, &response, (grid, gutter), (&layout, &folds));
    if ended && let Some(row) = Some(area.with_min_y(grid.bottom())) {
        let shell = session.shell_name();
        let (words, danger) = match (&session.failed, session.exited) {
            (Some(why), _) => (why.clone(), true),
            (None, Some(Some(code))) if code != 0 => (format!("{shell} exited with {code}"), true),
            _ => (format!("{shell} is not running"), false),
        };
        if ui::terminal::ended(ui, row, &words, danger) {
            session.last_title = None;
            session.start(ui.ctx(), size, colors(ui), &choices);
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    effects
}

/// Resizes the screen and the pty together once the pane settles.
///
/// A shorter screen drops the lines below the cursor, so the screen keeps the pty's size until the app can learn of
/// the change and draw again. A pane that returns to the pty's size before settling leaves the screen as it was.
fn resize(ui: &Ui, session: &mut Session, size: Size) {
    let Some(screen) = &mut session.screen else { return };
    if size == session.size {
        session.resizing = None;
        return;
    }
    let since = match session.resizing {
        Some((pending, since)) if pending == size => since,
        _ => Instant::now(),
    };
    session.resizing = Some((size, since));
    // A screen without an app has nothing to wait for.
    if since.elapsed() >= SETTLE || session.pty.is_none() {
        screen.resize(usize::from(size.cols), usize::from(size.rows), size.cell);
        if let Some(pty) = &session.pty {
            pty.resize(size);
        }
        (session.size, session.resizing) = (size, None);
    } else {
        ui.ctx().request_repaint_after(SETTLE);
    }
}

/// Sends the keys, the text and the pastes of this frame to the app.
fn keys(ui: &mut Ui, session: &mut Session, choices: &crate::system::preferences::Terminal) {
    let (Some(screen), Some(pty)) = (&mut session.screen, &session.pty) else { return };
    let keys = Keys { cursor: screen.cursor_keys(), kitty: screen.keyboard() };
    let meta = choices.option_as_meta.sends(option_on_left());
    let events = ui.input(|i| i.events.clone());
    let (mut sent, mut skip_text, mut jump) = (Vec::new(), false, None);
    let mac = cfg!(target_os = "macos");
    for event in events {
        let text = selected(screen, session.selection);
        match input::chord(&event, text.is_some(), mac) {
            Some(Chord::Copy) => {
                if let Some(text) = text {
                    ui.ctx().copy_text(text);
                    // The next ⌃C then interrupts the command.
                    session.selection = session.selection.filter(|_| mac);
                }
                continue;
            }
            Some(Chord::Paste) => {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                continue;
            }
            Some(Chord::Press(key)) => {
                sent.extend(input::key(key, Modifiers::CTRL, meta, keys).unwrap_or_default());
                continue;
            }
            None => {}
        }
        match event {
            Event::Key { key, pressed: true, modifiers, .. } => {
                if modifiers.mac_cmd && matches!(key, Key::ArrowUp | Key::ArrowDown) {
                    jump = Some(key == Key::ArrowDown);
                    continue;
                }
                if let Some(bytes) = input::key(key, modifiers, meta, keys) {
                    // ⌥ as Meta sends the key's own character, so the character that ⌥ typed is left out.
                    skip_text = meta && modifiers.alt;
                    sent.extend(bytes);
                }
            }
            Event::Text(text) if !std::mem::take(&mut skip_text) => sent.extend(input::text(&text)),
            Event::Ime(egui::ImeEvent::Commit(text)) => sent.extend(input::text(&text)),
            Event::Paste(text) => sent.extend(input::paste(&text, screen.bracketed_paste())),
            _ => {}
        }
    }
    if let Some(down) = jump {
        let max_scroll = screen.history() + usize::from(session.footed);
        session.scroll = prompt_scroll(screen, session.scroll, down, max_scroll);
    }
    if !sent.is_empty() {
        session.scroll = 0;
        session.since = Instant::now();
        session.keyed = Some(session.since);
        pty.write(sent);
    }
}

/// Pastes the quoted paths of the files dropped on the pane.
///
/// The drop is taken out of the frame's input, so that no tab opens the files.
fn drop(ui: &Ui, session: &mut Session, area: Rect) {
    let (Some(screen), Some(pty)) = (&session.screen, &session.pty) else { return };
    let ctx = ui.ctx();
    let paths: Vec<std::path::PathBuf> =
        ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
    if paths.is_empty() {
        return;
    }
    let at = crate::system::desktop::pointer(ctx).or_else(|| ctx.pointer_latest_pos());
    if !at.is_some_and(|at| area.contains(at)) {
        return;
    }
    ctx.input_mut(|i| i.raw.dropped_files.clear());
    pty.write(input::paste(&input::dropped(&paths), screen.bracketed_paste()));
    session.scroll = 0;
    session.since = Instant::now();
}

/// The scroll that shows the prompt before or after the line at the top of the view.
///
/// A scroll of `max_scroll` shows the first line at the top, which is past the history where a timer adds a line.
pub(super) fn prompt_scroll(
    screen: &Screen,
    scroll: usize,
    down: bool,
    max_scroll: usize,
) -> usize {
    let top = max_scroll - scroll.min(max_scroll);
    let prompts = (screen.commands().iter()).filter_map(|command| screen.resolve(&command.prompt));
    let lines: Vec<usize> = prompts.map(|point| point.line).collect();
    let line = match down {
        true => lines.iter().copied().find(|&line| line > top),
        false => lines.iter().rev().copied().find(|&line| line < top),
    };
    match line {
        Some(line) => max_scroll.saturating_sub(line.min(max_scroll)),
        None if down => 0,
        None => scroll,
    }
}

/// Copies the text of the selection out of the screen.
fn selected(screen: &Screen, selection: Option<(Point, Point, usize)>) -> Option<String> {
    let (from, to, at) = selection?;
    let shift = screen.evicted().saturating_sub(at);
    let moved = |p: Point| Point { line: p.line.saturating_sub(shift), ..p };
    let (from, to) = (moved(from.min(to)), moved(from.max(to)));
    let text = screen.text(from, to);
    (!text.is_empty()).then_some(text)
}

/// Whether the pointer goes to the app, because the app requests it and neither ⇧ nor ⌘ is down.
fn app_takes_pointer(ui: &Ui, session: &Session) -> bool {
    let selecting = ui.input(|i| i.modifiers.shift || i.modifiers.command);
    let mouse = session.screen.as_ref().map_or(Mouse::Off, |screen| screen.modes().mouse);
    mouse != Mouse::Off && !selecting && session.running()
}

/// Whether the right click that the page sees now goes to the app, because ⌥ was down at its press.
fn right_click_to_app(ui: &Ui, session: &Session) -> bool {
    let pressed = ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, Event::PointerButton {
                button: egui::PointerButton::Secondary, pressed: true, modifiers, ..
            } if modifiers.alt)
        })
    });
    app_takes_pointer(ui, session) && (pressed || session.right_to_app)
}

/// Sends the pointer to an app that requests it, or else selects and scrolls.
///
/// Holding ⇧ keeps the pointer for a selection. A right click opens the page's menu unless ⌥ sends it to the app.
fn pointer(
    ui: &Ui,
    session: &mut Session,
    response: &egui::Response,
    (rect, gutter): (Rect, f32),
    (layout, folds): (&Layout, &[(u64, std::ops::Range<usize>)]),
) {
    let Some(screen) = &session.screen else { return };
    let modes = screen.modes();
    let (_, rows) = screen.size();
    let shift = ui.input(|i| i.modifiers.shift);
    let reports = app_takes_pointer(ui, session);
    let hovered = response.hovered() || response.dragged();
    let cell_at = |pos, round| ui::terminal::cell_at(ui, rect, gutter, pos, round);
    if reports {
        let events = ui.input(|i| i.events.clone());
        let mut sent = Vec::new();
        let down = ui.input(|i| {
            let right = i.pointer.secondary_down() && session.right_to_app;
            i.pointer.primary_down() || right || i.pointer.middle_down()
        });
        let mut right_to_app = session.right_to_app;
        for event in events {
            let (pos, button, pressed, moved, modifiers) = match event {
                Event::PointerButton { pos, button, pressed, mut modifiers }
                    if rect.contains(pos) || !pressed =>
                {
                    let button = match button {
                        egui::PointerButton::Primary => Button::Left,
                        egui::PointerButton::Middle => Button::Middle,
                        egui::PointerButton::Secondary => {
                            let to_app = if pressed { modifiers.alt } else { right_to_app };
                            right_to_app = pressed && to_app;
                            if !to_app {
                                continue;
                            }
                            modifiers.alt = false;
                            Button::Right
                        }
                        _ => continue,
                    };
                    (pos, button, pressed, false, modifiers)
                }
                Event::PointerMoved(pos) if hovered => {
                    let any = modes.mouse == Mouse::Motion || (modes.mouse == Mouse::Drags && down);
                    if !any || modes.mouse == Mouse::Clicks {
                        continue;
                    }
                    let button = if down { Button::Left } else { Button::None };
                    (pos, button, true, true, ui.input(|i| i.modifiers))
                }
                Event::MouseWheel { delta, modifiers, unit, .. } if hovered => {
                    let lines = wheel_lines(&mut session.wheel, delta.y, unit, ui);
                    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { continue };
                    let button = if lines > 0 { Button::WheelUp } else { Button::WheelDown };
                    for _ in 0..lines.unsigned_abs() {
                        let (row, col) = cell_at(pos, false);
                        let row = row.clamp(0, rows as isize - 1) as usize;
                        let event = Pointer { button, pressed: true, moved: false, col, row };
                        sent.extend(input::pointer(event, modifiers, modes.encoding));
                    }
                    continue;
                }
                _ => continue,
            };
            if modes.mouse == Mouse::Clicks && moved {
                continue;
            }
            let (row, col) = cell_at(pos, false);
            let (cols, _) = screen.size();
            let row = row.clamp(0, rows as isize - 1) as usize;
            let event = Pointer { button, pressed, moved, col: col.min(cols - 1), row };
            // The plain encodings cannot say where a press past column 223 lands.
            if modes.encoding == Encoding::Plain && col > 222 {
                continue;
            }
            sent.extend(input::pointer(event, modifiers, modes.encoding));
        }
        session.right_to_app = right_to_app;
        if let Some(pty) = &session.pty {
            pty.write(sent);
        }
        return;
    }
    if hovered {
        let (lines, unit) = ui.input(|i| {
            (i.events.iter())
                .filter_map(|e| match e {
                    Event::MouseWheel { delta, unit, .. } => Some((delta.y, *unit)),
                    _ => None,
                })
                .fold((0.0, egui::MouseWheelUnit::Line), |(sum, _), (y, unit)| (sum + y, unit))
        });
        let lines = wheel_lines(&mut session.wheel, lines, unit, ui);
        if lines != 0 {
            if screen.alternate() {
                // The wheel on the alternate screen sends the arrows, so that a pager or an editor scrolls.
                let key = if lines > 0 { Key::ArrowUp } else { Key::ArrowDown };
                let keys = Keys { cursor: screen.cursor_keys(), ..Keys::default() };
                let bytes = input::key(key, Modifiers::NONE, false, keys).unwrap_or_default();
                if let Some(pty) = &session.pty {
                    pty.write(bytes.repeat(lines.unsigned_abs() as usize));
                }
            } else {
                // A scroll steps over hidden lines as over one line.
                // A timer's own line after the screen scrolls as the screen's lines do.
                let max_scroll = screen.history() + usize::from(session.footed);
                let total = max_scroll + rows;
                let scroll =
                    (session.scroll as isize + lines as isize).clamp(0, max_scroll as isize);
                let bottom = fold::snap(folds, total - scroll as usize, lines > 0);
                session.scroll = (total - bottom).min(max_scroll);
            }
        }
    }
    let point = |pos, round| {
        let (row, col) = cell_at(pos, round);
        Point { line: layout.line_clamped(row), col }
    };
    let evicted = screen.evicted();
    if response.drag_started()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let at = point(pos, true);
        session.selection = Some((at, at, evicted));
    }
    if response.dragged()
        && let (Some(pos), Some((from, _, at))) =
            (response.interact_pointer_pos(), session.selection)
    {
        session.selection = Some((from, point(pos, true), at));
        // A drag past the top or the foot of the grid scrolls the scrollback.
        if pos.y < rect.top() {
            session.scroll =
                (session.scroll + 1).min(screen.history() + usize::from(session.footed));
        } else if pos.y > rect.bottom() {
            session.scroll = session.scroll.saturating_sub(1);
        }
    }
    if response.triple_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        session.selection = Some(line_span(screen, point(pos, false), evicted));
    } else if response.double_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        session.selection = word(screen, point(pos, false), evicted);
    } else if response.clicked() {
        session.selection = None;
    }
    // The pointer stays an arrow while an app has the mouse, and turns to an I-beam while ⇧ takes it back.
    if hovered && (shift || modes.mouse == Mouse::Off) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
}

/// The whole lines that a wheel's `delta` moves, up being positive.
fn wheel_lines(rest: &mut f32, delta: f32, unit: egui::MouseWheelUnit, ui: &Ui) -> i32 {
    let lines = match unit {
        egui::MouseWheelUnit::Line => delta * NOTCH,
        egui::MouseWheelUnit::Point => delta / ui::terminal::cell(ui).y,
        egui::MouseWheelUnit::Page => delta * 20.0,
    };
    whole_lines(rest, lines)
}

/// Splits `lines` and the carried `rest` into whole lines, and keeps the fraction in `rest`.
///
/// The carry lets a trackpad's small steps add up.
/// A turn of direction drops it.
pub(super) fn whole_lines(rest: &mut f32, lines: f32) -> i32 {
    if lines * *rest < 0.0 {
        *rest = 0.0;
    }
    let total = *rest + lines;
    let whole = total.trunc();
    *rest = total - whole;
    whole as i32
}

/// The word around `at`, for a double click.
fn word(screen: &Screen, at: Point, evicted: usize) -> Option<(Point, Point, usize)> {
    let (cols, _) = screen.size();
    let line = screen.text(Point { line: at.line, col: 0 }, Point { line: at.line, col: cols });
    let chars: Vec<char> = line.chars().collect();
    let part = |c: &char| c.is_alphanumeric() || "_-./~:".contains(*c);
    if !chars.get(at.col).is_some_and(part) {
        return None;
    }
    let start = (0..at.col).rev().take_while(|&i| part(&chars[i])).last().unwrap_or(at.col);
    let end =
        (at.col..chars.len()).take_while(|&i| part(&chars[i])).last().map_or(at.col, |i| i + 1);
    Some((Point { col: start, ..at }, Point { col: end, ..at }, evicted))
}

/// Selects the line at `at` for a triple click.
///
/// A line that wraps is selected across all of its rows.
fn line_span(screen: &Screen, at: Point, evicted: usize) -> (Point, Point, usize) {
    let (first, end) = wrapped(screen, at.line, usize::MAX);
    let (cols, _) = screen.size();
    (Point { line: first, col: 0 }, Point { line: end, col: cols }, evicted)
}

/// Finds the first and the last row of the line that wraps through row `line`, up to `reach` rows away on each side.
fn wrapped(screen: &Screen, line: usize, reach: usize) -> (usize, usize) {
    let last = (screen.history() + screen.size().1 - 1).min(line.saturating_add(reach));
    let wraps = |line: usize| screen.rows(line, line + 1).first().is_some_and(|row| row.wraps);
    let (mut first, mut end) = (line, line);
    while first > line.saturating_sub(reach) && wraps(first - 1) {
        first -= 1;
    }
    while end < last && wraps(end) {
        end += 1;
    }
    (first, end)
}

/// Reports whether the ⌥ that is down is the left one.
///
/// It is false where the platform does not say.
fn option_on_left() -> bool {
    #[cfg(target_os = "macos")]
    {
        // The flags of the device say which ⌥ is down, the right one by bit 0x40.
        let flags = objc2_app_kit::NSEvent::modifierFlags_class();
        flags.0 & 0x40 == 0
    }
    #[cfg(not(target_os = "macos"))]
    true
}

/// The commands whose prompts show on the rows of `layout`, by their rows, their indexes and their marks.
fn marks(screen: &Screen, layout: &Layout) -> Vec<(usize, usize, ui::terminal::Mark)> {
    (screen.commands().iter().enumerate())
        .filter_map(|(at, command)| {
            let row = layout.row_showing(screen.resolve(&command.prompt)?.line)?;
            let mark = match (command.running(), command.status) {
                (false, Some(status)) if status != 0 => ui::terminal::Mark::Failed,
                _ => ui::terminal::Mark::Dot,
            };
            Some((row, at, mark))
        })
        .collect()
}

/// The time of the newest command that the shell started.
struct Timed {
    /// The line of the command's prompt.
    prompt: Option<usize>,
    outcome: ui::Outcome,
    /// The time when the command ended.
    ended: Option<Instant>,
    waits: bool,
    lead: String,
    time: String,
    elapsed: Duration,
    id: u64,
    text: Option<String>,
}

/// Times the newest command that the shell started.
///
/// A running command has a time once the command has run a second. A command that ended keeps its time until the next
/// command starts, and only when the command ran longer than `limits.interactive`. A full-screen app or an app that
/// reads the pointer has none.
fn timed(screen: &Screen, session: &Session, limits: &Limits) -> Option<Timed> {
    use ui::Outcome;
    if screen.alternate() || screen.modes().mouse != Mouse::Off {
        return None;
    }
    let command = screen.commands().iter().rev().find(|command| command.started.is_some())?;
    let elapsed = command.duration()?;
    let (outcome, lead, time) = match (command.running(), command.status) {
        (true, _) if session.running() => {
            (Outcome::Running, String::new(), running_label(elapsed)?)
        }
        (true, _) => return None,
        (false, _) if elapsed <= limits.interactive => return None,
        (false, Some(status)) if status != 0 => {
            (Outcome::Failed, format!("exit {status} · "), ended_label(elapsed))
        }
        (false, _) => (Outcome::Passed, String::new(), ended_label(elapsed)),
    };
    let waits = command.running() && (session.waits() || elapsed > limits.unresponsive);
    let text = command.text.clone();
    let prompt = screen.resolve(&command.prompt).map(|at| at.line);
    let id = command.id;
    Some(Timed { prompt, outcome, ended: command.ended, waits, lead, time, elapsed, id, text })
}

impl Timed {
    /// Builds the command's timer on `row`, showing the outcome's glyph where `glyph` is true.
    fn drawn(&self, row: usize, glyph: bool) -> ui::terminal::Timer<'_> {
        ui::terminal::Timer {
            row,
            outcome: self.outcome,
            glyph,
            waits: self.waits,
            lead: &self.lead,
            time: &self.time,
        }
    }
}

/// Counts the columns that the text of `line` takes, up to its last char that is not a space.
fn text_cols(screen: &Screen, line: usize) -> usize {
    let Some(row) = screen.rows(line, line + 1).pop() else { return 0 };
    let end = row.cells.iter().rposition(|cell| cell.ch != ' ').map_or(0, |at| at + 1);
    row.cells[..end].iter().map(|cell| if cell.wide { 2 } else { 1 }).sum()
}

/// Picks the line of a timer's own row.
///
/// A blank line under the cursor takes the timer. Otherwise the timer takes a line after the screen. The grid then
/// draws a row higher, and the app's screen keeps its size.
fn footer_line(screen: &Screen) -> usize {
    let (_, rows) = screen.size();
    let (_, row) = screen.cursor_at();
    let under = screen.history() + row + 1;
    let blank = |line| {
        screen
            .rows(line, line + 1)
            .first()
            .is_some_and(|row| row.cells.iter().all(|cell| cell.ch == ' '))
    };
    match row + 1 < rows && blank(under) {
        true => under,
        false => screen.history() + rows,
    }
}

/// The response of a timer, and the command whose menu a click on the timer opens.
type TimerPress = (egui::Response, Option<u64>);

/// An action of the menu of a terminal's grid.
#[derive(Clone, Copy, PartialEq)]
enum GridAction {
    Open,
    OpenAcross,
    OpenInBrowser,
    CopyLink,
    Copy,
    CopyOutput,
    CopyCommand,
    SelectOutput,
    HideOutput,
    RunAgain,
    Command(Command),
}

/// Adds a note with the outcome of the command to each mark in the gutter, and shows the menu of the page.
///
/// A right click on the grid, or a click on a mark, opens the menu. Over a command that ran, the menu acts on that
/// command first. Over a file or a web link, the menu opens it first, and `pane` says which way the other pane lies.
/// The menu ends in the groups of `menu`, which the window carries out.
fn context_menu(
    ui: &mut Ui,
    session: &mut Session,
    (id, pane, (grid, gutter, marked)): (egui::Id, usize, (Rect, f32, bool)),
    (response, layout): (&egui::Response, &Layout),
    (marks, timer): (&[(usize, usize, ui::terminal::Mark)], Option<TimerPress>),
    menu: &[Vec<(Command, (&'static str, String))>],
) -> Option<Effect> {
    let screen = session.screen.as_ref()?;
    let mut opened = None;
    for &(row, at, _) in marks.iter().filter(|_| marked) {
        let Some(command) = screen.commands().get(at) else { continue };
        let rect = ui::terminal::mark_rect(ui, grid, row);
        let response = ui.interact(rect, id.with(("mark", command.id)), egui::Sense::click());
        let note = match (command.running(), command.status, command.duration()) {
            (true, _, Some(duration)) => {
                let time = running_label(duration).unwrap_or_else(|| ended_label(duration));
                format!("Running for {time}")
            }
            (false, Some(status), Some(duration)) => {
                format!("Exited with {status} after {}", ended_label(duration))
            }
            _ => String::new(),
        };
        let response = if note.is_empty() { response } else { ui::note(response, &note) };
        if response.clicked() || response.secondary_clicked() {
            opened = Some(command.text.is_some().then_some(command.id));
            session.menu_target = None;
        }
    }
    if let Some((response, command)) = timer
        && (response.clicked() || response.secondary_clicked())
    {
        opened = Some(command);
        session.menu_target = None;
    }
    if opened.is_none()
        && response.secondary_clicked()
        && !right_click_to_app(ui, session)
        && let Some(pos) = response.interact_pointer_pos()
    {
        let (row, col) = ui::terminal::cell_at(ui, grid, gutter, pos, false);
        let line = layout.line_clamped(row);
        let at = command_at(screen, line);
        opened = Some(at.map(|at| screen.commands()[at].id));
        let link = (usize::try_from(row).ok())
            .and_then(|row| layout.line_at(row))
            .and_then(|line| link_at(screen, session.folder_now(), Point { line, col }));
        session.menu_target = link
            .map(|(_, _, target)| target)
            .filter(|target| matches!(target, Target::Url(_) | Target::File(..)));
    }
    if let Some(command) = opened {
        session.menu_command = command;
    }
    let at = (session.menu_command)
        .and_then(|command| screen.commands().iter().position(|c| c.id == command));
    let action = |value, label, on: bool| ui::menu::Action {
        muted: !on,
        ..ui::menu::Action::new(value, label)
    };
    let copy_keys = ui.ctx().format_shortcut(&crate::window::primary(Modifiers::NONE, Key::C));
    let copy =
        ui::menu::Action::edit(GridAction::Copy, ui::icon::COPY, "Copy").shortcut(Some(&copy_keys));
    let copies: Vec<_> = selected(screen, session.selection).map(|_| copy).into_iter().collect();
    let across = if pane == 0 { "Open Right" } else { "Open Left" };
    let link: Vec<_> = match &session.menu_target {
        Some(Target::File(..)) => vec![
            ui::menu::Action::new(GridAction::Open, "Open"),
            ui::menu::Action::new(GridAction::OpenAcross, across),
            ui::menu::Action::new(GridAction::CopyLink, "Copy Path"),
        ],
        Some(Target::Url(_)) => [
            Some(ui::menu::Action::new(GridAction::OpenInBrowser, "Open in Browser")),
            cfg!(feature = "webview")
                .then(|| ui::menu::Action::new(GridAction::OpenAcross, across)),
            Some(ui::menu::Action::new(GridAction::CopyLink, "Copy Link")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        _ => Vec::new(),
    };
    let command_actions: Vec<_> = match at.and_then(|at| screen.commands().get(at)) {
        Some(command) => {
            let ran = command.text.is_some();
            let output = command.output.is_some() && command.ended.is_some();
            let hide = match session.hidden.contains_key(&command.id) {
                true => "Show Output",
                false => "Hide Output",
            };
            vec![
                action(GridAction::CopyOutput, "Copy Output", output),
                action(GridAction::CopyCommand, "Copy Command", ran),
                action(GridAction::SelectOutput, "Select Output", output),
                action(GridAction::HideOutput, hide, output),
                action(GridAction::RunAgain, "Run Again", ran && !session_busy(screen)),
            ]
        }
        None => Vec::new(),
    };
    // A menu over a file or a web link leaves out the commands of the whole terminal.
    let menu = if link.is_empty() { menu } else { &[] };
    let commands: Vec<Vec<_>> = (menu.iter())
        .map(|group| {
            (group.iter())
                .map(|(command, (name, keys))| {
                    let keys = Some(keys.as_str()).filter(|keys| !keys.is_empty());
                    ui::menu::Action::new(GridAction::Command(*command), name).shortcut(keys)
                })
                .collect()
        })
        .collect();
    let groups: Vec<&[_]> = [&link[..], &copies, &command_actions]
        .into_iter()
        .chain(commands.iter().map(Vec::as_slice))
        .filter(|g| !g.is_empty())
        .collect();
    let choice = ui::menu::context_at(ui, id.with("menu"), opened.is_some(), &groups)?;
    // The terminal takes the keys back from the menu.
    ui.memory_mut(|m| m.request_focus(id));
    let command = at.and_then(|at| Some((at, screen.commands().get(at)?)));
    let output = command.and_then(|(at, command)| {
        (command.output.as_ref().and_then(|a| screen.resolve(a))).zip(screen.output_end(at))
    });
    match choice {
        GridAction::Command(command) => return Some(Effect::Command(command)),
        GridAction::Open => match session.menu_target.take() {
            Some(Target::File(path, None)) => return Some(Effect::Open { path, pinned: true }),
            Some(Target::File(path, Some(at))) => return Some(Effect::OpenAt { path, at }),
            _ => {}
        },
        GridAction::OpenAcross => match session.menu_target.take() {
            Some(Target::File(path, at)) => return Some(Effect::OpenOtherPane { path, at }),
            Some(Target::Url(url)) => return Some(Effect::Browse(url)),
            _ => {}
        },
        GridAction::OpenInBrowser => {
            if let Some(Target::Url(url)) = &session.menu_target {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
        GridAction::CopyLink => match &session.menu_target {
            Some(Target::Url(url)) => ui.ctx().copy_text(url.clone()),
            Some(Target::File(path, _)) => ui.ctx().copy_text(path.to_string()),
            _ => {}
        },
        GridAction::Copy => {
            if let Some(text) = selected(screen, session.selection) {
                ui.ctx().copy_text(text);
            }
        }
        GridAction::CopyOutput => {
            if let Some((from, to)) = output {
                ui.ctx().copy_text(screen.text(from, to).trim_end().to_string());
            }
        }
        GridAction::CopyCommand => {
            if let Some(text) = command.and_then(|(_, command)| command.text.as_ref()) {
                ui.ctx().copy_text(text.clone());
            }
        }
        GridAction::SelectOutput => {
            if let Some((from, to)) = output {
                session.selection = Some((from, to, screen.evicted()));
            }
        }
        GridAction::HideOutput => {
            if let Some((_, command)) = command
                && session.hidden.remove(&command.id).is_none()
            {
                session.hidden.insert(command.id, 0);
            }
        }
        // The command is typed at the prompt, and the person presses return.
        GridAction::RunAgain => {
            let text = command.and_then(|(_, command)| command.text.as_ref());
            if let (Some(text), Some(pty)) = (text, &session.pty) {
                pty.write(text.clone().into_bytes());
            }
        }
    }
    None
}

/// Finds the command that ran whose prompt, line or output shows on `line`.
///
/// A line belongs to the last command whose prompt starts at or above it, until that command's output ends.
fn command_at(screen: &Screen, line: usize) -> Option<usize> {
    let commands = screen.commands();
    let starts = |command: &super::screen::Command| {
        screen.resolve(&command.prompt).is_some_and(|prompt| prompt.line <= line)
    };
    let at = commands.iter().rposition(starts)?;
    let end = screen.output_end(at).map_or(usize::MAX, |end| end.line + usize::from(end.col > 0));
    (commands[at].text.is_some() && line < end).then_some(at)
}

/// Whether a command runs now.
fn session_busy(screen: &Screen) -> bool {
    screen.commands().back().is_some_and(|command| command.running())
}

/// The place that a link opens.
pub(super) enum Target {
    Url(String),
    /// A file, and the line and column from 0 where the text gave them.
    File(FilePath, Option<(usize, usize)>),
    /// A file or folder that no longer exists, in a folder that does.
    Gone,
    /// The files and folders that exist of those that a path with braces names, such as `shots/{light,dark}/`.
    Paths(Vec<FilePath>),
}

/// Picks [`Target::Gone`] for a `path` that does not exist in a folder that does, and none for any other missing path.
fn gone(path: &std::path::Path) -> Option<Target> {
    let folder = path.parent()?;
    (!path.exists() && folder.is_dir()).then_some(Target::Gone)
}

/// An address on the web, up to a space, a quote or a closing bracket.
static URL: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r#"(?:https?|file)://[^\s<>"'`)\]]+"#).ok());

/// A path to a file with an extension and an optional line and column.
///
/// A compiler prints a place in this form.
static PATH: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"[~\w./@+-]*[\w-]\.[\w]+(?::(\d+))?(?::(\d+))?").ok()
});

/// A path with a slash, such as a path to a folder.
static FOLDER: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"[~\w.@+-]*/[~\w./@+-]*").ok());

/// The most rows above and below the pointer that a search for a link reads of a line that wraps.
const LINK_REACH: usize = 32;

/// The most paths that a click on a path with braces opens without a question.
const MAX_OPENED_AT_ONCE: usize = 3;

/// The prompt that asks before a click opens more than [`MAX_OPENED_AT_ONCE`] paths.
#[derive(PartialEq)]
struct Opening(Vec<FilePath>);

/// Asks whether to open each of `paths`.
fn ask_open(window: &mut Window, paths: Vec<FilePath>) {
    let title = format!("Open {} files and folders?", paths.len());
    let subjects: Vec<Subject> =
        paths.iter().map(|path| Subject::new(path.as_str(), path.as_str())).collect();
    let choices = Choices::Confirm("Open All".into());
    window.modal.confirm(Confirmation::new(Opening(paths), title, "", choices).about(subjects));
}

/// The paths to open where the question of [`ask_open`] was answered with Open All.
fn opening(window: &mut Window) -> Vec<Effect> {
    match window.modal.take::<Opening>() {
        Some((Opening(paths), reply)) if reply.choice == Choice::Action => {
            paths.into_iter().map(|path| Effect::Open { path, pinned: true }).collect()
        }
        _ => Vec::new(),
    }
}

/// A path with at least one group of choices in braces, such as `shots/{light,dark}/`.
static BRACED: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?:[~\w./@+-]*\{[\w./@+-]*(?:,[\w./@+-]*)+\})+[~\w./@+-]*").ok()
});

/// Lists each path that the groups in braces of `path` name, in their order.
///
/// A group does not nest inside another.
pub(super) fn expand(path: &str) -> Vec<String> {
    let mut paths = vec![String::new()];
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|close| open + close) else { break };
        let (head, choices) = (&rest[..open], &rest[open + 1..close]);
        paths = (paths.iter())
            .flat_map(|path| choices.split(',').map(move |choice| format!("{path}{head}{choice}")))
            .collect();
        rest = &rest[close + 1..];
    }
    paths.into_iter().map(|path| path + rest).collect()
}

/// Finds the link at `at`.
///
/// It returns the first cell, the cell after the last and the target. A link may wrap over several rows.
/// An OSC 8 link comes first, then a web address, then a path with braces, then a path to a file, then any path with
/// a slash. A path is found from `folder`.
/// A path that does not exist is [`Target::Gone`] when its own folder exists.
pub(super) fn link_at(
    screen: &Screen,
    folder: &std::path::Path,
    at: Point,
) -> Option<(Point, Point, Target)> {
    for (from, to, uri) in screen.links(at.line, at.line + 1) {
        if from <= at && at < to {
            let target = match uri.strip_prefix("file://") {
                Some(rest) => {
                    let path = std::path::Path::new(&rest[rest.find('/').unwrap_or(0)..]);
                    match path.exists() {
                        true => Target::File(FilePath::from(path), None),
                        false => gone(path)?,
                    }
                }
                None => Target::Url(uri.to_string()),
            };
            return Some((from, to, target));
        }
    }
    let (first, last) = wrapped(screen, at.line, LINK_REACH);
    let mut text = String::new();
    // Each character's byte in the text, its cell and the cell after it.
    let mut cells = Vec::new();
    for (line, row) in (first..).zip(screen.rows(first, last + 1)) {
        let mut col = 0;
        for cell in &row.cells {
            let end = col + if cell.wide { 2 } else { 1 };
            cells.push((text.len(), Point { line, col }, Point { line, col: end }));
            text.push(cell.ch);
            col = end;
        }
    }
    let span = |start: usize, end: usize| {
        let from = cells.partition_point(|(byte, ..)| *byte < start);
        let to = cells.partition_point(|(byte, ..)| *byte < end).checked_sub(1)?;
        Some((cells.get(from)?.1, cells.get(to)?.2))
    };
    let over =
        |m: &regex::Match| span(m.start(), m.end()).is_some_and(|(from, to)| from <= at && at < to);
    if let Some(found) = URL.as_ref()?.find_iter(&text).find(over) {
        let url = found.as_str().trim_end_matches(['.', ',', ':', ';']);
        let (from, to) = span(found.start(), found.start() + url.len())?;
        return Some((from, to, Target::Url(url.to_string())));
    }
    let resolve = |text: &str| match text.strip_prefix("~/") {
        Some(rest) => super::session::home().join(rest),
        None => folder.join(text),
    };
    if let Some(braced) = BRACED.as_ref()?.find_iter(&text).find(over) {
        let name = braced.as_str().trim_end_matches(['.', ',', ':', ';']);
        let paths: Vec<FilePath> = (expand(name).iter())
            .map(|path| resolve(path))
            .filter(|path| path.exists())
            .map(FilePath::from)
            .collect();
        let (from, to) = span(braced.start(), braced.start() + name.len())?;
        return (!paths.is_empty()).then_some((from, to, Target::Paths(paths)));
    }
    let found = PATH.as_ref()?.captures_iter(&text).find(|c| c.get(0).is_some_and(|m| over(&m)));
    if let Some(found) = found
        && let Some(whole) = found.get(0)
        && let path = resolve(whole.as_str().split(':').next()?)
        && !path.is_dir()
    {
        let (from, to) = span(whole.start(), whole.end())?;
        if !path.is_file() {
            return Some((from, to, gone(&path)?));
        }
        let number = |at: usize| found.get(at)?.as_str().parse::<usize>().ok();
        let place = number(1)
            .map(|line| (line.saturating_sub(1), number(2).map_or(0, |col| col.saturating_sub(1))));
        return Some((from, to, Target::File(FilePath::from(path), place)));
    }
    let whole = FOLDER.as_ref()?.find_iter(&text).find(over)?;
    let name = whole.as_str().trim_end_matches(['.', ',', ':', ';']);
    let (from, to) = span(whole.start(), whole.start() + name.len())?;
    let path = resolve(name.trim_end_matches('/'));
    match path.exists() {
        true => Some((from, to, Target::File(FilePath::from(path), None))),
        false => Some((from, to, gone(&path)?)),
    }
}
