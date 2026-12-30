#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::time::Duration;

use egui::Modifiers;
use ui::testing::{Screen, Screenshot, press, wheel};

use crate::document::Doc;
#[cfg(unix)]
use crate::document::workspace::Change;
use crate::features::files::explorer::{Op, local};
use crate::features::files::tree::{LIST_SIZE, WATCHED_FILES};
use crate::filetype::Kind;
use crate::system::preferences::Preference;
use crate::system::work;
use crate::testing::{
    app, bare, click_on, clicked_with, code_text, colors, doc_text, draw_until, entered, folder,
    frames, ground, keyed, logged, notice, opened, opened_in, picked, retype, sent, served, soon,
    until, walked, window, within,
};
use crate::window::{Command, On, Root};
use crate::workspace::FilePath;

/// Returns whether `app` has a tab open on `path` inside its first folder.
fn has_tab(app: &Root, path: &str) -> bool {
    app.tabs.tab(&app.at(path)).is_some()
}

#[cfg(unix)]
#[test]
fn the_walk_runs_off_the_frame_and_reloads_only_the_files_left_clean_while_it_ran() {
    let root = folder("walk", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    // A walk waits to read this until it is opened for writing.
    let gate = root.join(".gitignore");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let (done, texts) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let screen = ui::testing::Screen::new(egui::vec2(800.0, 400.0));
        let mut app = app(&screen.ctx, root.clone());
        let refresh = crate::system::Limits::default().refresh.as_secs_f64();
        let shot = screen.draw_at(0.0, Vec::new(), |ui| app.draw(ui));
        assert!(!shot.has("Listing files…") && !shot.has("a.txt"), "{shot:?}");
        let shot = screen.draw_at(refresh, Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("Listing files…") && !shot.has("a.txt"), "{shot:?}");
        std::fs::write(&gate, "").unwrap();
        draw_until(&screen, &mut app, |shot| shot.has("b.txt"));
        opened(&screen, &mut app, "a.txt");
        opened(&screen, &mut app, "b.txt");
        // The watcher sees the new file and starts a walk.
        std::fs::write(root.join("c.txt"), "c\n").unwrap();
        notice(&app, "c.txt");
        // A pipe opens for writing without blocking once a walk opens it to read.
        // The walk then waits until the writer closes.
        let open = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).clone();
        let mut writer = None;
        soon(|| {
            screen.draw(Vec::new(), |ui| app.draw(ui));
            writer = open.open(&gate).ok();
            writer.is_some()
        });
        retype(&mut app.text("b.txt"), "typed\n");
        for (path, text) in [("a.txt", "A\n"), ("b.txt", "B\n")] {
            std::fs::write(root.join(path), text).unwrap();
            notice(&app, path);
        }
        drop(writer);
        // Each change that the watcher sees starts another walk, so the gate opens for whichever walk waits.
        soon(|| {
            let _ = open.open(&gate);
            let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
            shot.has("c.txt") && app.tabs.doc(&app.at("a.txt")).unwrap().text() == "A\n"
        });
        let _ = done.send([
            app.tabs.doc(&app.at("a.txt")).unwrap().text().clone(),
            app.tabs.doc(&app.at("b.txt")).unwrap().text().clone(),
        ]);
    });
    let texts = texts.recv_timeout(Duration::from_secs(90)).expect("frames while the walk waits");
    assert_eq!(texts, ["A\n", "typed\n"]);
}

#[cfg(unix)]
#[test]
fn a_slow_walk_without_a_watcher_waits_four_times_as_long_before_the_next() {
    let root = folder("slow_walk", &[("a.txt", "a\n")]);
    // A walk waits to read this until a writer opens it and closes it.
    let gate = root.join(".gitignore");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let (done, texts) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let screen = ui::testing::Screen::new(egui::vec2(800.0, 400.0));
        let mut app = app(&screen.ctx, root.clone());
        app.extensions.tree.watcher.fail("fseventsd stopped");
        let open = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).clone();
        let mut writer = None;
        // The clock stays put while the test waits on the walk, so the walk takes 10 s however slow the machine.
        soon(|| {
            screen.draw_at(0.0, Vec::new(), |ui| app.draw(ui));
            writer = open.open(&gate).ok();
            writer.is_some()
        });
        drop(writer);
        // The live stream of the faked watcher can queue a quick walk after this one, so the hint is read in the
        // frame where this walk ends.
        let mut shot = None;
        soon(|| {
            // The look at the top of the folder reads the gate before the walk does.
            let _ = open.open(&gate);
            shot = Some(screen.draw_at(10.0, Vec::new(), |ui| app.draw(ui)));
            app.extensions.tree.walked.is_some()
        });
        let shot = shot.unwrap();
        assert!(shot.has("a.txt"), "{shot:?}");
        let texts: Vec<String> = shot.texts().iter().map(|w| w.to_string()).collect();
        let _ = done.send(texts);
    });
    let texts = texts.recv_timeout(Duration::from_secs(90)).expect("frames while the walk waits");
    let hint = texts.iter().find(|w| w.starts_with("Listing files every")).expect("the hint");
    let every: f64 = hint.split(' ').nth(3).unwrap().parse().unwrap();
    assert_eq!(every, 40.0, "{hint}");
}

#[cfg(unix)]
#[test]
fn a_folder_opens_while_the_first_walk_still_runs() {
    let root = folder("walk_goes_on", &[("a.txt", ""), ("src/b.txt", ""), ("src/in/c.txt", "")]);
    // The walk waits to read this once it enters `slow/in`, until it is opened for writing.
    std::fs::create_dir_all(root.join("slow/in")).unwrap();
    let gate = root.join("slow/in/.gitignore");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let screen = ui::testing::Screen::new(egui::vec2(800.0, 400.0));
        let mut app = app(&screen.ctx, root);
        draw_until(&screen, &mut app, |shot| shot.has("a.txt"));
        clicked_with(&screen, &mut app, "src", Modifiers::NONE);
        draw_until(&screen, &mut app, |shot| shot.has("b.txt") && shot.has("in"));
        clicked_with(&screen, &mut app, "in", Modifiers::NONE);
        draw_until(&screen, &mut app, |shot| shot.has("c.txt"));
        assert!(app.extensions.tree.walked.is_none());
        let quiet = crate::system::Limits::default().quiet.as_secs_f64();
        let time = screen.ctx.input(|i| i.time) + quiet;
        let shot = screen.draw_at(time, Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("Listing files…"), "{shot:?}");
        std::fs::write(&gate, "").unwrap();
        until(&screen, &mut app, |app| app.extensions.tree.walked.is_some());
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("c.txt") && !shot.has("Listing files…"), "{shot:?}");
        assert!(app.extensions.tree.contents.is_empty());
        let _ = done.send(());
    });
    finished.recv_timeout(Duration::from_secs(90)).expect("the tree while the walk waits");
}

#[test]
fn a_folder_past_the_limit_of_a_walk_is_listed_once_opened() {
    let root = folder("past_limit", &[("a.txt", ""), ("src/b.txt", ""), ("src/c.txt", "")]);
    let screen = Screen::new(egui::vec2(800.0, 400.0));
    let mut app = app(&screen.ctx, root);
    app.window.shared.limits.walk_paths = 3;
    // The window's first walk may have begun without the limit.
    app.extensions.tree.stirred = true;
    walked(&screen, &mut app);
    clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("b.txt") && shot.has("c.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Too many files to search them all"), "{shot:?}");
    assert!(!ui::testing::is_subtle(shot.find("src").color));
}

#[cfg(unix)]
#[test]
fn an_open_folder_that_cannot_be_read_says_why_until_it_can() {
    let files = [(".gitignore", "target/\n"), ("shut/a.txt", ""), ("target/b.txt", "")];
    let root = folder("shut", &files);
    let allow = |mode| {
        for name in ["shut", "target"] {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(root.join(name), mode).unwrap();
        }
    };
    allow(0o000);
    let screen = Screen::new(egui::vec2(800.0, 400.0));
    let mut app = app(&screen.ctx, root.clone());
    until(&screen, &mut app, |app| app.extensions.tree.walked.is_some());
    for (name, count) in [("shut", 1), ("target", 2)] {
        clicked_with(&screen, &mut app, name, Modifiers::NONE);
        draw_until(&screen, &mut app, |shot| {
            let tally = |text| shot.texts().iter().filter(|t| **t == text).count();
            tally("Permission denied") == count && tally(ui::icon::LOCK_SIMPLE) >= count
        });
    }
    allow(0o755);
    // The watcher on macOS drops changes in a new folder.
    let changed = ["shut", "target"].map(|name| app.at(name).to_string());
    let watched = work::lock(&app.extensions.tree.watched).clone();
    assert!(changed.iter().all(|folder| watched.contains(folder)));
    work::lock(&app.extensions.tree.touched).extend(changed);
    draw_until(&screen, &mut app, |shot| {
        shot.has("a.txt") && shot.has("b.txt") && !shot.has("Permission denied")
    });
}

#[test]
fn an_ignored_folder_is_listed_once_opened_and_watched_only_while_open() {
    let files = [(".gitignore", "target/\n"), ("src/a.rs", ""), ("target/debug/x.o", "")];
    let (screen, mut app) = window("ignored", &[&files[..], &[("target/y.txt", "")]].concat());
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has(".gitignore") && shot.has("target") && !shot.has("y.txt"), "{shot:?}");
    let watched = |app: &Root, folder: &str| {
        work::lock(&app.extensions.tree.watched).contains(app.at(folder).as_str())
    };
    assert!(watched(&app, "src") && !watched(&app, "target"));
    clicked_with(&screen, &mut app, "target", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("y.txt") && shot.has("debug"));
    assert!(watched(&app, "target") && !watched(&app, "target/debug"));
    std::fs::write(app.root().join("target/z.txt"), "").unwrap();
    notice(&app, "target/z.txt");
    draw_until(&screen, &mut app, |shot| shot.has("z.txt"));
    clicked_with(&screen, &mut app, "target", Modifiers::NONE);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("y.txt") && !watched(&app, "target"), "{shot:?}");
}

#[test]
fn an_ignored_folder_that_contains_just_one_folder_opens_it_too() {
    let files = [(".gitignore", "cache/\n"), ("cache/inner/f.txt", ""), ("a.txt", "")];
    let (screen, mut app) = window("ignored-chain", &files);
    clicked_with(&screen, &mut app, "cache", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("cache/inner") && shot.has("f.txt"));
}

#[test]
fn a_chain_that_an_ignored_folder_leads_is_subtle() {
    let files = [(".gitignore", "cache/\n"), ("cache/inner/f.txt", ""), ("a.txt", "")];
    let (screen, mut app) = window("ignored-chain-subtle", &files);
    clicked_with(&screen, &mut app, "cache", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("cache/inner") && shot.has("f.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(ui::testing::is_subtle(shot.find("cache/inner").color));
    assert!(!ui::testing::is_subtle(shot.find("f.txt").color));
}

#[test]
fn what_git_ignores_is_subtle_at_its_own_path_and_not_inside_an_ignored_folder() {
    let files = [
        (".gitignore", "target/\n*.log\n"),
        (".git/HEAD", ""),
        ("a.log", ""),
        ("src/main.rs", ""),
        ("target/y.txt", ""),
    ];
    let (screen, mut app) = window("subtle", &files);
    clicked_with(&screen, &mut app, "target", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("y.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    for name in [".git", "a.log", "target"] {
        assert!(ui::testing::is_subtle(shot.find(name).color), "{name} is subtle");
    }
    for name in [".gitignore", "src", "y.txt"] {
        assert!(!ui::testing::is_subtle(shot.find(name).color), "{name} is not subtle");
    }
}

#[test]
fn an_ignored_folder_past_the_limit_shows_the_count_left_out_and_is_not_watched() {
    // The names sort as `a.log` to `c.log`, the fillers and then `d.log` and `e.log`, which are past the limit.
    let fillers = (0..LIST_SIZE - 3).map(|n| format!("logs/c{n:05}.log"));
    let paths: Vec<_> =
        ["a", "b", "c", "d", "e"].map(|n| format!("logs/{n}.log")).into_iter().collect();
    let paths: Vec<_> = paths.into_iter().chain(fillers).collect();
    let mut files: Vec<_> = paths.iter().map(|p| (&p[..], "")).collect();
    files.push((".gitignore", "logs/\n"));
    let (screen, mut app) = window("capped", &files);
    clicked_with(&screen, &mut app, "logs", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("a.log"));
    let over = screen.draw(Vec::new(), |ui| app.draw(ui)).at("a.log");
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(over), wheel(-1e7)]]);
    draw_until(&screen, &mut app, |shot| shot.has("and 2 more"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let last = format!("c{:05}.log", LIST_SIZE - 4);
    assert!(shot.has(&last) && !shot.has("d.log"), "{shot:?}");
    assert!(!work::lock(&app.extensions.tree.watched).contains(app.at("logs").as_str()));
}

#[test]
fn only_the_rows_on_screen_are_drawn_and_a_scroll_reaches_the_last() {
    let names: Vec<_> = (0..300).map(|n| format!("f{n:03}.txt")).collect();
    let files: Vec<_> = names.iter().map(|n| (&n[..], "")).collect();
    let (screen, mut app) = window("rows", &files);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("f000.txt") && !shot.has("f299.txt"), "{shot:?}");
    let over = shot.at("f000.txt");
    draw_until(&screen, &mut app, |_| true);
    let shot =
        frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(over), wheel(-100_000.0)]]);
    let shot = if shot.has("f299.txt") { shot } else { frames(&screen, &mut app, vec![]) };
    assert!(shot.has("f299.txt") && !shot.has("f000.txt"), "{shot:?}");
}

#[test]
fn a_filter_narrows_the_tree_with_its_folders_open_and_clearing_it_shows_the_tree_as_it_was() {
    let files = [("a/x.txt", ""), ("b/y.txt", ""), ("c.txt", "")];
    let (screen, mut app) = window("filter", &files);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("c.txt") && !shot.has("y.txt"), "{shot:?}");
    frames(&screen, &mut app, ui::testing::click_frames(shot.at("Filter files")).to_vec());
    screen.draw(vec![egui::Event::Text("y.t".into())], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("y.txt") && !shot.has("c.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("b") && !shot.has("a") && !shot.has("x.txt"), "{shot:?}");
    screen.draw(vec![egui::Event::Text("zz".into())], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("No matching files"));
    let erase = press(egui::Key::Backspace);
    screen.draw(vec![erase.clone(); 5], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("c.txt") && shot.has("a") && !shot.has("y.txt"), "{shot:?}");
}

#[test]
fn a_chain_of_lone_folders_is_one_row_whose_leading_folder_has_its_own_menu() {
    let (screen, mut app) = window("merged", &[("src/utils/a.rs", ""), ("b.txt", "")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let row = shot.find("src/utils").rect;
    assert!(!ui::testing::is_subtle(shot.find("src/utils").color), "src is not subtle");
    for (x, copied) in [(row.left() + 2.0, "src"), (row.right() - 2.0, "src/utils")] {
        let at = egui::pos2(x, row.center().y);
        screen.draw(ui::testing::right_click(at), |ui| app.draw(ui));
        let menu = screen.draw(Vec::new(), |ui| app.draw(ui));
        let output = screen.output(menu.click("Copy Relative Path"), |ui| app.draw(ui));
        let copy =
            egui::OutputCommand::CopyText(copied.replace('/', std::path::MAIN_SEPARATOR_STR));
        assert!(output.commands.contains(&copy), "{copied}: {:?}", output.commands);
        screen.draw(Vec::new(), |ui| app.draw(ui));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn reveal_in_finder_shows_the_row_or_every_selected_row_by_its_full_path() {
    let (screen, mut app) = window("reveal", &[("a.py", ""), ("b.py", ""), ("c.py", "")]);
    let revealed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = revealed.clone();
    app.shared.platform.reveal = Box::new(move |paths| sink.lock().unwrap().push(paths.to_vec()));
    picked(&screen, &mut app, "b.py", "Reveal in Finder");
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    clicked_with(&screen, &mut app, "c.py", Modifiers::SHIFT);
    picked(&screen, &mut app, "c.py", "Reveal in Finder");
    let full = |names: &[&str]| names.iter().map(|n| app.root().join(n)).collect::<Vec<_>>();
    assert_eq!(*revealed.lock().unwrap(), [full(&["b.py"]), full(&["a.py", "b.py", "c.py"])]);
}

#[test]
fn new_files_and_folders_are_created_from_a_menu_and_the_palette_and_a_name_in_use_is_refused() {
    let (screen, mut app) = window("create", &[("src/a.py", ""), ("b.py", "")]);
    let shot = picked(&screen, &mut app, "src", "New File…");
    assert!(shot.has("Parent") && shot.has("src/"), "{shot:?}");
    assert!(shot.has("Create File") && !shot.starts("editor-test-create"), "{shot:?}");
    entered(&screen, &mut app, "c.py");
    assert!(app.root().join("src/c.py").is_file() && has_tab(&app, "src/c.py"));
    let palette = ui::testing::key(egui::Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![palette], vec![egui::Event::Text("New Folder".into())]]);
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    assert!(shot.has("Create Folder") && shot.starts("editor-test-create"), "{shot:?}");
    entered(&screen, &mut app, "lib");
    assert!(app.root().join("src/lib").is_dir());
    draw_until(&screen, &mut app, |shot| shot.has("lib"));
    picked(&screen, &mut app, "lib", "New File…");
    let shot = entered(&screen, &mut app, "../b.py");
    assert!(shot.has("Enter a single name without /"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    picked(&screen, &mut app, "b.py", "New File…");
    let shot = entered(&screen, &mut app, "b.py");
    assert!(shot.has("Could not create") && shot.has("File `b.py` already exists"), "{shot:?}");
    assert!(shot.has("Create File"), "the modal stays open");
}

#[test]
fn typing_after_new_file_writes_into_the_new_file() {
    let (screen, mut app) = window("new-file-keys", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "c.py");
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("c.py")).is_some());
    frames(&screen, &mut app, vec![vec![egui::Event::Text("x".into())]]);
    until(&screen, &mut app, |app| doc_text(app, "c.py") == "x");
}

#[test]
fn renaming_an_open_dirty_file_moves_its_tab_and_reopens_it_in_its_server() {
    let (screen, mut app, log) = served("x = 1\n", "listen", "{}");
    app.text("a.py").splice(0..0, "y");
    picked(&screen, &mut app, "a.py", "Rename…");
    entered(&screen, &mut app, "b");
    draw_until(&screen, &mut app, |shot| shot.has("b.py") && !shot.has("a.py"));
    assert!(app.root().join("b.py").is_file() && app.tabs.doc(&app.at("b.py")).unwrap().dirty());
    let opened = sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    assert!(opened["params"]["textDocument"]["uri"].as_str().unwrap().ends_with("/b.py"));
    assert_eq!(opened["params"]["textDocument"]["text"], "yx = 1\n");
    let closed = logged(&log, "textDocument/didClose");
    assert!(closed[0]["params"]["textDocument"]["uri"].as_str().unwrap().ends_with("/a.py"));
}

#[test]
fn renaming_an_open_file_to_another_extension_colors_it_by_its_new_kind() {
    let text = "def f():\n    pass\n";
    let (screen, mut app) = opened_in("rekind", &[("a.txt", text)], "a.txt");
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().kind(), None);
    picked(&screen, &mut app, "a.txt", "Rename…");
    keyed(&screen, &mut app, &[egui::Key::A], Modifiers::COMMAND);
    entered(&screen, &mut app, "a.py");
    draw_until(&screen, &mut app, |shot| shot.has("a.py") && !shot.has("a.txt"));
    let doc = app.window.tabs.doc_mut(&app.at("a.py")).unwrap();
    assert_eq!(doc.kind(), Some(Kind::Python));
    let runs = colors(doc.syntax_mut(), text);
    assert!(runs.contains(&("def", lex::Token::Keyword)), "{runs:?}");
}

#[test]
fn renaming_an_open_file_to_a_kind_with_a_view_opens_each_tab_of_it_in_that_view() {
    let (screen, mut app) = opened_in("rekind-tabs", &[("a.txt", "x = 1\n")], "a.txt");
    app.another_tab("a.txt");
    picked(&screen, &mut app, "a.txt", "Rename…");
    keyed(&screen, &mut app, &[egui::Key::A], Modifiers::COMMAND);
    entered(&screen, &mut app, "a.py");
    draw_until(&screen, &mut app, |shot| shot.has("a.py") && !shot.has("a.txt"));
    let views: Vec<_> = app.tabs.iter().map(|tab| tab.preview.map(|v| v.command)).collect();
    assert_eq!(views, [Some(crate::window::Command::ShowNotebook); 2]);
}

#[test]
fn delete_confirms_that_unsaved_changes_are_lost_and_moves_the_file_to_the_trash() {
    let (screen, mut app) = opened_in("delete", &[("a.py", "x\n"), ("b.py", "")], "a.py");
    app.text("a.py").splice(0..0, "y");
    let shot = picked(&screen, &mut app, "a.py", "Delete");
    let detail = "Moves `a.py` to the Trash. The changes that you have not saved are lost.";
    assert!(shot.has("Delete a.py?") && shot.texts().join(" ").contains(detail), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Delete")]);
    draw_until(&screen, &mut app, |shot| !shot.has("a.py"));
    assert!(app.tabs.doc(&app.at("a.py")).is_none() && !app.root().join("a.py").exists());
}

#[test]
fn a_shift_click_selects_the_rows_between_and_their_menu_deletes_them_to_the_trash() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", ""), ("d.py", "")];
    let (screen, mut app) = window("select", &files);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    let shot = clicked_with(&screen, &mut app, "c.py", Modifiers::SHIFT);
    assert!(has_tab(&app, "a.py") && !has_tab(&app, "c.py"), "shift opens none");
    let selected = ground(&shot, "a.py");
    assert!(selected.is_some(), "{:?}", shot.rects().collect::<Vec<_>>());
    assert_eq!((ground(&shot, "b.py"), ground(&shot, "c.py")), (selected, selected));
    assert_eq!(ground(&shot, "d.py"), None);
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("b.py"))]);
    assert!(menu.has("Delete selected") && !menu.has("Delete"), "{menu:?}");
    let muted = menu.find("Copy Relative Path").color;
    assert_ne!(menu.find("New File…").color, muted);
    assert!(["Rename…", "Copy Path"].iter().all(|a| menu.find(a).color == muted), "{menu:?}");
    let shot = frames(&screen, &mut app, vec![menu.click("Delete selected")]);
    assert!(shot.has("Delete 3 items?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Delete")]);
    draw_until(&screen, &mut app, |shot| shot.has("Moved 3 items to the Trash"));
    assert!(["a.py", "b.py", "c.py"].iter().all(|p| !app.root().join(p).exists()));
    assert!(app.root().join("d.py").exists() && app.tabs.doc(&app.at("a.py")).is_none());
}

#[test]
fn a_shift_click_above_the_anchor_selects_the_rows_between_too() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", ""), ("d.py", "")];
    let (screen, mut app) = window("select-up", &files);
    clicked_with(&screen, &mut app, "d.py", Modifiers::NONE);
    let shot = clicked_with(&screen, &mut app, "b.py", Modifiers::SHIFT);
    let selected = ground(&shot, "d.py");
    assert!(selected.is_some(), "{:?}", shot.rects().collect::<Vec<_>>());
    assert_eq!((ground(&shot, "b.py"), ground(&shot, "c.py")), (selected, selected));
    assert_eq!(ground(&shot, "a.py"), None);
}

/// Presses each of `keys` with Shift down in its own frame.
fn shifted(screen: &Screen, app: &mut Root, keys: &[egui::Key]) -> Screenshot {
    keyed(screen, app, keys, Modifiers::SHIFT)
}

#[test]
fn up_and_down_move_the_selection_a_row_and_open_nothing() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", "")];
    let (screen, mut app) = window("select-step", &files);
    let shot = clicked_with(&screen, &mut app, "b.py", Modifiers::NONE);
    let selected = ground(&shot, "b.py");
    let shot = keyed(&screen, &mut app, &[egui::Key::ArrowDown], Modifiers::NONE);
    assert_eq!(ground(&shot, "c.py"), selected);
    assert_ne!(ground(&shot, "b.py"), selected, "the open file keeps its own ground");
    let up = egui::Key::ArrowUp;
    let shot = keyed(&screen, &mut app, &[up, up], Modifiers::NONE);
    assert_eq!(ground(&shot, "a.py"), selected);
    assert!(["b.py", "c.py"].iter().all(|r| ground(&shot, r) != selected), "{shot:?}");
    assert!(!has_tab(&app, "a.py") && !has_tab(&app, "c.py"));
}

#[test]
fn space_shows_the_row_selected_in_the_transient_tab_and_keeps_the_keys_in_the_tree() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", "")];
    let (screen, mut app) = window("select-space", &files);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    let (down, space) = (egui::Key::ArrowDown, egui::Key::Space);
    keyed(&screen, &mut app, &[down, space], Modifiers::NONE);
    assert!(has_tab(&app, "b.py"));
    assert!(!has_tab(&app, "a.py"), "b.py takes the transient tab of a.py");
    keyed(&screen, &mut app, &[down, space], Modifiers::NONE);
    assert!(has_tab(&app, "c.py"));
    assert!(!has_tab(&app, "b.py"), "the tree kept the keys");
}

#[test]
fn enter_opens_the_row_selected_pinned_and_moves_the_focus_to_its_text() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", "")];
    let (screen, mut app) = window("select-enter", &files);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    keyed(&screen, &mut app, &[egui::Key::ArrowDown, egui::Key::Enter], Modifiers::NONE);
    assert!(has_tab(&app, "b.py"));
    let code = code_text(&app, &app.at("b.py"));
    // The file loads off the frame, and its text takes the focus on the frame that first draws it.
    until(&screen, &mut app, |_| screen.ctx.memory(|m| m.has_focus(code)));
    clicked_with(&screen, &mut app, "c.py", Modifiers::NONE);
    assert!(has_tab(&app, "b.py"), "the next file opened does not replace it");
}

#[test]
fn command_shift_e_selects_the_file_shown_in_the_tree_and_escape_gives_the_keys_back_to_it() {
    let files = [("src/lib/x.py", ""), ("a.py", "")];
    let (screen, mut app) = opened_in("focus-tree", &files, "src/lib/x.py");
    let code = code_text(&app, &app.at("src/lib/x.py"));
    for folder in ["src/lib", "src"] {
        let folder = app.at(folder);
        app.extensions.tree.fold(&folder);
    }
    screen.ctx.memory_mut(|m| m.request_focus(code));
    let shot = frames(&screen, &mut app, vec![]);
    assert_eq!(shot.count("x.py"), 1, "only its tab shows it");
    let unselected = ground(&shot, "a.py");
    let focus = ui::testing::key(egui::Key::E, Modifiers::COMMAND | Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![focus]]);
    assert_eq!(shot.count("x.py"), 2, "its row shows");
    assert!(!screen.ctx.memory(|m| m.has_focus(code)));
    // The row under the file's row is selected next, so the file's row was the one selected.
    let shot = keyed(&screen, &mut app, &[egui::Key::ArrowDown], Modifiers::NONE);
    let selected = ground(&shot, "a.py");
    assert_ne!(selected, unselected, "the tree has the keys");
    let shot = keyed(&screen, &mut app, &[egui::Key::Escape], Modifiers::NONE);
    assert!(screen.ctx.memory(|m| m.has_focus(code)), "the text has the keys again");
    assert_eq!(ground(&shot, "a.py"), unselected);
}

#[test]
fn left_closes_a_folder_or_selects_its_parent_and_right_opens_it_or_selects_its_first_row() {
    let files = [("src/x.py", ""), ("src/y.py", ""), ("top.py", "")];
    let (screen, mut app) = window("select-in-out", &files);
    let shot = clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    assert!(shot.has("x.py"), "a click opens the folder");
    let selected = ground(&shot, "src");
    let (left, right) = (egui::Key::ArrowLeft, egui::Key::ArrowRight);
    let shot = keyed(&screen, &mut app, &[left], Modifiers::NONE);
    assert!(!shot.has("x.py") && ground(&shot, "src") == selected, "{shot:?}");
    let shot = keyed(&screen, &mut app, &[right], Modifiers::NONE);
    assert!(shot.has("x.py") && ground(&shot, "x.py") != selected, "{shot:?}");
    let shot = keyed(&screen, &mut app, &[right], Modifiers::NONE);
    assert_eq!(ground(&shot, "x.py"), selected);
    let shot = keyed(&screen, &mut app, &[egui::Key::ArrowDown, left], Modifiers::NONE);
    assert!(shot.has("y.py") && ground(&shot, "src") == selected, "{shot:?}");
    assert_ne!(ground(&shot, "y.py"), selected);
}

#[test]
fn shift_and_the_arrows_extend_the_selection_from_the_row_clicked_and_take_it_back() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", ""), ("d.py", "")];
    let (screen, mut app) = window("select-keys", &files);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    // The click reads the file on another thread, and its text must be there while the keys go.
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("a.py")).is_some());
    let down = egui::Key::ArrowDown;
    let shot = shifted(&screen, &mut app, &[down, down]);
    let selected = ground(&shot, "a.py");
    assert!(selected.is_some(), "{:?}", shot.rects().collect::<Vec<_>>());
    assert_eq!((ground(&shot, "b.py"), ground(&shot, "c.py")), (selected, selected));
    assert_eq!(ground(&shot, "d.py"), None);
    let shot = shifted(&screen, &mut app, &[egui::Key::ArrowUp]);
    assert_eq!((ground(&shot, "a.py"), ground(&shot, "b.py")), (selected, selected));
    assert_eq!(ground(&shot, "c.py"), None);
    assert!(
        app.tabs.doc(&app.at("a.py")).is_some_and(|doc| !doc.dirty()),
        "the text is not edited"
    );
}

#[test]
fn command_a_and_the_edit_menus_select_all_select_every_row_shown_while_the_tree_has_the_keys() {
    use crate::window::STANDARD;
    use crate::window::bar;
    let files = [("a.py", ""), ("b.py", ""), ("src/x.py", "")];
    let (screen, mut app) = window("select-all", &files);
    let shot = clicked_with(&screen, &mut app, "b.py", Modifiers::NONE);
    let (selected, unselected) = (ground(&shot, "b.py"), ground(&shot, "a.py"));
    let shot = keyed(&screen, &mut app, &[egui::Key::A], Modifiers::COMMAND);
    assert_eq!((ground(&shot, "a.py"), ground(&shot, "src")), (selected, selected));
    assert!(!shot.has("x.py"), "{shot:?}");
    let shot = keyed(&screen, &mut app, &[egui::Key::ArrowUp], Modifiers::NONE);
    assert_eq!((ground(&shot, "src"), ground(&shot, "a.py")), (unselected, selected));
    assert_ne!(ground(&shot, "b.py"), selected);
    bar::standard(&screen.ctx, STANDARD.iter().position(|s| s.1 == "Select All").unwrap());
    let shot = frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
    assert_eq!((ground(&shot, "src"), ground(&shot, "b.py")), (selected, selected));
    let shot = shifted(&screen, &mut app, &[egui::Key::ArrowUp]);
    assert_eq!((ground(&shot, "src"), ground(&shot, "a.py")), (selected, selected));
    assert_ne!(ground(&shot, "b.py"), selected);
}

#[test]
fn shift_and_up_extends_the_selection_above_the_row_clicked_and_stops_at_the_top() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", "")];
    let (screen, mut app) = window("select-keys-up", &files);
    let shot = clicked_with(&screen, &mut app, "c.py", Modifiers::NONE);
    let unselected = ground(&shot, "a.py");
    let up = egui::Key::ArrowUp;
    let shot = shifted(&screen, &mut app, &[up, up]);
    let selected = ground(&shot, "c.py");
    assert_eq!((ground(&shot, "a.py"), ground(&shot, "b.py")), (selected, selected));
    let shot = shifted(&screen, &mut app, &[up, up, up, egui::Key::ArrowDown]);
    assert_eq!((ground(&shot, "b.py"), ground(&shot, "c.py")), (selected, selected));
    assert_eq!(ground(&shot, "a.py"), unselected);
}

#[test]
fn a_press_outside_the_tree_and_a_right_click_outside_the_selection_leave_it() {
    let files = [("a.txt", "a\n"), ("b.txt", ""), ("c.txt", ""), ("src/lib/d.txt", "")];
    let (screen, mut app) = window("unselect", &files);
    clicked_with(&screen, &mut app, "a.txt", Modifiers::NONE);
    let shot = clicked_with(&screen, &mut app, "c.txt", Modifiers::SHIFT);
    assert!(ground(&shot, "b.txt").is_some());
    // The menu over the selection is a layer over the window, which a press on keeps the selection though it is
    // outside the tree, as the end of a menu opened at the sidebar's edge is.
    let edge = egui::pos2(230.0, shot.at("b.txt").y);
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(edge)]);
    let over = |w: &egui::WidgetRect| w.layer_id.order != egui::Order::Background;
    let item =
        screen.clickable().into_iter().filter(over).find(|w| w.rect.contains(menu.at("Rename…")));
    let item = item.expect("the item senses clicks").rect;
    assert!(item.right() > 260.0, "{item:?}");
    let shot = frames(
        &screen,
        &mut app,
        vec![ui::testing::click(item.right_center() - egui::vec2(4.0, 0.0))],
    );
    assert!(ground(&shot, "b.txt").is_some(), "the muted item keeps it");
    let page = egui::pos2(900.0, 500.0);
    let shot =
        frames(&screen, &mut app, vec![ui::testing::click(page), vec![egui::Event::PointerGone]]);
    assert_eq!(ground(&shot, "b.txt"), None);
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("b.txt"))]);
    assert!(menu.has("Delete") && !menu.has("Delete selected"), "{menu:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    clicked_with(&screen, &mut app, "a.txt", Modifiers::NONE);
    clicked_with(&screen, &mut app, "b.txt", Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("c.txt"))]);
    assert!(shot.has("Delete") && !shot.has("Delete selected"), "{shot:?}");
    let shot =
        frames(&screen, &mut app, vec![vec![press(egui::Key::Escape), egui::Event::PointerGone]]);
    assert!(ground(&shot, "c.txt").is_some() && ground(&shot, "b.txt").is_none());
    // A right click on the leading folder of a merged row selects that folder, which highlights the row.
    let row = shot.find("src/lib").rect;
    let leading = egui::pos2(row.left() + 2.0, row.center().y);
    frames(&screen, &mut app, vec![ui::testing::right_click(leading)]);
    let shot =
        frames(&screen, &mut app, vec![vec![press(egui::Key::Escape), egui::Event::PointerGone]]);
    assert!(ground(&shot, "src/lib").is_some() && ground(&shot, "c.txt").is_none());
}

#[test]
fn cmd_click_toggles_a_row_and_cmd_backspace_asks_to_delete_the_selection_until_escape_clears_it() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", ""), ("d.py", "")];
    let (screen, mut app) = window("toggle", &files);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    clicked_with(&screen, &mut app, "c.py", Modifiers::COMMAND);
    clicked_with(&screen, &mut app, "d.py", Modifiers::COMMAND);
    let shot = clicked_with(&screen, &mut app, "c.py", Modifiers::COMMAND);
    assert!(!has_tab(&app, "c.py") && !has_tab(&app, "d.py"), "⌘ opens none");
    let selected = [("a.py", true), ("b.py", false), ("c.py", false), ("d.py", true)];
    for (row, on) in selected {
        assert_eq!(ground(&shot, row).is_some(), on, "{row}");
    }
    let delete = ui::testing::key(egui::Key::Backspace, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![delete.clone()]]);
    assert!(shot.has("Delete 2 items?"), "{shot:?}");
    // Escape closes the modal first, then clears the selection, after which ⌘⌫ asks nothing.
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    assert!(!shot.has("Delete 2 items?") && ground(&shot, "d.py").is_none(), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![delete]]);
    assert!(!shot.texts().iter().any(|w| w.starts_with("Delete")), "{shot:?}");
    assert!(files.iter().all(|(p, _)| app.root().join(p).exists()));
}

/// Drags the row reading `from` onto the row reading `to`, and gives the output of the frame over `to`.
fn dragged(screen: &Screen, app: &mut Root, from: &str, to: &str) -> egui::PlatformOutput {
    let to = screen.draw(Vec::new(), |ui| app.draw(ui)).at(to);
    dragged_to(screen, app, from, to)
}

/// Drags the row reading `from` to the point `to`, and gives the output of the frame over `to`.
fn dragged_to(screen: &Screen, app: &mut Root, from: &str, to: egui::Pos2) -> egui::PlatformOutput {
    let from = screen.draw(Vec::new(), |ui| app.draw(ui)).at(from);
    frames(screen, app, ui::testing::drag_frames(from, to));
    let over = screen.output(Vec::new(), |ui| app.draw(ui));
    frames(screen, app, vec![vec![ui::testing::button(to, false)]]);
    over
}

#[test]
fn a_file_dragged_onto_a_folder_moves_with_its_tab_and_a_folder_never_moves_into_itself() {
    let (screen, mut app) =
        opened_in("drag", &[("a.py", ""), ("src/b.py", ""), ("src/lib/c.py", "")], "a.py");
    dragged(&screen, &mut app, "a.py", "src");
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("src/a.py")).is_some());
    assert!(app.root().join("src/a.py").is_file() && !app.root().join("a.py").exists());
    let src = screen.draw(Vec::new(), |ui| app.draw(ui)).click("src");
    frames(&screen, &mut app, vec![src]);
    let over = dragged(&screen, &mut app, "src", "lib");
    assert_eq!(over.cursor_icon, egui::CursorIcon::NoDrop);
    draw_until(&screen, &mut app, |shot| shot.has("lib"));
    assert!(app.root().join("src/lib/c.py").is_file() && !app.root().join("src/lib/src").exists());
}

#[test]
fn a_file_dropped_on_the_leading_folder_of_a_merged_row_moves_into_that_folder() {
    let (screen, mut app) =
        window("drag-leading", &[("src/utils/a.rs", ""), ("b.txt", ""), ("c.txt", "")]);
    let row = screen.draw(Vec::new(), |ui| app.draw(ui)).find("src/utils").rect;
    dragged_to(&screen, &mut app, "c.txt", egui::pos2(row.right() - 2.0, row.center().y));
    until(&screen, &mut app, |app| app.root().join("src/utils/c.txt").is_file());
    dragged_to(&screen, &mut app, "b.txt", egui::pos2(row.left() + 2.0, row.center().y));
    until(&screen, &mut app, |app| app.root().join("src/b.txt").is_file());
    assert!(!app.root().join("src/utils/b.txt").exists());
}

#[test]
fn the_shown_tab_and_the_drop_lines_are_in_the_workspaces_hue_or_else_the_accent() {
    let (screen, mut app) = opened_in("hue-marks", &[("a.py", ""), ("b.py", "")], "a.py");
    let (ctx, b) = (screen.ctx.clone(), app.at("b.py"));
    app.open(&ctx, &b, true);
    let other = folder("hue-marks-other", &[("c.py", "")]);
    app.add_folder(&ctx, &other);
    let header = |f: &std::path::Path| f.file_name().unwrap().to_string_lossy().to_uppercase();
    let (first, last) = (header(app.root()), header(&other));
    draw_until(&screen, &mut app, |shot| shot.has(&last) && shot.has("c.py"));
    let plain = ui::Theme::from_visuals(&ctx.global_style().visuals);
    let teal = plain.tinted(ui::Hue::Teal, ui::Share::Half).mark;
    assert_ne!(teal, plain.accent);
    for color in [plain.accent, teal] {
        if color == teal {
            let palette = ui::testing::key(egui::Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
            frames(&screen, &mut app, vec![vec![palette]]);
            for query in ["Change Workspace Color…", "teal"] {
                frames(&screen, &mut app, vec![vec![egui::Event::Text(query.into())]]);
                frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
            }
        }
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(shot.rects().any(|r| r.fill == color && r.rect.height() == 2.0), "the shown tab");
        let tab = |name: &str| {
            let tabs = shot.texts.iter().filter(|p| p.text == name).map(|p| p.rect.center());
            tabs.min_by(|a, b| a.y.total_cmp(&b.y)).unwrap()
        };
        let drags = [(tab("a.py"), tab("b.py")), (shot.at(&last), shot.at(&first))];
        for (from, to) in drags {
            let over = frames(&screen, &mut app, ui::testing::drag_frames(from, to));
            let lines: Vec<_> = (over.shapes.iter())
                .filter_map(|s| match &s.shape {
                    egui::Shape::LineSegment { stroke, .. } if stroke.width == 2.0 => {
                        Some(stroke.color)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(lines, [color], "the line where a drop from {from:?} lands");
            frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
            frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)]]);
        }
    }
}

#[test]
fn a_folders_header_dragged_onto_another_reorders_the_workspace_and_a_drop_outside_does_nothing() {
    let (screen, mut app) = window("order-a", &[("a.py", "")]);
    let (b, c) = (folder("order-b", &[("b.py", "")]), folder("order-c", &[("c.py", "")]));
    app.add_folder(&screen.ctx, &b);
    app.add_folder(&screen.ctx, &c);
    let a = app.root().to_path_buf();
    let header = |f: &std::path::Path| f.file_name().unwrap().to_string_lossy().to_uppercase();
    // Both walks end before the drags, since a walk that ended later would move the headers below its folder.
    draw_until(&screen, &mut app, |shot| {
        shot.has(&header(&c)) && shot.has("b.py") && shot.has("c.py")
    });
    dragged(&screen, &mut app, &header(&c), &header(&a));
    assert_eq!(app.folders, [c.clone(), a.clone(), b.clone()]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.at(&header(&c)).y < shot.at(&header(&a)).y, "{shot:?}");
    dragged(&screen, &mut app, &header(&c), &header(&b));
    assert_eq!(app.folders, [a.clone(), b.clone(), c.clone()]);
    // A folder dropped outside the window stays in its place, and nothing on disk moves.
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let from = shot.at(&header(&a));
    let outside = egui::pos2(-40.0, from.y);
    frames(&screen, &mut app, ui::testing::drag_frames(from, outside));
    frames(&screen, &mut app, vec![vec![ui::testing::button(outside, false)]]);
    assert_eq!(app.folders, [a.clone(), b, c]);
    assert!(a.join("a.py").is_file());
    assert!(!egui::DragAndDrop::has_any_payload(&screen.ctx));
}

#[test]
fn a_file_written_into_the_folder_appears_by_its_change_and_not_by_a_timer() {
    let (screen, mut app) = window("watch", &[("a.txt", "a\n")]);
    let start = screen.ctx.input(|i| i.time);
    // FSEvents may drop a change in a folder that it has only just begun to watch, so each frame writes the file again.
    // Each frame advances the frame clock by a 60th of a second, so frames this slow give a stalled watcher 12 s.
    within(Duration::from_secs(60), || {
        std::fs::write(app.root().join("b.txt"), "b\n").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        screen.draw(Vec::new(), |ui| app.draw(ui)).has("b.txt")
    });
    assert!(screen.ctx.input(|i| i.time) - start < 2.0, "listed by the 2 s timer");
}

/// Whether the tree of `app` has no change to take and no walk running.
fn tree_settled(app: &mut Root) -> bool {
    let tree = &app.extensions.tree;
    let touched = work::lock(&tree.touched).is_empty();
    let rest = !tree.stirred && !tree.reread_due && tree.folders_to_check.is_empty();
    touched && tree.walk.is_none() && rest
}

/// Stops the watcher of `app`, so that the test passes on each change itself, and paints until the tree settles.
fn unwatched(screen: &Screen, app: &mut Root) {
    app.extensions.tree.watcher = crate::workspace::files::Watcher::default();
    // The watcher's thread may still pass on a change that it saw before it stopped.
    std::thread::sleep(Duration::from_millis(100));
    until(screen, app, tree_settled);
}

#[test]
fn saving_an_open_file_starts_no_walk_and_a_write_in_place_still_reloads_it() {
    let files = [("a.txt", "a\n"), (".gitignore", "*.log\n"), ("src/b.txt", "b\n")];
    let (screen, mut app) = opened_in("save-walk", &files, "a.txt");
    unwatched(&screen, &mut app);
    let walks = app.extensions.tree.walks;
    retype(&mut app.text("a.txt"), "typed\n");
    keyed(&screen, &mut app, &[egui::Key::S], Modifiers::COMMAND);
    until(&screen, &mut app, |app| !app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
    notice(&app, "a.txt");
    until(&screen, &mut app, tree_settled);
    assert_eq!(std::fs::read_to_string(app.root().join("a.txt")).unwrap(), "typed\n");
    std::fs::write(app.root().join("a.txt"), "disk\n").unwrap();
    notice(&app, "a.txt");
    until(&screen, &mut app, |app| doc_text(app, "a.txt") == "disk\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("src") && !shot.has("Changed on disk"), "{shot:?}");
    assert!(!app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
    assert_eq!(app.extensions.tree.walks, walks);
}

#[test]
fn a_file_created_beside_an_open_one_starts_a_walk_that_shows_its_row() {
    let (screen, mut app) = opened_in("create-walk", &[("a.txt", "a\n")], "a.txt");
    unwatched(&screen, &mut app);
    let walks = app.extensions.tree.walks;
    std::fs::write(app.root().join("b.txt"), "b\n").unwrap();
    notice(&app, "b.txt");
    draw_until(&screen, &mut app, |shot| shot.has("b.txt"));
    assert_eq!(app.extensions.tree.walks, walks + 1);
}

#[test]
fn a_gitignore_written_in_place_applies_its_patterns_again() {
    let files = [("a.txt", "a\n"), ("b.log", "b\n"), (".gitignore", "*.tmp\n")];
    let (screen, mut app) = window("gitignore-walk", &files);
    unwatched(&screen, &mut app);
    let log = app.at("b.log");
    assert!(!app.extensions.tree.ignored.contains(log.as_str()));
    std::fs::write(app.root().join(".gitignore"), "*.log\n").unwrap();
    notice(&app, ".gitignore");
    until(&screen, &mut app, |app| app.extensions.tree.ignored.contains(log.as_str()));
}

#[test]
fn an_exclude_file_written_in_place_applies_its_patterns_again() {
    let files = [("a.txt", "a\n"), ("b.log", "b\n"), (".git/info/exclude", "*.tmp\n")];
    let (screen, mut app) = window("exclude-walk", &files);
    unwatched(&screen, &mut app);
    let (log, info) = (app.at("b.log"), app.at(".git/info"));
    assert!(!app.extensions.tree.ignored.contains(log.as_str()));
    assert!(work::lock(&app.extensions.tree.watched).contains(info.as_str()));
    std::fs::write(app.root().join(".git/info/exclude"), "*.log\n").unwrap();
    notice(&app, ".git/info/exclude");
    until(&screen, &mut app, |app| app.extensions.tree.ignored.contains(log.as_str()));
}

#[test]
fn an_exclude_file_outside_the_workspace_applies_its_patterns_again_once_written() {
    let files = [(".git/info/exclude", "*.tmp\n"), ("in/a.txt", "a\n"), ("in/b.log", "b\n")];
    let root = folder("exclude-outside", &files);
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, root.join("in"));
    until(&screen, &mut app, |app| app.extensions.tree.walked.is_some());
    unwatched(&screen, &mut app);
    let log = app.at("b.log");
    assert!(!app.extensions.tree.ignored.contains(log.as_str()));
    std::fs::write(root.join(".git/info/exclude"), "*.log\n").unwrap();
    until(&screen, &mut app, |app| app.extensions.tree.ignored.contains(log.as_str()));
}

#[test]
fn a_dirty_file_changed_on_disk_says_so_and_reloads_once_confirmed() {
    let (screen, mut app) = opened_in("changed", &[("a.txt", "a\n")], "a.txt");
    retype(&mut app.text("a.txt"), "typed\n");
    // A write truncates the file first, so a read may find it empty before its text arrives.
    std::fs::write(app.root().join("a.txt"), "").unwrap();
    notice(&app, "a.txt");
    draw_until(&screen, &mut app, |shot| shot.has("Keep Typed Text"));
    std::fs::write(app.root().join("a.txt"), "disk\n").unwrap();
    notice(&app, "a.txt");
    until(&screen, &mut app, |app| {
        app.tabs.doc(&app.at("a.txt")).unwrap().disk_text() == Some("disk\n")
    });
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "typed\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let shot = frames(&screen, &mut app, vec![shot.click("Reload…")]);
    assert!(shot.has("Reload from disk?"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Reload")]);
    let doc = app.tabs.doc(&app.at("a.txt")).unwrap();
    assert!(doc.text() == "disk\n" && !doc.dirty() && doc.disk_text().is_none());
    assert!(!shot.has("Keep Typed Text"), "{shot:?}");
}

#[test]
fn a_dirty_file_changed_on_disk_keeps_the_typed_text_from_its_toast() {
    let (screen, mut app) = opened_in("kept", &[("a.txt", "a\n")], "a.txt");
    retype(&mut app.text("a.txt"), "typed\n");
    std::fs::write(app.root().join("a.txt"), "disk\n").unwrap();
    notice(&app, "a.txt");
    draw_until(&screen, &mut app, |shot| shot.has("Keep Typed Text"));
    click_on(&screen, &mut app, "Keep Typed Text");
    let shot = frames(&screen, &mut app, Vec::new());
    let doc = app.tabs.doc(&app.at("a.txt")).unwrap();
    assert!(doc.text() == "typed\n" && doc.dirty() && doc.disk_text().is_none());
    assert!(!shot.has("Keep Typed Text"), "{shot:?}");
}

#[test]
fn a_clean_file_changed_on_disk_reloads_silently() {
    let (screen, mut app) = opened_in("reloaded", &[("a.txt", "a\n")], "a.txt");
    std::fs::write(app.root().join("a.txt"), "disk\n").unwrap();
    notice(&app, "a.txt");
    soon(|| {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(!shot.has("Keep Typed Text"), "{shot:?}");
        app.tabs.doc(&app.at("a.txt")).unwrap().text() == "disk\n"
    });
    assert!(!app.tabs.doc(&app.at("a.txt")).unwrap().dirty());
}

/// Appends `text` to the file `path`.
fn append(path: &std::path::Path, text: &str) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    std::io::Write::write_all(&mut file, text.as_bytes()).unwrap();
}

#[test]
fn a_file_outside_every_folder_reloads_when_a_command_appends_to_it() {
    let (screen, mut app) = window("outside-append", &[("a.txt", "a\n")]);
    let file = folder("outside-append-out", &[("out.txt", "one\n")]).join("out.txt");
    let out = FilePath::from(&*file);
    opened(&screen, &mut app, &out);
    until(&screen, &mut app, tree_settled);
    append(&file, "two\n");
    within(Duration::from_secs(10), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        doc_text(&app, &out) == "one\ntwo\n"
    });
}

#[test]
fn a_file_outside_every_folder_reloads_each_time_a_rename_replaces_it() {
    let (screen, mut app) = window("outside-rename", &[("a.txt", "a\n")]);
    let outside = folder("outside-rename-out", &[("out.txt", "one\n")]);
    let (file, out) = (outside.join("out.txt"), FilePath::from(&*outside.join("out.txt")));
    opened(&screen, &mut app, &out);
    until(&screen, &mut app, tree_settled);
    for text in ["two\n", "three\n"] {
        std::fs::write(outside.join("new.txt"), text).unwrap();
        std::fs::rename(outside.join("new.txt"), &file).unwrap();
        within(Duration::from_secs(10), || {
            screen.draw(Vec::new(), |ui| app.draw(ui));
            doc_text(&app, &out) == text
        });
    }
}

#[test]
fn a_file_in_a_shut_ignored_folder_reloads_when_a_command_appends_to_it() {
    let files = [("a.txt", "a\n"), (".gitignore", "tmp/\n"), ("tmp/out.txt", "one\n")];
    let (screen, mut app) = opened_in("ignored-append", &files, "tmp/out.txt");
    let tmp = app.at("tmp");
    until(&screen, &mut app, |app| app.extensions.tree.open_ignored.contains(tmp.as_str()));
    app.extensions.tree.fold(&tmp);
    until(&screen, &mut app, |app| !app.extensions.tree.open_ignored.contains(tmp.as_str()));
    until(&screen, &mut app, tree_settled);
    append(&app.root().join("tmp/out.txt"), "two\n");
    within(Duration::from_secs(10), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        doc_text(&app, "tmp/out.txt") == "one\ntwo\n"
    });
}

#[test]
fn only_the_latest_shown_files_outside_the_watched_folders_are_watched_one_by_one() {
    let (screen, mut app) = window("outside-latest", &[("a.txt", "a\n")]);
    let names: Vec<String> = (0..WATCHED_FILES + 2).map(|n| format!("{n}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "x\n")).collect();
    let outside = folder("outside-latest-out", &files);
    let paths: Vec<String> =
        names.iter().map(|name| FilePath::from(&*outside.join(name)).to_string()).collect();
    for path in &paths {
        opened(&screen, &mut app, path);
    }
    opened(&screen, &mut app, "a.txt");
    until(&screen, &mut app, tree_settled);
    let mut watched = app.extensions.tree.file_watcher.paths().to_vec();
    // The temporary folder may be in a repository, whose exclude file is watched too.
    watched.retain(|path| !path.ends_with("/info/exclude"));
    let latest: Vec<String> = paths.iter().rev().take(WATCHED_FILES).cloned().collect();
    assert_eq!(watched, latest);
}

#[test]
fn a_reload_to_the_text_already_open_makes_no_step_of_the_history() {
    let root = folder("reload-same", &[("a.txt", "a\n")]);
    let mut doc = Doc::read(&root, "a.txt").unwrap();
    let mut view = crate::document::TextView::default();
    let mut doc = crate::document::Text::new(&mut doc, &mut view);
    doc.splice(0..0, "b");
    let version = doc.version();
    doc.reload("ba\n".to_string());
    assert!(doc.version() == version && !doc.dirty());
    doc.undo(false);
    assert_eq!(doc.text().to_string(), "a\n");
}

#[test]
fn a_file_in_the_tree_without_a_deciding_name_is_tagged_by_its_shebang_without_being_opened() {
    let files =
        [("run", "#!/bin/sh\necho hi\n"), ("tool", "#!/usr/bin/env python3\n"), ("notes", "a\n")];
    let (screen, mut app) = window("tree_shebang", &files);
    draw_until(&screen, &mut app, |shot| shot.has("sh") && shot.has("py"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.texts.iter().filter(|p| p.text == "sh" || p.text == "py").count(), 2);
    assert!(!has_tab(&app, "run") && !has_tab(&app, "tool"));
}

#[test]
fn a_file_with_a_shared_extension_is_tagged_in_the_tree_by_its_start_without_being_opened() {
    let files = [
        ("store.h", "// Store.\n#import <Foundation/Foundation.h>\n"),
        ("vector.h", "#pragma once\n#include <vector>\n"),
        ("plain.h", "int add(int a, int b);\n"),
        ("family.pl", ":- module(family, [parent/2]).\nparent(tom, bob).\n"),
    ];
    let (screen, mut app) = window("tree_shared", &files);
    draw_until(&screen, &mut app, |shot| shot.has("m") && shot.has("c++") && shot.has("?\u{2013}"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let tags = |tag: &str| shot.texts.iter().filter(|p| p.text == tag).count();
    assert_eq!([tags("m"), tags("c++"), tags("c"), tags("?\u{2013}")], [1, 1, 1, 1]);
}

#[test]
fn a_copy_takes_the_name_itself_then_copy_and_a_count_before_the_extension() {
    use crate::features::files::explorer::copy_name;
    let taken = ["a.py", "a copy.py", ".env", "src"];
    let free = |n: &str| !taken.contains(&n);
    assert_eq!(copy_name("b.py", free), "b.py");
    assert_eq!(copy_name("a.py", free), "a copy 2.py");
    assert_eq!(copy_name(".env", free), ".env copy");
    assert_eq!(copy_name("src", free), "src copy");
    assert_eq!(copy_name("a.tar.gz", |n| n != "a.tar.gz"), "a.tar copy.gz");
}

/// Paints until no move, copy or deletion of the tree is running.
fn ops_done(screen: &Screen, app: &mut Root) {
    until(screen, app, |app| app.extensions.explorer.running_ops() == 0);
}

#[test]
fn a_rows_menu_leads_copy_and_paste_with_glyphs_and_its_other_actions_with_none() {
    let (screen, mut app) = window("glyphs", &[("a.py", "")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("a.py"))]);
    assert_eq!(menu.count(ui::icon::COPY), 1, "{menu:?}");
    assert_eq!(menu.count(ui::icon::CLIPBOARD), 1, "{menu:?}");
    let (cut, copy) = (menu.find("Cut").rect.left(), menu.find("Copy").rect.left());
    assert!((cut - copy).abs() < 1.0, "names lined up");
}

#[test]
fn a_copy_from_a_rows_menu_says_what_it_copied() {
    let (screen, mut app) = window("copy-toast", &[("src/a.py", "")]);
    let tree = frames(&screen, &mut app, vec![]);
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(tree.at("src"))]);
    screen.draw(menu.click_top("Copy"), |ui| app.draw(ui));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Copied `src`"), "{shot:?}");
}

#[test]
fn copy_from_a_rows_menu_pastes_into_a_folder_and_again_beside_the_first_under_a_new_name() {
    let (screen, mut app) = window("copy", &[("a.py", "x\n"), ("src/b.py", "")]);
    let menu = screen.draw(Vec::new(), |ui| app.draw(ui));
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(menu.at("a.py"))]);
    assert_ne!(menu.find("Paste").color, menu.find("Cut").color, "nothing was copied yet");
    let output = screen.output(menu.click_top("Copy"), |ui| app.draw(ui));
    let copy =
        egui::OutputCommand::CopyText(crate::workspace::paths::native(&app.root().join("a.py")));
    assert!(output.commands.contains(&copy), "{:?}", output.commands);
    picked(&screen, &mut app, "src", "Paste");
    ops_done(&screen, &mut app);
    picked(&screen, &mut app, "b.py", "Paste");
    ops_done(&screen, &mut app);
    assert_eq!(std::fs::read_to_string(app.root().join("src/a copy.py")).unwrap(), "x\n");
    assert!(app.root().join("src/a.py").is_file() && app.root().join("a.py").is_file());
    draw_until(&screen, &mut app, |shot| shot.has("a copy.py"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(ground(&shot, "a copy.py").is_some() && ground(&shot, "a.py").is_none());
}

#[test]
fn cmd_x_draws_the_selection_subtle_and_cmd_v_on_a_folder_moves_it_with_its_tab() {
    let (screen, mut app) =
        opened_in("cut", &[("a.py", ""), ("b.py", ""), ("src/c.py", "")], "a.py");
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    clicked_with(&screen, &mut app, "b.py", Modifiers::SHIFT);
    let cut = ui::testing::key(egui::Key::X, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![cut]]);
    assert!(ui::testing::is_subtle(shot.find("b.py").color), "{shot:?}");
    assert!(!ui::testing::is_subtle(shot.find("src").color), "{shot:?}");
    clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    let paste = ui::testing::key(egui::Key::V, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![paste.clone()]]);
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/a.py").is_file() && app.root().join("src/b.py").is_file());
    assert!(!app.root().join("a.py").exists() && app.tabs.doc(&app.at("src/a.py")).is_some());
    // The listing of `src` from before the paste already shows `c.py`, so the wait is for the rows that moved.
    let (moved, left) =
        ([app.at("src/a.py"), app.at("src/b.py")], [app.at("a.py"), app.at("b.py")]);
    until(&screen, &mut app, |app| {
        let files = app.files().1;
        let rows: Vec<_> =
            files.rows().iter().filter_map(crate::workspace::files::Row::path).collect();
        moved.iter().all(|p| rows.contains(&&p[..])) && !left.iter().any(|p| rows.contains(&&p[..]))
    });
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!ui::testing::is_subtle(shot.find("b.py").color), "{shot:?}");
    // A cut pastes once, so that a second ⌘V finds nothing to paste.
    clicked_with(&screen, &mut app, "c.py", Modifiers::NONE);
    frames(&screen, &mut app, vec![vec![paste]]);
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/a.py").is_file() && !app.root().join("src/a copy.py").exists());
}

#[test]
fn the_platforms_copy_and_paste_events_paste_only_the_text_that_the_tree_copied() {
    let (screen, mut app) = window("paste-event", &[("a.py", ""), ("src/b.py", "")]);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    let output = screen.output(vec![egui::Event::Copy], |ui| app.draw(ui));
    let text = crate::workspace::paths::native(&app.root().join("a.py"));
    assert!(output.commands.contains(&egui::OutputCommand::CopyText(text.clone())));
    clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    // Another app's copy of text takes the files off the clipboard.
    crate::testing::clipboard(&mut app);
    frames(&screen, &mut app, vec![vec![egui::Event::Paste("other text".into())]]);
    ops_done(&screen, &mut app);
    assert!(!app.root().join("src/a.py").exists(), "other text pastes nothing");
    frames(&screen, &mut app, vec![vec![egui::Event::Paste(text)]]);
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/a.py").is_file() && app.root().join("a.py").is_file());
}

#[test]
fn a_copy_in_the_tree_puts_its_files_on_the_clipboard_and_a_cut_puts_only_their_text() {
    let (screen, mut app) = window("copy-files", &[("a.py", ""), ("b.py", "")]);
    let clipboard = crate::testing::clipboard(&mut app);
    clicked_with(&screen, &mut app, "a.py", Modifiers::NONE);
    frames(&screen, &mut app, vec![vec![egui::Event::Copy]]);
    assert_eq!(*clipboard.files.lock().unwrap(), [app.root().join("a.py")]);
    let output = screen.output(vec![egui::Event::Cut], |ui| app.draw(ui));
    let text = crate::workspace::paths::native(&app.root().join("a.py"));
    assert!(output.commands.contains(&egui::OutputCommand::CopyText(text)));
    assert!(clipboard.files.lock().unwrap().is_empty());
}

#[test]
fn a_folder_pasted_onto_itself_is_copied_beside_it_and_never_moves_inside_itself() {
    let (screen, mut app) = window("paste-self", &[("src/lib/a.py", "x\n"), ("src/b.py", "")]);
    picked(&screen, &mut app, "src", "Copy");
    picked(&screen, &mut app, "src", "Paste");
    ops_done(&screen, &mut app);
    assert_eq!(std::fs::read_to_string(app.root().join("src copy/lib/a.py")).unwrap(), "x\n");
    picked(&screen, &mut app, "src", "Cut");
    let src = screen.draw(Vec::new(), |ui| app.draw(ui)).click("src");
    frames(&screen, &mut app, vec![src]);
    picked(&screen, &mut app, "lib", "Paste");
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.has("Could not move") && shot.has("`src` cannot go inside itself"), "{shot:?}");
    assert!(app.root().join("src/lib/a.py").is_file() && !app.root().join("src/lib/src").exists());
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

/// Drags `paths` from another app to `at` with `modifiers` down and drops them, giving a frame where the drag hovered.
fn dropped_at(
    screen: &Screen,
    app: &mut Root,
    paths: &[std::path::PathBuf],
    at: egui::Pos2,
    modifiers: Modifiers,
) -> Screenshot {
    let frame = |events, hovered: bool, dropped: bool, app: &mut Root| {
        let mut input = ui::testing::input_at(screen.size, events);
        let path = |p: &std::path::PathBuf| egui::HoveredFile {
            path: Some(p.clone()),
            ..Default::default()
        };
        input.hovered_files = paths.iter().filter(|_| hovered).map(path).collect();
        let file = |p: &std::path::PathBuf| -> egui::DroppedFileHandle {
            std::sync::Arc::new(Foreign(p.clone()))
        };
        input.dropped_files = paths.iter().filter(|_| dropped).map(file).collect();
        Screenshot::new(ui::testing::draw(&screen.ctx, input, |ui| app.draw(ui)))
    };
    let enter = vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at)];
    frame(enter, true, false, app);
    let hovering = frame(Vec::new(), true, false, app);
    frame(Vec::new(), false, true, app);
    frame(vec![egui::Event::ModifiersChanged(Modifiers::NONE)], false, false, app);
    hovering
}

#[test]
fn a_file_dragged_from_finder_onto_a_folder_moves_into_it_and_is_copied_with_option_down() {
    let (screen, mut app) = window("finder-drop", &[("src/b.py", "")]);
    let outside = folder("finder-drop-out", &[("a.py", "x\n"), ("c.py", "y\n")]);
    let src = screen.draw(Vec::new(), |ui| app.draw(ui)).at("src");
    let hovering = dropped_at(&screen, &mut app, &[outside.join("a.py")], src, Modifiers::NONE);
    assert!(ground(&hovering, "src").is_some(), "{hovering:?}");
    ops_done(&screen, &mut app);
    assert_eq!(std::fs::read_to_string(app.root().join("src/a.py")).unwrap(), "x\n");
    assert!(!outside.join("a.py").exists());
    let src = screen.draw(Vec::new(), |ui| app.draw(ui)).at("src");
    let copies = if cfg!(target_os = "macos") { Modifiers::ALT } else { Modifiers::CTRL };
    dropped_at(&screen, &mut app, &[outside.join("c.py")], src, copies);
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/c.py").is_file() && outside.join("c.py").is_file());
}

#[test]
fn the_space_under_the_rows_down_to_the_status_line_is_the_roots_and_takes_a_drop() {
    let (screen, mut app) = window("finder-root", &[("src/b.py", "")]);
    let outside = folder("finder-root-out", &[("a.py", "")]);
    let low = egui::pos2(100.0, 760.0);
    dropped_at(&screen, &mut app, &[outside.join("a.py")], low, Modifiers::NONE);
    ops_done(&screen, &mut app);
    assert!(app.root().join("a.py").is_file() && !outside.join("a.py").exists());
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(low)]);
    assert!(menu.has("New File…"), "{menu:?}");
}

#[test]
fn a_file_dragged_from_finder_onto_the_editor_opens_where_it_is_and_a_folder_joins_the_workspace() {
    let (screen, mut app) = window("finder-open", &[("b.py", "")]);
    let outside = folder("finder-open-out", &[("a.py", "x = 1\n"), ("lib/c.py", "")]);
    let page = egui::pos2(900.0, 500.0);
    dropped_at(&screen, &mut app, &[outside.join("a.py")], page, Modifiers::NONE);
    let path = FilePath::from(&*outside.join("a.py"));
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some_and(|doc| doc.text() == "x = 1\n"));
    assert!(outside.join("a.py").is_file() && !app.root().join("a.py").exists());
    dropped_at(&screen, &mut app, &[outside.join("lib")], page, Modifiers::NONE);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(app.folders, [app.root().to_path_buf(), outside.join("lib")]);
    assert!(shot.has("LIB") && !shot.has("Could not open"), "{shot:?}");
}

#[test]
fn files_dragged_out_and_moved_by_finder_close_their_clean_tabs_and_keep_unsaved_ones() {
    let files = [("src/a.py", "a\n"), ("src/b.py", "b\n"), ("c.py", "c\n")];
    let (screen, mut app) = window("drag-out", &files);
    ["src/a.py", "src/b.py", "c.py"].iter().for_each(|p| opened(&screen, &mut app, p));
    app.text("src/b.py").splice(0..0, "y");
    let elsewhere = folder("drag-out-elsewhere", &[]);
    crate::testing::rename(app.root().join("src"), elsewhere.join("src"));
    let src = app.root().join("src");
    let (explorer, mut files) = app.files();
    explorer.moved_out(&mut files, &[src]);
    assert!(!has_tab(&app, "src/a.py"), "a clean tab closes");
    assert!(app.tabs.doc(&app.at("src/b.py")).is_some_and(Doc::dirty), "an unsaved tab stays");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    // The tab is drawn after the tree, whose row may stay until the walk ends.
    let tab = shot.texts.iter().rfind(|p| p.text == "b.py").unwrap();
    assert!(ui::testing::is_muted(tab.color), "{shot:?}");
    assert!(has_tab(&app, "c.py"));
    draw_until(&screen, &mut app, |shot| !shot.has("src"));
}

#[test]
fn a_move_of_several_paths_starts_one_walk_and_no_frame_starts_more() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", ""), ("src/d.py", "")];
    let (screen, mut app) = window("move-walks", &files);
    draw_until(&screen, &mut app, |shot| shot.has("c.py"));
    until(&screen, &mut app, |app| app.extensions.tree.walk.is_none());
    let moved = ["a.py", "b.py", "c.py"];
    let into = |p: &str| Some(local(&app.root().join("src").join(p)));
    let moves = moved.map(|p| (local(&app.root().join(p)), into(p))).into();
    let (explorer, files) = app.files();
    explorer.file(&files, Op::Move, moves);
    let before = app.extensions.tree.walks;
    soon(|| {
        let walks = app.extensions.tree.walks;
        screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(
            app.extensions.tree.walks <= walks + 1,
            "{} walks in a frame",
            app.extensions.tree.walks - walks
        );
        app.extensions.explorer.running_ops() == 0 && app.extensions.tree.walks > before
    });
    assert!(moved.iter().all(|p| app.root().join("src").join(p).is_file()));
}

#[test]
fn files_dragged_onto_the_trash_go_there_closing_their_clean_tabs_and_keeping_unsaved_ones() {
    let files = [("src/a.py", "a\n"), ("src/b.py", "b\n"), ("c.py", "c\n")];
    let (screen, mut app) = window("drag-trash", &files);
    ["src/a.py", "src/b.py", "c.py"].iter().for_each(|p| opened(&screen, &mut app, p));
    app.text("src/b.py").splice(0..0, "y");
    let moves = ["src", "c.py"].map(|p| (local(&app.root().join(p)), None)).into();
    let (explorer, files) = app.files();
    explorer.file(&files, Op::TrashDropped, moves);
    ops_done(&screen, &mut app);
    assert!(!app.root().join("src").exists() && !app.root().join("c.py").exists());
    assert!(!has_tab(&app, "src/a.py") && !has_tab(&app, "c.py"));
    assert!(app.tabs.doc(&app.at("src/b.py")).is_some_and(Doc::dirty), "an unsaved tab stays");
    draw_until(&screen, &mut app, |shot| shot.has("Moved 2 items to the Trash"));
}

#[test]
fn the_tab_of_a_file_deleted_on_disk_is_struck_through_until_a_save_writes_it_again() {
    let (screen, mut app) = opened_in("gone", &[("a.py", "x\n"), ("b.py", "")], "a.py");
    app.text("a.py").splice(0..0, "y");
    std::fs::remove_file(app.root().join("a.py")).unwrap();
    notice(&app, "a.py");
    draw_until(&screen, &mut app, |shot| shot.count("a.py") == 1);
    draw_until(&screen, &mut app, |shot| ui::testing::is_muted(shot.find("a.py").color));
    let save = ui::testing::key(egui::Key::S, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![save]]);
    draw_until(&screen, &mut app, |shot| !ui::testing::is_muted(shot.find("a.py").color));
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "yx\n");
}

#[test]
fn files_copied_in_finder_paste_into_the_selected_folder_as_copies() {
    let (screen, mut app) = window("finder-paste", &[("src/b.py", "")]);
    let outside = folder("finder-paste-out", &[("a.py", "x\n")]);
    let copied = outside.join("a.py");
    *crate::testing::clipboard(&mut app).files.lock().unwrap() = vec![copied];
    clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    frames(&screen, &mut app, vec![vec![egui::Event::Paste("a.py".into())]]);
    ops_done(&screen, &mut app);
    frames(&screen, &mut app, vec![vec![egui::Event::Paste("a.py".into())]]);
    ops_done(&screen, &mut app);
    assert_eq!(std::fs::read_to_string(app.root().join("src/a.py")).unwrap(), "x\n");
    assert!(app.root().join("src/a copy.py").is_file() && outside.join("a.py").is_file());
}

#[test]
fn open_adds_a_folder_outside_the_root_under_a_header_of_its_name() {
    let root = folder("own", &[("a.txt", "a\n")]);
    let added = folder("added", &[("src/b.txt", "b\n")]);
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let mut app = app(&screen.ctx, root.clone());
    let picked = added.clone();
    app.shared.platform.pick_path =
        Box::new(move |_, _| crate::testing::answer_with(Some(picked.clone())));
    draw_until(&screen, &mut app, |shot| shot.has("a.txt"));
    let root_header = root.file_name().unwrap().to_string_lossy().to_uppercase();
    draw_until(&screen, &mut app, |shot| shot.has(&root_header));
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    let name = added.file_name().unwrap().to_string_lossy().to_uppercase();
    draw_until(&screen, &mut app, |shot| shot.has(&name) && shot.has("src"));
    clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("b.txt"));
    let path = format!("{}/src/b.txt", FilePath::from(&*added));
    opened(&screen, &mut app, &path);
    assert_eq!(*app.tabs.doc(&path).unwrap().text(), "b\n");
    assert!(
        !app.runs(crate::window::Command::Delete, On::Row(&FilePath::from(&*added))),
        "a header is not deleted"
    );
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let folders = [root, added];
    assert_eq!(app.folders, folders, "a folder already in the workspace is not added again");
}

#[test]
fn opening_a_folder_inside_the_workspace_unfolds_it_instead_of_adding_it() {
    let root = folder("inside", &[("deep/er/c.txt", "c\n"), ("d.txt", "d\n")]);
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let mut app = app(&screen.ctx, root.clone());
    until(&screen, &mut app, |app| app.extensions.tree.walked.is_some());
    app.add_folder(&screen.ctx, &root.join("deep/er"));
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.has("c.txt") && !shot.has("ER"), "the tree unfolds deep/er: {shot:?}");
    assert_eq!(app.folders, [root]);
}

#[test]
fn opening_a_folder_in_a_window_whose_sidebar_is_collapsed_shows_the_sidebar_again() {
    let root = folder("collapsed", &[("a.txt", "a\n")]);
    let added = folder("collapsed-added", &[("b.txt", "b\n")]);
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let mut app = app(&screen.ctx, root);
    draw_until(&screen, &mut app, |shot| shot.has("a.txt"));
    app.run_command(&screen.ctx, crate::window::Command::ToggleSidebar, On::Shown);
    draw_until(&screen, &mut app, |shot| !shot.has("a.txt"));
    app.open_sent(&screen.ctx, &added);
    draw_until(&screen, &mut app, |shot| shot.has("b.txt"));
}

#[test]
fn a_file_sent_to_the_window_opens_in_a_pinned_tab_named_by_its_folder_of_the_workspace() {
    let root = folder("sent", &[("src/a.txt", "a\n")]);
    let added = folder("sent-added", &[("b.txt", "b\n")]);
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let mut app = app(&screen.ctx, root.clone());
    let ctx = screen.ctx.clone();
    app.open_sent(&ctx, &root.join("src/a.txt"));
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("src/a.txt")).is_some());
    draw_until(&screen, &mut app, |shot| shot.count("a.txt") == 2);
    app.open_sent(&ctx, &added);
    let file = added.join("b.txt");
    app.open_sent(&ctx, &file);
    let path = FilePath::from(&*file);
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    assert_eq!(*app.tabs.doc(&path).unwrap().text(), "b\n");
}

#[test]
fn a_window_of_no_folder_lists_nothing_until_open_gives_it_a_first_folder() {
    let added = folder("first", &[("a.txt", "a\n")]);
    let (screen, mut app) = bare(&added);
    let picked = added.clone();
    app.shared.platform.pick_path =
        Box::new(move |_, _| crate::testing::answer_with(Some(picked.clone())));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(app.folders.is_empty() && !shot.has("a.txt"));
    app.run_command(&screen.ctx, crate::window::Command::Open, On::Shown);
    let name = added.file_name().unwrap().to_string_lossy().to_uppercase();
    draw_until(&screen, &mut app, |shot| shot.has(&name) && shot.has("a.txt"));
    assert_eq!(app.folders, [added]);
}

#[test]
fn each_folder_labels_its_files_by_its_name_and_serves_them_from_itself() {
    let first = folder("labels", &[("a.py", "a = 1\n")]);
    let other = folder("labels-other", &[("b.py", "b = 1\n")]);
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let mut app = app(&screen.ctx, first.clone());
    let a = app.at("a.py");
    assert_eq!(app.label(&a), "a.py", "one folder leaves its name out");
    app.add_folder(&screen.ctx, &other);
    let b = FilePath::from(&*other.join("b.py"));
    let other_name = other.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(app.label(&b), format!("{other_name}/b.py"));
    assert_eq!(app.server_id(&a), Some((first, Kind::Python, Kind::Python.servers()[0].name)));
    assert_eq!(
        app.server_id(&b),
        Some((other.clone(), Kind::Python, Kind::Python.servers()[0].name))
    );
    let loose = std::env::temp_dir().join("loose").join("c.py");
    let loose_folder = loose.parent().unwrap().to_path_buf();
    assert_eq!(
        app.server_id(&FilePath::from(&*loose)),
        Some((loose_folder, Kind::Python, Kind::Python.servers()[0].name))
    );
}

#[test]
fn a_click_on_a_folders_header_folds_its_tree_and_opening_a_file_there_unfolds_it() {
    let (screen, mut app) = window("folding", &[("a.txt", "a\n")]);
    let header = app.root().file_name().unwrap().to_string_lossy().to_uppercase();
    draw_until(&screen, &mut app, |shot| shot.has("a.txt"));
    let at = screen.draw(Vec::new(), |ui| app.draw(ui)).at(&header);
    for events in ui::testing::click_frames(at) {
        screen.draw(events, |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| shot.has(&header) && !shot.has("a.txt"));
    opened(&screen, &mut app, "a.txt");
    draw_until(&screen, &mut app, |shot| shot.has(&header) && shot.count("a.txt") == 2);
}

#[test]
fn an_empty_folder_says_that_it_has_no_files_until_a_click_on_its_header_folds_it() {
    let (screen, mut app) = window("bare", &[]);
    let header = app.root().file_name().unwrap().to_string_lossy().to_uppercase();
    draw_until(&screen, &mut app, |shot| shot.has("No files in this folder"));
    let at = screen.draw(Vec::new(), |ui| app.draw(ui)).at(&header);
    for events in ui::testing::click_frames(at) {
        screen.draw(events, |ui| app.draw(ui));
    }
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has(&header) && !shot.has("No files in this folder"), "{shot:?}");
}

#[test]
fn an_empty_folder_added_to_the_workspace_is_watched_and_shows_its_first_file() {
    let (screen, mut app) = window("beside-bare", &[("a.txt", "a\n")]);
    walked(&screen, &mut app);
    let bare = folder("added-bare", &[]);
    app.add_folder(&screen.ctx, &bare);
    walked(&screen, &mut app);
    let path = FilePath::from(&bare);
    assert!(work::lock(&app.extensions.tree.watched).contains(path.as_str()));
    std::fs::write(bare.join("first.txt"), "").unwrap();
    notice(&app, &format!("{path}/first.txt"));
    draw_until(&screen, &mut app, |shot| shot.has("first.txt"));
}

#[test]
fn a_headers_menu_removes_its_folder_and_leaves_its_open_tabs_open() {
    let first = folder("keep", &[("a.txt", "a\n"), ("a.py", "a = 1\n")]);
    let second = folder("drop", &[("b.py", "b = 1\n")]);
    let screen = Screen::new(egui::vec2(1000.0, 600.0));
    let mut app = app(&screen.ctx, first.clone());
    app.add_folder(&screen.ctx, &second);
    let b = FilePath::from(&*second.join("b.py"));
    opened(&screen, &mut app, "a.py");
    opened(&screen, &mut app, &b);
    retype(&mut app.text(&b), "b = 2\n");
    let header = second.file_name().unwrap().to_string_lossy().to_uppercase();
    // A walk that ends after this paint would move the header below where the clicks land.
    let walked = |shot: &Screenshot| shot.has("a.txt") && shot.count("b.py") == 2;
    draw_until(&screen, &mut app, |shot| !shot.has("Listing files…") && walked(shot));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at(&header))]);
    assert!(menu.has("Close Folder…"), "{menu:?}");
    let first_header = first.file_name().unwrap().to_string_lossy().to_uppercase();
    let first_menu =
        frames(&screen, &mut app, vec![ui::testing::right_click(shot.at(&first_header))]);
    assert!(first_menu.has("Close Folder…"));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at(&header))]);
    frames(&screen, &mut app, vec![menu.click("Close Folder…")]);
    draw_until(&screen, &mut app, |shot| !shot.has(&header) && shot.has("a.txt"));
    let server_id = (second.clone(), Kind::Python, Kind::Python.servers()[0].name);
    assert_eq!(
        app.server_id(&b),
        Some(server_id),
        "a file of no project is served from its own folder"
    );
    assert_eq!(app.folders, [first]);
    assert!(
        app.tabs.doc(&b).is_some_and(|doc| doc.text() == "b = 2\n" && doc.dirty()),
        "the tab stays open"
    );
}

#[test]
fn the_palettes_close_folder_asks_which_folder_and_the_last_one_leaves_no_tree() {
    let (screen, mut app) = window("remove-last", &[("a.txt", "a\n")]);
    app.run_command(&screen.ctx, crate::window::Command::CloseFolder, On::Shown);
    let name = app.root().file_name().unwrap().to_string_lossy().into_owned();
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.count("Close Folder") == 2 && shot.has(&name), "{shot:?}");
    let button = shot.texts.iter().rfind(|p| p.text == "Close Folder").unwrap().rect.center();
    let shot = frames(&screen, &mut app, vec![ui::testing::click(button)]);
    assert!(app.folders.is_empty() && !shot.has("Filter files"));
    assert!(!app.runs(crate::window::Command::CloseFolder, On::Shown));
}

#[test]
fn a_long_name_run_on_in_the_tree_covers_the_sidebars_scroll_bar_and_border() {
    let long = "quant-jobs-worker-and-market-schedule-reconciliation.service";
    let mut names: Vec<String> = (0..60).map(|i| format!("u{i:02}.py")).collect();
    names.push(long.to_string());
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "x")).collect();
    let (screen, mut app) = window("tree-run-on", &files);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let at = shot.find(long).rect.left_center() + egui::vec2(20.0, 0.0);
    screen.draw(vec![egui::Event::PointerMoved(at), wheel(-5.0)], |ui| app.draw(ui));
    let shot = frames(&screen, &mut app, vec![vec![wheel(5.0)], Vec::new()]);
    let row = shot.find(long).rect;
    let fill = |s: &egui::epaint::ClippedShape| match &s.shape {
        egui::Shape::Rect(r) if r.rect.y_range().contains(row.center().y) => {
            Some((r.rect.x_range(), r.fill))
        }
        _ => None,
    };
    // The sidebar's scroll bar and border lie where the name crosses the sidebar's edge, under its last fill.
    let edge = 240.0 - 9.0..=240.0;
    let covers = |shot: &Screenshot| {
        let (last, color) = shot.shapes.iter().rev().find_map(fill).expect("the name's fill");
        assert!(
            last.contains(*edge.start()) && last.contains(*edge.end()),
            "{last:?} leaves {edge:?} uncovered"
        );
        assert!(color.is_opaque(), "the fill {color:?} shows the scroll bar through it");
    };
    covers(&shot);
    // A selected row's tint is see-through, and its run-on still hides the scroll bar and border.
    let shot = frames(&screen, &mut app, vec![ui::testing::click(at), Vec::new()]);
    covers(&shot);
}

/// Presses ⌘Z, or ⇧⌘Z where `redo`, and gives the frame after the undo that it starts ends.
fn undone(screen: &Screen, app: &mut Root, redo: bool) -> Screenshot {
    let modifiers = if redo { Modifiers::COMMAND | Modifiers::SHIFT } else { Modifiers::COMMAND };
    let shot = keyed(screen, app, &[egui::Key::Z], modifiers);
    settled(screen, app, shot)
}

/// Waits for the text of the new file `path` to take the keys, then takes them back so that ⌘Z undoes in the tree.
fn unfocus_new_file(screen: &Screen, app: &mut Root, path: &str) {
    text_has_keys(screen, app, path);
    crate::focus::unfocus_widgets(&screen.ctx);
}

/// Paints until the text of the file `path` has the keys.
fn text_has_keys(screen: &Screen, app: &mut Root, path: &str) {
    let code = code_text(app, &app.at(path));
    until(screen, app, |_| screen.ctx.memory(|m| m.has_focus(code)));
}

/// Reads the titles of the Edit menu's Undo and Redo.
fn undo_titles(screen: &Screen) -> Vec<String> {
    crate::window::bar::queue(&screen.ctx, |q| q.undo_titles.clone()).to_vec()
}

/// Paints until the undo or redo of file operations off the frame ends, and gives the frame after it.
fn settled(screen: &Screen, app: &mut Root, mut shot: Screenshot) -> Screenshot {
    soon(|| {
        let undoing = app.workspace.undoing();
        shot = frames(screen, app, Vec::new());
        !undoing
    });
    shot
}

#[test]
fn cmd_z_in_the_tree_undoes_a_rename_with_its_tab_and_cmd_shift_z_makes_it_again() {
    let (screen, mut app) = opened_in("undo-rename", &[("a.py", "x\n")], "a.py");
    picked(&screen, &mut app, "a.py", "Rename…");
    entered(&screen, &mut app, "b");
    draw_until(&screen, &mut app, |shot| shot.has("b.py") && !shot.has("a.py"));
    let titles = || crate::window::bar::queue(&screen.ctx, |q| q.undo_titles.clone());
    assert_eq!(titles(), ["Undo Rename `a.py`", "Redo"]);
    undone(&screen, &mut app, false);
    assert_eq!(titles(), ["Undo", "Redo Rename `a.py`"]);
    assert!(app.root().join("a.py").is_file() && !app.root().join("b.py").exists());
    assert!(app.tabs.doc(&app.at("a.py")).is_some() && app.tabs.doc(&app.at("b.py")).is_none());
    undone(&screen, &mut app, true);
    assert!(app.root().join("b.py").is_file() && app.tabs.doc(&app.at("b.py")).is_some());
}

#[test]
fn undo_moves_a_dragged_file_back_and_then_a_pasted_cut_back() {
    let (screen, mut app) = window("undo-move", &[("a.py", ""), ("b.py", ""), ("src/c.py", "")]);
    dragged(&screen, &mut app, "a.py", "src");
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/a.py").is_file());
    draw_until(&screen, &mut app, |shot| !shot.has("a.py"));
    picked(&screen, &mut app, "b.py", "Cut");
    picked(&screen, &mut app, "src", "Paste");
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/b.py").is_file());
    undone(&screen, &mut app, false);
    assert!(app.root().join("b.py").is_file() && !app.root().join("src/b.py").exists());
    undone(&screen, &mut app, false);
    assert!(app.root().join("a.py").is_file() && !app.root().join("src/a.py").exists());
}

#[test]
fn undo_puts_a_deleted_file_back_from_where_the_trash_says_that_it_went() {
    let (screen, mut app) = window("undo-delete", &[("a.py", "x\n"), ("b.py", "")]);
    std::fs::create_dir_all(crate::testing::trash(app.root())).unwrap();
    std::fs::write(crate::testing::trash(app.root()).join("a.py"), "older\n").unwrap();
    let shot = picked(&screen, &mut app, "a.py", "Delete");
    frames(&screen, &mut app, vec![shot.click("Delete")]);
    draw_until(&screen, &mut app, |shot| shot.has("Moved `a.py` to the Trash"));
    assert!(!app.root().join("a.py").exists());
    undone(&screen, &mut app, false);
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "x\n");
    draw_until(&screen, &mut app, |shot| shot.has("a.py"));
    undone(&screen, &mut app, true);
    assert!(!app.root().join("a.py").exists());
}

#[test]
fn undo_of_a_new_file_trashes_it_at_once_and_asks_first_once_it_has_content() {
    let (screen, mut app) = window("undo-new", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "c.py");
    unfocus_new_file(&screen, &mut app, "c.py");
    assert!(app.root().join("c.py").is_file());
    let shot = undone(&screen, &mut app, false);
    assert!(!shot.has("Undo New File `c.py`?") && !app.root().join("c.py").exists(), "{shot:?}");
    assert!(app.tabs.doc(&app.at("c.py")).is_none());
    undone(&screen, &mut app, true);
    assert!(app.root().join("c.py").is_file());
    std::fs::write(app.root().join("c.py"), "written\n").unwrap();
    let shot = undone(&screen, &mut app, false);
    assert!(shot.has("Undo New File `c.py`?") && app.root().join("c.py").exists(), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Undo")]);
    settled(&screen, &mut app, shot);
    assert!(!app.root().join("c.py").exists());
}

#[test]
fn cmd_z_in_a_new_files_text_with_nothing_left_to_undo_asks_to_undo_the_new_file() {
    let (screen, mut app) = window("undo-new-in-text", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "c.py");
    text_has_keys(&screen, &mut app, "c.py");
    frames(&screen, &mut app, vec![vec![egui::Event::Text("x".into())]]);
    let undo = || vec![ui::testing::key(egui::Key::Z, Modifiers::COMMAND)];
    let shot = frames(&screen, &mut app, vec![undo()]);
    assert_eq!(doc_text(&app, "c.py"), "");
    assert!(!shot.has("Undo New File `c.py`?"), "the text takes back its own edit first");
    assert_eq!(undo_titles(&screen)[0], "Undo New File `c.py`");
    let shot = frames(&screen, &mut app, vec![undo()]);
    assert!(shot.has("Undo New File `c.py`?") && shot.has("Moves `c.py` to the Trash"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    assert!(app.root().join("c.py").is_file() && has_tab(&app, "c.py"));
    text_has_keys(&screen, &mut app, "c.py");
    let shot = frames(&screen, &mut app, vec![undo()]);
    assert!(shot.has("Undo New File `c.py`?"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Undo")]);
    settled(&screen, &mut app, shot);
    assert!(!app.root().join("c.py").exists() && !has_tab(&app, "c.py"));
}

#[test]
fn a_redo_of_a_new_file_that_an_undo_trashed_keeps_the_redo_of_its_text() {
    let (screen, mut app) = window("redo-new-history", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "c.py");
    text_has_keys(&screen, &mut app, "c.py");
    let undo = || vec![ui::testing::key(egui::Key::Z, Modifiers::COMMAND)];
    let shot =
        frames(&screen, &mut app, vec![vec![egui::Event::Text("typed".into())], undo(), undo()]);
    assert!(shot.has("Undo New File `c.py`?"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Undo")]);
    settled(&screen, &mut app, shot);
    assert!(!app.root().join("c.py").exists() && !has_tab(&app, "c.py"));
    undone(&screen, &mut app, true);
    assert!(app.root().join("c.py").is_file());
    opened(&screen, &mut app, "c.py");
    assert_eq!(doc_text(&app, "c.py"), "");
    app.text("c.py").undo(true);
    assert_eq!(doc_text(&app, "c.py"), "typed");
}

#[test]
fn cmd_z_stays_in_the_text_of_a_new_file_once_a_newer_action_follows_it() {
    let (screen, mut app) = window("undo-new-older", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "c.py");
    text_has_keys(&screen, &mut app, "c.py");
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "d.py");
    text_has_keys(&screen, &mut app, "d.py");
    let code = code_text(&app, &app.at("c.py"));
    app.window.tabs.show(&app.at("c.py"));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    let shot = keyed(&screen, &mut app, &[egui::Key::Z], Modifiers::COMMAND);
    assert!(!shot.has("Undo New File"), "{shot:?}");
    assert_eq!(undo_titles(&screen)[0], "Undo");
    assert!(app.root().join("c.py").is_file() && app.root().join("d.py").is_file());
}

#[test]
fn cmd_z_in_a_renamed_files_text_with_nothing_left_to_undo_asks_to_undo_the_rename() {
    let (screen, mut app) = opened_in("undo-rename-in-text", &[("a.py", "x\n")], "a.py");
    picked(&screen, &mut app, "a.py", "Rename…");
    entered(&screen, &mut app, "b");
    draw_until(&screen, &mut app, |shot| shot.has("b.py") && !shot.has("a.py"));
    let code = code_text(&app, &app.at("b.py"));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    frames(&screen, &mut app, Vec::new());
    assert_eq!(undo_titles(&screen)[0], "Undo Rename `a.py`");
    std::fs::write(app.root().join("a.py"), "").unwrap();
    let undo = || vec![ui::testing::key(egui::Key::Z, Modifiers::COMMAND)];
    frames(&screen, &mut app, vec![undo()]);
    draw_until(&screen, &mut app, |shot| shot.has("`a.py` already exists"));
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(!shot.has("Undo Rename `a.py`?") && has_tab(&app, "b.py"), "{shot:?}");
    std::fs::remove_file(app.root().join("a.py")).unwrap();
    let shot = frames(&screen, &mut app, vec![undo()]);
    assert!(shot.has("Undo Rename `a.py`?") && shot.has("Moves `b.py` back to `a.py`"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Undo")]);
    settled(&screen, &mut app, shot);
    assert!(app.root().join("a.py").is_file() && !app.root().join("b.py").exists());
    assert!(has_tab(&app, "a.py") && !has_tab(&app, "b.py"));
    assert_eq!(doc_text(&app, "a.py"), "x\n");
}

#[test]
fn undo_of_a_new_file_leaves_the_frame_free_while_the_trash_takes_it() {
    let (screen, mut app) = window("undo-new-slow", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "New File…");
    entered(&screen, &mut app, "c.py");
    unfocus_new_file(&screen, &mut app, "c.py");
    let trash = std::mem::take(&mut app.shared.platform.trash);
    let slow = ["sh", "-c", "sleep 1 && \"$@\"", "slow"].map(String::from);
    app.shared.platform.trash = slow.into_iter().chain(trash).collect();
    let started = std::time::Instant::now();
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![undo]]);
    assert!(started.elapsed() < Duration::from_millis(900) && app.workspace.undoing());
    assert!(app.root().join("c.py").exists());
    settled(&screen, &mut app, shot);
    assert!(!app.root().join("c.py").exists());
    let titles = crate::window::bar::queue(&screen.ctx, |q| q.undo_titles.clone());
    assert_eq!(titles[1], "Redo New File `c.py`");
}

#[test]
fn a_redo_off_the_frame_stays_to_undo_under_an_action_recorded_while_it_ran() {
    let (screen, mut app) = window("redo-overtaken", &[("a.py", "x\n"), ("b.py", "")]);
    let shot = picked(&screen, &mut app, "a.py", "Delete");
    frames(&screen, &mut app, vec![shot.click("Delete")]);
    draw_until(&screen, &mut app, |shot| shot.has("Moved `a.py` to the Trash"));
    undone(&screen, &mut app, false);
    assert!(app.root().join("a.py").is_file());
    let mut gate = app.root().as_os_str().to_owned();
    gate.push("-gate");
    let trash = app.shared.platform.trash.clone();
    let wait = "while [ ! -e \"$0\" ]; do kill -0 $PPID || exit 1; sleep 0.01; done; exec \"$@\"";
    let gated = ["sh".into(), "-c".into(), wait.into(), gate.to_string_lossy().into_owned()];
    app.shared.platform.trash = gated.into_iter().chain(trash.iter().cloned()).collect();
    let redo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![redo]]);
    app.shared.platform.trash = trash;
    assert!(app.workspace.undoing());
    picked(&screen, &mut app, "b.py", "New File…");
    entered(&screen, &mut app, "c.py");
    assert!(app.workspace.undoing() && app.root().join("c.py").is_file());
    std::fs::write(&gate, "").unwrap();
    let shot = frames(&screen, &mut app, Vec::new());
    settled(&screen, &mut app, shot);
    unfocus_new_file(&screen, &mut app, "c.py");
    frames(&screen, &mut app, Vec::new());
    assert!(!app.root().join("a.py").exists());
    let titles = || crate::window::bar::queue(&screen.ctx, |q| q.undo_titles.clone());
    assert_eq!(titles(), ["Undo New File `c.py`", "Redo"]);
    undone(&screen, &mut app, false);
    assert!(!app.root().join("c.py").exists());
    assert_eq!(titles(), ["Undo Delete `a.py`", "Redo New File `c.py`"]);
    undone(&screen, &mut app, false);
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "x\n");
}

#[test]
fn undo_of_a_paste_moves_the_copy_to_the_trash_and_leaves_the_original() {
    let (screen, mut app) = window("undo-copy", &[("a.py", "x\n"), ("src/b.py", "")]);
    picked(&screen, &mut app, "a.py", "Copy");
    picked(&screen, &mut app, "src", "Paste");
    ops_done(&screen, &mut app);
    assert!(app.root().join("src/a.py").is_file());
    let shot = undone(&screen, &mut app, false);
    assert!(!shot.has("Undo Copy `a.py`?"), "{shot:?}");
    assert!(!app.root().join("src/a.py").exists() && app.root().join("a.py").is_file());
}

#[test]
fn undo_refuses_with_a_toast_that_names_the_file_where_it_moved_since() {
    let (screen, mut app) = window("undo-refused", &[("a.py", "")]);
    picked(&screen, &mut app, "a.py", "Rename…");
    entered(&screen, &mut app, "b");
    std::fs::rename(app.root().join("b.py"), app.root().join("c.py")).unwrap();
    let shot = undone(&screen, &mut app, false);
    assert!(shot.has("Could not undo Rename `a.py`"), "{shot:?}");
    assert!(shot.texts().join(" ").contains("`b.py` no longer exists"), "{shot:?}");
    assert!(app.root().join("c.py").is_file() && !app.root().join("a.py").exists());
}

#[cfg(unix)]
/// A window whose workspace history has one action whose undo applies `edits`.
///
/// The folder `ro` refuses new files, so that an undo that moves a file into it fails there.
fn undoing_into_read_only(
    name: &str,
    edits: impl Fn(&crate::workspace::FilePath) -> Vec<Change>,
) -> (Screen, Root) {
    let files = [("src/a.py", "a\n"), ("src/b.py", "b\n"), ("ro/c.py", "")];
    let (screen, mut app) = window(name, &files);
    let root = FilePath::from(app.root());
    std::fs::set_permissions(app.root().join("ro"), std::fs::Permissions::from_mode(0o555))
        .unwrap();
    app.workspace.record("Move Both".into(), edits(&root));
    (screen, app)
}

#[cfg(unix)]
fn writable(app: &Root) {
    std::fs::set_permissions(app.root().join("ro"), std::fs::Permissions::from_mode(0o755))
        .unwrap();
}

#[cfg(unix)]
#[test]
fn an_undo_that_fails_partway_moves_back_what_it_moved_and_stays_to_undo() {
    let (screen, mut app) = undoing_into_read_only("undo-atomic", |root| {
        vec![
            Change::Move { from: root.join("src/a.py"), to: root.join("a.py") },
            Change::Move { from: root.join("src/b.py"), to: root.join("ro/b.py") },
        ]
    });
    let shot = undone(&screen, &mut app, false);
    writable(&app);
    assert!(shot.has("Could not undo Move Both"), "{shot:?}");
    assert!(shot.texts().join(" ").contains("`b.py`:"), "{shot:?}");
    assert!(app.root().join("src/a.py").is_file() && !app.root().join("a.py").exists());
    let titles = crate::window::bar::queue(&screen.ctx, |q| q.undo_titles.clone());
    assert_eq!(titles, ["Undo Move Both", "Redo"]);
    undone(&screen, &mut app, false);
    assert!(app.root().join("a.py").is_file() && app.root().join("ro/b.py").is_file());
}

#[cfg(unix)]
#[test]
fn an_undo_that_cannot_take_back_its_first_edit_leaves_each_part_where_the_disk_has_it() {
    let (screen, mut app) = undoing_into_read_only("undo-part", |root| {
        let (from, to) = (root.join("src/a.py"), root.join("a.py"));
        let restore = Change::Restore { from, to, confirm: false };
        vec![restore, Change::Move { from: root.join("src/b.py"), to: root.join("ro/b.py") }]
    });
    // The Trash refuses `a.py`, so the put back of `a.py` cannot be taken back once the move of `b.py` fails.
    app.shared.platform.trash = vec!["false".into()];
    let shot = undone(&screen, &mut app, false);
    writable(&app);
    let texts = shot.texts().join(" ");
    assert!(
        texts.contains("`b.py`:") && texts.contains("`a.py` did not go to the Trash"),
        "{shot:?}"
    );
    assert!(shot.has("Only part was done, and the rest is left to undo"), "{shot:?}");
    assert!(app.root().join("a.py").is_file() && app.root().join("src/b.py").is_file());
    let titles = crate::window::bar::queue(&screen.ctx, |q| q.undo_titles.clone());
    assert_eq!(titles, ["Undo Move Both", "Redo Move Both"]);
    undone(&screen, &mut app, false);
    assert!(app.root().join("ro/b.py").is_file() && app.root().join("a.py").is_file());
}

/// Reads the lines of the long file open in the tab that `shot` draws.
fn visible_lines(shot: &Screenshot) -> Vec<String> {
    let lines = shot.texts.iter().filter(|p| p.text.starts_with("line "));
    lines.map(|p| p.text.clone()).collect()
}

/// Scrolls the long file open in the tab to its end with the wheel, and gives the lines drawn.
fn scrolled_to_end(screen: &Screen, app: &mut Root) -> Vec<String> {
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let over = shot.at("line 001");
    frames(screen, app, vec![vec![egui::Event::PointerMoved(over), wheel(-100_000.0)]]);
    still(screen, app)
}

/// Paints until the code draws the same lines for 20 frames and gives them.
fn still(screen: &Screen, app: &mut Root) -> Vec<String> {
    let (mut last, mut same) = (Vec::new(), 0);
    soon(|| {
        let lines = visible_lines(&screen.draw(Vec::new(), |ui| app.draw(ui)));
        same = if lines == last { same + 1 } else { 0 };
        last = lines;
        same == 20
    });
    last
}

/// Clicks the line `line` of the long file open in the tab, then scrolls the code down past it, and gives the lines drawn.
fn placed(screen: &Screen, app: &mut Root, line: &str) -> Vec<String> {
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(screen, app, vec![shot.click(line)]);
    frames(screen, app, vec![vec![egui::Event::PointerMoved(shot.at(line)), wheel(-1500.0)]]);
    let lines = still(screen, app);
    assert!(!lines.contains(&line.to_string()), "{lines:?}");
    lines
}

/// Builds a text of 200 lines that starts with `first` and numbers `line` after it.
fn long_text(first: &str) -> String {
    let rest = (1..200).map(|n| format!("line {n:03}\n"));
    std::iter::once(format!("{first}\n")).chain(rest).collect()
}

#[test]
fn a_clean_file_reloaded_from_disk_keeps_its_scroll_and_caret() {
    let (screen, mut app) =
        opened_in("reload-place", &[("a.txt", &long_text("line 000"))], "a.txt");
    let lines = placed(&screen, &mut app, "line 005");
    let caret = crate::testing::selection(&app, &app.at("a.txt"));
    assert_eq!(caret, (45, 45));
    std::fs::write(app.root().join("a.txt"), long_text("first")).unwrap();
    notice(&app, "a.txt");
    until(&screen, &mut app, |app| doc_text(app, "a.txt").starts_with("first"));
    assert_eq!(still(&screen, &mut app), lines);
    assert_eq!(crate::testing::selection(&app, &app.at("a.txt")), caret);
}

#[test]
fn a_view_that_shows_the_last_line_follows_the_lines_appended_on_disk() {
    let (screen, mut app) = opened_in("follow-end", &[("a.log", &long_text("line 000"))], "a.log");
    let lines = scrolled_to_end(&screen, &mut app);
    assert!(lines.contains(&"line 199".to_string()), "{lines:?}");
    for (added, last) in [("line 200\nline 201\n", "line 201"), ("line 202\n", "line 202")] {
        append(&app.root().join("a.log"), added);
        notice(&app, "a.log");
        until(&screen, &mut app, |app| doc_text(app, "a.log").ends_with(&format!("{last}\n")));
        let lines = still(&screen, &mut app);
        assert!(lines.contains(&last.to_string()), "{lines:?}");
    }
}

#[test]
fn a_tab_behind_another_that_showed_the_last_line_shows_the_lines_appended_while_it_was_hidden() {
    let (screen, mut app) =
        opened_in("follow-hidden", &[("a.log", &long_text("line 000"))], "a.log");
    scrolled_to_end(&screen, &mut app);
    let other = app.another_tab("a.log");
    let shown = app.view("a.log");
    app.tabs.show_view(other);
    still(&screen, &mut app);
    let added = ["line 200\nline 201\nline 202\n", "line 203\n"];
    for (added, last) in added.into_iter().zip(["line 202", "line 203"]) {
        append(&app.root().join("a.log"), added);
        notice(&app, "a.log");
        until(&screen, &mut app, |app| doc_text(app, "a.log").ends_with(&format!("{last}\n")));
    }
    app.tabs.show_view(shown);
    let lines = still(&screen, &mut app);
    assert!(lines.contains(&"line 203".to_string()), "{lines:?}");
}

#[test]
fn a_view_above_the_last_line_stays_where_it_is_as_lines_are_appended_on_disk() {
    let (screen, mut app) = opened_in("stay-put", &[("a.log", &long_text("line 000"))], "a.log");
    let lines = still(&screen, &mut app);
    append(&app.root().join("a.log"), "line 200\n");
    notice(&app, "a.log");
    until(&screen, &mut app, |app| doc_text(app, "a.log").ends_with("line 200\n"));
    assert_eq!(still(&screen, &mut app), lines);
}

#[test]
fn a_clean_file_reloaded_from_disk_keeps_the_caret_of_each_tab_of_it() {
    let (screen, mut app) =
        opened_in("reload-carets", &[("a.txt", "line 000\nline 001\n")], "a.txt");
    let views = [app.view("a.txt"), app.another_tab("a.txt")];
    for view in views {
        app.tabs.text_mut(view).unwrap().set_selection((12, 12));
    }
    std::fs::write(app.root().join("a.txt"), "first 000\nline 001\n").unwrap();
    notice(&app, "a.txt");
    until(&screen, &mut app, |app| doc_text(app, "a.txt").starts_with("first"));
    let carets = views.map(|view| app.tabs.text_mut(view).unwrap().selection());
    assert_eq!(carets, [(12, 12); 2]);
}

#[test]
fn an_open_file_renamed_in_the_tree_keeps_its_scroll_and_caret() {
    let (screen, mut app) =
        opened_in("rename-place", &[("a.txt", &long_text("line 000"))], "a.txt");
    let lines = placed(&screen, &mut app, "line 005");
    let caret = crate::testing::selection(&app, &app.at("a.txt"));
    assert_eq!(caret, (45, 45));
    picked(&screen, &mut app, "a.txt", "Rename…");
    keyed(&screen, &mut app, &[egui::Key::A], Modifiers::COMMAND);
    entered(&screen, &mut app, "b.txt");
    draw_until(&screen, &mut app, |shot| shot.has("b.txt") && !shot.has("a.txt"));
    assert_eq!(still(&screen, &mut app), lines);
    assert_eq!(crate::testing::selection(&app, &app.at("b.txt")), caret);
}

#[test]
fn a_renamed_file_stays_in_the_recent_files_by_its_new_name() {
    let (screen, mut app) = opened_in("rename-recent", &[("a.txt", "a"), ("b.txt", "b")], "a.txt");
    opened(&screen, &mut app, "b.txt");
    let (old, new) = (app.at("a.txt"), app.at("c.txt"));
    std::fs::rename(&old, &new).unwrap();
    app.renamed(&screen.ctx, &old, &new);
    frames(&screen, &mut app, vec![Vec::new()]);
    let recent = app.tabs.recent.iter().filter_map(|&view| app.tabs.tab_by_id(view));
    let recent: Vec<&str> = recent.map(|t| t.path().as_str()).collect();
    assert_eq!(recent, [app.at("b.txt"), new]);
}

#[test]
fn a_file_closed_and_opened_again_shows_its_start_with_the_caret_there() {
    let (screen, mut app) =
        opened_in("reopen-place", &[("a.txt", &long_text("line 000"))], "a.txt");
    placed(&screen, &mut app, "line 005");
    app.window.close_tab(app.view("a.txt"));
    opened(&screen, &mut app, "a.txt");
    assert_eq!(still(&screen, &mut app)[0], "line 000");
    assert_eq!(crate::testing::selection(&app, &app.at("a.txt")), (0, 0));
}

#[test]
fn a_window_whose_tree_shows_an_open_folder_stays_idle() {
    let files = [("a.txt", "a\n"), ("src/b.py", "b = 1\n"), ("src/lib/c.rs", "")];
    let (screen, mut app) = window("rest-tree", &files);
    let src = screen.draw(Vec::new(), |ui| app.draw(ui)).click("src");
    frames(&screen, &mut app, vec![src]);
    draw_until(&screen, &mut app, |shot| shot.has("b.py"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[cfg(unix)]
#[test]
fn a_window_is_not_called_idle_while_a_slow_walk_still_runs() {
    let (screen, mut app) = window("rest-slow-walk", &[("a.txt", "")]);
    walked(&screen, &mut app);
    // A walk waits to read this until a writer opens it and closes it.
    let gate = app.root().join(".gitignore");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    app.extensions.tree.stirred = true;
    let measuring = std::sync::atomic::AtomicBool::new(true);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while measuring.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(700));
                let mut open = std::fs::OpenOptions::new();
                _ = open.write(true).custom_flags(libc::O_NONBLOCK).open(&gate);
            }
        });
        let activity = crate::testing::idle_activity(&screen, &mut app);
        measuring.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(activity.quiet(), "{activity:#?}");
    });
}

/// Opens a window on two folders with more files than half the sidebar shows.
fn two_long_folders(name: &str) -> (Screen, Root, String, String) {
    let names = |stem: &str| (0..40).map(|n| format!("{stem}_{n:02}.txt")).collect::<Vec<_>>();
    let (first, second) = (names("first"), names("second"));
    fn files(names: &[String]) -> Vec<(&str, &str)> {
        names.iter().map(|n| (n.as_str(), "")).collect()
    }
    let second = folder(&format!("{name}-second"), &files(&second));
    let (screen, mut app) = window(name, &files(&first));
    app.add_folder(&screen.ctx, &second);
    let header = |f: &std::path::Path| f.file_name().unwrap().to_string_lossy().to_uppercase();
    let (a, b) = (header(app.root()), header(&second));
    draw_until(&screen, &mut app, |shot| {
        shot.has(&b) && shot.has("first_00.txt") && shot.has("second_00.txt")
    });
    (screen, app, a, b)
}

#[test]
fn each_folder_scrolls_on_its_own_and_both_headers_stay_in_view() {
    let (screen, mut app, a, b) = two_long_folders("split-scroll");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (top, middle) = (shot.find(&a).pos.y, shot.find(&b).pos.y);
    assert!(middle < 840.0 / 2.0 + 60.0 && middle > 840.0 / 2.0 - 120.0, "{middle}");
    let over = shot.at("first_01.txt");
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(over)]]);
    for _ in 0..10 {
        screen.draw(vec![wheel(-200.0)], |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| !shot.has("first_01.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!((shot.find(&a).pos.y, shot.find(&b).pos.y), (top, middle));
    assert!(shot.has("first_39.txt") && shot.has("second_00.txt"), "{shot:?}");
}

#[test]
fn the_line_between_two_open_folders_drags_to_resize_them() {
    let (screen, mut app, _, b) = two_long_folders("split-drag");
    let line = screen.draw(Vec::new(), |ui| app.draw(ui)).find(&b).pos.y - 5.0;
    let (from, to) = (egui::pos2(120.0, line), egui::pos2(120.0, line - 120.0));
    frames(&screen, &mut app, ui::testing::drag_frames(from, to));
    frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)]]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let moved = shot.find(&b).pos.y - 5.0;
    assert!((moved - (line - 120.0)).abs() < 2.0, "the line moved from {line} to {moved}");
}

#[test]
fn the_drop_line_under_the_last_folder_is_below_its_rows_or_at_the_foot() {
    let line = |screen: &Screen, app: &mut Root, from: &str| {
        let from = screen.draw(Vec::new(), |ui| app.draw(ui)).at(from);
        let to = egui::pos2(from.x, 740.0);
        let over = frames(screen, app, ui::testing::drag_frames(from, to));
        let line = over.segments().find(|(_, stroke)| stroke.width == 2.0).map(|(at, _)| at[0].y);
        frames(screen, app, vec![vec![press(egui::Key::Escape)]]);
        frames(screen, app, vec![vec![ui::testing::button(to, false)]]);
        line.expect("a line where the drop lands")
    };
    let (screen, mut app, a, b) = two_long_folders("drop-line-long");
    assert!(line(&screen, &mut app, &a) > 780.0, "the line lies at the foot");
    for header in [&a, &b] {
        let click = screen.draw(Vec::new(), |ui| app.draw(ui)).click(header);
        frames(&screen, &mut app, vec![click]);
    }
    draw_until(&screen, &mut app, |shot| !shot.has("first_00.txt") && !shot.has("second_00.txt"));
    let under = |screen: &Screen, app: &mut Root, last: &str| {
        let row = screen.draw(Vec::new(), |ui| app.draw(ui)).at(last).y;
        row..row + ui::Theme::dark().row
    };
    let folded = under(&screen, &mut app, &b);
    assert!(folded.contains(&line(&screen, &mut app, &a)), "the line lies under the last header");

    let (screen, mut app) = window("drop-line-short", &[("a.py", "")]);
    let other = folder("drop-line-other", &[("b.py", ""), ("c.py", "")]);
    app.add_folder(&screen.ctx, &other);
    draw_until(&screen, &mut app, |shot| shot.has("a.py") && shot.has("c.py"));
    let a = app.root().file_name().unwrap().to_string_lossy().to_uppercase();
    let short = under(&screen, &mut app, "c.py");
    assert!(short.contains(&line(&screen, &mut app, &a)), "the line lies under the last row");
}

#[test]
fn a_folded_folder_after_the_open_one_rests_its_header_at_the_sidebars_foot() {
    let (screen, mut app, a, b) = two_long_folders("split-foot");
    let at = screen.draw(Vec::new(), |ui| app.draw(ui)).at(&b);
    for events in ui::testing::click_frames(at) {
        screen.draw(events, |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| !shot.has("second_00.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.find(&b).pos.y > 840.0 - 80.0, "{:?}", shot.find(&b).pos);
    let at = shot.at(&a);
    for events in ui::testing::click_frames(at) {
        screen.draw(events, |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| !shot.has("first_00.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.find(&a).pos.y < shot.find(&b).pos.y && shot.find(&b).pos.y < 120.0, "{shot:?}");
}

#[test]
fn a_filter_that_matches_nothing_says_so_once_under_the_last_folder() {
    let (screen, mut app, a, b) = two_long_folders("split-hint");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(&screen, &mut app, ui::testing::click_frames(shot.at("Filter files")).to_vec());
    screen.draw(vec![egui::Event::Text("second_01".into())], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| !shot.has("second_00.txt") && shot.has("second_01.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("No matching files"), "{shot:?}");
    let row = ui::Theme::dark().row;
    assert!(
        shot.find(&b).pos.y - shot.find(&a).pos.y < row + 1.0,
        "the first folder took more than its header: {:?}",
        shot.texts()
    );
    screen.draw(vec![egui::Event::Text("zz".into())], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("No matching files"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count("No matching files"), 1);
    assert!(shot.find(&a).pos.y < shot.find(&b).pos.y);
    assert!(shot.find(&b).pos.y < shot.find("No matching files").pos.y);
}

#[test]
fn a_drag_makes_a_short_folder_taller_than_its_rows() {
    let (screen, mut app) = window("split-tall", &[("a.txt", "")]);
    let names = (0..40).map(|n| format!("long_{n:02}.txt")).collect::<Vec<_>>();
    let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "")).collect();
    let second = folder("split-tall-second", &files);
    app.add_folder(&screen.ctx, &second);
    let b = second.file_name().unwrap().to_string_lossy().to_uppercase();
    draw_until(&screen, &mut app, |shot| shot.has(&b) && shot.has("long_00.txt"));
    let line = screen.draw(Vec::new(), |ui| app.draw(ui)).find(&b).pos.y - 5.0;
    let (from, to) = (egui::pos2(120.0, line), egui::pos2(120.0, line + 200.0));
    frames(&screen, &mut app, ui::testing::drag_frames(from, to));
    frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)]]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let moved = shot.find(&b).pos.y - 5.0;
    assert!((moved - (line + 200.0)).abs() < 2.0, "the line moved from {line} to {moved}");
}

/// Locates the row under the sidebar's header `header` that reads `label`.
fn section_row(shot: &Screenshot, header: &str, label: &str) -> egui::Pos2 {
    let top = shot.at(header).y;
    let rows = shot.texts.iter().filter(|t| t.text == label && t.pos.x < 240.0 && t.pos.y > top);
    let row = rows.min_by(|a, b| a.pos.y.total_cmp(&b.pos.y));
    row.unwrap_or_else(|| panic!("{label:?} in {:?}", shot.texts())).rect.center()
}

#[test]
fn the_sidebar_lists_every_open_tab_in_one_section_only_while_the_preference_is_on() {
    let (screen, mut app) = window("sidebar-tabs", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "a.txt");
    opened(&screen, &mut app, "b.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("TABS") && !shot.has("TERMINALS"), "{shot:?}");
    app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(!shot.has("TABS") && shot.has("TERMINALS"), "{shot:?}");
    app.run_command(&screen.ctx, Command::ToggleSidebarTabs, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(shot.has("TABS") && !shot.has("TERMINALS"), "{shot:?}");
    assert_eq!(app.extensions.tab_rows(&app.window, None, "").len(), 3);
    let row = section_row(&shot, "TABS", "a.txt");
    frames(&screen, &mut app, vec![ui::testing::click(row), vec![]]);
    assert_eq!(app.tabs.active_path(), Some(&app.at("a.txt")));
    app.run_command(&screen.ctx, Command::ToggleSidebarTabs, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(!shot.has("TABS") && shot.has("TERMINALS"), "{shot:?}");
}

#[test]
fn a_tab_row_names_its_folder_only_while_another_file_has_its_title() {
    let files = [("one/mod.rs", ""), ("two/mod.rs", ""), ("lib.rs", "")];
    let (screen, mut app) = window("sidebar-tab-folders", &files);
    app.run_command(&screen.ctx, Command::ToggleSidebarTabs, On::Shown);
    let folders = |app: &Root, filter: &str| -> Vec<String> {
        let rows = app.extensions.tab_rows(&app.window, None, filter);
        rows.iter().map(|row| row.tab().folder.to_owned()).collect()
    };
    opened(&screen, &mut app, "one/mod.rs");
    opened(&screen, &mut app, "lib.rs");
    assert_eq!(folders(&app, ""), ["", ""]);
    opened(&screen, &mut app, "two/mod.rs");
    assert_eq!(folders(&app, ""), ["one", "", "two"]);
    assert_eq!(folders(&app, "MOD"), ["one", "two"]);
}

#[test]
fn a_tab_rows_menu_offers_only_what_its_file_takes_and_closes_its_tab() {
    let (screen, mut app) = window("sidebar-tab-menu", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    app.run_command(&screen.ctx, Command::ToggleSidebarTabs, On::Shown);
    opened(&screen, &mut app, "a.txt");
    opened(&screen, &mut app, "b.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let row = section_row(&shot, "TABS", "a.txt");
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(row), vec![]]);
    assert!(menu.has("Copy Path") && !menu.has("Restart"), "{menu:?}");
    frames(&screen, &mut app, vec![menu.click("Close"), vec![]]);
    assert!(!has_tab(&app, "a.txt") && has_tab(&app, "b.txt"));
}

/// Keeps the names of `names` that have a row in the tree.
fn rows<'n>(app: &Root, names: &[&'n str]) -> Vec<&'n str> {
    let paths = app.extensions.tree.shown_rows().iter().filter_map(|row| row.path());
    let row_names: Vec<&str> = paths.map(crate::workspace::paths::name).collect();
    names.iter().filter(|name| row_names.contains(name)).copied().collect()
}

const PEEKED: [(&str, &str); 6] = [
    ("api/v1/a.py", "a\n"),
    ("api/v1/near.py", "n\n"),
    ("api/v1/sub/deep.py", "d\n"),
    ("api/top.py", "t\n"),
    ("web/w.py", "w\n"),
    ("z.py", "z\n"),
];
const PEEKED_NAMES: [&str; 5] = ["a.py", "near.py", "deep.py", "top.py", "w.py"];

#[test]
fn only_the_path_of_the_file_shown_stays_open_as_files_open_switch_and_close() {
    let (screen, mut app) = opened_in("peek-switch", &PEEKED, "api/v1/a.py");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["a.py", "near.py", "top.py"]);
    opened(&screen, &mut app, "web/w.py");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["w.py"]);
    let a = app.at("api/v1/a.py");
    app.window.tabs.show(&a);
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["a.py", "near.py", "top.py"]);
    let views: Vec<_> = app.tabs.iter().map(|tab| tab.id()).collect();
    views.into_iter().for_each(|view| app.window.tabs.close(view));
    frames(&screen, &mut app, vec![]);
    assert!(rows(&app, &PEEKED_NAMES).is_empty(), "no file is shown");
    assert!(app.extensions.tree.layout.unfolded.is_empty(), "the saved layout has no peek");
}

#[test]
fn a_click_on_a_file_beside_the_one_shown_keeps_their_folder_open() {
    let (screen, mut app) = opened_in("peek-sibling", &PEEKED, "api/v1/a.py");
    clicked_with(&screen, &mut app, "near.py", Modifiers::NONE);
    opened(&screen, &mut app, "web/w.py");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["a.py", "near.py", "top.py", "w.py"]);
}

#[test]
fn a_click_keeps_the_folders_around_its_row_and_not_the_deeper_ones() {
    let (screen, mut app) = opened_in("peek-upper", &PEEKED, "api/v1/a.py");
    clicked_with(&screen, &mut app, "top.py", Modifiers::NONE);
    assert_eq!(rows(&app, &["a.py", "top.py"]), ["a.py", "top.py"], "a click closes nothing");
    opened(&screen, &mut app, "z.py");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["top.py"]);
}

#[test]
fn opening_a_folder_inside_a_peeked_one_keeps_both() {
    let (screen, mut app) = opened_in("peek-inner", &PEEKED, "api/v1/a.py");
    clicked_with(&screen, &mut app, "sub", Modifiers::NONE);
    opened(&screen, &mut app, "z.py");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["a.py", "near.py", "deep.py", "top.py"]);
}

#[test]
fn a_peeked_folder_that_is_closed_stays_closed_and_is_kept_once_opened_again() {
    let (screen, mut app) = opened_in("peek-close", &PEEKED, "api/v1/a.py");
    clicked_with(&screen, &mut app, "v1", Modifiers::NONE);
    frames(&screen, &mut app, vec![Vec::new(); 2]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["top.py"], "the file is still shown");
    clicked_with(&screen, &mut app, "v1", Modifiers::NONE);
    opened(&screen, &mut app, "z.py");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["a.py", "near.py", "top.py"]);
}

#[test]
fn a_file_picked_from_the_filter_is_only_peeked() {
    let (screen, mut app) = opened_in("peek-filter", &PEEKED, "z.py");
    app.extensions.tree.filter = "web".into();
    draw_until(&screen, &mut app, |shot| shot.has("w.py"));
    clicked_with(&screen, &mut app, "w.py", Modifiers::NONE);
    app.extensions.tree.filter.clear();
    frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["w.py"]);
    opened(&screen, &mut app, "z.py");
    frames(&screen, &mut app, vec![]);
    assert!(rows(&app, &PEEKED_NAMES).is_empty());
}

#[test]
fn both_panes_peek_their_files_and_a_turn_of_the_focus_moves_no_row() {
    let (screen, mut app) = opened_in("peek-panes", &PEEKED, "api/v1/a.py");
    let other = app.window.tabs.other_pane(0);
    app.window.tabs.focus(other);
    opened(&screen, &mut app, "web/w.py");
    frames(&screen, &mut app, vec![]);
    let both = ["a.py", "near.py", "top.py", "w.py"];
    assert_eq!(rows(&app, &PEEKED_NAMES), both);
    app.window.tabs.focus(0);
    frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(rows(&app, &PEEKED_NAMES), both);
}

#[test]
fn a_tab_outside_the_tree_leaves_the_last_file_peeked_until_its_tab_closes() {
    let (screen, mut app) = opened_in("peek-untitled", &PEEKED, "web/w.py");
    let view = app.view("web/w.py");
    crate::testing::untitled(&screen, &mut app, "draft");
    frames(&screen, &mut app, vec![]);
    assert_eq!(rows(&app, &PEEKED_NAMES), ["w.py"]);
    app.window.tabs.close(view);
    frames(&screen, &mut app, vec![]);
    assert!(rows(&app, &PEEKED_NAMES).is_empty());
}

#[test]
fn renaming_the_file_shown_keeps_its_folder_open() {
    let (screen, mut app) = opened_in("peek-rename", &PEEKED, "web/w.py");
    let (old, new) = (app.at("web/w.py"), app.at("web/x.py"));
    crate::testing::rename(old.as_path(), new.as_path());
    app.renamed(&screen.ctx, &old, &new);
    opened(&screen, &mut app, "z.py");
    until(&screen, &mut app, |app| rows(app, &["w.py", "x.py"]) == ["x.py"]);
}

#[test]
fn an_ignored_folder_is_let_go_once_its_file_is_no_longer_shown() {
    let files = [(".gitignore", "dist/\n"), ("dist/out.js", ""), ("dist/b.js", ""), ("z.py", "")];
    let (screen, mut app) = opened_in("peek-ignored", &files, "dist/out.js");
    let dist = app.at("dist").to_string();
    until(&screen, &mut app, |app| rows(app, &["b.js"]) == ["b.js"]);
    assert!(app.extensions.tree.open_ignored.contains(&dist));
    opened(&screen, &mut app, "z.py");
    frames(&screen, &mut app, vec![]);
    assert!(app.extensions.tree.open_ignored.is_empty());
}

#[test]
fn a_file_opened_scrolls_to_its_row_and_folders_that_close_above_move_no_row_on_screen() {
    let names: Vec<String> = (0..60).map(|n| format!("a/{n:02}.txt")).collect();
    let more: Vec<String> = (0..60).map(|n| format!("m{n:02}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().chain(&more).map(|f| (f.as_str(), "")).collect();
    let (screen, mut app) = opened_in("peek-scroll", &files, "a/55.txt");
    // The scroll to a row is animated.
    draw_until(&screen, &mut app, |shot| shot.count("55.txt") == 2);
    let settled = |app: &mut Root| {
        let mut last = f32::NAN;
        until(&screen, app, |app| {
            let scroll = *app.extensions.tree.scrolls.values().next().unwrap();
            std::mem::replace(&mut last, scroll) == scroll
        });
    };
    settled(&mut app);
    let wheeled = vec![egui::Event::PointerMoved(egui::pos2(60.0, 400.0)), wheel(-1200.0)];
    frames(&screen, &mut app, vec![wheeled]);
    settled(&mut app);
    let before = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(before.has("m20.txt") && !before.has("m00.txt"), "{before:?}");
    app.open(&screen.ctx, &app.at("m20.txt"), false);
    let after = frames(&screen, &mut app, vec![]);
    assert!(rows(&app, &["55.txt"]).is_empty());
    assert_eq!(after.at("m21.txt"), before.at("m21.txt"));
}

/// Reads the text of the header of the first folder of `app`.
fn header(app: &Root) -> String {
    app.root().file_name().unwrap().to_string_lossy().to_uppercase()
}

/// Renames the first folder of `app` to `name` from its header, and gives the frame after it.
fn rename_root(screen: &Screen, app: &mut Root, name: &str) -> Screenshot {
    let header = header(app);
    picked(screen, app, &header, "Rename…");
    entered(screen, app, name)
}

#[test]
fn renaming_a_workspace_folder_keeps_its_rows_tabs_and_unsaved_text() {
    let files = [("a.txt", "a\n"), ("src/b.txt", "b\n"), ("src/c.txt", "c\n")];
    let (screen, mut app) = opened_in("root-rename", &files, "a.txt");
    walked(&screen, &mut app);
    clicked_with(&screen, &mut app, "src", Modifiers::NONE);
    draw_until(&screen, &mut app, |shot| shot.has("c.txt"));
    retype(&mut app.text("a.txt"), "typed\n");
    let old = app.root().to_path_buf();
    let new = old.with_file_name("root-renamed");
    let shot = rename_root(&screen, &mut app, "root-renamed");
    assert!(shot.has("ROOT-RENAMED") && shot.has("c.txt"), "{shot:?}");
    assert!(new.join("src/b.txt").is_file() && !old.exists());
    assert_eq!(app.root(), new);
    let doc = app.tabs.doc(&app.at("a.txt")).unwrap();
    assert!(doc.dirty() && doc.text() == "typed\n");
    walked(&screen, &mut app);
    assert!(app.extensions.tree.watcher.flush(&new, Duration::from_secs(20)));
    std::fs::write(new.join("later.txt"), "").unwrap();
    draw_until(&screen, &mut app, |shot| shot.has("later.txt") && shot.has("c.txt"));
}

#[test]
fn an_undo_and_a_redo_of_a_workspace_folders_rename_move_the_workspace_too() {
    let (screen, mut app) = window("root-undo", &[("a.txt", "")]);
    let old = app.root().to_path_buf();
    let new = old.with_file_name("root-undone");
    rename_root(&screen, &mut app, "root-undone");
    assert_eq!(app.root(), new);
    undone(&screen, &mut app, false);
    assert!(app.folders == [old.clone()] && old.is_dir() && !new.exists());
    undone(&screen, &mut app, true);
    assert!(app.folders == [new.clone()] && new.is_dir() && !old.exists());
}

#[test]
fn a_workspace_folder_cannot_take_the_name_of_a_folder_beside_it() {
    let taken = folder("root-taken", &[]);
    let (screen, mut app) = window("root-refused", &[("a.txt", "")]);
    let old = app.root().to_path_buf();
    let name = taken.file_name().unwrap().to_string_lossy().into_owned();
    let shot = rename_root(&screen, &mut app, &name);
    assert!(shot.has("Could not rename"), "{shot:?}");
    assert!(app.folders == [old.clone()] && old.is_dir());
}

#[test]
fn renaming_a_folder_moves_a_workspace_folder_inside_it() {
    let (screen, mut app) = window("root-inner", &[("in/sub/a.txt", "")]);
    let root = app.root().to_path_buf();
    // A folder that is added after one inside it leaves both in the workspace.
    app.close_folder(&screen.ctx, &FilePath::from(&root));
    app.add_folder(&screen.ctx, &root.join("in/sub"));
    app.add_folder(&screen.ctx, &root);
    let (from, to) = (root.join("in"), root.join("out"));
    crate::testing::rename(&from, &to);
    app.renamed(&screen.ctx, &FilePath::from(&from), &FilePath::from(&to));
    assert_eq!(app.folders, [to.join("sub"), root]);
}

#[test]
fn a_renamed_workspace_folder_starts_its_server_at_the_new_path_and_stops_the_old_one() {
    let (screen, mut app, log) = served("x = 1\n", "listen", "{}");
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    let new = app.root().with_file_name("root-served");
    rename_root(&screen, &mut app, "root-served");
    let folders = |app: &Root| app.extensions.servers.folders();
    until(&screen, &mut app, |app| folders(app) == [new.clone()]);
    assert!(app.server_id(&app.at("a.py")).is_some_and(|id| id.0 == new));
}

#[test]
fn trust_follows_a_renamed_folder_and_leaves_the_old_path() {
    let (screen, mut app) = window("root-trust", &[("a.md", ""), ("b.md", "")]);
    let old = app.root().to_path_buf();
    let file = app.at("a.md").to_string();
    let store = &mut app.window.shared.settings.store;
    store.change(Preference::TrustFolder(old.clone()));
    store.change(Preference::TrustFile(file.clone()));
    rename_root(&screen, &mut app, "root-trusted");
    let trust = &app.shared.settings.store.state().trust;
    assert_eq!(trust.folders, [app.root()]);
    assert_eq!(trust.files, [app.at("a.md").to_string()]);
    assert!(!trust.trusts(&file));
}

/// Opens a window on a folder below the folder `name` and waits until the watcher passes on changes there.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn watched_window(name: &str) -> (Screen, Root) {
    let around = folder(name, &[("project/a.txt", "a\n"), ("project/src/b.txt", "b\n")]);
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, around.join("project"));
    walked(&screen, &mut app);
    assert!(app.extensions.tree.watcher.flush(app.root(), Duration::from_secs(20)));
    walked(&screen, &mut app);
    (screen, app)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_workspace_folder_that_another_program_renames_is_followed_with_its_unsaved_text() {
    let (screen, mut app) = watched_window("follow-rename");
    opened(&screen, &mut app, "a.txt");
    retype(&mut app.text("a.txt"), "typed\n");
    let old = app.root().to_path_buf();
    app.window.shared.settings.store.change(Preference::TrustFolder(old.clone()));
    let new = old.with_file_name("renamed");
    std::fs::rename(&old, &new).unwrap();
    until(&screen, &mut app, |app| app.root() == new);
    let doc = app.tabs.doc(&app.at("a.txt")).unwrap();
    assert!(doc.dirty() && doc.text() == "typed\n");
    frames(&screen, &mut app, vec![Vec::new()]);
    assert_eq!(app.shared.settings.store.state().trust.folders, [app.root()]);
    walked(&screen, &mut app);
    let path = app.at("a.txt");
    app.window.tabs.save(&screen.ctx, &path);
    until(&screen, &mut app, |_| std::fs::read_to_string(new.join("a.txt")).unwrap() == "typed\n");
    assert!(!old.exists());
    // The folder is watched at its new path, so a second rename is followed too.
    assert!(app.extensions.tree.watcher.flush(&new, Duration::from_secs(20)));
    std::fs::rename(&new, &old).unwrap();
    until(&screen, &mut app, |app| app.root() == old);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_rename_of_a_folder_around_the_workspace_is_followed_once_the_window_comes_to_the_front() {
    let (screen, mut app) = watched_window("follow-around");
    let around = app.root().parent().unwrap().to_path_buf();
    let new = around.with_file_name("follow-around-renamed");
    std::fs::rename(&around, &new).unwrap();
    frames(&screen, &mut app, vec![vec![egui::Event::WindowFocused(true)]]);
    until(&screen, &mut app, |app| app.root() == new.join("project"));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_workspace_folder_that_is_trashed_deleted_or_replaced_is_not_followed() {
    use crate::workspace::handle::{Change, FolderHandle};
    let root = folder("follow-not", &[("a/x", ""), ("b/x", ""), ("c/x", ""), (".Trash/x", "")]);
    let [a, b, c] = ["a", "b", "c"].map(|name| root.join(name));
    let handles = [&a, &b, &c].map(|folder| FolderHandle::open(folder).unwrap());
    assert!(handles[0].check(&a).is_none());
    std::fs::rename(&a, root.join(".Trash/a")).unwrap();
    std::fs::remove_dir_all(&b).unwrap();
    std::fs::rename(&c, root.join("c-old")).unwrap();
    std::fs::create_dir(&c).unwrap();
    assert!(handles[0].check(&a).is_none() && handles[1].check(&b).is_none());
    assert!(matches!(handles[2].check(&c), Some(Change::Replaced(_))));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn an_earlier_rename_is_undone_at_the_new_path_of_a_followed_folder() {
    let (screen, mut app) = watched_window("follow-undo");
    picked(&screen, &mut app, "a.txt", "Rename…");
    entered(&screen, &mut app, "z");
    until(&screen, &mut app, |app| app.root().join("z.txt").exists());
    let new = app.root().with_file_name("renamed");
    std::fs::rename(app.root(), &new).unwrap();
    until(&screen, &mut app, |app| app.root() == new);
    undone(&screen, &mut app, false);
    assert!(new.join("a.txt").exists() && !new.join("z.txt").exists());
}
