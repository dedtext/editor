use std::time::Duration;

use egui::Modifiers;
use ui::testing::{Screen, Screenshot, press};

use crate::document::{Doc, Text, TextView};
#[cfg(unix)]
use crate::features::lsp::Server;
use crate::filetype::Kind;
use crate::system::work;
#[cfg(unix)]
use crate::testing::app;
use crate::testing::{
    answer_with, backups, bare, char_pos, clicked_with, code_text, doc_text, draw_until, entered,
    folder, frame_sizes, frames, ground, key, keyed, movie, opened, opened_in, request_close,
    retype, selection, settings_path, soon, until, untitled, window, window_sizes, with_settings,
};
use crate::window::{Command, On, Root, Scope, SubjectKey, Tab, TabContent};
use crate::workspace::FilePath;

#[test]
fn a_window_settles_only_after_slow_work_with_a_deadline_has_ended() {
    let (screen, mut app) = window("slow-work", &[]);
    let slow = Duration::from_secs(4);
    let work = work::Work::start(&screen.ctx, Some(Duration::from_secs(60)), move |job| {
        std::thread::sleep(slow);
        job.send(());
        Ok(())
    });
    let mut work = Some(work);
    crate::testing::assert_window_idle(&screen, &mut app);
    assert_eq!(work::poll(&mut work), (vec![()], Some(work::Outcome::Done)));
}

#[cfg(unix)]
#[test]
fn a_file_opens_through_its_loading_state_and_one_read_past_its_limit_is_unreadable() {
    let (screen, mut app) = window("opening", &[("a.txt", "hello")]);
    app.shared.limits.background = Duration::from_millis(50);
    app.shared.limits.refresh = Duration::ZERO;
    // A pipe with no writer blocks its read as a hung disk would.
    let gate = std::process::Command::new("mkfifo").arg(app.root().join("gate.txt")).status();
    assert!(gate.unwrap().success());
    app.open(&screen.ctx, &app.at("gate.txt"), true);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Opening…"), "{shot:?}");
    std::thread::sleep(app.shared.limits.background);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("`gate.txt` took over 50ms to read"), "{shot:?}");
    opened(&screen, &mut app, "a.txt");
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "hello");
}

#[test]
fn typing_during_a_save_leaves_the_file_dirty_and_a_failed_save_says_why() {
    let (screen, mut app) = opened_in("saving", &[("a.txt", "a")], "a.txt");
    let (ctx, file) = (screen.ctx.clone(), app.root().join("a.txt"));
    retype(&mut app.text("a.txt"), "ab");
    app.window.tabs.save(&ctx, &app.at("a.txt"));
    screen.draw(Vec::new(), |ui| app.draw(ui));
    retype(&mut app.text("a.txt"), "abc");
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("a.txt")).unwrap().saved() == "ab");
    assert!(
        app.tabs.doc(&app.at("a.txt")).unwrap().dirty()
            && std::fs::read_to_string(&file).unwrap() == "ab"
    );
    let mut read_only = std::fs::metadata(&file).unwrap().permissions();
    read_only.set_readonly(true);
    std::fs::set_permissions(&file, read_only).unwrap();
    app.window.tabs.save(&ctx, &app.at("a.txt"));
    draw_until(&screen, &mut app, |shot| shot.starts("Could not save"));
    assert!(app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
}

#[test]
fn the_window_draws_a_notebook_a_csv_table_and_a_parquet_file() {
    let notebook = "\"\"\"A study\n\nOf things.\n\"\"\"\n\n# %% Setup\nx = 1\n\n# %% [markdown]\n# Some *notes*\n\n# %% Print\nprint(x)\n";
    let csv = format!("a,b\n1,x\n2.5,y\n{}", "3,z\n".repeat(200_000));
    let (screen, mut app) = window("window", &[("n.py", notebook), ("d.csv", &csv)]);
    app.shared.limits.refresh = Duration::ZERO;
    let mut shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("n.py") && shot.has("d.csv"));
    opened(&screen, &mut app, "n.py");
    for _ in 0..3 {
        shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    }
    assert!(shot.has("Setup") && shot.has("Run All"), "{shot:?}");
    opened(&screen, &mut app, "d.csv");
    app.window.tabs.tab_mut(app.view("d.csv")).unwrap().preview = Some(&crate::views::table::CSV);
    shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Opening…"), "{shot:?}");
    draw_until(&screen, &mut app, |shot| shot.has("2.5"));
}

#[test]
fn a_markdown_file_opens_as_its_text_and_its_glyph_renders_it_as_a_document_until_code_is_picked() {
    let (screen, mut app) =
        window("document", &[("notes.md", "# Rates\n\nBootstrapped *daily*.\n")]);
    opened(&screen, &mut app, "notes.md");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Bootstrapped daily.") && shot.has(ui::icon::FILE_TEXT), "{shot:?}");
    let shot =
        frames(&screen, &mut app, ui::testing::click_frames(shot.at(ui::icon::FILE_TEXT)).into());
    assert!(shot.has("Rates") && shot.has("Bootstrapped daily."), "{shot:?}");
    retype(&mut app.text("notes.md"), "# Rates\n\nFixed weekly.\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Fixed weekly.") && !shot.has("Bootstrapped daily."), "{shot:?}");
    let shot = frames(&screen, &mut app, ui::testing::click_frames(shot.at(ui::icon::CODE)).into());
    assert!(!shot.has("Bootstrapped daily."), "{shot:?}");
}

#[test]
fn the_palette_shows_a_file_only_as_the_rendered_view_that_it_offers_or_as_its_code() {
    let (screen, mut app) =
        window("show-as", &[("notes.md", "# Rates\n"), ("d.csv", "a\n1\n"), ("a.txt", "a\n")]);
    let commands =
        [Command::ShowNotebook, Command::ShowTable, Command::ShowDocument, Command::ShowCode];
    let mut offered = Vec::new();
    for path in ["notes.md", "d.csv", "a.txt"] {
        opened(&screen, &mut app, path);
        offered.push(commands.map(|command| app.runs(command, On::Shown)));
    }
    let expected = [[false, false, true, false], [false, true, false, false], [false; 4]];
    assert_eq!(offered, expected);
    opened(&screen, &mut app, "notes.md");
    let shot = frames(&screen, &mut app, vec![in_palette("").remove(0)]);
    assert!(shot.has("Run a command"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::Text("markdown".into())]]);
    assert!(shot.has("Show as Document") && !shot.has("Show as Code"), "{shot:?}");
    let typed = vec![egui::Event::Text(" render".into())];
    frames(&screen, &mut app, vec![typed, vec![ui::testing::press(egui::Key::Enter)]]);
    assert_eq!(
        app.tabs.tab(&app.at("notes.md")).unwrap().preview.map(|v| v.command),
        Some(Command::ShowDocument)
    );
    let shown = [Command::ShowDocument, Command::ShowCode].map(|c| app.runs(c, On::Shown));
    assert_eq!(shown, [false, true]);
    app.run_command(&screen.ctx, Command::ShowCode, On::Shown);
    assert!(app.tabs.tab(&app.at("notes.md")).unwrap().preview.is_none());
}

#[test]
fn a_tab_set_to_a_view_that_its_file_no_longer_offers_shows_its_code() {
    let command = |kind: Kind| kind.filetype().preview.map(|preview| preview.command);
    assert_eq!(command(Kind::Markdown), Some(Command::ShowDocument));
    assert_eq!(command(Kind::Csv), Some(Command::ShowTable));
    let (_screen, mut app) = opened_in("forms", &[("notes.md", "# Rates\n")], "notes.md");
    let doc = app.text("notes.md");
    let shows = |view| doc.shows(Some(view)).map(|preview| preview.command);
    assert_eq!(shows(&crate::views::document::PREVIEW), Some(Command::ShowDocument));
    assert_eq!(shows(&crate::views::table::CSV), None);
}

#[test]
fn undo_and_redo_step_through_typing_a_paste_and_a_replace_all() {
    let texts =
        ["héllo two\n", "héllo two!\n", "héllo pasted\nlines two!\n", "HÉLLO PASTED\nLINES TWO!\n"];
    let root = folder("undo", &[("a.txt", texts[0])]);
    let mut doc = Doc::read(&root, "a.txt").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    for (k, text) in texts.iter().enumerate().skip(1) {
        doc.set_selection((k, k));
        retype(&mut doc, text);
    }
    for k in (0..texts.len() - 1).rev() {
        doc.undo(false);
        assert_eq!((&doc.text().to_string()[..], doc.selection()), (texts[k], (k + 1, k + 1)));
    }
    doc.undo(false);
    assert_eq!(doc.text(), texts[0]);
    for text in &texts[1..] {
        doc.undo(true);
        assert_eq!(doc.text(), *text);
    }
    retype(&mut doc, "new");
    doc.undo(true);
    assert_eq!(doc.text(), "new");
}

#[test]
fn copy_takes_the_selected_text_while_no_widget_has_focus() {
    let (screen, mut app) = opened_in("page-copy", &[("a.txt", "one two\n")], "a.txt");
    let path = app.at("a.txt");
    app.text(&path).set_selection((4, 7));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &path)));
    frames(&screen, &mut app, vec![vec![]]);
    screen.ctx.memory_mut(|m| m.surrender_focus(code_text(&app, &path)));
    assert_eq!(app.focused(&screen.ctx), crate::focus::Focused::Page);
    let output = screen.output(vec![egui::Event::Copy], |ui| app.draw(ui));
    let copied = output.commands.into_iter().find_map(|command| match command {
        egui::OutputCommand::CopyText(text) => Some(text),
        _ => None,
    });
    assert_eq!(copied.as_deref(), Some("two"));
}

#[test]
fn undo_puts_the_caret_back_before_a_typed_char_and_redo_puts_it_after() {
    let (screen, mut app) = opened_in("undo-caret", &[("a.txt", "ab\n")], "a.txt");
    let path = app.at("a.txt");
    app.text(&path).set_selection((1, 1));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &path)));
    frames(&screen, &mut app, vec![vec![], vec![egui::Event::Text("x".into())]]);
    let doc = app.tabs.doc(&path).unwrap();
    assert_eq!((doc.text().to_string(), selection(&app, &path)), ("axb\n".into(), (2, 2)));
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![undo]]);
    let doc = app.tabs.doc(&path).unwrap();
    assert_eq!((doc.text().to_string(), selection(&app, &path)), ("ab\n".into(), (1, 1)));
    let redo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![redo]]);
    let doc = app.tabs.doc(&path).unwrap();
    assert_eq!((doc.text().to_string(), selection(&app, &path)), ("axb\n".into(), (2, 2)));
}

/// Saves `a.txt` as `saved`, then types `typed` and closes its tab.
fn closed_after(screen: &Screen, app: &mut Root, saved: &str, typed: &str) {
    opened(screen, app, "a.txt");
    let path = app.at("a.txt");
    retype(&mut app.text(&path), saved);
    keyed(screen, app, &[egui::Key::S], Modifiers::COMMAND);
    until(screen, app, |app| !app.tabs.doc(&path).unwrap().dirty());
    retype(&mut app.text(&path), typed);
    app.window.close_tab(app.view(&path));
}

/// Focuses the text of `path` and presses ⌘Z, or ⌘⇧Z where `redo`.
fn undone(screen: &Screen, app: &mut Root, path: &str, redo: bool) -> String {
    screen.ctx.memory_mut(|m| m.request_focus(code_text(app, path)));
    let shift = if redo { Modifiers::SHIFT } else { Modifiers::NONE };
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND | shift);
    frames(screen, app, vec![vec![], vec![undo]]);
    app.tabs.doc(path).unwrap().text().to_string()
}

#[test]
fn a_reopened_file_undoes_its_edits_from_before_its_tab_closed_and_redoes_the_discarded_ones() {
    let (screen, mut app) = window("undo-reopened", &[("a.txt", "ab\n")]);
    closed_after(&screen, &mut app, "axb\n", "axyb\n");
    opened(&screen, &mut app, "a.txt");
    let path = app.at("a.txt");
    assert_eq!(app.tabs.doc(&path).unwrap().text(), "axb\n");
    assert_eq!(undone(&screen, &mut app, &path, false), "ab\n");
    assert_eq!(undone(&screen, &mut app, &path, true), "axb\n");
    assert_eq!(undone(&screen, &mut app, &path, true), "axyb\n");
}

#[test]
fn a_walk_that_read_a_file_before_it_was_closed_and_reopened_leaves_the_reopened_text_alone() {
    let (screen, mut app) = opened_in("reread-reopened", &[("a.txt", "ab\n")], "a.txt");
    let path = app.at("a.txt");
    let walk = crate::document::reload::rereading(&screen.ctx, &app.tabs, &app.window.folders);
    std::fs::write(app.root().join("a.txt"), "axb\n").unwrap();
    app.window.close_tab(app.view(&path));
    opened(&screen, &mut app, "a.txt");
    app.tabs.documents.reread = Some(walk());
    crate::document::reload::reload(
        &mut app.window.tabs,
        &app.window.folders,
        &mut app.window.shared,
    );
    assert_eq!(app.tabs.doc(&path).unwrap().text(), "axb\n");
}

#[test]
fn a_file_changed_on_disk_while_closed_reopens_without_its_history() {
    let (screen, mut app) = window("undo-reopened-changed", &[("a.txt", "ab\n")]);
    closed_after(&screen, &mut app, "axb\n", "axb\n");
    std::fs::write(app.root().join("a.txt"), "other\n").unwrap();
    opened(&screen, &mut app, "a.txt");
    let path = app.at("a.txt");
    assert_eq!(undone(&screen, &mut app, &path, false), "other\n");
}

#[test]
fn a_replace_of_the_whole_text_is_one_step_that_undo_and_redo_swap_with_the_text_before() {
    let root = folder("undo-whole", &[("a.txt", "a b a\n")]);
    let mut doc = Doc::read(&root, "a.txt").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    retype(&mut doc, "a b a b\n");
    let version = doc.version();
    doc.replace(ropey::Rope::from("x b x b\n"));
    assert_eq!(
        (doc.text().to_string(), doc.version(), doc.dirty()),
        ("x b x b\n".into(), version + 1, true)
    );
    doc.undo(false);
    assert_eq!(doc.text(), "a b a b\n");
    doc.undo(false);
    assert_eq!(doc.text(), "a b a\n");
    doc.undo(true);
    doc.undo(true);
    assert_eq!(doc.text(), "x b x b\n");
}

#[test]
fn replace_all_in_a_large_file_replaces_off_the_frame_as_one_step_of_the_history() {
    let text = "ab\n".repeat(700_000);
    let (screen, mut app) = opened_in("replace-large", &[("a.txt", text.as_str())], "a.txt");
    let path = app.at("a.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("ab"), |ui| app.draw(ui));
    app.text(&path).set_selection((0, 1));
    // The query is filled with the selection, and the second press moves into the replacement once the bar is drawn.
    let replace = || vec![ui::testing::key(egui::Key::F, Modifiers::COMMAND | Modifiers::ALT)];
    frames(
        &screen,
        &mut app,
        vec![replace(), vec![], replace(), vec![], vec![egui::Event::Text("x".into())]],
    );
    draw_until(&screen, &mut app, |shot| shot.has("Replace all") && shot.has("1 of 700000"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Replace all"), |ui| app.draw(ui));
    until(&screen, &mut app, |app| app.tabs.doc(&path).unwrap().text().byte(0) == b'x');
    assert_eq!(*app.tabs.doc(&path).unwrap().text(), text.replace('a', "x"));
    app.text(&path).undo(false);
    assert_eq!(*app.tabs.doc(&path).unwrap().text(), text);
}

#[cfg(unix)]
#[test]
fn quitting_ends_a_hung_server_and_a_running_notebook() {
    if !work::testing::isolated("window::tests::quitting_ends_a_hung_server_and_a_running_notebook")
    {
        return;
    }
    let text =
        "# %%\nimport os, time\nopen('kernel', 'w').write(str(os.getpid()))\ntime.sleep(100)\n";
    let root = folder("quit", &[("n.py", text)]);
    let screen = ui::testing::Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, root.clone());
    let limits = work::Limits {
        stop_grace: Duration::from_secs(60),
        quit_grace: Duration::from_millis(100),
    };
    work::set_limits(&screen.ctx, limits);
    let hung = "import os, time; open('pid', 'w').write(str(os.getpid())); time.sleep(100)";
    let command = ["python3", "-c", hung];
    app.extensions.servers.insert_server(
        (root.clone(), Kind::Python, Kind::Python.servers()[0].name),
        Server::run(
            Kind::Python.servers()[0].clone(),
            Kind::Python,
            &root,
            &screen.ctx,
            app.shared.limits,
            &command,
        ),
    );
    opened(&screen, &mut app, "n.py");
    let (view, mode) = (app.view("n.py"), crate::features::notebook::Mode::All);
    app.extensions.notebook.start(&mut app.window, view, (None, mode));
    let pid = |name: &str| std::fs::read_to_string(root.join(name)).ok()?.parse().ok();
    until(&screen, &mut app, |_| pid("kernel").is_some() && pid("pid").is_some());
    let groups: [libc::pid_t; 2] = [pid("kernel").unwrap(), pid("pid").unwrap()];
    let start = std::time::Instant::now();
    app.on_exit();
    // The quit grace, not the stop grace of a minute, bounds the quit, and the rest is slack for a loaded machine.
    assert!(start.elapsed() < Duration::from_secs(10), "the quit waited for the stop grace");
    // SAFETY: `killpg` with signal 0 only checks that the group exists.
    assert!(groups.into_iter().all(|g| unsafe { libc::killpg(g, 0) } != 0));
}

/// A folder with a file matched in its name, one in a folder, a hidden one, an ignored one and an ignored folder.
const RANKED: [(&str, &str); 6] = [
    (".gitignore", "build/\nnotes.txt\n"),
    ("src/app/main.rs", ""),
    ("lib/app.rs", ""),
    ("build/out/app.log", ""),
    ("notes.txt", ""),
    (".config/app.toml", ""),
];

/// Reads the files of [`RANKED`] that the palette lists, top to bottom.
///
/// The palette sits right of the tree, which draws the names of the root's files too.
fn palette_rows(shot: &Screenshot) -> Vec<(String, bool)> {
    let names = RANKED.map(|(path, _)| path);
    let mut rows: Vec<_> = (shot.shapes.iter())
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text)
                if names.contains(&text.galley.text()) && text.pos.x > 320.0 =>
            {
                let color = text.galley.job.sections.last().map(|s| s.format.color);
                let subtle = color.is_some_and(ui::testing::is_subtle);
                Some((text.pos.y, text.galley.text().to_string(), subtle))
            }
            _ => None,
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, path, subtle)| (path, subtle)).collect()
}

/// Returns the frames that open Go to File and type `query` into it.
fn go_to_file(query: &str) -> Vec<Vec<egui::Event>> {
    let opener = ui::testing::key(egui::Key::P, Modifiers::COMMAND);
    vec![vec![opener], vec![egui::Event::Text(query.into())]]
}

/// Returns the frames that open the command palette and type `query` into it.
fn in_palette(query: &str) -> Vec<Vec<egui::Event>> {
    let palette = ui::testing::key(egui::Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
    vec![vec![palette], vec![egui::Event::Text(query.into())]]
}

/// Runs the command named `name` from the command palette, and gives the frame after the press of Enter.
fn command(screen: &Screen, app: &mut Root, name: &str) -> Screenshot {
    frames(screen, app, [in_palette(name), vec![vec![press(egui::Key::Enter)]]].concat())
}

/// Opens Go to File, types `query`, and gives the [`palette_rows`] after closing the palette again.
fn gone_to(screen: &Screen, app: &mut Root, query: &str) -> Vec<(String, bool)> {
    let shot = frames(screen, app, go_to_file(query));
    frames(screen, app, vec![vec![press(egui::Key::Escape)]]);
    palette_rows(&shot)
}

#[test]
fn go_to_file_ranks_a_match_in_a_name_first_then_a_hidden_one_then_one_in_a_folder() {
    let (screen, mut app) = window("ranked", &RANKED);
    let rows = gone_to(&screen, &mut app, "app");
    let expected = [("lib/app.rs", false), (".config/app.toml", false), ("src/app/main.rs", false)];
    assert_eq!(rows, expected.map(|(p, m)| (p.to_string(), m)));
}

#[test]
fn go_to_file_lists_open_tabs_then_the_tree_then_ignored_files() {
    let (screen, mut app) = opened_in("unsearched", &RANKED, "lib/app.rs");
    opened(&screen, &mut app, "src/app/main.rs");
    let rows = gone_to(&screen, &mut app, "");
    let expected = [
        ("src/app/main.rs", false),
        ("lib/app.rs", false),
        (".config/app.toml", false),
        (".gitignore", false),
        ("notes.txt", true),
    ];
    assert_eq!(rows, expected.map(|(p, m)| (p.to_string(), m)));
}

#[test]
fn go_to_file_searches_an_ignored_folder_only_once_its_query_names_the_folder_and_a_slash() {
    let (screen, mut app) = window("ignored_row", &RANKED);
    assert!(!gone_to(&screen, &mut app, "build").iter().any(|(p, _)| p.starts_with("build/")));
    frames(&screen, &mut app, go_to_file("build/"));
    let ignored_row = ("build/out/app.log".to_string(), true);
    draw_until(&screen, &mut app, |shot| palette_rows(shot).contains(&ignored_row));
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::Text(" app".into())]]);
    assert_eq!(palette_rows(&shot), [ignored_row]);
}

/// Opens a window on `files` whose walk leaves out every folder, and whose Go to File enters few folders at once.
fn window_left_out(name: &str, files: &[(&str, &str)]) -> (Screen, Root) {
    let (screen, mut app) = window(name, files);
    app.shared.limits.walk_paths = 0;
    app.extensions.tree.stirred = true;
    crate::testing::walked(&screen, &mut app);
    app.shared.limits.walk_paths = 2;
    (screen, app)
}

#[test]
fn go_to_file_offers_a_folder_that_the_walk_left_out_and_a_pick_searches_inside_it() {
    let files = [("top.txt", ""), ("lib/one/two/deep.txt", "found\n"), ("lib/one/b.txt", "")];
    let (screen, mut app) = window_left_out("left_out", &files);
    let shot = frames(&screen, &mut app, go_to_file("lib"));
    assert!(shot.has("lib/") && !shot.has("lib/one/b.txt"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    assert_eq!(app.extensions.palette.query, "lib/");
    // The search has no room for the folder's own folders, so it offers them in turn.
    draw_until(&screen, &mut app, |shot| shot.has("lib/one/"));
    // The caret is at the end of the query that the pick wrote.
    frames(&screen, &mut app, vec![vec![egui::Event::Text("one/".into())]]);
    assert_eq!(app.extensions.palette.query, "lib/one/");
    draw_until(&screen, &mut app, |shot| shot.has("lib/one/two/") && shot.has("lib/one/b.txt"));
    frames(&screen, &mut app, vec![vec![egui::Event::Text("two/".into())]]);
    draw_until(&screen, &mut app, |shot| shot.has("lib/one/two/deep.txt"));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("lib/one/two/deep.txt")).is_some());
    assert!(!app.extensions.palette.open);
}

#[test]
fn go_to_file_lists_the_files_of_a_folder_left_out_once_the_tree_shows_it_open() {
    let files = [("top.txt", ""), ("lib/in/c.txt", ""), ("lib/b.txt", "")];
    let (screen, mut app) = window_left_out("left_out_open", &files);
    clicked_with(&screen, &mut app, "lib", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("b.txt"));
    let shot = frames(&screen, &mut app, go_to_file("txt"));
    assert!(shot.has("lib/b.txt") && !shot.has("lib/in/c.txt"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    // The query names the folder, so its search lists the file that the tree gave before, and only once.
    frames(&screen, &mut app, go_to_file("lib/"));
    draw_until(&screen, &mut app, |shot| shot.has("lib/in/") || shot.has("lib/in/c.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.texts().iter().filter(|text| **text == "lib/b.txt").count(), 1);
}

#[test]
fn go_to_file_lists_the_same_files_for_a_query_typed_a_char_at_a_time_and_then_erased() {
    let (screen, mut app) = window("narrowed", &RANKED);
    let (src_rows, s_rows) = (gone_to(&screen, &mut app, "src"), gone_to(&screen, &mut app, "s"));
    assert!(s_rows.len() > src_rows.len(), "{s_rows:?}");
    let opener = ui::testing::key(egui::Key::P, Modifiers::COMMAND);
    let typed = ["s", "r", "c"].map(|c| vec![egui::Event::Text(c.into())]);
    let shot = frames(&screen, &mut app, [vec![vec![opener]], typed.to_vec()].concat());
    assert_eq!(palette_rows(&shot), src_rows);
    let erased = vec![press(egui::Key::Backspace)];
    let shot = frames(&screen, &mut app, vec![erased.clone(), erased]);
    assert_eq!(palette_rows(&shot), s_rows);
}

#[test]
fn go_to_file_lists_the_files_of_an_ignored_folder_only_while_the_tree_shows_it_open() {
    let (screen, mut app) = window("open-ignored", &RANKED);
    clicked_with(&screen, &mut app, "build", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("out") || shot.has("build/out"));
    let app_log = ("build/out/app.log".to_string(), true);
    until(&screen, &mut app, |app| app.extensions.tree.contents.len() == 2);
    assert_eq!(gone_to(&screen, &mut app, "app.l"), [app_log]);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let out = app.at("build/out").to_string();
    app.extensions.tree.fold(&out);
    until(&screen, &mut app, |app| !app.extensions.tree.contents.contains_key(&out));
    assert_eq!(gone_to(&screen, &mut app, "app.log"), []);
}

#[test]
fn go_to_file_lists_the_matches_of_a_key_in_its_frame_and_opens_the_one_picked() {
    let (screen, mut app) = window("go-to", &[("x/a.txt", "a\n"), ("dir/b.txt", "b\n")]);
    screen.draw(vec![ui::testing::key(egui::Key::P, Modifiers::COMMAND)], |ui| app.draw(ui));
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let shot = screen.draw(vec![egui::Event::Text("*b.t".into())], |ui| app.draw(ui));
    assert!(shot.has("dir/b.txt") && !shot.has("x/a.txt"), "{shot:?}");
    assert!(shot.has("1/2"), "the count of matches over files: {:?}", shot.texts());
    screen.draw(vec![press(egui::Key::Enter)], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("b.txt") && !shot.has("Go to file"), "{shot:?}");
}

#[test]
fn go_to_file_matches_more_files_than_a_frame_may_off_the_frame_and_opens_the_one_picked() {
    let (screen, mut app) = window("go-to-off-frame", &[("x/a.txt", "a\n"), ("dir/b.txt", "b\n")]);
    app.shared.limits.frame_files = 1;
    screen.draw(vec![ui::testing::key(egui::Key::P, Modifiers::COMMAND)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("x/a.txt") && shot.has("dir/b.txt"));
    let shot = screen.draw(vec![egui::Event::Text("*b.t".into())], |ui| app.draw(ui));
    assert!(!shot.has("No matches.") && !shot.has("1/2"), "{shot:?}");
    draw_until(&screen, &mut app, |shot| shot.has("1/2") && !shot.has("x/a.txt"));
    screen.draw(vec![press(egui::Key::Enter)], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("b.txt") && !shot.has("Go to file"), "{shot:?}");
}

#[test]
fn go_to_file_lists_the_open_files_of_a_window_without_a_folder_and_the_query_filters_them() {
    let outside = folder("go-to-loose", &[("a.txt", "a\n"), ("b.md", "b\n")]);
    let (screen, mut app) = bare(&outside);
    for name in ["a.txt", "b.md"] {
        app.open_sent(&screen.ctx, &outside.join(name));
    }
    let [a, b] = ["a.txt", "b.md"].map(|name| FilePath::from(&*outside.join(name)));
    draw_until(&screen, &mut app, |_| true);
    screen.draw(vec![ui::testing::key(egui::Key::P, Modifiers::COMMAND)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has(&a) && shot.has(&b));
    screen.draw(vec![egui::Event::Text("b.m".into())], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has(&b) && !shot.has(&a));
}

#[test]
fn go_to_file_ranks_a_hidden_folder_left_out_by_its_length_and_a_hidden_file_after_the_others() {
    let paths =
        ["/w/code/confab/config.toml", "/w/code/confab/main.rs", "/w/.x/conf", "/w/.config/"];
    let walked: Vec<(std::sync::Arc<str>, bool)> = paths.map(|p| (p.into(), false)).into();
    let folders = [std::path::PathBuf::from("/w")];
    let ranked = |query: &str| {
        let open = std::collections::HashMap::new();
        let found = crate::features::palette::best(query, &walked, None, &folders, None, &open);
        found.rows.iter().map(|(path, _, _)| path.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(ranked("conf"), [paths[3], paths[0], paths[2], paths[1]]);
    assert_eq!(ranked(""), paths);
}

#[test]
fn go_to_file_lists_an_open_file_that_a_query_matches_before_the_other_files() {
    let walked: Vec<(std::sync::Arc<str>, bool)> =
        ["/w/rest.txt", "/w/deep/folder/rest.txt", "/w/other.md"].map(|p| (p.into(), false)).into();
    let folders = [std::path::PathBuf::from("/w")];
    let open = [("/w/deep/folder/rest.txt", 0), ("/w/other.md", 1), ("/loose/rest.md", 2)];
    let open = open.map(|(path, used)| (path.to_string(), used)).into();
    let found = crate::features::palette::best("rest", &walked, None, &folders, None, &open);
    let rows: Vec<&str> = found.rows.iter().map(|(path, _, _)| &**path).collect();
    assert_eq!(rows, ["/loose/rest.md", "/w/deep/folder/rest.txt", "/w/rest.txt"]);
    assert_eq!((found.open_row_count, found.tally.matched, found.tally.searched), (2, 3, 4));
}

#[test]
fn cmd_p_goes_to_a_file_and_shift_cmd_p_runs_an_action_while_cmd_k_on_text_does_nothing() {
    let (screen, mut app) = window("shortcuts", &[("a.txt", "a\n")]);
    let (files, commands) = ("Go to file", "Run a command");
    let command = egui::Modifiers::COMMAND;
    for (modifiers, key, placeholder, other) in [
        (command, egui::Key::P, files, commands),
        (command | egui::Modifiers::SHIFT, egui::Key::P, commands, files),
    ] {
        screen.draw(vec![ui::testing::key(key, modifiers)], |ui| app.draw(ui));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has(placeholder) && !shot.has(other), "{key:?}: {:?}", shot.texts());
        screen.draw(vec![ui::testing::press(egui::Key::Escape)], |ui| app.draw(ui));
    }
    screen.draw(vec![ui::testing::key(egui::Key::K, command)], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has(files) && !shot.has(commands), "{shot:?}");
}

#[test]
fn the_palette_hides_an_action_that_cannot_run_until_one_is_searched_then_draws_it_subtle() {
    let (screen, mut app) = window("palette", &[("a.txt", "a\n")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let keys = shot.has("⌘") && shot.has("⇧⌘") && shot.has("P");
    assert!(shot.has("Go to File") && keys, "{shot:?}");
    for events in ui::testing::click_frames(shot.at("Show Command Palette")) {
        screen.draw(events, |ui| app.draw(ui));
    }
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("New Buffer") && !shot.has("Save"), "{shot:?}");
    screen.draw(vec![egui::Event::Text("sa".into())], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.find("Save").color, shot.find("⌘S").color, "Save is as subtle as its keys");
    assert!(ui::testing::is_subtle(shot.find("Save").color), "{shot:?}");
    screen.draw(vec![ui::testing::press(egui::Key::Enter)], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Save") && shot.has("Go to File"), "{shot:?}");
}

#[test]
fn the_palette_lists_an_action_that_can_run_before_one_that_cannot() {
    let (screen, mut app) = window("palette-order", &[("a.md", "# a\n")]);
    frames(&screen, &mut app, go_to_file("a.md"));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    crate::testing::until(&screen, &mut app, |app| app.tabs.doc(&app.at("a.md")).is_some());
    let shot = frames(&screen, &mut app, in_palette("ren"));
    let (runnable, muted) = (shot.find("Open Preview"), shot.find("Rename Symbol…"));
    assert!(runnable.pos.y < muted.pos.y, "{shot:?}");
    assert_eq!(muted.color, shot.find("F2").color, "Rename Symbol is as muted as its key");
}

#[test]
fn the_palette_leaves_out_a_command_that_does_not_apply_to_the_file_shown() {
    let (screen, mut app) = window("palette-applies", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    let shot = frames(&screen, &mut app, in_palette(">show"));
    let views =
        ["Show as Table", "Show as Notebook", "Show as Image", "Show as Document", "Zoom In"];
    assert!(views.iter().all(|view| !shot.has(view)), "{shot:?}");
}

#[test]
fn boo_in_the_palette_closes_it_and_calls_the_mascot_out() {
    for opened in [in_palette("boo!"), go_to_file("boo!")] {
        let (screen, mut app) = window("palette-boo", &[("a.txt", "a\n")]);
        frames(&screen, &mut app, opened);
        assert!(!app.extensions.palette.open && app.extensions.tree.skeleton.is_out());
    }
}

#[test]
fn boo_in_the_palette_does_nothing_while_the_mascot_is_suppressed() {
    let (screen, mut app) = window("palette-boo-suppressed", &[("a.txt", "a\n")]);
    let text = "{\"suppress\": {\"mascot\": true}}";
    with_settings(&screen, &mut app, &[("preferences.json", text)]);
    frames(&screen, &mut app, in_palette("boo!"));
    assert!(app.extensions.palette.open && !app.extensions.tree.skeleton.is_out());
}

/// Lists `commands` as the palette lists them.
fn command_rows(commands: &[Command]) -> Vec<crate::features::palette::CommandRow> {
    let rows = commands.iter().map(|&command| {
        let spec = command.spec();
        let view_specific = matches!(spec.run, crate::window::Run::View(Some(_), ..));
        let choice = ui::input::Choice { name: spec.name.into(), ..Default::default() };
        crate::features::palette::CommandRow {
            command,
            choice,
            keywords: spec.keywords,
            view_specific,
        }
    });
    rows.collect()
}

/// Ranks `rows` for `query` after the runs of `recent`.
fn ranked(
    query: &str,
    rows: &[crate::features::palette::CommandRow],
    recent: &[Command],
) -> Vec<Command> {
    crate::features::palette::rank(query, rows, recent).iter().map(|l| l.command).collect()
}

#[test]
fn a_command_of_the_view_shown_wins_a_tie_of_fit_over_a_command_of_the_window() {
    let commands = command_rows(&[Command::PreviousMatch, Command::OpenPreview]);
    assert_eq!(ranked("prev", &commands, &[]), [Command::OpenPreview, Command::PreviousMatch]);
}

#[test]
fn the_palette_ranks_a_match_in_a_name_over_one_in_its_words() {
    // "view" is inside the name Open Preview, only among Show as Code's keywords, and nowhere in Close Tab.
    let commands = command_rows(&[Command::ShowCode, Command::CloseTab, Command::OpenPreview]);
    assert_eq!(ranked("view", &commands, &[]), [Command::OpenPreview, Command::ShowCode]);
}

#[test]
fn the_palette_ranks_a_word_start_over_a_match_inside_a_word() {
    let commands = command_rows(&[Command::Delete, Command::RotateLeft]);
    assert_eq!(ranked("le", &commands, &[]), [Command::RotateLeft, Command::Delete]);
}

#[test]
fn a_search_ranks_recent_commands_by_fit_and_then_by_their_last_run() {
    let commands = command_rows(&[Command::ShowTable, Command::ShowImage, Command::Save]);
    let recent = [Command::Save, Command::ShowImage];
    assert_eq!(ranked("show", &commands, &recent), [Command::ShowImage, Command::ShowTable]);
    let commands = command_rows(&[Command::StopLanguageServer, Command::ZoomToFit]);
    let recent = [Command::StopLanguageServer];
    assert_eq!(ranked("to", &commands, &recent), [Command::ZoomToFit, Command::StopLanguageServer]);
}

#[test]
fn the_palette_lists_three_recent_commands_then_the_tabs_and_then_the_windows() {
    use crate::features::palette::sections::{Section, by_section};
    let commands = command_rows(Command::ALL);
    let recent =
        [Command::ChangeTheme, Command::SplitRight, Command::FindInWorkspace, Command::NewWindow];
    let rows = by_section(&commands, &recent);
    let commands_in = |section| -> Vec<Command> {
        rows.iter().filter(|(s, _)| *s == section).map(|(_, row)| row.command).collect()
    };
    assert_eq!(commands_in(Section::Recent), recent[..3]);
    let (tab, window) = (commands_in(Section::Tab), commands_in(Section::Window));
    assert!(rows.is_sorted_by_key(|(section, _)| *section));
    assert_eq!((tab[0], window[0]), (Command::GoTo, Command::Settings));
    let after_settings = [Command::NewBuffer, Command::NewTerminal, Command::NewWindow];
    assert_eq!(window[1..4], after_settings);
    let last = [Command::CloseFolder, Command::CloseTab, Command::CloseWindow];
    assert!(window.ends_with(&last), "{window:?}");
    assert!(!tab.contains(&Command::NewFile) && !window.contains(&Command::NewFile));
    assert!(!tab.contains(&Command::ChangeTheme) && !window.contains(&Command::ChangeTheme));
}

#[test]
fn the_palette_labels_its_sections_until_a_search() {
    let (screen, mut app) = opened_in("palette-labels", &[("a.txt", "a\n")], "a.txt");
    let open = in_palette("").remove(0);
    let shot = frames(&screen, &mut app, vec![open, vec![]]);
    let row = |name: &str| shot.find(name).rect.center().y;
    assert!(row("FILE") < row("Go to Line…") && row("Go to Line…") < row("WINDOW"), "{shot:?}");
    assert!(row("WINDOW") < row("Settings…") && !shot.has("New File…"), "{shot:?}");
    let typed = vec![vec![egui::Event::Text("new".into())], vec![]];
    let shot = frames(&screen, &mut app, typed);
    assert!(!shot.has("FILE") && !shot.has("WINDOW") && shot.has("New File…"), "{shot:?}");
}

#[test]
fn the_text_toggles_apply_to_code_and_notebooks_but_not_to_tables_or_documents() {
    let files =
        [("a.txt", "a\n"), ("n.py", "# %%\nx = 1\n"), ("d.csv", "a\n1\n"), ("m.md", "# A\n")];
    let (screen, mut app) = window("palette-toggles", &files);
    let views = [
        ("a.txt", None, true),
        ("n.py", Some(Command::ShowNotebook), true),
        ("d.csv", Some(Command::ShowTable), false),
        ("m.md", Some(Command::ShowDocument), false),
    ];
    for (path, view, applies) in views {
        opened(&screen, &mut app, path);
        if let Some(view) = view {
            app.run_command(&screen.ctx, view, On::Shown);
            frames(&screen, &mut app, vec![vec![]]);
        }
        let tab = app.tabs.active_tab().unwrap();
        assert_eq!(tab.preview.map(|preview| preview.command), view, "{path}");
        assert_eq!(app.offers(Command::ToggleLineWrap, On::Shown), applies, "{path}");
    }
}

#[test]
fn the_settings_command_lists_the_preferences_without_itself() {
    let (screen, mut app) = opened_in("palette-settings", &[("a.txt", "a\n")], "a.txt");
    command(&screen, &mut app, "");
    let comma = ui::testing::key(egui::Key::Comma, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)], vec![comma], vec![]]);
    let preferences = ["Change Theme…", "Change Workspace Color…", "Toggle Line Wrap"];
    assert!(preferences.iter().all(|name| shot.has(name)), "{shot:?}");
    assert!(!shot.has("Settings…") && !shot.has("Toggle Structure Marks"), "{shot:?}");
}

#[test]
fn the_palette_lists_the_command_last_run_first() {
    let (screen, mut app) = window("palette-recent", &[("a.txt", "a\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    command(&screen, &mut app, "Change Theme…");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let shot = frames(&screen, &mut app, in_palette(""));
    let theme = shot.find("Change Theme…");
    assert!(theme.pos.y < shot.find("New Buffer").pos.y, "{shot:?}");
}

#[test]
fn the_welcome_page_offers_new_buffer_by_cmd_n_and_the_palette_still_offers_new_file() {
    let (screen, mut app) = window("welcome", &[("a.txt", "a\n")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("New Buffer") && shot.has("⌘") && shot.has("N"), "{shot:?}");
    assert!(!shot.has("New File…"), "{shot:?}");
    for events in ui::testing::click_frames(shot.at("New Buffer")) {
        screen.draw(events, |ui| app.draw(ui));
    }
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::Text("hi".into())]]);
    assert!(shot.has("hi") && !shot.has("Create File"), "{shot:?}");
    assert_eq!(
        app.tabs.doc(&crate::workspace::paths::untitled_path("Untitled")).unwrap().text(),
        "hi"
    );
    frames(&screen, &mut app, in_palette("New File…"));
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    assert!(shot.has("Create File"), "{shot:?}");
    entered(&screen, &mut app, "b.py");
    assert!(app.root().join("b.py").is_file() && app.tabs.tab(&app.at("b.py")).is_some());
}

#[test]
fn shift_cmd_n_starts_a_window_of_no_folder_and_cmd_n_does_not() {
    let (screen, mut app) = window("new-window", &[("a.txt", "a\n")]);
    let started = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let starting = std::sync::Arc::clone(&started);
    app.shared.platform.new_window = Box::new(move |folders, files| {
        starting.lock().unwrap().push((folders.to_vec(), files.to_vec()));
        Ok(crate::window::WindowId::default())
    });
    keyed(&screen, &mut app, &[egui::Key::N], Modifiers::COMMAND);
    assert!(started.lock().unwrap().is_empty());
    let new = ui::testing::key(egui::Key::N, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![new]]);
    assert_eq!(*started.lock().unwrap(), [(Vec::new(), Vec::new())]);
    assert_eq!(app.folders, [app.root().to_path_buf()]);
}

#[test]
fn open_settings_starts_a_window_on_the_settings_with_preferences_json() {
    let (screen, mut app) = window("settings-window", &[("a.txt", "a\n")]);
    let started = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let starting = std::sync::Arc::clone(&started);
    app.shared.platform.new_window = Box::new(move |folders, files| {
        starting.lock().unwrap().push((folders.to_vec(), files.to_vec()));
        Ok(crate::window::WindowId::default())
    });
    command(&screen, &mut app, "Open Settings");
    let settings = crate::system::storage::settings();
    let preferences = settings.join(crate::system::preferences::PREFERENCES);
    assert_eq!(*started.lock().unwrap(), [(vec![settings], vec![preferences])]);
}

#[test]
fn open_settings_in_a_window_of_no_folder_shows_a_new_preferences_json() {
    let outside = folder("settings-here", &[]);
    let (screen, mut app) = bare(&outside);
    command(&screen, &mut app, "Open Settings");
    let settings = crate::system::storage::settings();
    let preferences = FilePath::from(&*settings.join(crate::system::preferences::PREFERENCES));
    assert!(app.tabs.contains(&preferences));
    assert_eq!(app.tabs.doc(&preferences).map(|doc| doc.text().to_string()), Some("{}\n".into()));
}

#[test]
fn a_new_window_that_does_not_start_says_why() {
    let (screen, mut app) = window("new-window-fails", &[("a.txt", "a\n")]);
    app.shared.platform.new_window = Box::new(|_, _| Err("no executable".into()));
    let new = ui::testing::key(egui::Key::N, Modifiers::COMMAND | Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![new], vec![]]);
    assert!(shot.has("Could not open a new window"), "{shot:?}");
}

#[test]
fn change_theme_marks_the_current_theme_and_sets_light_dark_or_the_systems() {
    let (screen, mut app) = window("theme", &[("a.txt", "a\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let modes = [
        ("Light", egui::ThemePreference::Light),
        ("Dark", egui::ThemePreference::Dark),
        ("System", egui::ThemePreference::System),
    ];
    for (name, preference) in modes {
        command(&screen, &mut app, "Change Theme…");
        let typed = vec![egui::Event::Text(name.into())];
        frames(&screen, &mut app, vec![typed, vec![press(egui::Key::Enter)]]);
        assert_eq!(screen.ctx.options(|o| o.theme_preference), preference, "{name}");
        let shot = command(&screen, &mut app, "Change Theme…");
        // The current theme's row is checked.
        let check = shot.text_shape(ui::icon::CHECK);
        let current = check.pos.y + check.galley.rect.center().y;
        let row = shot.texts.iter().filter(|p| p.text == name);
        assert!(
            row.into_iter().any(|p| (p.pos.y + 8.0 - current).abs() < 6.0),
            "{name}: {:?}",
            shot.texts()
        );
        frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    }
}

/// Picks the last painted text that reads `name`.
fn row(shot: &Screenshot, name: &str) -> f32 {
    shot.texts.iter().rfind(|p| p.text == name).map(|p| p.pos.y).expect(name)
}

#[test]
fn change_theme_lists_the_current_theme_first_and_shows_the_highlighted_one_until_a_close() {
    let (screen, mut app) = window("theme-preview", &[("a.txt", "a\n")]);
    app.shared.settings.keep_theme("light");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let theme = |screen: &Screen| screen.ctx.options(|o| o.theme_preference);
    let shot = command(&screen, &mut app, "Change Theme…");
    let (light, system, dark) = (row(&shot, "Light"), row(&shot, "System"), row(&shot, "Dark"));
    assert!(light < system && system < dark, "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::ArrowDown)]]);
    assert_eq!(theme(&screen), egui::ThemePreference::System);
    frames(&screen, &mut app, vec![vec![press(egui::Key::ArrowDown)]]);
    assert_eq!(theme(&screen), egui::ThemePreference::Dark);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)], vec![]]);
    assert_eq!(theme(&screen), egui::ThemePreference::Light, "a close restores the theme");
    command(&screen, &mut app, "Change Theme…");
    let keys = vec![vec![press(egui::Key::ArrowDown)], vec![press(egui::Key::Enter)], vec![]];
    frames(&screen, &mut app, keys);
    assert_eq!(theme(&screen), egui::ThemePreference::System, "a pick keeps the theme");
}

#[test]
fn change_language_mode_colors_the_file_as_the_highlighted_language_without_choosing_it() {
    let (screen, mut app) = opened_in("language-preview", &[("a.json", "{}\n")], "a.json");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let shot = command(&screen, &mut app, "Change Language");
    assert!(row(&shot, "JSON") < row(&shot, "Plain Text"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::ArrowDown)]]);
    let doc = app.tabs.doc(&app.at("a.json")).unwrap();
    assert_eq!((doc.kind(), doc.previewed()), (Some(Kind::Json), Some(None)));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)], vec![]]);
    let doc = app.tabs.doc(&app.at("a.json")).unwrap();
    assert_eq!((doc.kind(), doc.previewed()), (Some(Kind::Json), None));
}

#[test]
fn the_theme_button_opens_change_theme() {
    let (screen, mut app) = window("theme-button", &[("a.txt", "a\n")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    for events in ui::testing::click_frames(shot.at("Dark")) {
        screen.draw(events, |ui| app.draw(ui));
    }
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.starts("Select a theme") && shot.has("System"), "{shot:?}");
}

#[test]
fn change_theme_lists_a_theme_file_and_previews_it_until_a_pick_keeps_it() {
    let nord = r##"{"extends": "dark", "colors": {"accent": "#112233"}}"##;
    let (screen, mut app) = window("theme-picker", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[("themes/nord.json", nord)]);
    let builtin = ui::Theme::dark().accent;
    let mine = egui::Color32::from_rgb(0x11, 0x22, 0x33);
    let shot = command(&screen, &mut app, "Change Theme");
    assert!(shot.has("Nord") && shot.has("Dark"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("nord".into())]]);
    assert_eq!(ui::Theme::dark().accent, mine, "the highlighted theme shows");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)], vec![]]);
    assert_eq!(ui::Theme::dark().accent, builtin, "a close without a pick shows the kept theme");
    command(&screen, &mut app, "Change Theme");
    let picks = vec![vec![egui::Event::Text("nord".into())], vec![press(egui::Key::Enter)], vec![]];
    frames(&screen, &mut app, picks);
    assert_eq!(app.shared.settings.store.state().view.theme, "nord");
    assert_eq!(ui::Theme::dark().accent, mine);
}

#[test]
fn change_decorations_previews_a_look_of_typehints_goes_back_on_escape_and_keeps_a_pick() {
    let (screen, mut app) = window("decorations-picker", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[]);
    let typehints = |screen: &Screen| ui::decorations(&screen.ctx).typehints;
    let shot = command(&screen, &mut app, "Change Decorations");
    assert!(shot.starts("Select what to decorate"), "{shot:?}");
    assert!(shot.has("Change Typehints") && shot.has("Colorful"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    assert!(shot.has("Typehints ›") && shot.starts("Select a decoration style"), "{shot:?}");
    assert!(row(&shot, "Sunken") < row(&shot, "Raised"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("raised".into())]]);
    assert_eq!(typehints(&screen), ui::Typehints::Raised, "the highlighted look shows");
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)], vec![]]);
    assert_eq!(typehints(&screen), ui::Typehints::Colorful, "going back restores the look");
    assert!(shot.starts("Select what to decorate"), "{shot:?}");
    let picks = vec![
        vec![press(egui::Key::Enter)],
        vec![],
        vec![egui::Event::Text("raised".into())],
        vec![press(egui::Key::Enter)],
        vec![],
    ];
    frames(&screen, &mut app, picks);
    assert_eq!(app.shared.settings.decorations().typehints, ui::Typehints::Raised);
    assert_eq!(typehints(&screen), ui::Typehints::Raised);
    assert!(!app.extensions.palette.open);
}

#[test]
fn change_structure_marks_lists_the_looks_of_a_files_fields_and_keeps_a_pick() {
    let (screen, mut app) = window("hex-fields-picker", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[]);
    let shot = command(&screen, &mut app, "Change Decorations");
    assert!(shot.has("Change Structure Marks") && shot.has("Boxes"), "{shot:?}");
    let picks = vec![
        vec![egui::Event::Text("marks".into())],
        vec![press(egui::Key::Enter)],
        vec![],
        vec![egui::Event::Text("zebra".into())],
    ];
    let shot = frames(&screen, &mut app, picks);
    assert!(shot.has("Structure Marks ›") && shot.has("Zebra Stripes"), "{shot:?}");
    assert_eq!(
        ui::decorations(&screen.ctx).structure,
        ui::Structure::Zebra,
        "the highlighted look shows"
    );
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    assert_eq!(app.shared.settings.decorations().structure, ui::Structure::Zebra);
    assert_eq!(app.shared.settings.decorations().typehints, ui::Typehints::default());
}

#[test]
fn a_new_theme_shows_as_it_is_typed_and_is_gone_once_its_tab_closes() {
    let (screen, mut app) = window("new-theme", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[]);
    let builtin = ui::Theme::dark().accent;
    command(&screen, &mut app, "Change Theme");
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::Text("Dusk".into())]]);
    assert!(shot.has("New Theme `Dusk`"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    let path = settings_path("themes/dusk.json");
    assert_eq!(doc_text(&app, &path), "{\n  \"colors\": {},\n  \"extends\": \"dark\"\n}\n");
    assert!(!std::path::Path::new(&path).exists(), "nothing is on disk before a save");
    let view = app.tabs.tab(&path).unwrap().id();
    let mut doc = app.window.tabs.text_mut(view).unwrap();
    retype(&mut doc, r##"{"colors": {"accent": "#112233"}}"##);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert_eq!(ui::Theme::dark().accent, egui::Color32::from_rgb(0x11, 0x22, 0x33));
    assert!(shot.has("Dusk"), "the status line names the theme: {:?}", shot.texts());
    app.window.tabs.close(view);
    frames(&screen, &mut app, vec![vec![], vec![]]);
    assert_eq!(ui::Theme::dark().accent, builtin);
}

#[test]
fn an_edit_in_the_shortcuts_table_is_saved_at_once_and_undo_saves_it_back() {
    let (screen, mut app) = window("shortcuts-table", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[]);
    let path = settings_path("keyboard.json");
    command(&screen, &mut app, "Change Shortcuts");
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(shot.has("COMMAND") && shot.has("Go to File"), "{shot:?}");
    let shortcut = ui::shortcut::parse("cmd+p").unwrap();
    let shot = frames(&screen, &mut app, vec![shot.click(&ui::shortcut::label(&shortcut)), vec![]]);
    assert!(shot.has("Press a key"), "{shot:?}");
    let save = ui::testing::key(egui::Key::S, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![save], vec![]]);
    assert!(shot.has("Used by `Save`") && shot.has("Swap ↩"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    let on_disk = || std::fs::read_to_string(settings_path("keyboard.json")).unwrap_or_default();
    until(&screen, &mut app, |_| on_disk().contains("\"go-to-file\": \"cmd+s\""));
    until(&screen, &mut app, |_| Command::Save.keys().first() == Some(&shortcut));
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![undo], vec![]]);
    until(&screen, &mut app, |_| !on_disk().contains("go-to-file"));
    until(&screen, &mut app, |app| !app.tabs.doc(&path).unwrap().dirty());
}

#[test]
fn a_reset_in_the_preferences_table_keeps_the_comments_and_undo_brings_the_key_back() {
    let (screen, mut app) = window("preferences-table", &[("a.txt", "a\n")]);
    let text = "{\n  // mine\n  \"view\": {},\n  \"terminal\": {\"scrollback\": 500}\n}\n";
    with_settings(&screen, &mut app, &[("preferences.json", text)]);
    let path = settings_path("preferences.json");
    app.open(&screen.ctx, &path, true);
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    let shown = ["TERMINAL", "Scrollback", "terminal.scrollback", "Show Whitespace", "10000"];
    assert!(shown.iter().all(|text| shot.has(text)), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("10000"), vec![]]);
    let on_disk = || std::fs::read_to_string(&path).unwrap_or_default();
    let reset = "{\n  // mine\n  \"view\": {}\n}\n";
    until(&screen, &mut app, |_| on_disk() == reset);
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![undo], vec![]]);
    until(&screen, &mut app, |_| on_disk() == text);
}

#[test]
fn a_click_on_the_search_path_in_the_preferences_table_lists_it_in_the_code() {
    let (screen, mut app) = window("search-path-table", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[("preferences.json", "{}\n")]);
    let path = settings_path("preferences.json");
    app.open(&screen.ctx, &path, true);
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    let count = format!("{} folders", crate::system::search_path::builtin().count() - 1);
    let filter = vec![egui::Event::Text("search path".into())];
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    let shot = frames(&screen, &mut app, vec![shot.click("Filter settings"), filter, vec![]]);
    assert!(shot.has("Search Path") && shot.has("tools.path"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click(&count), vec![], vec![]]);
    assert!(!shot.has("Search Path"), "the code is shown: {shot:?}");
    let text = app.tabs.doc(&path).unwrap().text().to_string();
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file, serde_json::json!({"tools": {"path": ["..."]}}));
}

#[test]
fn a_theme_opens_as_a_table_and_a_click_on_a_word_lights_the_row_of_its_color() {
    let (screen, mut app) = window("theme-table", &[("a.py", "@cache\n")]);
    // No language server starts, since one would recolor the word.
    app.shared.limits.message_size = 0;
    crate::testing::opened(&screen, &mut app, "a.py");
    with_settings(&screen, &mut app, &[("themes/nord.json", "{\"colors\": {}}\n")]);
    let path = settings_path("themes/nord.json");
    app.window.focus_other_pane();
    app.open(&screen.ctx, &path, true);
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(shot.has("DARK") && shot.has("accent"), "{shot:?}");
    let before = ground(&shot, "syntax-decorator");
    let at = char_pos(&shot, "@cache", 3);
    // A click lights nothing until the code is colored, which is off the frame.
    soon(|| {
        frames(&screen, &mut app, ui::testing::click_frames(at).into());
        ground(&frames(&screen, &mut app, vec![vec![]]), "syntax-decorator") != before
    });
}

#[test]
fn a_new_language_server_is_kept_for_its_language_and_picked() {
    let (screen, mut app) = opened_in("new-server", &[("a.txt", "a\n"), ("a.py", "")], "a.py");
    with_settings(&screen, &mut app, &[]);
    app.run_command(&screen.ctx, Command::ChangeLanguageServer, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![], vec![egui::Event::Text("nope-ls".into())]]);
    assert!(shot.has("New Language Server `nope-ls`…"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![], vec![]]);
    assert!(shot.has("New Python Language Server"), "{shot:?}");
    draw_until(&screen, &mut app, |shot| shot.has("No `nope-ls` found on path"));
    let typed = vec![egui::Event::Text(" --stdio".into())];
    frames(&screen, &mut app, vec![typed, vec![press(egui::Key::Enter)], vec![]]);
    let read = |file: &str| std::fs::read_to_string(settings_path(file)).unwrap_or_default();
    until(&screen, &mut app, |_| read("languages/python.json").contains("\"nope-ls\""));
    let server: serde_json::Value = serde_json::from_str(&read("servers/nope-ls.json")).unwrap();
    assert_eq!(server["command"], serde_json::json!(["nope-ls", "--stdio"]));
    let path = app.at("a.py");
    until(&screen, &mut app, |app| app.server_id(&path).is_some_and(|id| id.2 == "nope-ls"));
}

#[test]
fn a_new_formatter_is_kept_for_a_language_without_one_and_formats_it_on_save() {
    let (screen, mut app) = opened_in("new-formatter", &[("a.css", "a{}\n")], "a.css");
    with_settings(&screen, &mut app, &[]);
    let css = app.at("a.css");
    let scope = |app: &crate::window::Root| app.window.scope(&css);
    assert!(!app.window.shared.settings.format_on_save(&scope(&app)));
    app.run_command(&screen.ctx, Command::ChangeFormatter, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![], vec![egui::Event::Text("prettier".into())]]);
    assert!(shot.has("New Formatter `prettier`…"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![], vec![]]);
    assert!(shot.has("New CSS Formatter"), "{shot:?}");
    let typed = vec![egui::Event::Text(" --stdin-filepath ${file}".into())];
    frames(&screen, &mut app, vec![typed, vec![press(egui::Key::Enter)], vec![]]);
    let read = |file: &str| std::fs::read_to_string(settings_path(file)).unwrap_or_default();
    until(&screen, &mut app, |_| read("languages/css.json").contains("\"prettier\""));
    let formatter: serde_json::Value =
        serde_json::from_str(&read("formatters/prettier.json")).unwrap();
    assert_eq!(
        formatter["command"],
        serde_json::json!(["prettier", "--stdin-filepath", "${file}"])
    );
    until(&screen, &mut app, |app| app.window.shared.settings.format_on_save(&scope(app)));
}

#[test]
fn a_toast_opens_a_settings_file_at_its_problem_and_an_open_file_raises_none() {
    let (screen, mut app) = window("settings-toast", &[("a.txt", "a\n")]);
    with_settings(&screen, &mut app, &[("themes/nord.json", "{\n  \"colors\": 3\n}\n")]);
    draw_until(&screen, &mut app, |shot| shot.starts("Open `themes/nord.json`"));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    frames(&screen, &mut app, vec![shot.click("Open `themes/nord.json`")]);
    let path = settings_path("themes/nord.json");
    until(&screen, &mut app, |app| {
        app.tabs.tab(&path).is_some_and(|tab| tab.views.text.selection.1 > 4)
    });
}

#[test]
fn cmd_n_and_the_palette_open_a_buffer_titled_by_its_first_line_and_the_next_is_untitled_2() {
    let (screen, mut app) = window("untitled", &[("a.txt", "a\n")]);
    let shot = untitled(&screen, &mut app, "");
    assert!(shot.has("Untitled") && shot.has("Plain Text"), "{shot:?}");
    let shot =
        frames(&screen, &mut app, vec![vec![egui::Event::Text("#!/bin/sh\necho hi\n".into())]]);
    let path = crate::workspace::paths::untitled_path("Untitled");
    let doc = app.tabs.doc(&path).unwrap();
    assert!(doc.text() == "#!/bin/sh\necho hi\n" && doc.dirty(), "{:?}", doc.text());
    assert_eq!(doc.kind(), Some(Kind::Shell), "its shebang decides its kind");
    assert!(shot.has("echo hi") && shot.has("Shell Script"), "{shot:?}");
    assert!(!shot.has("Untitled") && !shot.has("Save File"), "{shot:?}");
    assert!(app.extensions.servers.server_of(&app.window, &path).is_none());
    let shot = untitled(&screen, &mut app, "");
    assert!(shot.has("Untitled 2"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("second".into())]]);
    assert_eq!(
        app.tabs.doc(&crate::workspace::paths::untitled_path("Untitled 2")).unwrap().text(),
        "second"
    );
    command(&screen, &mut app, "New Buffer");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("third".into())]]);
    assert_eq!(
        app.tabs.doc(&crate::workspace::paths::untitled_path("Untitled 3")).unwrap().text(),
        "third"
    );
    let shot = frames(&screen, &mut app, go_to_file("Unt"));
    assert!(shot.starts("No matches"), "Go to File lists no untitled tab: {:?}", shot.texts());
}

#[test]
fn cmd_s_on_an_untitled_tab_asks_for_its_path_and_saving_writes_the_file_and_retitles_the_tab() {
    use crate::window::bar::queue;
    let (screen, mut app) = window("untitled-save", &[("a.txt", "a\n"), ("src/b.txt", "")]);
    untitled(&screen, &mut app, "a = 1\n");
    frames(&screen, &mut app, vec![Vec::new()]);
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    assert!(!enabled.contains(&Command::CopyPath) && !enabled.contains(&Command::CopyRelativePath));
    let save = || ui::testing::key(egui::Key::S, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![save()], Vec::new()]);
    assert!(shot.has("Save File") && shot.has("src"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let untitled = crate::workspace::paths::untitled_path("Untitled");
    assert!(
        app.tabs.doc(&untitled).is_some_and(crate::document::Doc::dirty),
        "a cancel leaves it untitled"
    );
    frames(&screen, &mut app, vec![vec![save()], Vec::new()]);
    let all = ui::testing::key(egui::Key::A, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![all]]);
    let shot = entered(&screen, &mut app, "a.txt");
    assert!(shot.has("File `a.txt` already exists") && shot.has("Save File"), "{shot:?}");
    assert_eq!(std::fs::read_to_string(app.root().join("a.txt")).unwrap(), "a\n");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    frames(&screen, &mut app, vec![vec![save()], Vec::new()]);
    let all = ui::testing::key(egui::Key::A, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![all]]);
    entered(&screen, &mut app, "c.toml");
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("c.toml")).is_some_and(|d| !d.dirty()));
    assert_eq!(std::fs::read_to_string(app.root().join("c.toml")).unwrap(), "a = 1\n");
    assert!(app.tabs.doc(&untitled).is_none());
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Untitled") && !shot.has("Save File"), "{shot:?}");
    let mut doc = app.text("c.toml");
    assert_eq!(doc.kind(), Some(Kind::Toml), "its name decides its kind");
    doc.undo(false);
    assert!(doc.text() == "" && doc.dirty(), "its history stays");
}

#[test]
fn a_buffers_heading_is_its_first_line_with_words_past_any_shebang_cut_to_forty_chars() {
    let heading = |text: &str| crate::document::doc::heading(&ropey::Rope::from(text));
    assert_eq!(heading(""), None);
    assert_eq!(heading("\n  \n"), None);
    assert_eq!(heading("  TODO deploy notes  \nmore"), Some("TODO deploy notes".into()));
    assert_eq!(heading("#!/bin/sh\n\necho hi\n"), Some("echo hi".into()));
    let long = heading(&"word ".repeat(20)).unwrap();
    assert!(long.ends_with('…') && long.chars().count() <= 40, "{long}");
}

#[test]
fn change_language_mode_sets_the_language_of_the_active_file_until_it_is_renamed() {
    let (screen, mut app) = opened_in("language", &[("a.txt", "fn main() {}\n")], "a.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Plain Text"), "{shot:?}");
    let pick = |screen: &Screen, app: &mut Root, language: &str| {
        command(screen, app, "Change Language");
        let typed = egui::Event::Text(language.into());
        frames(screen, app, vec![vec![typed], vec![press(egui::Key::Enter)]])
    };
    let shot = pick(&screen, &mut app, "Rust");
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().kind(), Some(Kind::Rust));
    assert!(shot.has("Rust") && !shot.starts("Select a language"), "{shot:?}");
    let mut doc = app.text("a.txt");
    doc.splice(0..0, "// a comment\n");
    assert_eq!(doc.kind(), Some(Kind::Rust), "an edit of the first line keeps the choice");
    pick(&screen, &mut app, "Plain");
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().kind(), None);
    let doc = app.window.tabs.doc_mut(&app.at("a.txt")).unwrap();
    doc.rename(&FilePath::from("a.py"));
    assert_eq!(doc.kind(), Some(Kind::Python), "a new name decides again");
}

#[test]
fn a_file_of_no_kind_is_told_again_only_by_a_line_break_near_its_top() {
    let (_screen, mut app) = opened_in("retold", &[("notes", "")], "notes");
    let mut doc = app.text("notes");
    doc.splice(0..0, "{");
    assert_eq!(doc.kind(), None, "a line half typed keeps the kind");
    doc.splice(0..1, "# Imports.\n");
    for (at, typed) in "import os".char_indices() {
        doc.splice(11 + at..11 + at, &typed.to_string());
        assert_eq!(doc.kind(), None, "{typed:?}");
    }
    doc.splice(20..20, "\n");
    assert_eq!(doc.kind(), Some(Kind::Python), "a finished line below a comment tells the kind");
}

#[test]
fn the_status_line_names_the_language_and_a_click_on_it_lists_the_languages() {
    let (screen, mut app) = opened_in("status-language", &[("a.json", "{}\n")], "a.json");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let shot = frames(&screen, &mut app, ui::testing::click_frames(shot.at("JSON")).into());
    assert!(shot.starts("Select a language") && shot.has("Plain Text"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::Text("JSON".into())]]);
    // The language in use is checked, and no row names it in words.
    assert!(shot.has(ui::icon::CHECK) && !shot.has("Current"), "{shot:?}");
    let erase = vec![press(egui::Key::Backspace); 4];
    let go = vec![egui::Event::Text("Go".into())];
    frames(&screen, &mut app, vec![erase, go, vec![press(egui::Key::Enter)]]);
    assert_eq!(app.tabs.doc(&app.at("a.json")).unwrap().kind(), Some(Kind::Go));
}

#[test]
fn change_language_mode_lists_the_languages_of_the_file_shown_and_command_l_does_not() {
    let (screen, mut app) = opened_in("key-language", &[("a.json", "{}\n")], "a.json");
    let language = ui::testing::key(egui::Key::L, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![language], Vec::new()]);
    assert!(!shot.starts("Select a language"), "{shot:?}");
    app.run_command(&screen.ctx, crate::window::Command::ChangeLanguageMode, On::Shown);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.starts("Select a language") && shot.has("Plain Text"), "{shot:?}");
}

#[test]
fn saving_a_buffer_suggests_its_first_line_as_a_name_in_the_folder_of_the_active_file_before() {
    let (screen, mut app) = opened_in("buffer-save", &[("src/b.txt", "")], "src/b.txt");
    untitled(&screen, &mut app, "fn main() {}\n");
    assert_eq!(
        app.tabs.doc(&crate::workspace::paths::untitled_path("Untitled")).unwrap().kind(),
        Some(Kind::Rust)
    );
    let save = ui::testing::key(egui::Key::S, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![save], Vec::new()]);
    assert!(shot.has("Save File"), "{shot:?}");
    // The stem is selected, so typed text replaces it and keeps the extension.
    entered(&screen, &mut app, "app");
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("src/app.rs")).is_some_and(|d| !d.dirty()));
    assert_eq!(std::fs::read_to_string(app.root().join("src/app.rs")).unwrap(), "fn main() {}\n");
}

#[test]
fn the_name_suggested_for_a_buffer_is_its_heading_in_file_name_chars_with_its_kinds_extension() {
    let (screen, mut app) = window("buffer-name", &[("a.txt", "")]);
    untitled(&screen, &mut app, "fn main() {}\n");
    let save = || ui::testing::key(egui::Key::S, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![save()], Vec::new()]);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], Vec::new()]);
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("fn-main.rs")).is_some_and(|d| !d.dirty()));
    untitled(&screen, &mut app, "");
    frames(&screen, &mut app, vec![vec![save()], Vec::new()]);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], Vec::new()]);
    until(&screen, &mut app, |app| app.root().join("untitled.txt").is_file());
}

#[test]
fn closing_a_dirty_untitled_tab_asks_to_discard_and_an_empty_one_just_closes() {
    let (screen, mut app) = window("untitled-close", &[("a.txt", "a\n")]);
    let close = || ui::testing::key(egui::Key::W, Modifiers::COMMAND);
    untitled(&screen, &mut app, "");
    let shot = frames(&screen, &mut app, vec![vec![close()]]);
    assert!(!shot.has("Discard unsaved changes?") && !shot.has("Untitled"), "{shot:?}");
    untitled(&screen, &mut app, "typed");
    let shot = frames(&screen, &mut app, vec![vec![close()]]);
    assert!(shot.has("Discard unsaved changes?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Discard")]);
    assert!(app.tabs.doc(&crate::workspace::paths::untitled_path("Untitled")).is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn a_tab_dragged_under_the_title_bar_moves_while_the_bands_empty_part_drags_the_window() {
    let (screen, mut app) = opened_in("tab-drag", &[("a.py", ""), ("b.py", "")], "a.py");
    opened(&screen, &mut app, "b.py");
    let header = ui::Theme::dark().page_header();
    let tab = |shot: &Screenshot, name: &str| {
        let on_band = |p: &&ui::testing::Text| p.text == name && p.rect.center().y < header;
        shot.texts.iter().find(on_band).unwrap_or_else(|| panic!("no tab {name}: {shot:?}")).rect
    };
    let drags = |app: &mut Root, from: egui::Pos2, to: egui::Pos2| {
        frames(&screen, app, ui::testing::drag_frames(from, to));
        let bar = screen.ctx.dragged_id() == Some(egui::Id::unique("title bar"));
        frames(&screen, app, vec![vec![ui::testing::button(to, false)]]);
        bar
    };
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (a, b) = (tab(&shot, "a.py"), tab(&shot, "b.py"));
    assert!(!drags(&mut app, a.center(), b.center()), "the tab takes its own drag");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(tab(&shot, "b.py").left() < tab(&shot, "a.py").left(), "{shot:?}");
    let empty = egui::pos2(tab(&shot, "a.py").right() + 100.0, a.center().y);
    assert!(
        drags(&mut app, empty, empty + egui::vec2(40.0, 0.0)),
        "the empty band drags the window"
    );
}

#[test]
fn the_filter_sits_in_the_top_of_the_tree_unless_the_window_draws_its_buttons() {
    let (screen, mut app) = window("lights", &[("a.txt", "a")]);
    let mut filter_at = |fullscreen| {
        let mut input = ui::testing::input_at(screen.size, Vec::new());
        input.viewports.entry(egui::ViewportId::ROOT).or_default().fullscreen = fullscreen;
        let shapes = ui::testing::draw(&screen.ctx, input, |ui| app.draw(ui));
        let texts = ui::testing::texts(&shapes);
        let filter = texts.into_iter().find(|p| p.text == "Filter files").expect("the filter");
        filter.rect.top() > ui::band::LIGHTS
    };
    assert!(!filter_at(None));
    assert!(!filter_at(Some(true)));
    assert_eq!(filter_at(Some(false)), cfg!(target_os = "macos"));
}

#[test]
fn the_sidebar_hides_at_its_shortcut_and_shows_again_at_the_toggle_before_the_first_tab() {
    let (screen, mut app) = window("sidebar-toggle", &[("a.txt", "a")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Filter files"), "{shot:?}");
    let shortcut = Command::ToggleSidebar.keys()[0];
    let mac = if cfg!(target_os = "macos") { Modifiers::MAC_CMD } else { Modifiers::NONE };
    let press = ui::testing::key(shortcut.logical_key, shortcut.modifiers | mac);
    screen.draw(vec![press], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Filter files"), "{shot:?}");
    let toggle = egui::pos2(17.0, 16.0);
    for events in ui::testing::click_frames(toggle) {
        screen.draw(events, |ui| app.draw(ui));
    }
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Filter files"), "{shot:?}");
}

#[test]
fn a_click_on_the_trees_toggle_never_draws_a_second_toggle_past_the_tree() {
    // The glyph of `ui::button::sidebar`.
    const TOGGLE: &str = "\u{eab6}";
    let (screen, mut app) = window("sidebar-click", &[("a.txt", "a")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count(TOGGLE), 1, "{shot:?}");
    let toggle = shot.at(TOGGLE);
    for events in ui::testing::click_frames(toggle) {
        let shot = screen.draw(events, |ui| app.draw(ui));
        assert_eq!(shot.count(TOGGLE), 1, "{shot:?}");
    }
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Filter files"), "{shot:?}");
    assert!(shot.at(TOGGLE).x < toggle.x, "{shot:?}");
}

#[test]
fn a_save_asked_for_during_a_save_writes_the_later_text() {
    let (screen, mut app) = opened_in("save-again", &[("a.txt", "a")], "a.txt");
    let ctx = screen.ctx.clone();
    retype(&mut app.text("a.txt"), "ab");
    app.window.tabs.save(&ctx, &app.at("a.txt"));
    retype(&mut app.text("a.txt"), "abc");
    app.window.tabs.save(&ctx, &app.at("a.txt"));
    until(&screen, &mut app, |app| !app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
    assert_eq!(std::fs::read_to_string(app.root().join("a.txt")).unwrap(), "abc");
}

#[test]
fn the_menu_bar_offers_every_action_but_a_rows_once_by_its_palette_name_and_key() {
    use crate::window::Command;
    use crate::window::bar::{self, MENUS};
    let offered: Vec<Command> =
        MENUS.iter().flat_map(|title| bar::groups(title).concat()).collect();
    for (at, &command) in Command::ALL.iter().enumerate() {
        let crate::window::CommandSpec { name, keys, .. } = *command.spec();
        let (times, rows) = (offered.iter().filter(|&&a| a == command).count(), bar::rows_only());
        let left_out = rows.into_iter().any(|a| a == command)
            || bar::KEYS_ONLY.contains(&command)
            || bar::PALETTE_ONLY.contains(&command)
            || bar::TAB_ONLY.contains(&command)
            || bar::APP.contains(&command);
        assert_eq!(times, usize::from(!left_out), "{command:?}");
        assert_eq!(bar::item(command), (name, at, keys.first().copied()), "{command:?}");
    }
    let palette = bar::item(Command::ShowCommandPalette).2;
    let shift_p = crate::window::primary(Modifiers::SHIFT, egui::Key::P);
    assert_eq!(palette, Some(shift_p));
}

#[test]
fn the_items_that_the_bar_shows_for_a_text_an_image_or_a_terminal_each_have_their_own_key() {
    use crate::window::bar;
    use crate::window::{Command, STANDARD};
    let (screen, mut app) = window("menu-keys", &[("a.txt", "a\n")]);
    let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255]));
    image.save(app.root().join("a.png")).unwrap();
    let mut shown = Vec::new();
    for path in ["a.txt", "a.png"] {
        opened(&screen, &mut app, path);
        shown.push(bar::queue(&screen.ctx, |queued| queued.visible.clone()));
    }
    app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    shown.push(bar::queue(&screen.ctx, |queued| queued.visible.clone()));
    // Crop to Selection and Clear Terminal share ⌘K, and each shows only where the other does not.
    let k = crate::window::primary(Modifiers::NONE, egui::Key::K);
    let with_k: Vec<Vec<Command>> = shown
        .iter()
        .map(|visible| visible.iter().copied().filter(|&a| bar::item(a).2 == Some(k)).collect())
        .collect();
    assert_eq!(with_k, [vec![], vec![Command::CropToSelection], vec![Command::ClearTerminal]]);
    // A hidden item does not take its key, so each press reaches the one item shown.
    let items: Vec<Command> =
        (bar::MENUS.iter().flat_map(|title| bar::groups(title).concat())).chain(bar::APP).collect();
    for visible in shown {
        let keys = visible.iter().filter(|a| items.contains(a)).filter_map(|&a| bar::item(a).2);
        let keys: Vec<_> = keys.chain(STANDARD.iter().map(|s| s.2)).collect();
        for (at, key) in keys.iter().enumerate() {
            assert!(!keys[at + 1..].contains(key), "{key:?}");
        }
    }
}

#[test]
fn the_menu_bar_runs_each_item_clicked_and_enables_only_the_actions_that_run() {
    use crate::window::bar::queue;
    let (screen, mut app) = window("menu-bar", &[("a.txt", "hello\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    let runs =
        [Command::GoToFile, Command::ShowCommandPalette, Command::NewBuffer, Command::NewFile];
    assert!(runs.iter().all(|a| enabled.contains(a)), "{enabled:?}");
    // No file is shown, so none is saved or closed.
    assert!(
        !enabled.contains(&Command::Save) && !enabled.contains(&Command::CloseTab),
        "{enabled:?}"
    );
    queue(&screen.ctx, |queued| queued.clicks = vec![Command::Save, Command::ShowCommandPalette]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.has("Run a command"), "{shot:?}");
    screen.draw(vec![press(egui::Key::Escape)], |ui| app.draw(ui));
    opened(&screen, &mut app, "a.txt");
    retype(&mut app.text("a.txt"), "hello!\n");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    assert!(
        enabled.contains(&Command::Save) && enabled.contains(&Command::CloseTab),
        "{enabled:?}"
    );
    queue(&screen.ctx, |queued| queued.clicks = vec![Command::Save]);
    until(&screen, &mut app, |app| !app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
    assert_eq!(std::fs::read_to_string(app.root().join("a.txt")).unwrap(), "hello!\n");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!queue(&screen.ctx, |queued| queued.enabled.contains(&Command::Save)), "a clean file");
}

#[test]
fn the_menu_bar_shows_only_the_actions_that_apply_to_the_file_shown() {
    use crate::window::bar::queue;
    let (screen, mut app) = window("menu-shown", &[("a.txt", "hello\n"), ("b.csv", "a,b\n1,2\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let visible = queue(&screen.ctx, |queued| queued.visible.clone());
    assert!(
        visible.contains(&Command::GoToFile) && !visible.contains(&Command::RenameSymbol),
        "{visible:?}"
    );
    opened(&screen, &mut app, "a.txt");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let visible = queue(&screen.ctx, |queued| queued.visible.clone());
    assert!(visible.contains(&Command::RenameSymbol), "{visible:?}");
    assert!(!visible.contains(&Command::FormatCode), "plain text has no formatter");
    let servers = [
        Command::StopLanguageServer,
        Command::RestartLanguageServer,
        Command::InstallLanguageServer,
    ];
    assert!(servers.iter().all(|a| !visible.contains(a)), "{visible:?}");
    assert!(
        !visible.contains(&Command::ZoomIn) && !visible.contains(&Command::RotateLeft),
        "{visible:?}"
    );
    opened(&screen, &mut app, "b.csv");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let visible = queue(&screen.ctx, |queued| queued.visible.clone());
    assert!(
        visible.contains(&Command::ShowTable) && !visible.contains(&Command::ShowCode),
        "{visible:?}"
    );
    let views = [Command::ShowNotebook, Command::ShowDocument, Command::ShowImage];
    assert!(views.iter().all(|a| !visible.contains(a)), "{visible:?}");
}

#[test]
fn the_edit_menu_undoes_and_selects_all_in_the_code_view_and_asks_the_window_for_the_clipboard() {
    use crate::window::STANDARD;
    use crate::window::bar;
    let item = |title| STANDARD.iter().position(|s| s.1 == title).unwrap();
    let (screen, mut app) = opened_in("menu-edit", &[("a.txt", "hello\n")], "a.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    for events in ui::testing::click_frames(char_pos(&shot, "hello", 5)) {
        screen.draw(events, |ui| app.draw(ui));
    }
    frames(&screen, &mut app, vec![vec![egui::Event::Text("!".into())]]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "hello!\n");
    bar::standard(&screen.ctx, item("Undo"));
    frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "hello\n");
    bar::standard(&screen.ctx, item("Redo"));
    frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "hello!\n");
    bar::standard(&screen.ctx, item("Select All"));
    frames(&screen, &mut app, vec![Vec::new(), vec![egui::Event::Text("x".into())]]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "x");
    for (title, command) in [
        ("Cut", egui::ViewportCommand::RequestCut),
        ("Copy", egui::ViewportCommand::RequestCopy),
        ("Paste", egui::ViewportCommand::RequestPaste),
    ] {
        bar::standard(&screen.ctx, item(title));
        let input = ui::testing::input_at(screen.size, Vec::new());
        let mut output = screen.ctx.run_ui(input, |ui| app.draw(ui));
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(commands.contains(&command), "{title}: {commands:?}");
        std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
    }
    bar::standard(&screen.ctx, item("Quit"));
    assert!(bar::QUIT_ALL.swap(false, std::sync::atomic::Ordering::AcqRel));
}

#[test]
fn a_path_sent_with_trimmed_marks_opens_and_warns_of_the_marks() {
    use crate::system::instance::Sent;
    use crate::window::directory::{Arrival, post};
    let (screen, mut app) = window("trimmed", &[("BRIEF.md", "brief")]);
    let brief = app.root().join("BRIEF.md");
    let sent = |marks: &str| Arrival::Open(Sent { path: brief.clone(), marks: marks.into() });
    assert!(post(app.window.id, sent(".")));
    draw_until(&screen, &mut app, |shot| shot.has("Opened `BRIEF.md` instead of `BRIEF.md.`"));
    // The toast shows before the file is read.
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("BRIEF.md")).is_some());
    assert_eq!(doc_text(&app, "BRIEF.md"), "brief");
    assert!(post(app.window.id, sent("`.")));
    draw_until(&screen, &mut app, |shot| shot.has("Opened `BRIEF.md` instead of BRIEF.md`."));
}

#[test]
fn a_run_of_ded_wait_opens_its_file_and_ends_when_the_files_tab_closes() {
    use crate::system::instance::{Address, Incoming, Listener, Request, Sent, send, waited};
    use crate::window::directory::{self, Arrival};
    let (screen, mut app) = window("wait", &[("COMMIT_EDITMSG", "Fix a leak\n")]);
    // A socket's path is short, and the test's own folder may be too deep to hold one.
    let dir = std::path::Path::new("/tmp");
    let address = Address::with_name(dir, &format!("ded-test-{}-wait", std::process::id()));
    let listener = Listener::listen(address.clone(), || {}).unwrap();
    let sent = Sent { path: app.root().join("COMMIT_EDITMSG"), marks: String::new() };
    let stream = send(&address, &Request::Wait(sent)).expect("the editor listens");
    let mut incoming = Vec::new();
    soon(|| {
        incoming.extend(listener.take());
        !incoming.is_empty()
    });
    let Some(Incoming::Wait(sent, waiter)) = incoming.pop() else { panic!("a wait should arrive") };
    directory::post(app.window.id, Arrival::Open(sent));
    directory::wait(app.window.id, waiter);
    let (sender, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(waited(stream).is_ok()));
    let file = app.at("COMMIT_EDITMSG");
    soon(|| {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        app.tabs.contains(&file)
    });
    assert!(ended.try_recv().is_err(), "the run waits while the tab is open");
    let view = app.view("COMMIT_EDITMSG");
    app.run_command(&screen.ctx, Command::CloseTab, On::View(view));
    frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(ended.recv_timeout(Duration::from_secs(60)), Ok(true));
}

/// A window that other windows send tabs to.
fn listening(name: &str, files: &[(&str, &str)]) -> (Screen, Root) {
    window(name, files)
}

/// Sends the tab of `path` from `from` to the window `target`, and paints both windows until `done`.
fn send_tab(
    (from_screen, from): (&Screen, &mut Root),
    (to_screen, to): (&Screen, &mut Root),
    path: &str,
    target: Option<crate::window::WindowId>,
    done: impl Fn(&Screenshot, &Root, &Root) -> bool,
) {
    let view = from.tabs.tab(path).unwrap().id();
    from.send_tab(&from_screen.ctx, view, target, (0.0, 0.0));
    soon(|| {
        let shot = from_screen.draw(Vec::new(), |ui| from.draw(ui));
        to_screen.draw(Vec::new(), |ui| to.draw(ui));
        done(&shot, from, to)
    });
}

/// Sends the tab of `path` from `from` to the window `target`, and gives the sizes that `to` asks its window to take.
///
/// The sizes count from the frame that takes the tab, because a view that loads at once fits its window on that frame.
fn sent_sizes(
    (from_screen, from): (&Screen, &mut Root),
    (to_screen, to): (&Screen, &mut Root),
    path: &str,
    target: Option<crate::window::WindowId>,
) -> Vec<egui::Vec2> {
    let view = from.tabs.tab(path).unwrap().id();
    from.send_tab(&from_screen.ctx, view, target, (0.0, 0.0));
    let mut sizes = Vec::new();
    soon(|| {
        from_screen.draw(Vec::new(), |ui| from.draw(ui));
        sizes.extend(frame_sizes(to_screen, to));
        to.tabs.contains(path)
    });
    sizes.extend(window_sizes(to_screen, to, path));
    sizes
}

#[test]
fn a_tab_moves_to_another_window_with_its_unsaved_text_and_selection() {
    let (from_screen, mut from) = opened_in("tab-from", &[("a.txt", "a\n")], "a.txt");
    let path = from.at("a.txt");
    let mut text = from.tabs.text(&path).unwrap();
    retype(&mut text, "a changed\n");
    text.set_selection((2, 9));
    let (to_screen, mut to) = listening("tab-to", &[]);
    let moved = |_: &Screenshot, from: &Root, to: &Root| {
        !from.tabs.contains(&path) && to.tabs.contains(&path)
    };
    let target = Some(to.window.id);
    send_tab((&from_screen, &mut from), (&to_screen, &mut to), &path, target, moved);
    let doc = to.tabs.doc(&path).unwrap();
    assert_eq!((doc.text().to_string(), doc.dirty()), ("a changed\n".into(), true));
    assert_eq!(selection(&to, &path), (2, 9));
    assert_eq!(to.tabs.active_path().map(FilePath::as_str), Some(path.as_str()));
}

#[test]
fn a_moved_tab_undoes_each_edit_that_it_had_in_the_other_window() {
    let (from_screen, mut from) = opened_in("tab-undo-from", &[("a.txt", "a\n")], "a.txt");
    let path = from.at("a.txt");
    retype(&mut from.tabs.text(&path).unwrap(), "a b\n");
    retype(&mut from.tabs.text(&path).unwrap(), "a b c\n");
    let (to_screen, mut to) = listening("tab-undo-to", &[]);
    let moved = |_: &Screenshot, from: &Root, to: &Root| {
        !from.tabs.contains(&path) && to.tabs.contains(&path)
    };
    let target = Some(to.window.id);
    send_tab((&from_screen, &mut from), (&to_screen, &mut to), &path, target, moved);
    assert_eq!(undone(&to_screen, &mut to, &path, false), "a b\n");
    assert_eq!(undone(&to_screen, &mut to, &path, false), "a\n");
    assert_eq!(undone(&to_screen, &mut to, &path, true), "a b\n");
}

#[test]
fn a_tab_stays_where_the_other_window_has_its_file_open_with_other_text() {
    let (from_screen, mut from) = opened_in("tab-clash-from", &[("a.txt", "a\n")], "a.txt");
    let path = from.at("a.txt");
    retype(&mut from.tabs.text(&path).unwrap(), "b\n");
    let (to_screen, mut to) = listening("tab-clash-to", &[]);
    opened(&to_screen, &mut to, &path);
    let why = "The other window has the file open with other changes";
    let refused = |shot: &Screenshot, _: &Root, _: &Root| shot.has(why);
    let target = Some(to.window.id);
    send_tab((&from_screen, &mut from), (&to_screen, &mut to), &path, target, refused);
    assert_eq!(doc_text(&from, "a.txt"), "b\n");
    assert_eq!(to.tabs.iter().filter(|tab| tab.path == path).count(), 1);
}

#[test]
fn an_untitled_tab_takes_the_next_untitled_name_in_the_window_that_it_moves_to() {
    let (from_screen, mut from) = window("untitled-from", &[]);
    untitled(&from_screen, &mut from, "moved");
    let (to_screen, mut to) = listening("untitled-to", &[]);
    untitled(&to_screen, &mut to, "kept");
    let (first, second) = (crate::workspace::untitled_nth(1), crate::workspace::untitled_nth(2));
    let moved = |_: &Screenshot, from: &Root, to: &Root| {
        from.tabs.iter().count() == 0 && to.tabs.contains(&second)
    };
    let target = Some(to.window.id);
    send_tab((&from_screen, &mut from), (&to_screen, &mut to), &first, target, moved);
    assert_eq!(to.tabs.doc(&first).unwrap().text().to_string(), "kept");
    assert_eq!(to.tabs.doc(&second).unwrap().text().to_string(), "moved");
}

#[test]
fn a_tab_dropped_off_every_window_of_the_editor_moves_to_a_new_window() {
    let (from_screen, mut from) = opened_in("tab-away-from", &[("a.txt", "a\n")], "a.txt");
    let path = from.at("a.txt");
    // The listening window stands in for the new window.
    let (to_screen, mut to) = listening("tab-away-to", &[]);
    let new = to.window.id;
    from.shared.platform.new_window = Box::new(move |folders, files| {
        assert!(folders.is_empty() && files.is_empty());
        Ok(new)
    });
    let moved = |_: &Screenshot, from: &Root, to: &Root| {
        !from.tabs.contains(&path) && to.tabs.contains(&path)
    };
    send_tab((&from_screen, &mut from), (&to_screen, &mut to), &path, None, moved);
    assert_eq!(doc_text(&to, &path), "a\n");
}

#[cfg(feature = "webview")]
#[test]
fn a_video_dragged_off_every_window_fits_its_new_window_to_the_video() {
    let (from_screen, mut from) = window("video-away-from", &[]);
    std::fs::write(from.root().join("a.mp4"), movie(640, 360)).unwrap();
    let path = from.at("a.mp4");
    opened(&from_screen, &mut from, &path);
    // The new window opens with no folders and no files, as the platform's new window does.
    let (to_screen, mut to) = bare(&folder("video-away-to", &[]));
    let new = to.window.id;
    from.shared.platform.new_window = Box::new(move |_, _| Ok(new));
    let sizes = sent_sizes((&from_screen, &mut from), (&to_screen, &mut to), &path, None);
    assert_eq!(sizes.len(), 1, "{sizes:?}");
    assert!(sizes[0].x >= 640.0 && sizes[0].x < 680.0 && sizes[0].y > 360.0, "{sizes:?}");
}

#[test]
fn a_video_moved_to_a_window_with_a_folder_leaves_that_window_as_it_is() {
    let (from_screen, mut from) = window("video-moved-from", &[]);
    std::fs::write(from.root().join("a.mp4"), movie(640, 360)).unwrap();
    let path = from.at("a.mp4");
    opened(&from_screen, &mut from, &path);
    let (to_screen, mut to) = listening("video-moved-to", &[]);
    let target = Some(to.window.id);
    let sizes = sent_sizes((&from_screen, &mut from), (&to_screen, &mut to), &path, target);
    assert_eq!(sizes, Vec::<egui::Vec2>::new());
}

#[test]
fn a_link_in_the_text_of_a_markdown_file_shows_the_hand_and_opens_only_with_cmd() {
    let text = "See [b](docs/b.md) or https://example.com/ or [end](#the-end)\n\n# The end\n";
    let files = [("a.md", text), ("docs/b.md", "b\n")];
    let (screen, mut app) = opened_in("markdown-links", &files, "a.md");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let line = shot.text_starting("See [b]");
    let at = |word: &str| {
        let char = egui::text::CCursor::new(text.find(word).unwrap());
        line.pos + line.galley.pos_from_cursor(char).center().to_vec2() + egui::vec2(2.0, 0.0)
    };
    let mut cursor = |word: &str, modifiers| {
        let moved =
            vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at(word))];
        screen.output(moved.clone(), |ui| app.draw(ui));
        screen.output(moved, |ui| app.draw(ui)).cursor_icon
    };
    let (none, command) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND);
    for word in ["b.md", "https", "example", "#the"] {
        assert_eq!(cursor(word, none), egui::CursorIcon::Text, "{word}");
        assert_eq!(cursor(word, command), egui::CursorIcon::PointingHand, "{word}");
    }
    assert_eq!(cursor("or", command), egui::CursorIcon::Text);

    let click = |app: &mut Root, word: &str, modifiers| {
        let mut commands = Vec::new();
        for mut events in ui::testing::click_frames(at(word)) {
            events.insert(0, egui::Event::ModifiersChanged(modifiers));
            commands.extend(screen.output(events, |ui| app.draw(ui)).commands);
        }
        commands
    };
    let web = egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://example.com/"));
    assert!(!click(&mut app, "example", none).contains(&web));
    assert!(click(&mut app, "example", command).contains(&web));
    let path = app.at("a.md");
    click(&mut app, "#the", command);
    until(&screen, &mut app, |app| selection(app, &path).1 == text.find("# The").unwrap());
    click(&mut app, "b.md", none);
    assert!(!app.tabs.contains(&app.at("docs/b.md")));
    click(&mut app, "b.md", command);
    assert!(app.tabs.contains(&app.at("docs/b.md")));
}

#[test]
fn a_link_to_a_heading_scrolls_a_rendered_file_and_says_where_there_is_no_such_heading() {
    let text = format!(
        "[down](#far-below) and [lost](#nowhere)\n\n{}# Far below\n\n{}",
        "Words.\n\n".repeat(80),
        "More.\n\n".repeat(80)
    );
    let (screen, mut app) = opened_in("markdown-heading", &[("a.md", &text)], "a.md");
    app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.starts("down and"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let line = shot.text_starting("down and");
    let at = |char: usize| {
        let char = egui::text::CCursor::new(char);
        line.pos + line.galley.pos_from_cursor(char).center().to_vec2() + egui::vec2(2.0, 0.0)
    };
    for events in ui::testing::click_frames(at(10)) {
        screen.draw(events, |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|t| t.contains("#nowhere")));
    for events in ui::testing::click_frames(at(1)) {
        screen.draw(events, |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| {
        shot.has("Far below") && shot.find("Far below").rect.top() < 120.0
    });
}

#[test]
fn a_link_to_a_heading_of_another_file_opens_it_at_the_heading() {
    let text = "a\n\n# Second part\n";
    let files = [("a.md", "[b](b.md#second-part)\n"), ("b.md", text)];
    let (screen, mut app) = opened_in("markdown-heading-of-another", &files, "a.md");
    let view = app.tabs.active();
    app.apply(view, [crate::window::Effect::OpenLink("b.md#second-part".into())]);
    let path = app.at("b.md");
    until(&screen, &mut app, |app| {
        app.tabs.doc(&path).is_some() && selection(app, &path).1 == text.find('#').unwrap()
    });
}

#[test]
fn a_link_in_a_rendered_file_to_a_heading_of_another_scrolls_that_one_rendered() {
    let text = format!("{0}# Far below\n\n{0}", "Words.\n\n".repeat(80));
    let files = [("a.md", "a\n"), ("b.md", text.as_str())];
    let (screen, mut app) = opened_in("rendered-heading-of-another", &files, "a.md");
    let view = app.tabs.active().unwrap();
    app.window.show_view(Command::ShowDocument, view);
    app.apply(Some(view), [crate::window::Effect::OpenLink("b.md#far-below".into())]);
    draw_until(&screen, &mut app, |shot| {
        shot.has("Far below") && shot.find("Far below").rect.top() < 120.0
    });
}

#[test]
fn a_link_from_a_rendered_file_opens_a_document_rendered_and_one_from_code_opens_its_code() {
    let files = [
        ("a.md", "a\n"),
        ("b.md", "b\n"),
        ("c.tex", "\\documentclass{article}\n\\begin{document}\nc\n\\end{document}\n"),
        ("d.rs", "d\n"),
        ("e.py", "# %%\ne = 1\n"),
    ];
    let (screen, mut app) = opened_in("link-rendered", &files, "a.md");
    let from = app.tabs.active();
    let follow = |app: &mut Root, target: &str| {
        app.apply(from, [crate::window::Effect::OpenLink(target.into())]);
        let path = app.at(target);
        until(&screen, app, |app| app.tabs.doc(&path).is_some());
        let tab = app.tabs.tab(&path).unwrap();
        tab.shows(app.tabs.doc(&path)).map(|preview| preview.command)
    };
    // Each file stays open, so that a later link finds it as its code.
    assert_eq!(follow(&mut app, "b.md"), None);
    app.tabs.tab_mut(from.unwrap()).unwrap().transient = false;
    app.window.show_view(Command::ShowDocument, from.unwrap());
    assert_eq!(follow(&mut app, "b.md"), Some(Command::ShowDocument));
    assert_eq!(follow(&mut app, "c.tex"), Some(Command::ShowDocument));
    assert_eq!(follow(&mut app, "e.py"), Some(Command::ShowNotebook));
    assert_eq!(follow(&mut app, "d.rs"), None);
}

#[cfg(not(feature = "webview"))]
#[test]
fn a_web_page_opens_in_the_systems_browser_where_the_build_has_no_webview() {
    let (screen, mut app) = opened_in("web-off", &[("a.txt", "a\n")], "a.txt");
    let tabs = app.tabs.iter().count();
    let url = "https://example.com/";
    app.apply(None, [crate::window::Effect::Browse(url.into())]);
    assert_eq!(app.tabs.iter().count(), tabs);
    let opens = |command: &egui::OutputCommand| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == url);
    assert!(screen.ctx.output(|output| output.commands.iter().any(opens)));
}

#[cfg(feature = "webview")]
#[test]
fn a_web_tab_moves_to_another_window_at_the_address_of_its_page() {
    let (from_screen, mut from) = window("web-from", &[]);
    from.apply(None, [crate::window::Effect::Browse("https://example.com/page".into())]);
    let web = |app: &Root| app.extensions.browser.keep(&app.window);
    let tab = from.tabs.iter().find(|tab| crate::features::browser::owns(&tab.path));
    let path = tab.map(|tab| tab.path.to_string()).unwrap();
    let (to_screen, mut to) = listening("web-to", &[]);
    let moved =
        |_: &Screenshot, from: &Root, to: &Root| web(from).is_empty() && !web(to).is_empty();
    let target = Some(to.window.id);
    send_tab((&from_screen, &mut from), (&to_screen, &mut to), &path, target, moved);
    assert_eq!(web(&to)[0].url, "https://example.com/page");
}

#[cfg(feature = "webview")]
#[test]
fn a_restart_and_a_reopened_window_bring_back_each_web_tab_in_its_pane() {
    let (_screen, mut app) = opened_in("web-restart", &[("a.txt", "a\n")], "a.txt");
    app.apply(None, [crate::window::Effect::Browse("https://example.com/".into())]);
    let pages = app.hand_over().unwrap().pages;
    let page =
        crate::system::state::WebTab { url: "https://example.com/".into(), pane: 1, shown: false };
    assert_eq!(pages, [page]);
    let (later_screen, mut later) = opened_in("web-restarted", &[("a.txt", "a\n")], "a.txt");
    crate::features::browser::arrive(later.window.id, pages);
    later_screen.draw(Vec::new(), |ui| later.draw(ui));
    assert_eq!(
        later.extensions.browser.keep(&later.window),
        app.extensions.browser.keep(&app.window)
    );
    app.record_closed();
    let closed = app.extensions.recents.history.state().closed.first().cloned().unwrap();
    assert_eq!(closed.pages, app.extensions.browser.keep(&app.window));
}

#[cfg(feature = "webview")]
#[test]
fn a_web_tab_that_had_the_focus_takes_it_again_in_its_pane() {
    let (screen, mut app) = opened_in("web-shown", &[("a.txt", "a\n")], "a.txt");
    let page = |url: &str, shown| crate::system::state::WebTab { url: url.into(), pane: 1, shown };
    let pages = vec![page("https://example.com/", true), page("https://example.org/", false)];
    crate::features::browser::arrive(app.window.id, pages.clone());
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(app.extensions.browser.keep(&app.window), pages);
}

#[test]
fn a_run_pins_the_transient_tab_so_that_the_next_file_opened_does_not_replace_it() {
    let files = [("Makefile", "hi:\n\t@echo hello\n"), ("a.txt", "a\n")];
    let (screen, mut app) = window("run-pins", &files);
    let (make, other) = (app.at("Makefile"), app.at("a.txt"));
    app.open(&screen.ctx, &make, false);
    soon(|| screen.draw(Vec::new(), |ui| app.draw(ui)).has("hi:"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(key(&shot, "hi:"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.texts.iter().any(|p| p.text.ends_with("ms")));
    app.open(&screen.ctx, &other, false);
    assert!(app.tabs.doc(&make).is_some(), "the run's tab is still open");
}

#[test]
fn a_double_click_on_a_transient_tab_pins_it_so_that_the_next_file_opened_does_not_replace_it() {
    let (screen, mut app) = window("tab-pins", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let (a, b) = (app.at("a.txt"), app.at("b.txt"));
    app.open(&screen.ctx, &a, false);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    // The tab is right of the tree's row, which reads the same.
    let tab = shot.texts.iter().filter(|p| p.text == "a.txt");
    let tab = tab.max_by(|x, y| x.rect.left().total_cmp(&y.rect.left()));
    let at = tab.expect("the tab of a.txt").rect.center();
    let click = ui::testing::click(at);
    frames(&screen, &mut app, vec![[click.clone(), click].concat()]);
    app.open(&screen.ctx, &b, false);
    assert!(app.tabs.tab(&a).is_some(), "the pinned tab is still open");
}

#[test]
fn a_system_without_ptys_offers_no_terminal() {
    let (screen, mut app) = window("no-ptys", &[("a.txt", "a\n")]);
    let offered = |app: &Root| {
        [On::Shown, On::Row("a.txt")].map(|on| app.offers(crate::window::Command::NewTerminal, on))
    };
    app.window.shared.platform.terminals = true;
    assert_eq!(offered(&app), [true; 2]);
    assert!(screen.draw(Vec::new(), |ui| app.draw(ui)).has("New Terminal"));
    app.window.shared.platform.terminals = false;
    assert_eq!(offered(&app), [false; 2]);
    assert!(!screen.draw(Vec::new(), |ui| app.draw(ui)).has("New Terminal"));
}

#[test]
fn the_welcome_page_of_no_folder_offers_open_first_and_no_go_to_file() {
    let home = folder("welcome-empty", &[]);
    let (screen, mut app) = bare(&home);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Open…") && !shot.has("Open Folder…"), "{shot:?}");
    assert!(shot.find("Open…").pos.y < shot.find("New Buffer").pos.y, "{shot:?}");
    assert!(!shot.has("Go to File") && shot.has("Show Command Palette"), "{shot:?}");
}

#[test]
fn the_welcome_page_of_a_folder_offers_open_first_and_go_to_file_after_the_palette() {
    let (screen, mut app) = window("welcome-folder", &[("a.txt", "a\n")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Open…") && !shot.has("Open Folder…"), "{shot:?}");
    assert!(shot.find("Open…").pos.y < shot.find("New Buffer").pos.y, "{shot:?}");
    let (palette, go) = (shot.find("Show Command Palette").pos, shot.find("Go to File").pos);
    assert!(palette.y < go.y, "{shot:?}");
}

#[test]
fn open_picks_a_file_into_a_tab_without_adding_a_folder() {
    let loose = folder("open-loose", &[("a.txt", "a\n")]);
    let (screen, mut app) = bare(&loose);
    let picked = loose.join("a.txt");
    app.shared.platform.pick_path = Box::new(move |_, _| answer_with(Some(picked.clone())));
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    let path = FilePath::from(&*loose.join("a.txt"));
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    assert!(app.folders.is_empty());
    assert_eq!(*app.tabs.doc(&path).unwrap().text(), "a\n");
}

#[test]
fn open_picks_a_file_of_a_folder_as_go_to_file_opens_it() {
    let (screen, mut app) = window("open-inside", &[("deep/b.txt", "b\n")]);
    let picked = app.root().join("deep/b.txt");
    app.shared.platform.pick_path = Box::new(move |_, _| answer_with(Some(picked.clone())));
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    let path = app.at("deep/b.txt");
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    draw_until(&screen, &mut app, |shot| shot.count("b.txt") == 2);
    assert_eq!(app.folders.len(), 1);
}

#[test]
fn a_window_draws_while_the_open_panel_waits_and_opens_the_file_once_it_answers() {
    let (screen, mut app) = window("open-later", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let (sender, answer) = std::sync::mpsc::channel();
    let answer = std::sync::Mutex::new(Some(answer));
    app.shared.platform.pick_path =
        Box::new(move |_, _| answer.lock().unwrap().take().unwrap_or_else(|| answer_with(None)));
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("a.txt"));
    let path = app.at("b.txt");
    assert!(app.shared.panel.is_some() && !app.tabs.contains(&path));
    sender.send(Some(app.root().join("b.txt"))).unwrap();
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    assert!(app.shared.panel.is_none());
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(app.shared.panel.is_none(), "a canceled panel leaves nothing to wait on");
}

#[test]
fn a_save_panel_that_answers_after_its_tab_was_saved_elsewhere_moves_nothing() {
    let outside = folder("save-late", &[]);
    let (screen, mut app) = bare(&outside);
    let (sender, answer) = std::sync::mpsc::channel();
    let answer = std::sync::Mutex::new(Some(answer));
    app.shared.platform.pick_save =
        Box::new(move |_, _, _| answer.lock().unwrap().take().unwrap_or_else(|| answer_with(None)));
    untitled(&screen, &mut app, "scratch\n");
    let view = app.tabs.active().unwrap();
    app.run_command(&screen.ctx, crate::window::Command::Save, On::Shown);
    let first = FilePath::from(outside.join("first.txt"));
    app.files().1.save_as(view, &first);
    sender.send(Some(outside.join("second.txt"))).unwrap();
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(app.shared.panel.is_none());
    assert_eq!(app.tabs.path(view), Some(&first));
}

#[test]
fn a_window_on_a_loose_file_has_no_tree_and_saves_a_buffer_where_the_save_panel_says() {
    let outside = folder("loose", &[("notes.txt", "notes\n"), ("lib/a.txt", "a\n")]);
    let (screen, mut app) = bare(&outside);
    let saved = outside.join("saved.txt");
    let target = saved.clone();
    app.shared.platform.pick_save =
        Box::new(move |_, _, name| answer_with((name == "scratch.txt").then(|| target.clone())));
    let notes = outside.join("notes.txt");
    app.open_sent(&screen.ctx, &notes);
    draw_until(&screen, &mut app, |shot| shot.has("notes.txt") && !shot.has("Filter files"));
    until(&screen, &mut app, |app| app.tabs.doc(&FilePath::from(&*notes)).is_some());
    let blocked = [crate::window::Command::NewFile, crate::window::Command::NewFolder];
    assert!(blocked.iter().all(|&command| !app.runs(command, On::Shown)));
    let searches =
        [crate::window::Command::FindInWorkspace, crate::window::Command::ReplaceInWorkspace];
    assert!(searches.iter().all(|&command| app.runs(command, On::Shown)));
    untitled(&screen, &mut app, "scratch\n");
    app.run_command(&screen.ctx, crate::window::Command::Save, On::Shown);
    soon(|| {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        let clean = app.tabs.doc(&FilePath::from(&*saved)).is_some_and(|doc| !doc.dirty());
        clean && std::fs::read_to_string(&saved).is_ok_and(|text| text == "scratch\n")
    });
    app.add_folder(&screen.ctx, &outside.join("lib"));
    draw_until(&screen, &mut app, |shot| shot.has("Filter files") && shot.has("a.txt"));
    assert!(blocked.iter().all(|&command| app.runs(command, On::Shown)));
}

#[test]
fn a_loose_file_belongs_to_the_project_that_the_markers_of_its_language_find() {
    let marked = [
        ("cargo/Cargo.toml", "[workspace]\nmembers = [\"a\"]\n"),
        ("cargo/a/Cargo.toml", "[package]\nname = \"a\"\n"),
        ("crate/Cargo.toml", "[package]\nname = \"c\"\n"),
        ("uv/pyproject.toml", "[tool.uv.workspace]\nmembers = [\"pkg\"]\n"),
        ("uv/pkg/pyproject.toml", "[project]\nname = \"pkg\"\n"),
        ("go/go.work", "go 1.24\n"),
        ("go/mod/go.mod", "module m\n"),
        ("web/package.json", "{}"),
        ("web/app/tsconfig.json", "{}"),
        ("cabal/cabal.project", "packages: shop\n"),
        ("clj/deps.edn", "{}"),
    ];
    let empty = "cargo/a/src/lib.rs crate/src/main.rs uv/pkg/src/m.py venv/.venv/pyvenv.cfg \
        venv/scripts/s.py go/mod/x.go gem/Gemfile gem/lib/g.rb web/app/a.ts web/b.js c/Makefile \
        c/a.c thesis/.latexmkrc thesis/chapters/intro.tex gradle/settings.gradle.kts \
        gradle/app/build.gradle.kts gradle/app/src/main/java/App.java maven/pom.xml \
        maven/core/pom.xml maven/core/src/main/java/Core.java lone/build.gradle lone/src/Lone.java \
        dotnet/Shop.sln dotnet/src/Shop.Api/Shop.Api.csproj \
        dotnet/src/Shop.Api/Controllers/Orders.cs tool/Tool.csproj tool/Program.cs \
        package/Package.swift package/Sources/App/main.swift xcode/buildServer.json \
        xcode/App/ContentView.swift zig/build.zig zig/src/main.zig cabal/shop/shop.cabal cabal/shop/src/Shop.hs hs/shop.cabal \
        hs/app/Main.hs clj/src/app/core.clj lean/lakefile.toml lean/App/Main.lean \
        leanold/lakefile.lean leanold/Main.lean infra/.terraform.lock.hcl infra/main.tf \
        infra/modules/vpc/main.tf stray/Cargo.toml stray/x/y.rs";
    let files: Vec<_> = marked.into_iter().chain(empty.split(' ').map(|p| (p, ""))).collect();
    let root = folder("projects", &files);
    let home = root.parent();
    let found = |kind, path: &str| crate::workspace::project::root(kind, &root.join(path), home);
    let at = |path: &str| Some(root.join(path));
    assert_eq!(found(Kind::Rust, "cargo/a/src/lib.rs"), at("cargo"));
    assert_eq!(found(Kind::Rust, "crate/src/main.rs"), at("crate"));
    assert_eq!(found(Kind::Python, "uv/pkg/src/m.py"), at("uv"));
    assert_eq!(found(Kind::Python, "venv/scripts/s.py"), at("venv"));
    assert_eq!(found(Kind::Go, "go/mod/x.go"), at("go"));
    assert_eq!(found(Kind::Ruby, "gem/lib/g.rb"), at("gem"));
    assert_eq!(found(Kind::TypeScript, "web/app/a.ts"), at("web/app"));
    assert_eq!(found(Kind::JavaScript, "web/b.js"), at("web"));
    assert_eq!(found(Kind::Tex, "thesis/chapters/intro.tex"), at("thesis"));
    assert_eq!(found(Kind::Java, "gradle/app/src/main/java/App.java"), at("gradle"));
    assert_eq!(found(Kind::Java, "maven/core/src/main/java/Core.java"), at("maven"));
    assert_eq!(found(Kind::Java, "lone/src/Lone.java"), at("lone"));
    assert_eq!(found(Kind::CSharp, "dotnet/src/Shop.Api/Controllers/Orders.cs"), at("dotnet"));
    assert_eq!(found(Kind::CSharp, "tool/Program.cs"), at("tool"));
    assert_eq!(found(Kind::Swift, "package/Sources/App/main.swift"), at("package"));
    assert_eq!(found(Kind::Swift, "xcode/App/ContentView.swift"), at("xcode"));
    assert_eq!(found(Kind::Zig, "zig/src/main.zig"), at("zig"));
    assert_eq!(found(Kind::Haskell, "cabal/shop/src/Shop.hs"), at("cabal"));
    assert_eq!(found(Kind::Haskell, "hs/app/Main.hs"), at("hs"));
    assert_eq!(found(Kind::Clojure, "clj/src/app/core.clj"), at("clj"));
    assert_eq!(found(Kind::Lean, "lean/App/Main.lean"), at("lean"));
    assert_eq!(found(Kind::Lean, "leanold/Main.lean"), at("leanold"));
    assert_eq!(found(Kind::Terraform, "infra/modules/vpc/main.tf"), at("infra"));
    assert_eq!(found(Kind::C, "c/a.c"), None, "clangd finds its own compile commands");
    let stray = crate::workspace::project::root(
        Kind::Rust,
        &root.join("stray/x/y.rs"),
        Some(&root.join("stray")),
    );
    assert_eq!(stray, None, "a marker in the home folder makes no project");
}

#[test]
fn a_loose_file_of_a_project_is_served_and_run_from_the_projects_folder() {
    let root =
        folder("loose-project", &[("pyproject.toml", "[project]\n"), ("src/m.py", "x = 1\n")]);
    let (screen, mut app) = bare(&root);
    let file = root.join("src/m.py");
    app.open_sent(&screen.ctx, &file);
    let path = FilePath::from(&*file);
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    assert_eq!(
        app.server_id(&path),
        Some((root.clone(), Kind::Python, Kind::Python.servers()[0].name))
    );
    assert_eq!(app.folder_of(&path), root);
}

#[test]
fn a_loose_file_renamed_or_saved_as_finds_its_project_by_its_new_path() {
    let root =
        folder("loose-rename", &[("pyproject.toml", "[project]\n"), ("src/m.py", "x = 1\n")]);
    let (screen, mut app) = bare(&root);
    app.open_sent(&screen.ctx, &root.join("src/m.py"));
    let (old, new) = (root.join("src"), root.join("lib"));
    let path = FilePath::from(&*new.join("m.py"));
    until(&screen, &mut app, |app| app.tabs.doc(&FilePath::from(&*old.join("m.py"))).is_some());
    crate::testing::rename(&old, &new);
    app.renamed(&screen.ctx, &FilePath::from(&*old), &FilePath::from(&*new));
    assert_eq!(
        app.server_id(&path),
        Some((root.clone(), Kind::Python, Kind::Python.servers()[0].name))
    );
    assert_eq!(app.folder_of(&path), root);
    untitled(&screen, &mut app, "y = 2\n");
    let from = app.tabs.active_tab().unwrap().id();
    let saved = FilePath::from(&*new.join("n.py"));
    std::fs::write(&saved, "").unwrap();
    app.files().1.save_as(from, &saved);
    assert_eq!(
        app.server_id(&saved),
        Some((root.clone(), Kind::Python, Kind::Python.servers()[0].name))
    );
}

#[test]
fn icon_decodes_at_twice_the_largest_size_of_the_dock() {
    let icon = crate::icon();
    assert_eq!((icon.width, icon.height), (512, 512));
    let corner = &icon.rgba[..4];
    assert_eq!(corner[3], 0, "the icon's corner is transparent padding");
}

#[test]
fn the_window_title_names_the_first_folder_and_shortens_the_home_folder() {
    use std::path::{Path, PathBuf};

    use crate::window::window_title;
    let home = Some(Path::new("/home/me"));
    let folders = [PathBuf::from("/home/me/code/ded"), PathBuf::from("/srv/other")];
    assert_eq!(window_title(&folders, Some("/srv/a.txt"), home), "Ded — ~/code/ded");
    assert_eq!(window_title(&[PathBuf::from("/home/me")], None, home), "Ded — ~");
    assert_eq!(window_title(&[PathBuf::from("/home/meow")], None, home), "Ded — /home/meow");
}

#[test]
fn the_window_title_of_no_folder_names_the_first_file_or_else_only_the_editor() {
    use crate::window::window_title;
    assert_eq!(window_title(&[], Some("/srv/a.txt"), None), "Ded — /srv/a.txt");
    assert_eq!(window_title(&[], None, None), "Ded");
}

#[test]
fn a_second_view_keeps_its_selection_on_its_chars_through_a_splice_of_the_first() {
    let root = folder("two-views", &[("a.txt", "ab cd\n")]);
    let mut doc = Doc::read(&root, "a.txt").unwrap();
    let (mut first, mut second) = (TextView::default(), TextView::default());
    (first.selection, second.selection) = ((1, 1), (3, 5));
    Text::new(&mut doc, &mut first).splice(0..0, "xyz ");
    assert_eq!(first.selection, (1, 1), "the view that spliced keeps its own selection");
    assert_eq!(Text::new(&mut doc, &mut second).selection(), (7, 9));
    Text::new(&mut doc, &mut first).replace(ropey::Rope::from("x\n"));
    assert_eq!(
        Text::new(&mut doc, &mut second).selection(),
        (2, 2),
        "a whole text keeps it inside"
    );
}

#[test]
fn an_undo_of_another_views_step_keeps_the_caret_of_the_view_that_undoes_on_its_chars() {
    let root = folder("undo-other-view", &[("a.txt", "ab cd\n")]);
    let mut doc = Doc::read(&root, "a.txt").unwrap();
    let (mut first, mut second) = (TextView::default(), TextView::default());
    (first.selection, second.selection) = ((0, 0), (4, 4));
    Text::new(&mut doc, &mut first).splice(0..0, "xyz ");
    first.selection = (4, 4);
    Text::new(&mut doc, &mut second).undo(false);
    assert_eq!(doc.text().to_string(), "ab cd\n");
    assert_eq!(second.selection, (4, 4), "the caret stays after `ab c`");
    assert_eq!(Text::new(&mut doc, &mut first).selection(), (0, 0), "the first view catches up");
}

#[test]
fn an_undo_of_a_views_own_step_restores_its_selection_while_the_other_view_catches_up() {
    let root = folder("undo-own-view", &[("a.txt", "ab cd\n")]);
    let mut doc = Doc::read(&root, "a.txt").unwrap();
    let (mut first, mut second) = (TextView::default(), TextView::default());
    (first.selection, second.selection) = ((2, 2), (4, 5));
    Text::new(&mut doc, &mut first).splice(0..0, "xyz ");
    first.selection = (6, 6);
    assert_eq!(Text::new(&mut doc, &mut second).selection(), (8, 9));
    Text::new(&mut doc, &mut first).undo(false);
    assert_eq!(first.selection, (2, 2), "the view that made the step gets its selection back");
    assert_eq!(Text::new(&mut doc, &mut second).selection(), (4, 5));
    Text::new(&mut doc, &mut second).undo(true);
    assert_eq!(second.selection, (8, 9), "a redo from the other view keeps its chars too");
    assert_eq!(Text::new(&mut doc, &mut first).selection(), (6, 6));
}

#[test]
fn a_document_shown_in_two_views_stays_open_until_both_close_and_each_keeps_its_caret() {
    use crate::window::{Tab, Tabs};
    let mut tabs = Tabs::default();
    let path = crate::workspace::untitled_nth(1);
    let crate::window::TabContent::Text(id) =
        tabs.add_doc(Doc::new(path.clone(), ropey::Rope::from("ab cd\n"), None))
    else {
        panic!("a document is kept as text")
    };
    let view = || Tab::new(path.clone(), None, crate::window::TabContent::Text(id));
    tabs.push(view());
    tabs.push(view());
    let views: Vec<TextView> = tabs.iter().map(|tab| tab.views.text.clone()).collect();
    let [mut first, mut second] = <[TextView; 2]>::try_from(views).unwrap();
    assert_ne!(first.id, second.id);
    second.selection = (3, 3);
    Text::new(tabs.doc_mut(&path).unwrap(), &mut first).splice(0..0, "x");
    assert_eq!(Text::new(tabs.doc_mut(&path).unwrap(), &mut second).selection(), (4, 4));
    tabs.close(first.id);
    assert!(tabs.closed.pop().is_some_and(|closed| closed.doc.is_none()));
    assert_eq!(tabs.doc(&path).map(|doc| doc.text().to_string()), Some("xab cd\n".into()));
    tabs.close(second.id);
    assert!(tabs.closed.pop().is_some_and(|closed| closed.doc.is_some()));
    assert!(tabs.doc(&path).is_none());
}

#[test]
fn closing_the_window_while_a_discard_is_open_asks_one_question_at_a_time_and_both_answers_act() {
    let (screen, mut app) = window("one-question", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    for name in ["a.txt", "b.txt"] {
        opened(&screen, &mut app, name);
        retype(&mut app.text(name), "typed\n");
    }
    let close = ui::testing::key(egui::Key::W, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![close]]);
    let shot = request_close(&screen, &mut app);
    assert!(shot.has("Discard unsaved changes?"), "{shot:?}");
    assert!(!shot.starts("Save changes"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Discard"), Vec::new()]);
    assert!(app.tabs.doc(&app.at("b.txt")).is_none(), "the discard closed its tab");
    assert!(shot.has("Save changes to a.txt?"), "{shot:?}");
    assert!(!shot.has("Discard unsaved changes?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Don't Save")]);
    assert!(app.quitting, "the quit closed the window");
}

#[test]
fn closing_the_window_while_a_reload_is_open_asks_one_question_at_a_time_and_both_answers_act() {
    let (screen, mut app) = window("one-reload", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    for name in ["b.txt", "a.txt"] {
        opened(&screen, &mut app, name);
        retype(&mut app.text(name), "typed\n");
    }
    std::fs::write(app.root().join("a.txt"), "disk\n").unwrap();
    crate::testing::notice(&app, "a.txt");
    until(&screen, &mut app, |app| {
        app.tabs.doc(&app.at("a.txt")).unwrap().disk_text() == Some("disk\n")
    });
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(&screen, &mut app, vec![shot.click("Reload…")]);
    let shot = request_close(&screen, &mut app);
    assert!(shot.has("Reload from disk?"), "{shot:?}");
    assert!(!shot.starts("Save changes"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Reload"), Vec::new()]);
    assert_eq!(doc_text(&app, "a.txt"), "disk\n", "the reload took the disk's text");
    assert!(shot.has("Save changes to b.txt?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Don't Save")]);
    assert!(app.quitting, "the quit closed the window");
}

/// A window on `a.txt`, `b.txt` and `c.txt`.
fn closing_two_dirty_tabs(name: &str) -> (Screen, Root, Screenshot) {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (screen, mut app) = window(name, &files);
    for name in ["a.txt", "b.txt", "c.txt"] {
        opened(&screen, &mut app, name);
    }
    for name in ["a.txt", "b.txt"] {
        retype(&mut app.text(name), &format!("typed {name}\n"));
    }
    let shot = request_close(&screen, &mut app);
    (screen, app, shot)
}

#[test]
fn closing_the_window_with_several_dirty_tabs_lists_only_them_in_one_confirmation() {
    let (_screen, app, shot) = closing_two_dirty_tabs("list");
    assert_eq!(shot.count("Save changes to 2 tabs?"), 1, "{shot:?}");
    assert!(shot.has("Save Checked") && shot.has("Don't Save"), "{shot:?}");
    assert!(!app.quitting);
}

#[test]
fn an_unchecked_tab_stays_unsaved_when_the_window_saves_the_checked_ones_and_closes() {
    let (screen, mut app, shot) = closing_two_dirty_tabs("unchecked");
    let shot = frames(&screen, &mut app, vec![shot.click_top("b.txt")]);
    assert!(shot.has("Save changes to 1 of 2 tabs?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Save Checked")]);
    until(&screen, &mut app, |app| app.quitting);
    let disk = |name: &str| std::fs::read_to_string(app.root().join(name)).unwrap();
    assert_eq!((disk("a.txt"), disk("b.txt")), ("typed a.txt\n".into(), "b\n".into()));
}

/// A window on `a.txt` to `f.txt`, with `b.txt`, `c.txt` and `d.txt` typed over.
fn closing_other_tabs(name: &str) -> (Screen, Root, Screenshot) {
    let names = ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"];
    let files: Vec<(&str, &str)> = names.iter().map(|n| (*n, "text\n")).collect();
    let (screen, mut app) = window(name, &files);
    for name in names {
        opened(&screen, &mut app, name);
    }
    for name in ["b.txt", "c.txt", "d.txt"] {
        retype(&mut app.text(name), &format!("typed {name}\n"));
    }
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let tabs = shot.texts.iter().filter(|p| p.text == "a.txt");
    let tab = tabs.min_by(|a, b| a.pos.y.total_cmp(&b.pos.y)).unwrap();
    let menu =
        frames(&screen, &mut app, vec![ui::testing::right_click(tab.pos + egui::vec2(2.0, 4.0))]);
    let shot = frames(&screen, &mut app, vec![menu.click_top("Close Other Tabs"), Vec::new()]);
    (screen, app, shot)
}

#[test]
fn close_other_tabs_closes_the_clean_ones_and_lists_the_dirty_ones_in_one_confirmation() {
    let (_screen, app, shot) = closing_other_tabs("close-others");
    assert_eq!(shot.count("Save changes to 3 tabs?"), 1, "{shot:?}");
    assert!(!shot.has("Discard unsaved changes?"), "{shot:?}");
    assert!(shot.has("Save Checked") && shot.has("Don't Save"), "{shot:?}");
    let open = |name: &str| app.tabs.contains(&app.at(name));
    assert!(["a.txt", "b.txt", "c.txt", "d.txt"].into_iter().all(open));
    assert!(!open("e.txt") && !open("f.txt"));
}

#[test]
fn cancel_on_the_list_of_close_other_tabs_keeps_every_dirty_tab_open() {
    let (screen, mut app, shot) = closing_other_tabs("close-others-cancelled");
    let shot = frames(&screen, &mut app, vec![shot.click_top("Cancel"), Vec::new()]);
    assert!(!shot.starts("Save changes"), "{shot:?}");
    for name in ["b.txt", "c.txt", "d.txt"] {
        assert!(app.tabs.doc(&app.at(name)).unwrap().dirty(), "{name} stays open and dirty");
    }
}

#[test]
fn dont_save_on_the_list_of_close_other_tabs_closes_every_dirty_tab_unsaved() {
    let (screen, mut app, shot) = closing_other_tabs("close-others-unsaved");
    let shot = frames(&screen, &mut app, vec![shot.click_top("b.txt")]);
    frames(&screen, &mut app, vec![shot.click("Don't Save"), Vec::new()]);
    for name in ["b.txt", "c.txt", "d.txt"] {
        assert!(!app.tabs.contains(&app.at(name)), "{name} closed");
        assert_eq!(std::fs::read_to_string(app.root().join(name)).unwrap(), "text\n");
    }
}

#[test]
fn save_checked_on_the_list_of_close_other_tabs_saves_the_checked_and_closes_them_all() {
    let (screen, mut app, shot) = closing_other_tabs("close-others-saved");
    let shot = frames(&screen, &mut app, vec![shot.click_top("b.txt")]);
    assert!(shot.has("Save changes to 2 of 3 tabs?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Save Checked")]);
    until(&screen, &mut app, |app| {
        ["b.txt", "c.txt", "d.txt"].iter().all(|n| !app.tabs.contains(&app.at(n)))
    });
    let disk = |name: &str| std::fs::read_to_string(app.root().join(name)).unwrap();
    assert_eq!(disk("b.txt"), "text\n");
    assert_eq!((disk("c.txt"), disk("d.txt")), ("typed c.txt\n".into(), "typed d.txt\n".into()));
}

#[test]
fn quitting_with_an_untitled_tab_closes_the_window_once_its_save_as_is_written() {
    let (screen, mut app) = window("quit-untitled", &[("a.txt", "a\n")]);
    untitled(&screen, &mut app, "typed\n");
    let shot = request_close(&screen, &mut app);
    let shot = frames(&screen, &mut app, vec![shot.click_top("Save"), Vec::new()]);
    assert!(shot.has("Save File"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    let saved = app.at("typed.txt");
    until(&screen, &mut app, |app| app.quitting);
    let dirty = app.tabs.tab(&saved).is_some_and(|tab| app.tabs.tab_dirty(tab));
    assert!(!dirty, "the window closed before the save was written");
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "typed\n");
}

#[test]
fn save_checked_on_a_list_with_an_untitled_tab_closes_it_once_its_save_as_is_written() {
    let (screen, mut app) = window("close-untitled", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    for name in ["a.txt", "b.txt"] {
        opened(&screen, &mut app, name);
    }
    untitled(&screen, &mut app, "typed\n");
    retype(&mut app.text("b.txt"), "typed b.txt\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let tabs = shot.texts.iter().filter(|p| p.text == "a.txt");
    let tab = tabs.min_by(|a, b| a.pos.y.total_cmp(&b.pos.y)).unwrap();
    let menu =
        frames(&screen, &mut app, vec![ui::testing::right_click(tab.pos + egui::vec2(2.0, 4.0))]);
    let shot = frames(&screen, &mut app, vec![menu.click_top("Close Other Tabs"), Vec::new()]);
    let shot = frames(&screen, &mut app, vec![shot.click_top("typed")]);
    assert!(shot.has("Save changes to 2 tabs?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Save Checked")]);
    until(&screen, &mut app, |app| app.extensions.explorer.picker.is_some());
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    let saved = app.at("typed.txt");
    until(&screen, &mut app, |app| {
        !app.tabs.contains(&saved) && !app.tabs.contains(&app.at("b.txt"))
    });
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "typed\n");
}

#[test]
fn close_tab_on_one_dirty_tab_still_asks_the_plain_question() {
    let (screen, mut app) = window("close-one-dirty", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    for name in ["a.txt", "b.txt"] {
        opened(&screen, &mut app, name);
    }
    retype(&mut app.text("b.txt"), "typed\n");
    let close = ui::testing::key(egui::Key::W, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![close]]);
    assert!(shot.has("Discard unsaved changes?"), "{shot:?}");
    assert!(!shot.starts("Save changes") && !shot.has("Save Checked"), "{shot:?}");
}

#[test]
fn cancel_on_the_list_of_dirty_tabs_keeps_the_window_open_and_saves_nothing() {
    let (screen, mut app, shot) = closing_two_dirty_tabs("cancelled");
    let shot = frames(&screen, &mut app, vec![shot.click_top("Cancel"), Vec::new()]);
    assert!(!shot.starts("Save changes"), "{shot:?}");
    assert!(!app.quitting, "the window stays open");
    let disk = |name: &str| std::fs::read_to_string(app.root().join(name)).unwrap();
    assert_eq!((disk("a.txt"), disk("b.txt")), ("a\n".into(), "b\n".into()));
    assert!(
        app.tabs.doc(&app.at("a.txt")).unwrap().dirty()
            && app.tabs.doc(&app.at("b.txt")).unwrap().dirty()
    );
}

#[test]
fn an_untitled_tab_is_listed_under_its_tabs_title_and_glyph() {
    let (screen, mut app) = opened_in("untitled-row", &[("src/a.txt", "a\n")], "src/a.txt");
    retype(&mut app.text("src/a.txt"), "typed\n");
    untitled(&screen, &mut app, "fn main() {}\n");
    let tab = app.tabs.tab(&crate::workspace::paths::untitled_path("Untitled")).unwrap();
    let subject = app.tab_subject(tab, SubjectKey::View(tab.id()));
    assert_eq!((subject.label.as_str(), subject.tag), ("fn main() {}", Kind::Rust.tag()));
    let shot = request_close(&screen, &mut app);
    assert!(shot.has("Save changes to 1 of 2 tabs?"), "{shot:?}");
    assert!(!shot.has("Untitled"), "{shot:?}");
}

#[test]
fn a_command_from_a_view_acts_on_that_view_and_not_on_another_tab_of_its_file() {
    let (screen, mut app) = window("two-views", &[("notes.md", "# Rates\n")]);
    opened(&screen, &mut app, "notes.md");
    let second = app.another_tab("notes.md");
    app.run_command(&screen.ctx, Command::ShowDocument, On::View(second));
    let views = app.tabs.iter().map(|tab| tab.preview.map(|v| v.command)).collect::<Vec<_>>();
    assert_eq!(views, [None, Some(Command::ShowDocument)]);
    app.run_command(&screen.ctx, Command::CloseTab, On::View(second));
    assert_eq!(app.tabs.iter().map(Tab::id).collect::<Vec<_>>(), [app.view("notes.md")]);
}

#[test]
fn closing_one_of_two_tabs_of_a_dirty_text_closes_that_tab_without_asking() {
    let (screen, mut app) = window("two-dirty-texts", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    retype(&mut app.text("a.txt"), "typed\n");
    let (first, second) = (app.view("a.txt"), app.another_tab("a.txt"));
    app.run_command(&screen.ctx, Command::CloseTab, On::View(second));
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!shot.has("Discard unsaved changes?"), "{shot:?}");
    assert_eq!(app.tabs.iter().map(Tab::id).collect::<Vec<_>>(), [first]);
    assert!(app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
}

#[test]
fn closing_the_window_lists_a_dirty_text_once_however_many_tabs_show_it() {
    let (screen, mut app) = window("two-tabs-quit", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    for name in ["a.txt", "b.txt"] {
        opened(&screen, &mut app, name);
        retype(&mut app.text(name), "typed\n");
    }
    app.another_tab("a.txt");
    let shot = request_close(&screen, &mut app);
    assert!(shot.has("Save changes to 2 tabs?"), "{shot:?}");
}

/// A window on the image `a.png` that two tabs show.
fn two_turned_tabs(name: &str) -> (Screen, Root, [crate::focus::ViewId; 2]) {
    let (screen, mut app) = window(name, &[]);
    let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255]));
    image.save(app.root().join("a.png")).unwrap();
    opened(&screen, &mut app, "a.png");
    let tab = app.window.load(&screen.ctx, &app.at("a.png"), true);
    let views = [app.view("a.png"), tab.id()];
    app.tabs.push(tab);
    until(&screen, &mut app, |app| {
        app.tabs.iter().all(|t| matches!(t.content, TabContent::View(_)))
    });
    for view in views {
        app.run_command(&screen.ctx, Command::RotateLeft, On::View(view));
    }
    (screen, app, views)
}

#[test]
fn discarding_the_turn_of_the_second_tab_of_an_image_closes_that_tab() {
    let (screen, mut app, [first, second]) = two_turned_tabs("two-turned-discard");
    app.run_command(&screen.ctx, Command::CloseTab, On::View(second));
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let shot = frames(&screen, &mut app, vec![shot.click("Discard"), Vec::new()]);
    assert!(!shot.has("Discard unsaved changes?"), "{shot:?}");
    assert_eq!(app.tabs.iter().map(Tab::id).collect::<Vec<_>>(), [first]);
    assert!(app.tabs.dirty(first));
}

#[test]
fn closing_the_window_saves_the_turn_of_each_tab_of_an_image_in_turn_before_it_closes() {
    let (screen, mut app, views) = two_turned_tabs("two-turned-quit");
    let shot = request_close(&screen, &mut app);
    assert!(shot.has("Save changes to 2 tabs?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Save Checked")]);
    until(&screen, &mut app, |app| app.quitting);
    assert!(views.iter().all(|&view| !app.tabs.dirty(view)));
    let saved = image::open(app.root().join("a.png")).unwrap();
    assert_eq!((saved.width(), saved.height()), (4, 2), "both turns were written");
}

/// A window that shows the image `a.png`.
fn opened_image(name: &str) -> (Screen, Root, crate::focus::ViewId) {
    let (screen, mut app) = window(name, &[]);
    let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255]));
    image.save(app.root().join("a.png")).unwrap();
    opened(&screen, &mut app, "a.png");
    let view = app.view("a.png");
    (screen, app, view)
}

/// Whether the tab of `view` shows its file in the hex view.
fn hex_shown(screen: &Screen, app: &mut Root, view: crate::focus::ViewId) -> bool {
    until(screen, app, |app| {
        matches!(app.tabs.tab_by_id(view).unwrap().content, TabContent::View(_))
    });
    app.tabs.tab_by_id(view).unwrap().content.view().is_some_and(crate::views::hex::is_hex)
}

#[test]
fn show_as_hex_shows_an_images_bytes_and_hide_hex_shows_the_image_again() {
    let (screen, mut app, view) = opened_image("show-as-hex");
    assert!(!hex_shown(&screen, &mut app, view));
    assert!(app.runs(Command::ShowHex, On::View(view)));
    assert!(!app.runs(Command::HideHex, On::View(view)));
    app.run_command(&screen.ctx, Command::ShowHex, On::View(view));
    assert!(hex_shown(&screen, &mut app, view));
    assert!(!app.runs(Command::ShowHex, On::View(view)));
    assert!(app.runs(Command::HideHex, On::View(view)));
    app.run_command(&screen.ctx, Command::HideHex, On::View(view));
    assert!(!hex_shown(&screen, &mut app, view));
    assert!(app.runs(Command::ShowHex, On::View(view)));
}

#[test]
fn an_image_shown_as_hex_stays_hex_when_its_file_changes_on_disk() {
    let (screen, mut app, view) = opened_image("show-as-hex-reread");
    app.run_command(&screen.ctx, Command::ShowHex, On::View(view));
    assert!(hex_shown(&screen, &mut app, view));
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
    image.save(app.root().join("a.png")).unwrap();
    let stamp = app.tabs.tab_by_id(view).unwrap().stamp;
    crate::testing::notice(&app, "a.png");
    until(&screen, &mut app, |app| app.tabs.tab_by_id(view).unwrap().stamp != stamp);
    assert!(hex_shown(&screen, &mut app, view));
}

#[test]
fn a_text_or_a_file_without_a_view_of_its_own_offers_neither_hex_command() {
    let (screen, mut app) = window("show-as-hex-none", &[("a.txt", "a\n")]);
    std::fs::write(app.root().join("a.bin"), [0u8, 1, 2, 255]).unwrap();
    for name in ["a.txt", "a.bin"] {
        opened(&screen, &mut app, name);
        let view = app.view(name);
        for command in [Command::ShowHex, Command::HideHex] {
            assert!(!app.runs(command, On::View(view)), "{name} offers {command:?}");
        }
    }
}

#[test]
fn a_right_click_on_an_images_tab_or_in_the_image_offers_show_as_hex() {
    let (screen, mut app, view) = opened_image("show-as-hex-menus");
    assert!(!hex_shown(&screen, &mut app, view));
    let middle = egui::pos2(screen.size.x * 0.6, screen.size.y * 0.5);
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(middle), vec![]]);
    assert!(shot.has("Show as Hex"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)], vec![]]);
    // The tree's row draws the name first, so the tab's label is the last.
    let shot = frames(&screen, &mut app, vec![vec![]]);
    let tab = shot.texts.iter().rfind(|t| t.text == "a.png").unwrap().rect.center();
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(tab), vec![]]);
    assert!(shot.has("Show as Hex") && shot.has("Split Right"), "{shot:?}");
    assert!(shot.has("Close Other Tabs"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Show as Hex"), vec![]]);
    assert!(hex_shown(&screen, &mut app, view));
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(tab), vec![]]);
    assert!(shot.has("Hide Hex") && !shot.has("Show as Hex"), "{shot:?}");
}

#[test]
fn the_status_tally_reads_the_diagnostics_again_once_they_change() {
    use crate::document::diagnostics::{Diagnostic, DiagnosticStore, FileDiagnostics};
    use ui::code::{Explanation, Severity};
    const SERVER: &str = "server";
    let file = |severity| {
        let found = Diagnostic {
            start: (0, 0),
            end: (0, 1),
            severity,
            saved: false,
            why: Explanation::from("x"),
        };
        FileDiagnostics { version: 0, utf16: false, tallied: true, found: vec![found] }
    };
    let (mut diagnostics, mut tally) = (DiagnosticStore::default(), super::Tally::default());
    let git = crate::features::git::Git::default();
    let counts = |tally: &super::Tally| (tally.errors.len(), tally.warnings.len());
    tally.update(&diagnostics, &git);
    assert_eq!(counts(&tally), (0, 0));
    diagnostics.set(SERVER, "/b.rs", file(Severity::Error));
    diagnostics.set(SERVER, "/a.rs", file(Severity::Error));
    tally.update(&diagnostics, &git);
    assert_eq!(counts(&tally), (2, 0));
    assert_eq!(tally.errors[0].0, "/a.rs", "the tally is sorted by file");
    diagnostics.set(SERVER, "/b.rs", file(Severity::Warning));
    tally.update(&diagnostics, &git);
    assert_eq!(counts(&tally), (1, 1));
    diagnostics.clear(SERVER, "/a.rs");
    tally.update(&diagnostics, &git);
    assert_eq!(counts(&tally), (0, 1));
}

#[test]
fn a_window_on_an_empty_folder_stays_idle() {
    let (screen, mut app) = window("rest-empty", &[]);
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_restart_starts_the_new_build_on_the_folder_and_tabs_and_keeps_the_unsaved_changes() {
    let name = "window::tests::a_restart_starts_the_new_build_on_the_folder_and_tabs_and_keeps_the_unsaved_changes";
    if !work::testing::isolated(name) {
        return;
    }
    let (screen, mut app) = window("restart", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "b.txt");
    opened(&screen, &mut app, "a.txt");
    retype(&mut app.text("a.txt"), "typed\n");
    app.offer_restart();
    // The clock stands still, so that typing never pauses long enough for a backup.
    let time = screen.ctx.input(|i| i.time);
    soon(|| screen.draw_at(time, Vec::new(), |ui| app.draw(ui)).has("Ded was updated"));
    assert!(backups(&app).is_empty(), "backed up before typing paused");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(&screen, &mut app, vec![shot.click("Restart")]);
    assert!(app.restart_requested, "the app restarts every window");
    let root = app.root().to_path_buf();
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    let expected = crate::NewWindow::new(std::slice::from_ref(&root), &[b, a.clone(), a]);
    let expected = crate::NewWindow { resumes: true, ..expected };
    assert_eq!(app.hand_over(), Ok(expected));
    assert_eq!(backups(&app), ["typed\n"]);
    (app.restarting, app.quitting) = (true, true);
    app.on_exit();
    assert_eq!(backups(&app), ["typed\n"], "a restart keeps the backups");
}

#[test]
fn toggle_line_wrap_wraps_every_file_until_it_is_run_again() {
    use ui::code::LongLines;
    let files = [("a.py", "a = 1\n"), ("b.md", "# B\n")];
    let (screen, mut app) = opened_in("wrap", &files, "a.py");
    let long_lines = |app: &Root, name| crate::testing::code_editor(app, &app.at(name)).long_lines;
    assert_eq!(long_lines(&app, "a.py"), LongLines::Scroll);
    command(&screen, &mut app, "Toggle Line Wrap");
    crate::testing::opened(&screen, &mut app, "b.md");
    assert_eq!(
        (long_lines(&app, "a.py"), long_lines(&app, "b.md")),
        (LongLines::Wrap, LongLines::Wrap)
    );
    command(&screen, &mut app, "Toggle Line Wrap");
    assert_eq!(
        (long_lines(&app, "a.py"), long_lines(&app, "b.md")),
        (LongLines::Scroll, LongLines::Scroll)
    );
}

#[test]
fn an_indent_picked_in_the_status_line_is_kept_for_the_kind_in_its_folder() {
    use crate::testing::frames;
    use lex::lines::Indent;
    let (screen, mut app) =
        opened_in("indent-kept", &[("a.py", ""), ("b.py", ""), ("c.md", "")], "a.py");
    // The status line moves its items when the server's "ty starting" becomes "ty", which would move the click.
    crate::testing::draw_until(&screen, &mut app, |shot| shot.has("ty"));
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    frames(&screen, &mut app, vec![shot.click("4 spaces")]);
    let card = frames(&screen, &mut app, vec![Vec::new()]);
    frames(&screen, &mut app, vec![card.click("2 spaces")]);
    let indentation = |app: &Root, name: &str| {
        let doc = app.tabs.doc(&app.at(name)).unwrap();
        doc.indentation(app.window.saved_indent(doc))
    };
    assert_eq!(indentation(&app, "a.py"), Indent::Spaces(2));
    crate::testing::opened(&screen, &mut app, "b.py");
    assert_eq!(indentation(&app, "b.py"), Indent::Spaces(2), "another Python file takes it");
    crate::testing::opened(&screen, &mut app, "c.md");
    assert_eq!(indentation(&app, "c.md"), Indent::Spaces(4), "another kind keeps its own");
    let root = app.root().to_path_buf();
    assert_eq!(
        app.shared.settings.indent(&Scope::new(Some(Kind::Python), Some(&root))),
        Some(Indent::Spaces(2))
    );
}

#[test]
fn the_indent_card_of_a_kind_without_a_formatter_has_no_switch_of_formatting_on_save() {
    use crate::testing::frames;
    let (screen, mut app) = opened_in("indent-switch", &[("a.py", ""), ("b.md", "")], "a.py");
    // The status line moves its items when the server's "ty starting" becomes "ty", which would move the click.
    crate::testing::draw_until(&screen, &mut app, |shot| shot.has("ty"));
    let card = |screen: &ui::testing::Screen, app: &mut Root| {
        let shot = frames(screen, app, vec![Vec::new()]);
        frames(screen, app, vec![shot.click("4 spaces")]);
        frames(screen, app, vec![Vec::new()])
    };
    assert!(card(&screen, &mut app).has("Format on save"), "Python has formatters");
    // The card may stay open over the next file, where a click on the indent would close it.
    frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Escape)]]);
    crate::testing::opened(&screen, &mut app, "b.md");
    let markdown = card(&screen, &mut app);
    assert!(markdown.has("Tabs") && !markdown.has("Format on save"), "{markdown:?}");
}

#[test]
fn toggle_whitespace_marks_every_space_and_tab_of_the_code_view_until_it_is_run_again() {
    let (screen, mut app) = opened_in("whitespace", &[("a.py", "a = 1\n")], "a.py");
    assert!(!crate::testing::code_editor(&app, &app.at("a.py")).whitespace);
    command(&screen, &mut app, "Toggle Whitespace");
    assert!(crate::testing::code_editor(&app, &app.at("a.py")).whitespace);
    command(&screen, &mut app, "Toggle Whitespace");
    assert!(!crate::testing::code_editor(&app, &app.at("a.py")).whitespace);
}

#[test]
fn shift_cmd_w_closes_the_window_and_not_the_tab() {
    let (screen, mut app) = opened_in("close-window", &[("a.txt", "a\n")], "a.txt");
    let close = ui::testing::key(egui::Key::W, Modifiers::COMMAND | Modifiers::SHIFT);
    let input = ui::testing::input_at(screen.size, vec![close]);
    let (_, outputs) = ui::testing::pass(&screen.ctx, input, |ui| app.draw(ui));
    let commands = &outputs[&egui::ViewportId::ROOT].commands;
    assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
    assert!(app.tabs.contains(&app.at("a.txt")));
}

#[test]
fn adding_a_folder_that_another_window_has_brings_that_window_forward() {
    use crate::window::WindowId;
    use crate::window::directory::{self, Arrival};
    let (screen, mut app) = window("folder-elsewhere", &[("a.txt", "a\n")]);
    let shared =
        dunce::canonicalize(folder("folder-elsewhere-shared", &[("b.txt", "b\n")])).unwrap();
    let other = WindowId::next();
    directory::register(other);
    directory::update(other, std::slice::from_ref(&shared), None, work::Waker::new(&screen.ctx));
    let folders = app.window.folders.clone();
    app.add_folder(&screen.ctx, &shared);
    assert_eq!(app.window.folders, folders);
    let arrivals = directory::take(other);
    directory::remove(other);
    assert!(matches!(&arrivals[..], [Arrival::Open(sent)] if sent.path == shared));
}

#[test]
fn a_window_for_ded_wait_puts_the_caret_in_the_text_of_its_file() {
    let message = folder("wait-caret", &[("COMMIT_EDITMSG", "message\n")]).join("COMMIT_EDITMSG");
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let new = crate::NewWindow { target: Some(message), wait: true, ..Default::default() };
    let mut app = crate::start_window(&screen.ctx, crate::window::WindowId::next(), new);
    let focused = |app: &mut Root| {
        let view = app.tabs.active();
        view.is_some_and(|view| screen.ctx.memory(|m| m.has_focus(crate::focus::code_text(view))))
    };
    until(&screen, &mut app, focused);
}

fn tab_paths(app: &Root) -> Vec<String> {
    app.tabs.focused_pane().tabs.iter().map(|t| t.path.to_string()).collect()
}

#[test]
fn a_pinned_file_opens_after_the_tab_shown_and_closes_the_transient_tab() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n"), ("d.txt", "d\n")];
    let (screen, mut app) = window("open-after-shown", &files);
    let [a, b, c, d] = ["a.txt", "b.txt", "c.txt", "d.txt"].map(|name| app.at(name));
    let ctx = screen.ctx.clone();
    app.open(&ctx, &a, true);
    app.open(&ctx, &b, true);
    app.open(&ctx, &c, false);
    app.tabs.show(&a);
    app.open(&ctx, &d, true);
    assert_eq!(tab_paths(&app), [a.to_string(), d.to_string(), b.to_string()]);
}

#[test]
fn a_transient_file_takes_the_place_of_the_transient_tab() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n"), ("d.txt", "d\n")];
    let (screen, mut app) = window("open-transient-in-place", &files);
    let [a, b, c, d] = ["a.txt", "b.txt", "c.txt", "d.txt"].map(|name| app.at(name));
    let ctx = screen.ctx.clone();
    app.open(&ctx, &a, true);
    app.open(&ctx, &b, true);
    app.open(&ctx, &c, false);
    app.tabs.show(&a);
    app.open(&ctx, &d, false);
    assert_eq!(tab_paths(&app), [a.to_string(), b.to_string(), d.to_string()]);
}

#[test]
fn a_new_buffer_opens_after_the_tab_shown() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n")];
    let (screen, mut app) = window("new-buffer-after-shown", &files);
    let [a, b] = ["a.txt", "b.txt"].map(|name| app.at(name));
    let ctx = screen.ctx.clone();
    app.open(&ctx, &a, true);
    app.open(&ctx, &b, true);
    app.tabs.show(&a);
    app.new_untitled_with(&ctx, "");
    let paths = tab_paths(&app);
    assert_eq!((paths[0].as_str(), paths[2].as_str()), (a.as_str(), b.as_str()));
}

/// Counts the rects of `shot` in the head's ground of `hue`, the status line's ground and the track of the tabs.
fn tinted(screen: &Screen, shot: &Screenshot, hue: ui::Hue) -> [usize; 3] {
    let t = ui::Theme::from_visuals(&screen.ctx.global_style().visuals);
    let (full, half) = (t.tinted(hue, ui::Share::Full), t.tinted(hue, ui::Share::Half));
    let count = |fill| shot.rects().filter(|rect| rect.fill == fill).count();
    [count(full.bg), count(half.bg), count(half.sunken)]
}

/// The tint that the history saves for the folder of `app`.
fn saved_tint(app: &Root) -> Option<crate::system::state::Tint> {
    app.extensions.recents.history.state().tints.get(&app.folders[0]).copied()
}

#[test]
fn a_picked_workspace_color_tints_a_lone_window_and_automatic_takes_it_back() {
    let (screen, mut app) = window("tint-pick", &[("a.txt", "a\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let shot = command(&screen, &mut app, "Change Workspace Color…");
    assert!(shot.has("Select a color") && shot.has("Automatic"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("teal".into())]]);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(tinted(&screen, &shot, ui::Hue::Teal).iter().all(|&n| n > 0));
    let picked = crate::system::state::Tint::Picked(Some(ui::Hue::Teal));
    assert_eq!(saved_tint(&app), Some(picked));
    command(&screen, &mut app, "Change Workspace Color…");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("automatic".into())]]);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!((tinted(&screen, &shot, ui::Hue::Teal), saved_tint(&app)), ([0; 3], None));
}

#[test]
fn the_color_picker_previews_the_highlighted_color_and_escape_puts_back_the_last() {
    let (screen, mut app) = window("tint-preview", &[("a.txt", "a\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    command(&screen, &mut app, "Change Workspace Color…");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("purple".into())]]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(tinted(&screen, &shot, ui::Hue::Purple).iter().all(|&n| n > 0));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!((tinted(&screen, &shot, ui::Hue::Purple), saved_tint(&app)), ([0; 3], None));
}

#[cfg(unix)]
#[test]
fn the_primary_key_of_the_band_takes_the_workspace_color_but_not_once_it_drops_to_a_row() {
    let tests = "def test_adds():\n    assert 1 + 1 == 2\n";
    let cells = "# %%\ncount = 41\n";
    let files = [("t.py", tests), ("n.py", cells), (".venv/bin/python3", "#!/bin/sh\n")];
    let (screen, mut app) = window("tint-primary", &files);
    let program = app.root().join(".venv/bin/python3");
    std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .unwrap();
    let pick = crate::system::state::TintChoice::Hue(ui::Hue::Teal);
    app.extensions.recents.choose(&app.window, pick);
    let t = ui::Theme::from_visuals(&screen.ctx.global_style().visuals);
    let teal = t.tinted(ui::Hue::Teal, ui::Share::Half).mark;
    opened(&screen, &mut app, "t.py");
    draw_until(&screen, &mut app, |shot| shot.has("Run Tests"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.find("Run Tests").color, teal, "{shot:?}");
    opened(&screen, &mut app, "n.py");
    draw_until(&screen, &mut app, |shot| shot.has("Run All"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(ui::testing::is_accent(shot.find("Run All").color), "{shot:?}");
}

#[test]
fn none_keeps_a_workspace_plain() {
    let (screen, mut app) = window("tint-none", &[("a.txt", "a\n")]);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    command(&screen, &mut app, "Change Workspace Color…");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("none".into())]]);
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    assert_eq!(saved_tint(&app), Some(crate::system::state::Tint::Picked(None)));
    assert_eq!(app.extensions.recents.tint(&app.window), None);
}

#[test]
fn a_right_click_on_the_status_line_or_the_sidebar_head_offers_change_workspace_color() {
    let (screen, mut app) = window("tint-menu", &[("a.txt", "a\n")]);
    let head = screen.draw(Vec::new(), |ui| app.draw(ui)).at("Filter files");
    let status = egui::pos2(screen.size.x / 2.0, screen.size.y - 8.0);
    for at in [status, head] {
        frames(&screen, &mut app, vec![ui::testing::right_click(at)]);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(shot.has("Change Workspace Color…"), "{shot:?}");
        frames(
            &screen,
            &mut app,
            ui::testing::click_frames(shot.at("Change Workspace Color…")).to_vec(),
        );
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(shot.has("Select a color"), "{shot:?}");
        frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    }
}

#[test]
fn a_right_click_on_an_item_of_the_status_line_does_not_offer_change_workspace_color() {
    let (screen, mut app) = opened_in("tint-item", &[("a.txt", "a\n")], "a.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let item = shot.at("Plain Text");
    assert!(item.y > screen.size.y - 24.0, "{shot:?}");
    frames(&screen, &mut app, vec![ui::testing::right_click(item)]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!shot.has("Change Workspace Color…"), "{shot:?}");
}

#[test]
fn the_status_line_does_not_offer_a_workspace_color_without_a_folder() {
    let outside = folder("tint-loose", &[("a.txt", "a\n")]);
    let (screen, mut app) = bare(&outside);
    app.open_sent(&screen.ctx, &outside.join("a.txt"));
    draw_until(&screen, &mut app, |_| true);
    let status = egui::pos2(screen.size.x / 2.0, screen.size.y - 8.0);
    frames(&screen, &mut app, vec![ui::testing::right_click(status)]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!shot.has("Change Workspace Color…"), "{shot:?}");
}

#[test]
fn next_problem_and_previous_problem_walk_the_tallied_findings_by_file_and_hold_each_card() {
    use crate::document::diagnostics::{Diagnostic, FileDiagnostics};
    use ui::code::{Explanation, Severity};
    let files = [("a.txt", "one two\nthree\n"), ("b.txt", "x\n")];
    let (screen, mut app) = crate::testing::window("problems", &files);
    let finding = |start, end, severity, why: &str| Diagnostic {
        start,
        end,
        severity,
        saved: false,
        why: Explanation::from(why),
    };
    let found = |found| FileDiagnostics { version: 0, utf16: false, tallied: true, found };
    let (a, b) = (app.at("a.txt"), app.at("b.txt"));
    let a_found = vec![
        finding((1, 0), (1, 5), Severity::Error, "three is wrong"),
        finding((0, 4), (0, 7), Severity::Warning, "two is odd"),
    ];
    app.window.diagnostics.set("test", &a, found(a_found));
    app.window.diagnostics.set(
        "test",
        &b,
        found(vec![finding((0, 0), (0, 1), Severity::Error, "x is missing")]),
    );
    crate::testing::opened(&screen, &mut app, "a.txt");
    let step = |app: &mut Root, key| {
        crate::testing::frames(&screen, app, vec![vec![key]]);
        // A finding in a file that is not open selects its span once the file is read.
        crate::testing::soon(|| {
            screen.draw(Vec::new(), |ui| app.draw(ui));
            !matches!(app.tabs.active_tab().unwrap().content, TabContent::Loading(..))
        });
        let shot = crate::testing::frames(&screen, app, vec![vec![], vec![]]);
        let tab = app.tabs.active_tab().unwrap();
        (crate::workspace::paths::name(tab.path()).to_string(), tab.views.text.selection, shot)
    };
    let f8 = || ui::testing::key(egui::Key::F8, Modifiers::NONE);
    let (file, selection, shot) = step(&mut app, f8());
    assert_eq!((file.as_str(), selection), ("a.txt", (4, 7)));
    assert!(shot.has("two is odd"), "{shot:?}");
    let (file, selection, _) = step(&mut app, f8());
    assert_eq!((file.as_str(), selection), ("a.txt", (8, 13)));
    let (file, selection, _) = step(&mut app, f8());
    assert_eq!((file.as_str(), selection), ("b.txt", (0, 1)));
    let (file, _, _) = step(&mut app, f8());
    assert_eq!(file, "a.txt", "the walk wraps to the first file");
    let (file, _, shot) = step(&mut app, ui::testing::key(egui::Key::F8, Modifiers::SHIFT));
    assert_eq!(file, "b.txt");
    assert!(shot.has("x is missing"), "{shot:?}");
    let (_, _, shot) = step(&mut app, press(egui::Key::Escape));
    assert!(!shot.has("x is missing"));
    let shot = frames(&screen, &mut app, vec![in_palette("").remove(0), vec![]]);
    let row = |name: &str| shot.find(name).pos.y;
    assert!(row("WINDOW") < row("Next Problem"), "{shot:?}");
    assert!(row("Previous Problem") < row("Toggle Sidebar"), "{shot:?}");
}

#[test]
fn a_tab_closes_the_transient_tab_of_a_pane_that_shows_no_tab() {
    use crate::window::{Tab, TabContent, Tabs};
    let mut tabs = Tabs::default();
    tabs.push(Tab::new_transient(crate::workspace::untitled_nth(1), TabContent::Page));
    let tab = Tab::new(crate::workspace::untitled_nth(2), None, TabContent::Page);
    let view = tab.id();
    tabs.place(tab);
    assert_eq!(tabs.iter().map(Tab::id).collect::<Vec<_>>(), [view]);
}
