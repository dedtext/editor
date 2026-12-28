use super::screen::{Colors, Point, Screen};
use super::{page, restore, resume};
use crate::workspace::FilePath;

fn screen() -> Screen {
    Screen::new(40, 10, 100, Colors::default())
}

/// Lists the text of each row of `screen` without the spaces at the end.
fn lines(screen: &Screen) -> Vec<String> {
    let (_, rows) = screen.size();
    let rows = screen.rows(0, screen.history() + rows);
    let line = |row: &ui::terminal::Row| row.cells.iter().map(|c| c.ch).collect::<String>();
    rows.iter().map(|row| line(row).trim_end().to_string()).collect()
}

/// Feeds a prompt, the command `line`, the `output` and the exit `status`.
fn command(screen: &mut Screen, line: &str, output: &str, status: i32) {
    let bytes = format!(
        "\x1b]133;A\x07$ \x1b]133;B\x07{line}\r\n\x1b]133;C\x07{output}\x1b]133;D;{status}\x07"
    );
    screen.feed(bytes.as_bytes());
}

#[test]
fn kept_output_hides_secrets_and_keeps_colors_and_marks() {
    let mut old = screen();
    command(&mut old, "cat .env", "TOKEN=abc123\r\n", 0);
    command(&mut old, "echo password=hunter2", "password=hunter2\r\n", 0);
    command(&mut old, "make", "\x1b[31merror\x1b[0m: failed\r\n", 2);
    old.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    let saved = restore::keep(&old).unwrap();
    assert!(!saved.contains("abc123") && !saved.contains("hunter2"), "{saved:?}");
    let mut new = screen();
    new.feed(saved.as_bytes());
    let text = lines(&new).join("\n");
    assert!(text.contains("$ cat .env\n••••\n$ echo password=••••"), "{text}");
    assert!(text.contains("error: failed"), "{text}");
    let commands: Vec<_> = new.commands().iter().map(|c| (c.text.clone(), c.status)).collect();
    assert_eq!(commands[2], (Some("make".into()), Some(2)));
    let rows = new.rows(0, 10);
    let error = rows
        .iter()
        .find(|row| row.cells.iter().map(|c| c.ch).collect::<String>().starts_with("error"))
        .unwrap();
    assert_eq!(error.cells[0].style.fg, Some(lex::ansi::Color::Ansi(1)));
}

#[test]
fn nothing_is_kept_without_marks_or_on_the_alternate_screen() {
    let mut plain = screen();
    plain.feed(b"$ ls\r\nfile\r\n");
    assert_eq!(restore::keep(&plain), None);
    let mut full = screen();
    command(&mut full, "vim", "", 0);
    full.feed(b"\x1b[?1049hscreen of vim");
    assert_eq!(restore::keep(&full), None);
}

#[test]
fn saved_output_drops_the_last_line_of_a_secret_that_ends_without_a_new_line() {
    let mut old = screen();
    command(&mut old, "cat .netrc", "first\r\ncorrecthorse", 0);
    old.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    let saved = restore::keep(&old).unwrap();
    assert!(!saved.contains("first") && !saved.contains("correcthorse"), "{saved:?}");
}

#[test]
fn kept_output_shows_the_command_that_an_agent_prints_to_resume_its_session() {
    let mut old = screen();
    let resume = "claude --resume c8396680-a9e3-4d39-ac96-541580cc86f0";
    command(&mut old, "claude", &format!("Resume this session with:\r\n{resume}\r\n"), 0);
    let mut new = screen();
    new.feed(restore::keep(&old).unwrap().as_bytes());
    let text = lines(&new).concat();
    assert!(text.contains(resume), "{text}");
}

#[test]
fn a_saved_title_hides_the_secrets_of_its_command_line() {
    let title = restore::hidden("PGPASSWORD=hunter2 psql");
    assert!(!title.contains("hunter2") && title.contains("psql"), "{title}");
}

#[test]
fn a_row_names_the_first_line_of_the_last_command_with_its_secrets_hidden() {
    let mut screen = screen();
    assert_eq!(super::session::last_command(&screen), None);
    command(&mut screen, "make install", "done\r\n", 0);
    command(&mut screen, "PGPASSWORD=hunter2 psql", "", 1);
    screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    let title = super::session::last_command(&screen).unwrap();
    assert!(!title.contains("hunter2") && title.ends_with(" psql"), "{title}");
}

#[test]
fn a_title_that_leads_with_one_symbol_splits_into_the_symbol_and_the_rest() {
    assert_eq!(super::pictograph("◐ Terminal drag"), Some(("◐", "Terminal drag")));
    assert_eq!(super::pictograph("⠋ build"), Some(("⠋", "build")));
    assert_eq!(super::pictograph("✳\u{FE0F} Agent"), Some(("✳", "Agent")));
    assert_eq!(super::pictograph("🚀 deploy"), Some(("🚀", "deploy")));
    assert_eq!(super::pictograph("vim notes.md"), None);
    assert_eq!(super::pictograph("- notes"), None);
    assert_eq!(super::pictograph("◐◑ two"), None);
    assert_eq!(super::pictograph("◐ "), None);
}

#[test]
fn a_snapshot_draws_the_screen_its_marks_and_its_modes_again() {
    let mut old = Screen::new(20, 4, 100, Colors::default());
    command(&mut old, "ls", "\x1b[1;32mone\x1b[0m\r\ntwo\r\nthree\r\n", 0);
    old.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07agent\r\n\x1b]133;C\x07");
    old.feed(b"\x1b[?2004h\x1b[?1h\x1b[>1u\x1b[?1000h\x1b[?1006h\x1b[6 q\x1b]2;Agent\x07");
    old.feed(b"> typed\x1b[2D");
    let mut new = Screen::new(20, 4, 100, Colors::default());
    new.feed(resume::escapes(&old).as_bytes());
    assert_eq!(lines(&new), lines(&old));
    assert_eq!(new.cursor(), old.cursor());
    let style = |screen: &Screen| {
        let rows = screen.rows(0, screen.history() + 4);
        rows.into_iter().find(|row| row.cells[0].ch == 'o').map(|row| row.cells[0].style)
    };
    assert_eq!(style(&new), style(&old));
    assert!(new.bracketed_paste() && new.cursor_keys());
    assert_eq!(
        (new.keyboard(), new.modes(), new.cursor_style()),
        (old.keyboard(), old.modes(), old.cursor_style())
    );
    assert_eq!(new.title(), Some("Agent"));
    let commands = |screen: &Screen| {
        let commands = screen.commands().iter();
        commands.map(|c| (c.text.clone(), c.status, c.running())).collect::<Vec<_>>()
    };
    assert_eq!(commands(&new), commands(&old));
}

#[test]
fn a_snapshot_of_a_full_screen_app_keeps_the_shell_under_it() {
    let mut old = Screen::new(20, 4, 100, Colors::default());
    old.feed(b"$ vim\r\n\x1b[?1049h\x1b[Hfile text\x1b[2;1H~\x1b[1;3H");
    let mut new = Screen::new(20, 4, 100, Colors::default());
    new.feed(resume::escapes(&old).as_bytes());
    assert!(new.alternate());
    assert_eq!((lines(&new), new.cursor()), (lines(&old), old.cursor()));
    for screen in [&mut old, &mut new] {
        screen.feed(b"\x1b[?1049l");
    }
    assert_eq!((lines(&new), new.cursor()), (lines(&old), old.cursor()));
}

/// The tests that start a shell in a pty.
#[cfg(unix)]
mod shell {
    use egui::{Event, Key, Modifiers};
    use std::time::Duration;

    use crate::system::Limits;
    use crate::system::state::LiveShell;
    use crate::testing::{bare, draw_until, frames, until, window};
    use crate::window::{Command, On, Root, WindowId};
    use crate::workspace::FilePath;

    /// Limits under which a command's output is never still enough for it to wait at a prompt.
    fn still() -> Limits {
        Limits { quiet: Duration::ZERO, ..Limits::default() }
    }

    fn enter() -> Event {
        Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    /// Types `line` and Enter into the terminal that has the keys.
    fn run(screen: &ui::testing::Screen, app: &mut Root, line: &str) {
        screen.draw(vec![Event::Text(line.into()), enter()], |ui| app.draw(ui));
    }

    /// Runs `line`, which ends in `cat`, in the terminal `path`, and returns once `cat` answers a line.
    ///
    /// The shell's child is in the foreground before `cat` starts, and that child can still print or lose a ⌃C.
    /// On a busy macOS a shell sometimes cannot give `cat` a process group, and then `line` runs again.
    fn start_cat(screen: &ui::testing::Screen, app: &mut Root, path: &str, line: &str) {
        for _ in 0..5 {
            let count = app.extensions.terminals.text(path).matches("ready").count();
            run(screen, app, line);
            run(screen, app, "ready");
            until(screen, app, |app| {
                app.extensions.terminals.text(path).matches("ready").count() >= count + 2
            });
            // A shell that reads the line in place of `cat` prints an error after it.
            let echoed = app.extensions.terminals.text(path).trim_end().ends_with("ready\nready");
            if echoed && app.extensions.terminals.command_running(path).is_some() {
                return;
            }
            screen.draw(vec![interrupt()], |ui| app.draw(ui));
            until(screen, app, |app| app.extensions.terminals.text(path).trim_end().ends_with('$'));
        }
        panic!("`{line}` did not start: {}", app.extensions.terminals.text(path));
    }

    fn terminal_path(app: &Root) -> String {
        app.window.tabs.active_path().map(FilePath::to_string).unwrap_or_default()
    }

    #[test]
    fn a_restart_carries_a_running_command_to_the_new_window_with_its_screen() {
        let (screen, mut app) = window("terminal-carry", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        start_cat(&screen, &mut app, &path, "echo before; cat");
        let mut new = app.hand_over().unwrap();
        let terminal = &mut new.terminals[0];
        let live = terminal.live.expect("the shell runs");
        // The new build inherits its own descriptor of the pty, as the process that a restart starts does.
        // SAFETY: `dup` takes a plain integer and has no memory to misuse.
        terminal.live = Some(LiveShell { pty: unsafe { libc::dup(live.pty) }, ..live });
        super::super::resume::inherit(new.terminals.iter_mut());
        (app.restarting, app.quitting) = (true, true);
        app.close();
        let mut resumed = crate::start_window(&screen.ctx, WindowId::next(), new);
        screen.draw(Vec::new(), |ui| resumed.draw(ui));
        let path = terminal_path(&resumed);
        assert!(resumed.extensions.terminals.text(&path).lines().any(|line| line == "before"));
        run(&screen, &mut resumed, "after");
        until(&screen, &mut resumed, |app| {
            app.extensions.terminals.text(&path).matches("after").count() >= 2
        });
        assert!(resumed.extensions.terminals.command_running(&path).is_some());
        resumed.close();
    }

    #[test]
    fn a_restart_that_fails_leaves_the_running_command_in_its_window() {
        let (screen, mut app) = window("terminal-carry-fails", &[]);
        let path = cat(&screen, &mut app);
        let new = app.hand_over().unwrap();
        assert!(new.terminals[0].live.is_some());
        app.take_back_handover();
        run(&screen, &mut app, "after");
        until(&screen, &mut app, |app| {
            app.extensions.terminals.text(&path).matches("after").count() >= 2
        });
        assert!(app.extensions.terminals.command_running(&path).is_some());
        app.close();
    }

    /// Opens a terminal that runs `cat` after it prints `before`, and gives its path.
    fn cat(screen: &ui::testing::Screen, app: &mut Root) -> String {
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(app);
        until(screen, app, |app| app.extensions.terminals.text(&path).contains('$'));
        start_cat(screen, app, &path, "echo before; cat");
        path
    }

    #[test]
    fn a_terminal_moves_to_another_window_with_its_running_command_and_its_screen() {
        let (from_screen, mut from) = window("terminal-move-from", &[]);
        let path = cat(&from_screen, &mut from);
        let view = from.window.tabs.active().unwrap();
        assert!(from.window.leaves(view));
        from.extensions.terminals.rename(&path, "Moved");
        let (to_screen, mut to) = window("terminal-move-to", &[]);
        // The window has a terminal of its own, whose path the moved one may not take.
        to.run_command(&to_screen.ctx, Command::NewTerminal, On::Shown);
        let existing = terminal_path(&to);
        from.send_tab(&from_screen.ctx, view, Some(to.window.id), (0.0, 0.0));
        assert!(!from.window.tabs.contains(&path));
        until(&to_screen, &mut to, |to| terminal_path(to) != existing);
        let moved = terminal_path(&to);
        assert_eq!(to.extensions.terminals.title(&moved), "Moved");
        assert!(to.extensions.terminals.text(&moved).lines().any(|line| line == "before"));
        from_screen.draw(Vec::new(), |ui| from.draw(ui));
        from.close();
        run(&to_screen, &mut to, "after");
        until(&to_screen, &mut to, |to| {
            to.extensions.terminals.text(&moved).matches("after").count() >= 2
        });
        assert!(to.extensions.terminals.command_running(&moved).is_some());
        to.close();
    }

    #[test]
    fn a_terminal_that_could_not_move_opens_again_with_its_command_running() {
        let (screen, mut app) = window("terminal-move-fails", &[]);
        let path = cat(&screen, &mut app);
        app.shared.platform.new_window = Box::new(|_, _| Err("no window".into()));
        let view = app.window.tabs.active().unwrap();
        app.send_tab(&screen.ctx, view, None, (0.0, 0.0));
        draw_until(&screen, &mut app, |shot| shot.has("no window"));
        let path = Some(terminal_path(&app)).filter(|now| *now != path).unwrap();
        assert!(app.extensions.terminals.command_running(&path).is_some());
        // The window closes before it takes the terminal.
        let gone = WindowId::next();
        crate::window::directory::register(gone);
        let view = app.window.tabs.active().unwrap();
        app.send_tab(&screen.ctx, view, Some(gone), (0.0, 0.0));
        assert!(!app.window.tabs.contains(&path));
        std::thread::sleep(Duration::from_millis(50));
        crate::window::directory::remove(gone);
        until(&screen, &mut app, |app| super::super::owns(&terminal_path(app)));
        run(&screen, &mut app, "after");
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| {
            app.extensions.terminals.text(&path).matches("after").count() >= 2
        });
        app.close();
    }

    #[test]
    fn a_restart_keeps_the_bell_on_a_hidden_terminal_tab() {
        let (screen, mut app) = window("terminal-carry-bell", &[("a.txt", "a\n")]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, "sleep 1; printf '\\a'; cat");
        crate::testing::opened(&screen, &mut app, "a.txt");
        let rang = |app: &Root, path: &str| {
            app.extensions.terminals.glyph(path, &still()).1 == Some(super::super::Mark::Bell)
        };
        until(&screen, &mut app, |app| rang(app, &path));
        let mut new = app.hand_over().unwrap();
        let terminal = &mut new.terminals[0];
        assert!(terminal.bell && !terminal.shown);
        let live = terminal.live.expect("the shell runs");
        // SAFETY: `dup` takes a plain integer and has no memory to misuse.
        terminal.live = Some(LiveShell { pty: unsafe { libc::dup(live.pty) }, ..live });
        super::super::resume::inherit(new.terminals.iter_mut());
        (app.restarting, app.quitting) = (true, true);
        app.close();
        let mut resumed = crate::start_window(&screen.ctx, WindowId::next(), new);
        screen.draw(Vec::new(), |ui| resumed.draw(ui));
        let tab = resumed.window.tabs.iter().find(|tab| super::super::owns(tab.path()));
        let path = tab.unwrap().path().to_string();
        assert!(rang(&resumed, &path));
        resumed.close();
    }

    #[test]
    fn a_long_command_that_ends_as_a_restart_starts_marks_its_hidden_tab() {
        let (screen, mut app) = window("terminal-carry-ended", &[("a.txt", "a\n")]);
        app.shared.limits.interactive = Duration::from_secs(1);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        // The test's shell does not mark its prompts, so the command marks its own start and end.
        let marks = r"printf '\033]133;A\007\033]133;B\007\033]133;C\007'; sleep 2; printf '\033]133;D;0\007'; cat";
        run(&screen, &mut app, marks);
        until(&screen, &mut app, |app| app.extensions.terminals.command_running(&path).is_some());
        crate::testing::opened(&screen, &mut app, "a.txt");
        // No frame reads the shell while the command ends, so only the restart sees the end.
        std::thread::sleep(Duration::from_secs(3));
        let new = app.hand_over().unwrap();
        let outcome = Some(crate::system::state::CommandExit { status: Some(0) });
        assert_eq!(new.terminals[0].outcome, outcome);
        (app.restarting, app.quitting) = (true, true);
        app.close();
    }

    #[test]
    fn closing_a_window_asks_to_stop_a_command_once_its_unsaved_changes_are_answered() {
        let (screen, mut app) = window("terminal-quit", &[("a.txt", "a\n")]);
        crate::testing::opened(&screen, &mut app, "a.txt");
        crate::testing::retype(&mut app.text("a.txt"), "typed\n");
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, "sleep 30");
        until(&screen, &mut app, |app| app.extensions.terminals.command_running(&path).is_some());
        let shot = crate::testing::request_close(&screen, &mut app);
        assert!(shot.has("Save changes to a.txt?"), "{shot:?}");
        crate::testing::frames(&screen, &mut app, vec![shot.click("Don't Save")]);
        let shot = crate::testing::request_close(&screen, &mut app);
        assert!(shot.has("Terminate"), "{shot:?}");
        assert!(!app.closes);
    }

    /// Runs `script` in a new terminal until it prints `ready`, and confirms the close of the window.
    fn close_over(name: &str, script: &str, save: Duration) -> (ui::testing::Screen, Root, String) {
        let (screen, mut app) = window(name, &[]);
        app.window.shared.limits.save = save;
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, script);
        until(&screen, &mut app, |app| {
            let text = app.extensions.terminals.text(&path);
            text.lines().any(|line| line.trim() == "ready")
        });
        let shot = crate::testing::request_close(&screen, &mut app);
        assert!(shot.has("Terminate"), "{shot:?}");
        crate::testing::click_on(&screen, &mut app, "Terminate");
        (screen, app, path)
    }

    /// Draws frames until the window asks its viewport to close, and gives the time that this took.
    fn time_to_close(screen: &ui::testing::Screen, app: &mut Root) -> Duration {
        let start = std::time::Instant::now();
        crate::testing::soon(|| {
            assert!(app.closing(), "a Quit goes on while the commands end");
            let input = ui::testing::input_at(screen.size, Vec::new());
            let (_, outputs) = ui::testing::pass(&screen.ctx, input, |ui| app.draw(ui));
            let mut commands = outputs.values().flat_map(|output| &output.commands);
            commands.any(|command| *command == egui::ViewportCommand::Close)
        });
        let elapsed = start.elapsed();
        let mut input = ui::testing::input_at(screen.size, Vec::new());
        let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
        ui::testing::draw(&screen.ctx, input, |ui| app.draw(ui));
        assert!(app.closes);
        elapsed
    }

    #[test]
    fn a_closing_window_reads_what_a_command_prints_as_it_ends_and_the_next_prompt() {
        let script = r#"sh -c 'trap "sleep 0.2; echo resume-me; exit" TERM; echo ready; while kill -0 $PPID; do sleep 0.05; done'"#;
        let save = Duration::from_secs(20);
        let (screen, mut app, path) = close_over("terminal-goodbye", script, save);
        assert!(time_to_close(&screen, &mut app) < save, "the close waits only for the command");
        let text = app.extensions.terminals.text(&path);
        let goodbye = text.lines().position(|line| line.trim() == "resume-me");
        let goodbye = goodbye.unwrap_or_else(|| panic!("{text}"));
        assert!(text.lines().skip(goodbye + 1).any(|line| line.contains('$')), "{text}");
    }

    #[test]
    fn a_window_closes_at_the_limit_over_a_command_that_does_not_end() {
        let script =
            r#"sh -c 'trap "" TERM; echo ready; while kill -0 $PPID; do sleep 0.05; done'"#;
        let save = Duration::from_millis(400);
        let (screen, mut app, path) = close_over("terminal-stubborn", script, save);
        assert!(time_to_close(&screen, &mut app) >= Duration::from_millis(200));
        assert!(app.extensions.terminals.command_running(&path).is_some());
    }

    #[test]
    fn a_window_that_closes_without_a_frame_still_reads_what_its_command_prints() {
        let script = r#"sh -c 'trap "echo resume-me; exit" TERM; echo ready; while kill -0 $PPID; do sleep 0.05; done'"#;
        let (screen, mut app) = window("terminal-exit", &[]);
        app.window.shared.limits.save = Duration::from_secs(20);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, script);
        until(&screen, &mut app, |app| {
            let text = app.extensions.terminals.text(&path);
            text.lines().any(|line| line.trim() == "ready")
        });
        app.close();
        let text = app.extensions.terminals.text(&path);
        assert!(text.lines().any(|line| line.trim() == "resume-me"), "{text}");
    }

    #[test]
    fn a_new_terminal_opens_a_shell_in_the_workspace_folder_of_the_active_file() {
        let (screen, mut app) = window("terminal-folder", &[("sub/a.txt", "a")]);
        crate::testing::opened(&screen, &mut app, "sub/a.txt");
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        assert!(super::super::owns(&path));
        assert_eq!(app.extensions.terminals.folder_of(&path), Some(app.root()));
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, "pwd");
        let folder = dunce::canonicalize(app.root()).unwrap();
        let folder = FilePath::from(&*folder);
        until(&screen, &mut app, |app| {
            // A long path wraps onto a second row.
            app.extensions.terminals.text(&path).replace('\n', "").contains(folder.as_str())
        });
    }

    #[test]
    fn close_tab_asks_while_a_command_runs_and_closes_at_a_prompt() {
        let (screen, mut app) = window("terminal-close", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, "sleep 30");
        until(&screen, &mut app, |app| app.extensions.terminals.command_running(&path).is_some());
        app.run_command(&screen.ctx, Command::CloseTab, On::Shown);
        crate::testing::draw_until(&screen, &mut app, |shot| shot.has("Terminate"));
        assert!(app.window.tabs.contains(&path));
        screen.draw(
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            |ui| app.draw(ui),
        );
        // ⌃C ends the command, and the tab then closes without asking.
        screen.draw(Vec::new(), |ui| app.draw(ui));
        let view = app.window.tabs.active();
        app.window.focus.move_to(view);
        until(&screen, &mut app, |app| app.extensions.terminals.has_keys(&app.window, &screen.ctx));
        screen.draw(
            vec![Event::Key {
                key: Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }],
            |ui| app.draw(ui),
        );
        until(&screen, &mut app, |app| app.extensions.terminals.command_running(&path).is_none());
        app.run_command(&screen.ctx, Command::CloseTab, On::Shown);
        until(&screen, &mut app, |app| !app.window.tabs.contains(&path));
    }

    #[test]
    fn clicking_the_tab_of_a_terminal_gives_the_terminal_the_keys() {
        let (screen, mut app) = window("terminal-tab-keys", &[("a.txt", "a\n")]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        crate::testing::opened(&screen, &mut app, "a.txt");
        assert!(!app.extensions.terminals.has_keys(&app.window, &screen.ctx));
        let title = app.extensions.terminals.title(&path);
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let tab = crate::testing::tab_at(&shot, &title, (0.0, f32::MAX));
        crate::testing::frames(&screen, &mut app, ui::testing::click_frames(tab).into());
        until(&screen, &mut app, |app| app.extensions.terminals.has_keys(&app.window, &screen.ctx));
        run(&screen, &mut app, "echo typed-$((6*7))");
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains("typed-42"));
    }

    #[test]
    fn closing_terminals_in_a_row_gives_each_one_shown_next_the_keys() {
        let (screen, mut app) = window("terminal-close-keys", &[("a.txt", "a\n")]);
        crate::testing::opened(&screen, &mut app, "a.txt");
        for _ in 0..3 {
            app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
            let path = terminal_path(&app);
            until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        }
        let has_keys = |app: &mut Root| {
            let shown = crate::features::terminal::page::grid_id(&app.window, &terminal_path(app));
            screen.ctx.memory(|m| m.has_focus(shown))
        };
        // The tree keeps its selection while a terminal has the keys.
        app.extensions.explorer.select_alone(&app.at("a.txt"));
        until(&screen, &mut app, has_keys);
        // Off macOS a terminal with the keys sends ⌃W to its app, so the test runs Close Tab itself.
        let close = |app: &mut Root| app.run_command(&screen.ctx, Command::CloseTab, On::Shown);
        let path = terminal_path(&app);
        close(&mut app);
        until(&screen, &mut app, |app| !app.window.tabs.contains(&path));
        until(&screen, &mut app, has_keys);
        // The next one closes from a prompt, which takes the keys from the terminal.
        let path = terminal_path(&app);
        start_cat(&screen, &mut app, &path, "cat");
        close(&mut app);
        crate::testing::draw_until(&screen, &mut app, |shot| shot.has("Terminate"));
        crate::testing::click_on(&screen, &mut app, "Terminate");
        until(&screen, &mut app, |app| !app.window.tabs.contains(&path));
        until(&screen, &mut app, has_keys);
        run(&screen, &mut app, "echo typed-$((6*7))");
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains("typed-42"));
    }

    #[test]
    fn control_tab_in_a_terminal_shows_the_next_tab_as_in_terminal() {
        let (screen, mut app) = window("terminal-next-tab", &[("a.txt", "a\n")]);
        crate::testing::opened(&screen, &mut app, "a.txt");
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.has_keys(&app.window, &screen.ctx));
        let control = match cfg!(target_os = "macos") {
            true => Modifiers::CTRL,
            false => Modifiers::CTRL | Modifiers::COMMAND,
        };
        let tab = ui::testing::key(Key::Tab, control);
        crate::testing::frames(&screen, &mut app, vec![vec![tab], vec![]]);
        assert_eq!(app.window.tabs.active_path(), Some(&app.at("a.txt")));
        assert_ne!(terminal_path(&app), path);
    }

    #[test]
    fn new_terminal_on_the_welcome_page_of_no_folder_starts_where_ded_ran_and_a_restart_keeps_it() {
        let here = crate::testing::folder("terminal-here", &[]);
        let (screen, mut app) = bare(&here);
        app.extensions.terminals.here = Some(here.clone());
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        for events in ui::testing::click_frames(shot.at("New Terminal")) {
            screen.draw(events, |ui| app.draw(ui));
        }
        let path = terminal_path(&app);
        assert_eq!(app.extensions.terminals.folder_of(&path), Some(here.as_path()));
        assert_eq!(app.hand_over().unwrap().here, Some(here));
    }

    #[test]
    fn new_terminal_on_a_row_starts_in_its_folder_or_the_folder_of_its_file() {
        let (screen, mut app) = window("terminal-row", &[("sub/a.txt", "a\n")]);
        let sub = app.root().join("sub");
        for row in [app.at("sub/a.txt"), app.at("sub")] {
            app.run_command(&screen.ctx, Command::NewTerminal, On::Row(row.as_str()));
            let path = terminal_path(&app);
            assert_eq!(app.extensions.terminals.folder_of(&path), Some(sub.as_path()));
        }
    }

    #[test]
    fn an_exited_shell_keeps_its_output_and_restarts_in_the_same_tab() {
        let (screen, mut app) = window("terminal-exit", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, "echo before; exit 3");
        crate::testing::draw_until(&screen, &mut app, |shot| shot.has("sh exited with 3"));
        assert!(app.extensions.terminals.text(&path).contains("before"));
        crate::testing::click_on(&screen, &mut app, "Restart");
        until(&screen, &mut app, |app| {
            app.extensions.terminals.text(&path).matches('$').count() >= 2
        });
        assert!(app.extensions.terminals.text(&path).contains("before"));
    }

    #[test]
    fn a_picked_shell_restarts_the_terminal_after_asking_to_stop_its_command() {
        let (screen, mut app) = window("terminal-shell", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        start_cat(&screen, &mut app, &path, "cat");
        app.run_command(&screen.ctx, Command::ChangeShell, On::Shown);
        crate::testing::draw_until(&screen, &mut app, |shot| shot.has("Login Shell"));
        crate::testing::entered(&screen, &mut app, "bash");
        crate::testing::draw_until(&screen, &mut app, |shot| shot.has("Stop and Restart"));
        assert!(app.window.shared.settings.shell().is_some_and(|shell| shell.ends_with("bash")));
        crate::testing::click_on(&screen, &mut app, "Stop and Restart");
        until(&screen, &mut app, |app| {
            let shell = app.extensions.terminals.shell_of(&path);
            shell.is_some_and(|shell| shell.ends_with("bash"))
                && app.extensions.terminals.command_running(&path).is_none()
        });
    }

    #[test]
    fn a_new_shell_named_by_its_path_restarts_the_terminal_in_it() {
        let (screen, mut app) = window("terminal-new-shell", &[("shells/my-sh", "")]);
        let file = app.at("shells/my-sh").to_string();
        std::fs::write(&file, "#!/bin/sh\nexec /bin/sh \"$@\"\n").unwrap();
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        app.run_command(&screen.ctx, Command::ChangeShell, On::Shown);
        draw_until(&screen, &mut app, |shot| shot.has("Login Shell"));
        let shot = frames(&screen, &mut app, vec![vec![Event::Text(file.clone())], vec![]]);
        assert!(shot.has(&format!("New Shell `{file}`…")), "{shot:?}");
        frames(&screen, &mut app, vec![vec![enter()], vec![], vec![]]);
        // The path shows under the box once the search finds the file.
        draw_until(&screen, &mut app, |shot| {
            shot.texts().iter().filter(|t| **t == file).count() == 2
        });
        frames(&screen, &mut app, vec![vec![enter()], vec![]]);
        until(&screen, &mut app, |app| {
            app.extensions.terminals.shell_of(&path).is_some_and(|shell| shell.ends_with("my-sh"))
        });
        assert_eq!(app.window.shared.settings.shell(), Some(file.as_str()));
    }

    #[test]
    fn a_new_shell_that_is_not_found_is_not_chosen() {
        let (screen, mut app) = window("terminal-new-shell-missing", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        app.run_command(&screen.ctx, Command::ChangeShell, On::Shown);
        draw_until(&screen, &mut app, |shot| shot.has("Login Shell"));
        frames(&screen, &mut app, vec![vec![Event::Text("nope-sh".into())], vec![]]);
        frames(&screen, &mut app, vec![vec![enter()], vec![], vec![]]);
        draw_until(&screen, &mut app, |shot| shot.has("No `nope-sh` found on path"));
        let shot = frames(&screen, &mut app, vec![vec![enter()], vec![]]);
        assert!(shot.has("Use Shell"), "{shot:?}");
        assert_eq!(app.window.shared.settings.shell(), None);
    }

    #[test]
    fn an_app_that_asks_hears_that_it_lost_the_keys_when_its_tab_hides_and_got_them_back() {
        let (screen, mut app) = window("terminal-focus", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let first = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&first).contains('$'));
        let read = "stty raw -echo; printf '\\033[?1004h'; dd bs=1 count=6 2>/dev/null | od -An -tx1; stty sane";
        run(&screen, &mut app, read);
        until(&screen, &mut app, |app| {
            let session = &app.extensions.terminals.sessions[first.as_str()];
            session.screen.as_ref().is_some_and(|screen| screen.modes().focus)
        });
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let second = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&second).contains('$'));
        app.window.tabs.show(&first);
        app.window.focus.move_to(app.window.tabs.active());
        until(&screen, &mut app, |app| {
            let text = app.extensions.terminals.text(&first);
            text.split_whitespace().collect::<String>().contains("1b5b4f1b5b49")
        });
    }

    #[test]
    fn a_bell_in_a_hidden_terminal_marks_its_tab_and_the_dock_until_the_tab_shows() {
        let (screen, mut app) = window("terminal-bell", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let first = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&first).contains('$'));
        run(&screen, &mut app, "sleep 1; printf '\\a'");
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        until(&screen, &mut app, |app| app.extensions.terminals.ringing() == 1);
        let (glyph, mark) = app.extensions.terminals.glyph(&first, &still());
        assert_eq!((&*glyph, mark), (ui::icon::BELL_SIMPLE_FILL, Some(super::super::Mark::Bell)));
        app.window.tabs.show(&first);
        until(&screen, &mut app, |app| app.extensions.terminals.ringing() == 0);
        assert_eq!(app.extensions.terminals.glyph(&first, &still()).1, None);
    }

    #[test]
    fn a_symbol_that_leads_the_title_is_the_glyph_until_a_mark_takes_its_place() {
        let (screen, mut app) = window("terminal-pictograph", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.screen.as_mut().unwrap().feed("\x1b]0;◐ build\x07".as_bytes());
        let terminals = &app.extensions.terminals;
        assert_eq!(
            (&*terminals.glyph(&path, &still()).0, terminals.title(&path)),
            ("◐", "build".into())
        );
        app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap().bell = true;
        assert_eq!(&*app.extensions.terminals.glyph(&path, &still()).0, ui::icon::BELL_SIMPLE_FILL);
        assert_eq!(app.extensions.terminals.title(&path), "build");
    }

    #[test]
    fn a_running_command_spins_the_glyph_until_it_waits_at_a_prompt() {
        let (screen, mut app) = window("terminal-busy", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let glyph = |app: &Root| app.extensions.terminals.glyph(&path, &still()).0;
        assert_eq!(&*glyph(&app), ui::icon::TERMINAL_WINDOW);
        // An idle `cat` would turn the spinner into the hourglass.
        app.shared.limits.interactive = Duration::from_secs(60);
        start_cat(&screen, &mut app, &path, "cat");
        until(&screen, &mut app, |app| &*glyph(app) == ui::icon::CIRCLE_NOTCH);
        let long = Limits { unresponsive: Duration::ZERO, ..still() };
        let sand = |app: &Root| app.extensions.terminals.glyph(&path, &long).0;
        until(&screen, &mut app, |app| &*sand(app) == ui::icon::HOURGLASS);
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
        // The echo of ⌃C moves the cursor before `cat` ends, so the glyph alone does not tell that it ended.
        until(&screen, &mut app, |app| app.extensions.terminals.command_running(&path).is_none());
        assert_eq!(&*glyph(&app), ui::icon::TERMINAL_WINDOW);
        run(&screen, &mut app, "printf 'Name: '; read name");
        // The command line contains the prompt too, so only a line of the prompt alone is the output.
        until(&screen, &mut app, |app| {
            app.extensions.terminals.text(&path).lines().any(|line| line == "Name:")
        });
        for _ in 0..10 {
            screen.draw(Vec::new(), |ui| app.draw(ui));
            assert_eq!(&*glyph(&app), ui::icon::TERMINAL_WINDOW);
        }
    }

    #[test]
    fn a_lone_sleep_shows_the_hourglass_at_once_and_a_pipeline_keeps_the_spinner() {
        let (screen, mut app) = window("terminal-waits", &[]);
        app.shared.limits.quiet = Duration::from_millis(100);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let glyph = |app: &Root| app.extensions.terminals.glyph(&path, &still()).0;
        run(&screen, &mut app, "sleep 30");
        until(&screen, &mut app, |app| &*glyph(app) == ui::icon::HOURGLASS);
        let interrupt = Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        };
        screen.draw(vec![interrupt.clone()], |ui| app.draw(ui));
        until(&screen, &mut app, |app| &*glyph(app) == ui::icon::TERMINAL_WINDOW);
        run(&screen, &mut app, "sleep 30 | cat");
        until(&screen, &mut app, |app| &*glyph(app) == ui::icon::CIRCLE_NOTCH);
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(50));
            screen.draw(Vec::new(), |ui| app.draw(ui));
            assert_eq!(&*glyph(&app), ui::icon::CIRCLE_NOTCH);
        }
        screen.draw(vec![interrupt], |ui| app.draw(ui));
    }

    fn interrupt() -> Event {
        Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }
    }

    /// Draws frames for `time` and runs `check` after each.
    fn watch_for(
        screen: &ui::testing::Screen,
        app: &mut Root,
        time: Duration,
        check: impl Fn(&Root),
    ) {
        let start = std::time::Instant::now();
        while start.elapsed() < time {
            std::thread::sleep(Duration::from_millis(25));
            screen.draw(Vec::new(), |ui| app.draw(ui));
            check(app);
        }
    }

    /// Opens a terminal whose idle checks take a few hundred milliseconds, and returns its path.
    fn quick_terminal(name: &str) -> (ui::testing::Screen, Root, String) {
        let (screen, mut app) = window(name, &[]);
        app.shared.limits.quiet = Duration::from_millis(100);
        app.shared.limits.interactive = Duration::from_millis(300);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        (screen, app, path)
    }

    #[test]
    fn an_idle_command_shows_the_hourglass_and_a_busy_one_keeps_the_spinner() {
        let (screen, mut app, path) = quick_terminal("terminal-idle");
        let glyph = |app: &Root| app.extensions.terminals.glyph(&path, &still()).0.into_owned();
        start_cat(&screen, &mut app, &path, "cat");
        until(&screen, &mut app, |app| glyph(app) == ui::icon::HOURGLASS);
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
        until(&screen, &mut app, |app| glyph(app) == ui::icon::TERMINAL_WINDOW);
        run(&screen, &mut app, "sh -c 'while :; do :; done'");
        until(&screen, &mut app, |app| glyph(app) == ui::icon::CIRCLE_NOTCH);
        watch_for(&screen, &mut app, Duration::from_millis(1500), |app| {
            assert_eq!(glyph(app), ui::icon::CIRCLE_NOTCH);
        });
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
    }

    #[test]
    fn the_symbol_that_leads_the_title_wins_over_the_hourglass() {
        let (screen, mut app, path) = quick_terminal("terminal-idle-title");
        run(&screen, &mut app, "sleep 30");
        let waits = |app: &mut Root| app.extensions.terminals.sessions[path.as_str()].waits();
        until(&screen, &mut app, waits);
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.screen.as_mut().unwrap().feed("\x1b]0;◐ build\x07".as_bytes());
        watch_for(&screen, &mut app, Duration::from_millis(500), |app| {
            assert_eq!(&*app.extensions.terminals.glyph(&path, &still()).0, "◐");
        });
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
    }

    #[test]
    fn a_command_on_the_alternate_screen_never_shows_the_hourglass() {
        let (screen, mut app, path) = quick_terminal("terminal-idle-alternate");
        run(&screen, &mut app, "printf '\\033[?1049h'; sleep 30");
        let waits = |app: &mut Root| app.extensions.terminals.sessions[path.as_str()].waits();
        until(&screen, &mut app, waits);
        let long = Limits { unresponsive: Duration::ZERO, ..still() };
        watch_for(&screen, &mut app, Duration::from_millis(500), |app| {
            assert_ne!(&*app.extensions.terminals.glyph(&path, &long).0, ui::icon::HOURGLASS);
        });
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
    }

    #[test]
    fn an_app_on_the_alternate_screen_is_never_sampled() {
        let (screen, mut app, path) = quick_terminal("terminal-idle-alternate-sample");
        run(&screen, &mut app, "printf '\\033[?1049h'; cat");
        until(&screen, &mut app, |app| app.extensions.terminals.command_running(&path).is_some());
        watch_for(&screen, &mut app, Duration::from_millis(800), |app| {
            assert!(!app.extensions.terminals.sessions[path.as_str()].sampled());
        });
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
    }

    #[test]
    fn renaming_a_terminal_names_its_tab_and_a_blank_name_gives_back_its_own_title() {
        let (screen, mut app) = window("terminal-rename", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let default_title = app.extensions.terminals.title(&path);
        app.extensions.terminals.rename(&path, "  server  ");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("server"), "{shot:?}");
        app.extensions.terminals.rename(&path, " ");
        assert_eq!(app.extensions.terminals.title(&path), default_title);
    }

    #[test]
    fn a_row_at_a_prompt_names_the_shell_beside_its_folder_while_the_tab_names_the_folder() {
        let (screen, mut app) = window("terminal-row-shell", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        run(&screen, &mut app, r#"printf '\033]7;file://localhost%s\007' "$PWD""#);
        let folder = super::super::folder_name(app.root());
        until(&screen, &mut app, |app| app.extensions.terminals.title(&path) == folder);
        let shell = app.extensions.terminals.shell_of(&path).unwrap().file_name().unwrap();
        let shell = shell.to_string_lossy().trim_start_matches('-').to_string();
        let rows = app.extensions.tab_rows(&app.window, None, &folder);
        let [row] = rows.as_slice() else { panic!("{} rows", rows.len()) };
        assert_eq!((row.tab().label, row.tab().folder), (shell.as_str(), folder.as_str()));
    }

    #[test]
    fn rename_terminal_types_the_name_in_the_sidebar_row_and_enter_keeps_it() {
        let (screen, mut app) = window("terminal-rename-row", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        app.run_command(&screen.ctx, Command::RenameTerminal, On::Shown);
        screen.draw(Vec::new(), |ui| app.draw(ui));
        screen.draw(vec![Event::Text("api".into())], |ui| app.draw(ui));
        screen.draw(vec![enter()], |ui| app.draw(ui));
        until(&screen, &mut app, |app| app.extensions.terminals.title(&path) == "api");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("api"), "{shot:?}");
    }

    /// Drags the row reading `from` onto the row reading `to`.
    fn drag(screen: &ui::testing::Screen, app: &mut Root, from: &str, to: &str) {
        let to = screen.draw(Vec::new(), |ui| app.draw(ui)).at(to);
        drag_to(screen, app, from, to);
    }

    /// Drags the row reading `from` to the point `to`.
    fn drag_to(screen: &ui::testing::Screen, app: &mut Root, from: &str, to: egui::Pos2) {
        let from = screen.draw(Vec::new(), |ui| app.draw(ui)).at(from);
        frames(screen, app, ui::testing::drag_frames(from, to));
        frames(screen, app, vec![vec![ui::testing::button(to, false)]]);
    }

    #[test]
    fn the_terminals_header_dragged_onto_a_folders_moves_below_it_and_back_above() {
        let (screen, mut app) = window("terminal-order", &[("a.txt", "a")]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let folder = app.root().file_name().unwrap().to_string_lossy().to_uppercase();
        crate::testing::draw_until(&screen, &mut app, |shot| {
            shot.has("TERMINALS") && shot.has("a.txt")
        });
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.at("TERMINALS").y < shot.at(&folder).y, "{shot:?}");
        drag(&screen, &mut app, "TERMINALS", &folder);
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.at("TERMINALS").y > shot.at(&folder).y, "{shot:?}");
        assert_eq!(app.extensions.tree.layout.terminals_at, Some(usize::MAX));
        drag(&screen, &mut app, "TERMINALS", &folder);
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.at("TERMINALS").y < shot.at(&folder).y, "{shot:?}");
        assert_eq!(app.extensions.tree.layout.terminals_at, None);
    }

    #[test]
    fn a_header_dropped_on_the_rows_of_a_later_section_or_under_the_last_moves_below_it() {
        let (screen, mut app) = window("terminal-order-below", &[("a.txt", "a")]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let folder = app.root().file_name().unwrap().to_string_lossy().to_uppercase();
        crate::testing::draw_until(&screen, &mut app, |shot| {
            shot.has("TERMINALS") && shot.has("a.txt")
        });
        let row = ui::Theme::dark().row;
        let header = screen.draw(Vec::new(), |ui| app.draw(ui)).at("TERMINALS");
        let foot = egui::pos2(header.x, screen.ctx.content_rect().bottom() - row * 2.0);
        drag_to(&screen, &mut app, "TERMINALS", foot);
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.at("TERMINALS").y > shot.at(&folder).y, "{shot:?}");
        assert_eq!(app.extensions.tree.layout.terminals_at, Some(usize::MAX));
        let header = shot.at("TERMINALS");
        drag_to(&screen, &mut app, &folder, header + egui::vec2(0.0, row));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.at("TERMINALS").y < shot.at(&folder).y, "{shot:?}");
        assert_eq!(app.extensions.tree.layout.terminals_at, None);
    }

    #[test]
    fn a_long_command_that_fails_in_a_hidden_terminal_marks_its_tab() {
        let (screen, mut app) = window("terminal-outcome", &[]);
        app.shared.limits.interactive = std::time::Duration::ZERO;
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let first = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&first).contains('$'));
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        screen.draw(Vec::new(), |ui| app.draw(ui));
        let feed = |app: &mut Root, bytes: &[u8]| {
            let session = app.extensions.terminals.sessions.get_mut(first.as_str()).unwrap();
            session.screen.as_mut().unwrap().feed(bytes);
        };
        feed(&mut app, b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07");
        std::thread::sleep(std::time::Duration::from_millis(5));
        // The shell ends the command and draws the next prompt in one write.
        feed(&mut app, b"failed\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        screen.draw(Vec::new(), |ui| app.draw(ui));
        assert_eq!(
            app.extensions.terminals.glyph(&first, &still()).1,
            Some(super::super::Mark::Failed)
        );
    }

    /// A file that another app drags into the window.
    #[derive(Debug)]
    struct Foreign(std::path::PathBuf);

    impl egui::DroppedFile for Foreign {
        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|e| e.to_string())
        }
    }

    #[test]
    fn a_file_dropped_on_a_terminal_types_its_quoted_path_and_opens_no_tab() {
        let (screen, mut app) = window("terminal-drop", &[("a b.txt", "a")]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let file = app.root().join("a b.txt");
        let at = egui::pos2(screen.size.x * 0.75, screen.size.y * 0.5);
        let mut input = ui::testing::input_at(screen.size, vec![Event::PointerMoved(at)]);
        let dropped: egui::DroppedFileHandle = std::sync::Arc::new(Foreign(file.clone()));
        input.dropped_files = vec![dropped];
        ui::testing::draw(&screen.ctx, input, |ui| app.draw(ui));
        // A long folder wraps the path at the terminal's width, and a row drops a space at its end, so the search skips
        // the white space.
        let typed =
            |app: &mut Root| app.extensions.terminals.text(&path).replace(char::is_whitespace, "");
        until(&screen, &mut app, |app| typed(app).contains("a\\b.txt"));
        assert_eq!(terminal_path(&app), path);
        assert!(!app.window.tabs.contains(FilePath::from(&*file).as_str()));
    }

    #[test]
    fn a_right_click_on_a_terminal_tab_offers_to_move_it_beside_the_file_clear_and_restart() {
        let (screen, mut app) = window("terminal-tab-menu", &[("a.txt", "a\n")]);
        crate::testing::opened(&screen, &mut app, "a.txt");
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let title = app.extensions.terminals.title(&path);
        let tab = shot.texts.iter().filter(|t| t.text == title);
        let tab = tab.min_by(|a, b| a.pos.y.total_cmp(&b.pos.y)).unwrap().rect.center();
        let menu = crate::testing::frames(&screen, &mut app, vec![ui::testing::right_click(tab)]);
        for row in ["Close Tab", "Move Right", "Clear Terminal", "Restart Terminal"] {
            assert!(menu.has(row), "{row} in {:?}", menu.texts());
        }
        assert!(!menu.has("Split Right"), "{menu:?}");
        assert!(menu.at("Restart Terminal").y < menu.at("Move Right").y, "the move ends the menu");
        crate::testing::frames(&screen, &mut app, vec![menu.click("Move Right"), vec![]]);
        assert_eq!(app.window.tabs.panes().len(), 2);
        assert_eq!((app.window.tabs.focused(), terminal_path(&app)), (1, path));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let tab = shot.texts.iter().filter(|t| t.text == title && t.pos.y < 40.0);
        let tab = tab.max_by(|a, b| a.pos.x.total_cmp(&b.pos.x)).unwrap().rect.center();
        let menu = crate::testing::frames(&screen, &mut app, vec![ui::testing::right_click(tab)]);
        assert!(menu.has("Move Left") && !menu.has("Move Right"), "{menu:?}");
    }

    #[test]
    fn a_right_click_on_a_command_output_offers_its_actions_and_elsewhere_only_the_terminal() {
        let (screen, mut app) = window("terminal-page-menu", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let marked =
            b"\x1b]133;A\x07% \x1b]133;B\x07say\r\n\x1b]133;C\x07spoken words\r\n\x1b]133;D;0\x07";
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.screen.as_mut().unwrap().feed(marked);
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let row = shot.texts.iter().find(|t| t.text.starts_with("spoken words")).unwrap();
        let output = row.rect.left_center() + egui::vec2(20.0, 0.0);
        let menu = crate::testing::frames(
            &screen,
            &mut app,
            vec![ui::testing::right_click(output), vec![]],
        );
        for row in ["Copy Output", "Run Again", "Clear Terminal", "Restart Terminal"] {
            assert!(menu.has(row), "{row} in {:?}", menu.texts());
        }
        crate::testing::frames(&screen, &mut app, vec![menu.click("Copy Output"), vec![]]);
        let below = output + egui::vec2(0.0, 200.0);
        let menu = crate::testing::frames(
            &screen,
            &mut app,
            vec![ui::testing::right_click(below), vec![]],
        );
        assert!(menu.has("Clear Terminal") && !menu.has("Copy Output"), "{menu:?}");
    }

    #[test]
    fn a_shell_that_is_not_installed_says_so_at_the_foot_of_its_tab() {
        let (screen, mut app) = window("terminal-no-shell", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.shell = "/gone/fish".into();
        until(&screen, &mut app, |app| {
            app.extensions.terminals.sessions.get(path.as_str()).unwrap().failed.is_some()
        });
        assert!(screen.draw(Vec::new(), |ui| app.draw(ui)).has("`fish` is not installed"));
    }

    #[cfg(feature = "webview")]
    #[test]
    fn a_right_click_on_a_file_or_a_web_link_opens_it_here_or_on_the_right() {
        let (screen, mut app) = window("terminal-link-menu", &[("docs/notes.txt", "hello\n")]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        let notes = app.at("docs/notes.txt");
        // The whole path wraps in the half of the window that a split leaves.
        let lines = format!("\r\n{notes}\r\nhttps://example.com/page\r\n");
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.screen.as_mut().unwrap().feed(lines.as_bytes());
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let start = |text: &str| {
            let row = shot.texts.iter().rfind(|t| t.text.starts_with(text)).unwrap();
            row.rect.left_center() + egui::vec2(10.0, 0.0)
        };
        // A long path wraps here too, so its row is found by the start of the path. The terminal is drawn last.
        let head: String = notes.chars().take(20).collect();
        let (file, url) = (start(&head), start("https://"));
        let menu = frames(&screen, &mut app, vec![ui::testing::right_click(url), vec![]]);
        for row in ["Open in Browser", "Copy Link"] {
            assert!(menu.has(row), "{row} in {:?}", menu.texts());
        }
        assert!(menu.has("Open Right") && !menu.has("Clear Terminal"), "{menu:?}");
        frames(&screen, &mut app, vec![menu.click("Open Right"), vec![]]);
        let right = app.tabs.panes().get(1).and_then(|pane| pane.tabs.first());
        let web = right.map(|tab| tab.path().to_string()).expect("a tab on the right");
        assert!(crate::features::browser::owns(&web), "{web}");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("example.com"), "{shot:?}");
        frames(
            &screen,
            &mut app,
            vec![
                vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                vec![],
            ],
        );
        let menu = frames(&screen, &mut app, vec![ui::testing::right_click(file), vec![]]);
        for row in ["Open", "Open Right", "Copy Path"] {
            assert!(menu.has(row), "{row} in {:?}", menu.texts());
        }
        assert!(!menu.has("Restart Terminal"), "{menu:?}");
        frames(&screen, &mut app, vec![menu.click("Open Right"), vec![]]);
        until(&screen, &mut app, |app| app.tabs.tab(&notes).is_some());
        assert_eq!(app.tabs.pane_of(app.tabs.tab(&notes).unwrap().id()), Some(1));
    }

    #[test]
    fn a_right_click_opens_the_menu_over_an_app_that_reports_the_mouse_unless_option_is_held() {
        let (screen, mut app) = window("terminal-app-menu", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        start_cat(&screen, &mut app, &path, "cat");
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.screen.as_mut().unwrap().feed(b"\x1b[?1000h\x1b[?1006h");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let prompt = shot.texts.iter().find(|t| t.text.contains('$')).unwrap();
        let at = prompt.rect.left_center() + egui::vec2(20.0, 40.0);
        let right_click = |modifiers| {
            let (button, pos) = (egui::PointerButton::Secondary, at);
            let press = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers };
            vec![egui::Event::PointerMoved(at), press(true), press(false)]
        };
        let menu = crate::testing::frames(
            &screen,
            &mut app,
            vec![right_click(egui::Modifiers::ALT), vec![]],
        );
        assert!(!menu.has("Clear Terminal"), "{menu:?}");
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains("[<2;"));
        let menu = crate::testing::frames(
            &screen,
            &mut app,
            vec![right_click(egui::Modifiers::NONE), vec![]],
        );
        assert!(menu.has("Clear Terminal"), "{menu:?}");
    }

    #[test]
    fn a_pane_that_shrinks_and_returns_before_it_settles_keeps_the_lines_below_the_cursor() {
        let (screen, mut app) = window("terminal-bounce", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        start_cat(&screen, &mut app, &path, "cat");
        // An app such as Claude Code draws a footer below the line of its cursor.
        let drawing = format!("{}prompt\r\nfooter\x1b[1A\r", "\r\n".repeat(80));
        let session = app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap();
        session.screen.as_mut().unwrap().feed(drawing.as_bytes());
        let shorter = ui::testing::Screen {
            ctx: screen.ctx.clone(),
            size: screen.size - egui::vec2(0.0, 200.0),
        };
        let shot = shorter.draw(Vec::new(), |ui| app.draw(ui));
        let shown = |t: &&ui::testing::Text| t.clip.contains_rect(t.rect);
        assert!(shot.texts.iter().filter(shown).any(|t| t.text.starts_with("prompt")));
        screen.draw(Vec::new(), |ui| app.draw(ui));
        let text = app.extensions.terminals.text(&path);
        assert!(text.lines().any(|line| line == "footer"), "{text}");
    }

    /// Runs a command in a new terminal that marks a prompt of `$ timed`, runs `during`, and ends with `status`.
    ///
    /// The command sleeps `seconds` before it ends.
    ///
    /// The test's shell does not mark its prompts, so the command marks them. The session's shell is a script named
    /// `bash`, so that the page shows the marks and the timer.
    fn timed(
        name: &str,
        during: &str,
        seconds: &str,
        status: u8,
    ) -> (ui::testing::Screen, Root, String) {
        use std::os::unix::fs::PermissionsExt;
        let (screen, mut app) = window(name, &[]);
        app.shared.limits.interactive = Duration::ZERO;
        let script = "#!/bin/sh\nunset ENV\nexec /bin/sh -i\n";
        let shell =
            crate::testing::folder(&format!("{name}-shell"), &[("bash", script)]).join("bash");
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = terminal_path(&app);
        // The shell has its name before the first frame. A later name would add the gutter and resize the screen, and
        // a shell that is resized draws its prompt again over the marks.
        app.extensions.terminals.sessions.get_mut(path.as_str()).unwrap().shell = shell;
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains('$'));
        // Without job control, a busy macOS cannot fail to give a child a process group and print an error in the output.
        let marks = format!(
            r"set +m; printf '\033]133;A\007$ timed\033]133;B\007\n\033]133;C\007'; {during}sleep {seconds}; printf '\033]133;D;{status}\007\033]133;A\007'"
        );
        run(&screen, &mut app, &marks);
        (screen, app, path)
    }

    #[test]
    fn only_a_terminal_that_no_pane_shows_marks_its_work_loudly() {
        let (screen, mut app) = window("terminal-showing", &[]);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let first = terminal_path(&app);
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let second = terminal_path(&app);
        assert_ne!(first, second);
        let showing = |app: &Root, path: &str| {
            let tab = app.window.tabs.tab(path).expect("the terminal's tab");
            app.extensions.terminals.showing(&app.window, (tab.id(), path))
        };
        assert_eq!(showing(&app, &second), ui::band::Showing::InPane);
        assert_eq!(showing(&app, &first), ui::band::Showing::Hidden { heat: 0.0 });
    }

    /// Finds the text drawn on the row of `words` in `shot`.
    fn row_texts<'a>(shot: &'a ui::testing::Screenshot, words: &str) -> Vec<&'a str> {
        let row = shot.find(words).rect.center().y;
        let on_row = |t: &&ui::testing::Text| (t.rect.center().y - row).abs() < 4.0;
        shot.texts.iter().filter(on_row).map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn an_ended_command_shows_its_time_at_its_prompt_and_its_glyph_until_the_next_key() {
        let (screen, mut app, _) = timed("terminal-timer", "", "1.2", 2);
        let draw = |app: &mut Root, events| screen.draw(events, |ui| app.draw(ui));
        crate::testing::soon(|| draw(&mut app, Vec::new()).has("exit 2 · "));
        let shot = draw(&mut app, Vec::new());
        let row = row_texts(&shot, "exit 2 · ");
        assert!(row.contains(&ui::icon::X_CIRCLE), "{shot:?}");
        assert!(
            row.iter().any(|text| text.contains("timed")),
            "the time is not at its prompt: {row:?}"
        );
        draw(&mut app, vec![Event::Text("x".into())]);
        let shot = draw(&mut app, Vec::new());
        assert!(!row_texts(&shot, "exit 2 · ").contains(&ui::icon::X_CIRCLE), "{shot:?}");
        assert!(shot.has("exit 2 · "));
    }

    #[test]
    fn hidden_output_leaves_a_row_that_shows_20_more_lines_from_the_end_and_then_all_of_them() {
        let (screen, mut app, path) = timed("terminal-hide", "seq 60; ", "0", 0);
        until(&screen, &mut app, |app| {
            let session = &app.extensions.terminals.sessions[path.as_str()];
            let commands = session.screen.as_ref().map(|screen| screen.commands());
            commands.is_some_and(|commands| commands.iter().any(|c| c.ended.is_some()))
        });
        crate::testing::frames(&screen, &mut app, vec![Vec::new(); 3]);
        let hidden = |app: &Root| {
            let session = &app.extensions.terminals.sessions[path.as_str()];
            session.hidden.values().copied().collect::<Vec<_>>()
        };
        let line = |shot: &ui::testing::Screenshot, words: &str| {
            shot.texts.iter().any(|text| text.text.trim() == words)
        };
        // The prompt is above the pane, so the wheel brings it into view.
        let middle = egui::pos2(700.0, 300.0);
        let up = vec![Event::PointerMoved(middle), ui::testing::wheel(4000.0)];
        let shot = crate::testing::frames(&screen, &mut app, vec![up, Vec::new()]);
        let prompt = shot.texts.iter().rfind(|t| t.text.contains("$ timed")).expect("the prompt");
        let over = |at| vec![vec![Event::PointerMoved(at)], Vec::new()];
        let prompt = prompt.rect.center();
        let shot = crate::testing::frames(&screen, &mut app, over(prompt));
        let hide = shot.click(ui::icon::ARROWS_IN_LINE_VERTICAL);
        let shot = crate::testing::frames(&screen, &mut app, vec![hide, Vec::new()]);
        assert_eq!(hidden(&app), [0]);
        assert!(shot.has("60 lines") && !line(&shot, "60"), "{shot:?}");
        let row = shot.find("60 lines").rect.center();
        let shot = crate::testing::frames(&screen, &mut app, over(row));
        let more = shot.click(ui::icon::LIST_PLUS);
        let shot = crate::testing::frames(&screen, &mut app, vec![more, Vec::new()]);
        assert!(shot.has("40 lines") && line(&shot, "41") && line(&shot, "60"), "{shot:?}");
        assert!(!line(&shot, "40"), "{shot:?}");
        let all = shot.click("40 lines");
        let shot = crate::testing::frames(&screen, &mut app, vec![all, Vec::new()]);
        assert!(hidden(&app).is_empty() && !shot.has("40 lines"), "{shot:?}");
    }

    #[test]
    fn a_timer_whose_prompt_scrolled_off_draws_the_grid_a_row_higher_and_the_app_keeps_its_size() {
        let (screen, mut app, path) = timed("terminal-full", "seq 300; ", "3", 0);
        let session = |app: &Root| {
            let session = &app.extensions.terminals.sessions[path.as_str()];
            (session.screen.as_ref().map(|screen| screen.size().1), session.footed)
        };
        until(&screen, &mut app, |app| app.extensions.terminals.text(&path).contains("300"));
        let (before, _) = session(&app);
        until(&screen, &mut app, |app| session(app).1);
        assert_eq!(session(&app).0, before, "the app's screen keeps its rows");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let time = shot
            .texts
            .iter()
            .find(|t| t.text.ends_with('s') && t.text.starts_with(char::is_numeric));
        let time = time.expect("the time").rect;
        let lowest = shot.texts.iter().filter(|t| t.text.trim() == "300").map(|t| t.rect.bottom());
        assert!(lowest.fold(f32::MIN, f32::max) <= time.top() + 1.0, "{shot:?}");
        screen.draw(vec![interrupt()], |ui| app.draw(ui));
    }
}

#[test]
fn small_wheel_steps_add_up_to_lines_and_a_turn_drops_the_fraction() {
    let mut rest = 0.0;
    let steps: Vec<i32> = (0..8).map(|_| page::whole_lines(&mut rest, 0.3)).collect();
    assert_eq!(steps.iter().sum::<i32>(), 2);
    assert_eq!(page::whole_lines(&mut rest, -0.5), 0);
    assert_eq!(page::whole_lines(&mut rest, -0.5), -1);
    assert_eq!(page::whole_lines(&mut rest, 3.0), 3);
}

#[test]
fn a_path_that_is_gone_from_a_folder_that_exists_is_struck_and_others_are_not_links() {
    let folder = crate::testing::folder("terminal-gone", &[("kept.rs", "")]);
    let mut screen = screen();
    screen.feed(b"kept.rs gone.rs nowhere/gone.rs");
    let target = |col| page::link_at(&screen, &folder, Point { line: 0, col }).map(|l| l.2);
    assert!(matches!(target(1), Some(page::Target::File(..))));
    assert!(matches!(target(9), Some(page::Target::Gone)));
    assert!(target(18).is_none(), "a path in a folder that is missing is a link");
}

#[test]
fn a_path_with_a_slash_links_a_folder_and_strikes_a_folder_that_is_gone() {
    let folder = crate::testing::folder("terminal-folder", &[(".hidden/trees/kept/a.rs", "")]);
    let mut screen = screen();
    screen.feed(b".hidden/trees/kept .hidden/trees/old/ plain");
    let link = |col| page::link_at(&screen, &folder, Point { line: 0, col });
    let Some((from, to, page::Target::File(path, None))) = link(3) else {
        panic!("no folder link")
    };
    assert_eq!((from.col, to.col), (0, 18));
    assert!(path.ends_with(".hidden/trees/kept"));
    assert!(matches!(
        link(25),
        Some((Point { col: 19, .. }, Point { col: 37, .. }, page::Target::Gone))
    ));
    assert!(link(40).is_none(), "a word without a slash is a link");
}

#[test]
fn a_worktree_named_in_a_sentence_links_to_its_folder() {
    let folder = crate::testing::folder(
        "terminal-worktree",
        &[(".agents/worktrees/revert-toggles/a.rs", "")],
    );
    let mut screen = Screen::new(100, 10, 100, Colors::default());
    screen.feed(b"The worktree .agents/worktrees/revert-toggles has a commit that reverts it.");
    let link = page::link_at(&screen, &folder, Point { line: 0, col: 20 });
    let Some((from, to, page::Target::File(path, None))) = link else { panic!("no folder link") };
    assert_eq!((from.col, to.col), (13, 45));
    assert!(path.ends_with(".agents/worktrees/revert-toggles"));
    std::fs::remove_dir_all(folder.join(".agents/worktrees/revert-toggles")).unwrap();
    let link = page::link_at(&screen, &folder, Point { line: 0, col: 20 });
    assert!(matches!(link, Some((_, _, page::Target::Gone))));
    assert!(page::link_at(&screen, &folder, Point { line: 0, col: 75 }).is_none());
}

#[test]
fn a_path_that_wraps_links_from_each_of_its_rows() {
    let name = "docs/a-long-folder-name/a-long-file-name.txt";
    let folder = crate::testing::folder("terminal-wrapped-path", &[(name, "")]);
    let mut screen = Screen::new(20, 10, 100, Colors::default());
    screen.feed(format!("at {name}:7 ok\r\nplain").as_bytes());
    for at in [(0, 3), (0, 19), (1, 0), (1, 19), (2, 0), (2, 8)] {
        let at = Point { line: at.0, col: at.1 };
        let found = page::link_at(&screen, &folder, at);
        let Some((from, to, page::Target::File(path, Some((6, 0))))) = found else {
            panic!("no link at {at:?}")
        };
        assert_eq!((from, to), (Point { line: 0, col: 3 }, Point { line: 2, col: 9 }));
        assert!(path.ends_with(name));
    }
    for at in [(0, 0), (2, 10), (3, 0)] {
        let at = Point { line: at.0, col: at.1 };
        assert!(page::link_at(&screen, &folder, at).is_none(), "a link at {at:?}");
    }
}

#[test]
fn a_web_address_that_wraps_ends_at_the_edge_of_a_line_that_does_not() {
    let mut screen = Screen::new(20, 10, 100, Colors::default());
    // The second row is full, and a line end parts it from the third.
    let url = "https://example.com/a/page/of/some/words";
    screen.feed(format!("{url}\r\nnext").as_bytes());
    for line in [0, 1] {
        let found = page::link_at(&screen, "/".as_ref(), Point { line, col: 4 });
        let Some((from, to, page::Target::Url(found))) = found else { panic!("no link") };
        assert_eq!(found, url);
        assert_eq!((from, to), (Point { line: 0, col: 0 }, Point { line: 1, col: 20 }));
    }
    assert!(page::link_at(&screen, "/".as_ref(), Point { line: 2, col: 1 }).is_none());
}

#[test]
fn linked_words_that_wrap_link_from_each_of_their_rows() {
    let mut screen = Screen::new(20, 10, 100, Colors::default());
    screen.feed(b"see \x1b]8;;https://example.com\x07the pages of the manual\x1b]8;;\x07 now");
    for (line, col) in [(0, 6), (1, 2)] {
        let found = page::link_at(&screen, "/".as_ref(), Point { line, col });
        let Some((from, to, page::Target::Url(url))) = found else { panic!("no link") };
        assert_eq!(url, "https://example.com");
        assert_eq!((from, to), (Point { line: 0, col: 4 }, Point { line: 1, col: 7 }));
    }
}

#[test]
fn a_jump_to_a_prompt_puts_it_at_the_top_where_a_timer_adds_a_line() {
    let mut screen = screen();
    let output: String = (1..=30).map(|n| format!("{n}\r\n")).collect();
    for _ in 0..3 {
        command(&mut screen, "seq 30", &output, 0);
    }
    let prompt = |at: usize| screen.resolve(&screen.commands()[at].prompt).unwrap().line;
    for footed in [false, true] {
        let max_scroll = screen.history() + usize::from(footed);
        // The view's top line is `max_scroll - scroll`, so the first line is at the top.
        let scroll = page::prompt_scroll(&screen, max_scroll, true, max_scroll);
        assert_eq!(max_scroll - scroll, prompt(1), "footed {footed}");
        let scroll = page::prompt_scroll(&screen, scroll, false, max_scroll);
        assert_eq!(max_scroll - scroll, prompt(0), "footed {footed}");
    }
}

#[test]
fn braces_spell_out_each_path_in_order() {
    assert_eq!(page::expand("shots/{light,dark}/"), ["shots/light/", "shots/dark/"]);
    assert_eq!(page::expand("{a,b}/{x,y}.png"), ["a/x.png", "a/y.png", "b/x.png", "b/y.png"]);
    assert_eq!(page::expand("src/{,lib}.rs"), ["src/.rs", "src/lib.rs"]);
    assert_eq!(page::expand("plain/path"), ["plain/path"]);
}

#[test]
fn a_path_with_braces_links_to_each_file_and_folder_that_exists() {
    let root = crate::testing::folder(
        "terminal-braces",
        &[("shots/light/a.png", ""), ("shots/dark/a.png", "")],
    );
    let mut screen = screen();
    screen.feed(b"saved shots/{light,dark,dim}/ now");
    let found = page::link_at(&screen, &root, Point { line: 0, col: 12 });
    let Some((from, to, page::Target::Paths(paths))) = found else { panic!("no link") };
    assert_eq!((from.col, to.col), (6, 29));
    let want = ["shots/light/", "shots/dark/"].map(|folder| FilePath::from(root.join(folder)));
    assert_eq!(paths, want);
    screen.feed(b"\r\nsaved shots/{dim,none}/");
    assert!(page::link_at(&screen, &root, Point { line: 1, col: 12 }).is_none());
}

#[test]
fn a_path_with_braces_leaves_out_the_period_that_ends_a_sentence() {
    let files = ["code-10.png", "code-11.png", "find-10.png", "find-11.png"].map(|name| (name, ""));
    let root = crate::testing::folder("terminal-braces-period", &files);
    let mut screen = Screen::new(60, 10, 100, Colors::default());
    screen.feed(b"[{code,find}-{11,10}.png.]");
    let found = page::link_at(&screen, &root, Point { line: 0, col: 4 });
    let Some((from, to, page::Target::Paths(paths))) = found else { panic!("no link") };
    assert_eq!((from.col, to.col), (1, 24));
    let names = ["code-11.png", "code-10.png", "find-11.png", "find-10.png"];
    assert_eq!(paths, names.map(|name| FilePath::from(root.join(name))));
}

#[test]
fn a_symbol_stays_accent_for_a_while_after_it_turns_and_then_fades() {
    use std::time::Duration;
    assert_eq!(super::heat(Duration::ZERO), 1.0);
    assert_eq!(super::heat(super::HOT), 1.0);
    assert!((super::heat(super::HOT + super::FADE / 2) - 0.5).abs() < 1e-3);
    assert_eq!(super::heat(super::HOT + super::FADE), 0.0);
    assert_eq!(super::heat(Duration::from_secs(3600)), 0.0);
}

#[test]
fn only_a_symbol_that_turns_into_another_heats_its_glyph() {
    let mut session = super::Session::new(
        std::env::temp_dir(),
        &crate::system::preferences::published().terminal,
    );
    let mut retitle = |title: &str| {
        session.last_title = Some(title.into());
        super::note_symbol(&mut session);
        session.symbol_turned.is_some()
    };
    assert!(!retitle("✳ Claude Code"), "a first symbol is not a turn");
    assert!(!retitle("✳ Claude Code"));
    assert!(retitle("◐ Claude Code"));
    assert!(retitle("◓ Claude Code"));
    assert!(!retitle("Claude Code"), "a title without a symbol is muted");
}
