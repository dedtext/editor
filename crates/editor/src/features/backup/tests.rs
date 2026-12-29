use egui::Modifiers;
use serde_json::{Value, json};
use ui::testing::Screen;

use crate::filetype::Kind;
use crate::system::work;
use crate::testing::{
    app, backed_up, backups, bare, draw_until, folder, frames, keyed, opened, retype, stash, until,
    untitled, window,
};
use crate::window::Root;
use crate::workspace::FilePath;

#[test]
fn a_backup_has_the_kind_of_the_file_that_it_backs_up() {
    for path in [
        "a/main.tf.bak", "main.tf.BAK", "main.tf.bak2", "main.tf.bak.12", "main.tf.backup",
        "main.tf.orig", "main.tf~",
    ] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Terraform), "{path}");
    }
    assert_eq!(Kind::detect("Makefile~", ""), Some(Kind::Make));
    assert_eq!(Kind::detect("run.bak", "#!/bin/sh"), Some(Kind::Shell));
    for path in
        ["main.tf.bak.bak", "main.tf.bakx", "main.tf.bak.", "main.tf.2", "notes.txt.bak", "a.bak"]
    {
        assert_eq!(Kind::detect(path, ""), None, "{path}");
    }
}

#[test]
fn an_untitled_tab_is_backed_up_and_restored_as_untitled_beside_one_opened_since() {
    let (screen, mut app) = window("untitled-backup", &[("a.txt", "a\n")]);
    untitled(&screen, &mut app, "scratch");
    backed_up(&screen, &mut app, &["scratch"]);
    let root = app.root().to_path_buf();
    drop(app);
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = crate::testing::app(&screen.ctx, root);
    // The restore may end before or after the new tab opens, and neither takes the other's title.
    keyed(&screen, &mut app, &[egui::Key::N], Modifiers::COMMAND);
    let doc = |app: &Root, title| {
        app.tabs.doc(&crate::workspace::paths::untitled_path(title)).map(|d| d.text().to_string())
    };
    until(&screen, &mut app, |app| doc(app, "Untitled 2").is_some());
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.starts("Restored"), "{shot:?}");
    let mut texts = [doc(&app, "Untitled"), doc(&app, "Untitled 2")];
    texts.sort();
    assert_eq!(texts, [Some(String::new()), Some("scratch".into())]);
}

#[test]
fn a_folder_opened_again_does_not_restore_a_backup_whose_text_a_tab_already_shows() {
    let (screen, mut app) = window("restore-shown", &[("b.txt", "b\n")]);
    let ctx = screen.ctx.clone();
    app.add_folder(&ctx, &folder("restore-shown-other", &[]));
    untitled(&screen, &mut app, "scratch");
    backed_up(&screen, &mut app, &["scratch"]);
    let root = app.root().to_path_buf();
    // A backup that no tab shows is restored in the same read, which shows when the read has ended.
    let prefix = crate::system::storage::hash(root.as_os_str().as_encoded_bytes());
    let b = root.join("b.txt");
    let backup = json!({"folder": root, "path": b, "stamp": null, "text": "typed b\n"});
    std::fs::write(stash(&root).join(format!("{prefix:016x}-b.json")), backup.to_string()).unwrap();
    app.close_folder(&ctx, &FilePath::from(&*root));
    app.add_folder(&ctx, &root);
    draw_until(&screen, &mut app, |shot| shot.starts("Changed on disk since its backup"));
    assert!(app.tabs.doc(&FilePath::from(&*b)).is_some_and(|d| d.text() == "typed b\n"));
    let doc = |title| {
        app.tabs.doc(&crate::workspace::paths::untitled_path(title)).map(|d| d.text().to_string())
    };
    assert_eq!([doc("Untitled"), doc("Untitled 2")], [Some("scratch".into()), None]);
}

#[test]
fn a_dirty_file_is_backed_up_once_typing_pauses_and_a_save_or_a_discard_removes_its_backup() {
    let (screen, mut app) = window("backup", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    retype(&mut app.text("a.txt"), "typed\n");
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(backups(&app).is_empty(), "backed up before typing paused");
    backed_up(&screen, &mut app, &["typed\n"]);
    // A text of many chunks of the rope, with quotes, backslashes and wide chars to escape in each.
    let more = "typed \"more\" \\ 東京\t\n".repeat(1000);
    retype(&mut app.text("a.txt"), &more);
    backed_up(&screen, &mut app, &[&more]);
    app.window.tabs.save(&screen.ctx, &app.at("a.txt"));
    backed_up(&screen, &mut app, &[]);
    retype(&mut app.text("a.txt"), "discarded\n");
    backed_up(&screen, &mut app, &["discarded\n"]);
    screen.draw(vec![ui::testing::key(egui::Key::W, Modifiers::COMMAND)], |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(&screen, &mut app, vec![shot.click("Discard")]);
    backed_up(&screen, &mut app, &[]);
    assert!(app.tabs.doc(&app.at("a.txt")).is_none());
}

#[test]
fn a_window_opened_after_a_crash_restores_the_backed_up_text_as_unsaved_changes() {
    let name = "features::backup::tests::a_window_opened_after_a_crash_restores_the_backed_up_text_as_unsaved_changes";
    if !work::testing::isolated(name) {
        return;
    }
    let (screen, mut app) = window("restore", &[("a.txt", "a\n"), ("src/b.txt", "b\n")]);
    for (path, text) in [("a.txt", "typed a\n"), ("src/b.txt", "typed b\n")] {
        opened(&screen, &mut app, path);
        retype(&mut app.text(path), text);
    }
    backed_up(&screen, &mut app, &["typed a\n", "typed b\n"]);
    let root = app.root().to_path_buf();
    // A crash ends the window without `on_exit`.
    drop(app);
    std::fs::remove_file(root.join("src/b.txt")).unwrap();
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut restored = crate::testing::app(&screen.ctx, root.clone());
    let app = &mut restored;
    draw_until(&screen, app, |shot| shot.starts("Changed on disk since its backup"));
    let mut a = app.text("a.txt");
    assert!(a.text() == "typed a\n" && a.saved() == "a\n" && a.dirty());
    a.undo(false);
    assert!(a.text() == "a\n" && !a.dirty());
    let b = app.tabs.doc(&app.at("src/b.txt")).unwrap();
    assert!(b.text() == "typed b\n" && b.saved() == "" && b.dirty());
    // The clean file's backup goes, and saving the deleted one writes it anew.
    app.window.tabs.save(&screen.ctx, &app.at("src/b.txt"));
    backed_up(&screen, app, &[]);
    assert_eq!(std::fs::read_to_string(root.join("src/b.txt")).unwrap(), "typed b\n");
    retype(&mut app.text("a.txt"), "quit\n");
    backed_up(&screen, app, &["quit\n"]);
    app.on_exit();
    assert!(backups(app).is_empty(), "a quit discards the backups");
}

/// Reads the sorted texts of the backups in `dir`.
fn backups_in(dir: &std::path::Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let files = entries.map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json"));
    let read = |file| std::fs::read_to_string(file).ok();
    let text = |read: String| serde_json::from_str::<Value>(&read).unwrap()["text"].to_string();
    let mut texts: Vec<_> = files.filter_map(read).map(text).collect();
    texts.sort();
    texts
}

/// Collects the texts of the untitled tabs of `app`.
fn untitled_texts(app: &Root) -> Vec<String> {
    let texts = (1..5)
        .map(|n| app.tabs.doc(&crate::workspace::untitled_nth(n)).map(|d| d.text().to_string()));
    texts.flatten().collect()
}

#[test]
fn a_new_window_of_no_folder_restores_only_the_backups_of_ended_windows() {
    let home = folder("bare-windows", &[]);
    let dir = stash(&home);
    let (screen_a, mut a) = bare(&home);
    untitled(&screen_a, &mut a, "from a");
    until(&screen_a, &mut a, |_| backups_in(&dir) == ["\"from a\""]);
    let (screen_b, mut b) = bare(&home);
    untitled(&screen_b, &mut b, "from b");
    until(&screen_b, &mut b, |_| backups_in(&dir) == ["\"from a\"", "\"from b\""]);
    assert_eq!(untitled_texts(&b), ["from b"]);
    drop(a);
    let (screen_c, mut c) = bare(&home);
    until(&screen_c, &mut c, |c| untitled_texts(c) == ["from a"]);
    assert_eq!(untitled_texts(&b), ["from b"]);
}

#[test]
fn a_window_restores_the_untitled_tabs_of_two_ended_windows_and_removes_the_locks() {
    let name = "features::backup::tests::a_window_restores_the_untitled_tabs_of_two_ended_windows_and_removes_the_locks";
    if !work::testing::isolated(name) {
        return;
    }
    let home = folder("bare-ended", &[]);
    let dir = stash(&home);
    for (text, before) in [("one", &[][..]), ("two", &["one"][..])] {
        let (screen, mut app) = bare(&home);
        // The tab that a restore opens is shown, which would take the text typed in the frame that it lands.
        until(&screen, &mut app, |app| untitled_texts(app) == before);
        untitled(&screen, &mut app, text);
        until(&screen, &mut app, |_| backups_in(&dir).contains(&format!("{text:?}")));
    }
    let (screen, mut app) = bare(&home);
    until(&screen, &mut app, |app| untitled_texts(app).len() == 2);
    let mut texts = untitled_texts(&app);
    texts.sort();
    assert_eq!(texts, ["one", "two"]);
    app.on_exit();
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_window_of_no_folder_that_restarts_leaves_its_backups_to_the_window_that_replaces_it() {
    let home = folder("bare-restart", &[("ded", "old")]);
    let dir = stash(&home);
    let (screen, mut app) = bare(&home);
    untitled(&screen, &mut app, "kept");
    until(&screen, &mut app, |_| backups_in(&dir) == ["\"kept\""]);
    app.offer_restart();
    draw_until(&screen, &mut app, |shot| shot.has("Ded was updated"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(&screen, &mut app, vec![shot.click("Restart")]);
    assert!(app.restart_requested);
    app.hand_over().unwrap();
    (app.restarting, app.quitting) = (true, true);
    app.on_exit();
    let (screen_new, mut new) = bare(&home);
    until(&screen_new, &mut new, |new| untitled_texts(new) == ["kept"]);
}

#[test]
fn a_window_of_no_folder_restores_the_backups_that_were_named_by_the_empty_folder() {
    let home = folder("bare-legacy", &[]);
    let dir = stash(&home);
    std::fs::create_dir_all(&dir).unwrap();
    let empty = crate::system::storage::hash(b"");
    let path = crate::workspace::untitled_nth(1);
    let backup = json!({"folder": "", "path": path, "stamp": null, "text": "old"});
    std::fs::write(dir.join(format!("{empty:016x}-1.json")), backup.to_string()).unwrap();
    let (screen, mut app) = bare(&home);
    until(&screen, &mut app, |app| untitled_texts(app) == ["old"]);
}

#[test]
fn a_backup_that_names_its_file_inside_the_folder_is_restored_by_its_absolute_path() {
    let root = folder("old-backup", &[("a.txt", "a\n")]);
    let dir = stash(&root);
    std::fs::create_dir_all(&dir).unwrap();
    let hash = crate::system::storage::hash;
    let prefix = hash(root.as_os_str().as_encoded_bytes());
    let old = dir.join(format!("{prefix:016x}-{:016x}.json", hash(b"a.txt")));
    let backup = json!({"folder": FilePath::from(&*root), "path": "a.txt", "text": "typed\n"});
    std::fs::write(&old, backup.to_string()).unwrap();
    let screen = Screen::new(egui::vec2(800.0, 600.0));
    let mut app = app(&screen.ctx, root.clone());
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| {
        app.tabs.doc(&path).is_some_and(|doc| doc.text() == "typed\n" && doc.dirty())
    });
    assert!(!old.exists(), "the backup is named by the absolute path now");
}

#[test]
fn an_untitled_tab_is_restored_in_its_folder_after_the_folder_is_renamed() {
    let (screen, mut app) = window("untitled-moved", &[("a.txt", "a\n")]);
    untitled(&screen, &mut app, "scratch");
    backed_up(&screen, &mut app, &["scratch"]);
    let old = app.root().to_path_buf();
    let new = old.with_file_name("untitled-moved-since");
    crate::testing::rename(&old, &new);
    app.renamed(&screen.ctx, &FilePath::from(&old), &FilePath::from(&new));
    let folders = || {
        let entries = std::fs::read_dir(stash(&old)).unwrap().flatten().map(|entry| entry.path());
        let files = entries.filter(|path| path.extension().is_some_and(|e| e == "json"));
        let read = files.filter_map(|path| std::fs::read_to_string(path).ok());
        let backups = read.filter_map(|text| serde_json::from_str::<Value>(&text).ok());
        backups.map(|backup| backup["folder"].as_str().unwrap().into()).collect::<Vec<FilePath>>()
    };
    until(&screen, &mut app, |_| folders() == [FilePath::from(&new)]);
}
