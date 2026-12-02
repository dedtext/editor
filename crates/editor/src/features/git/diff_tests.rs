use std::path::Path;

use ui::button::Sidebar;
use ui::testing::{Screen, Screenshot, right_click};

use super::page::{DIFF, Scope};
use super::tests::{git_in, repository, rests};
use super::*;
use crate::testing::{click_on, draw_until, frames, opened, until};

/// Writes the lines `0` to `count` and capitalizes those at `changed`.
fn numbered(count: usize, changed: &[usize]) -> String {
    let line =
        |at| if changed.contains(&at) { format!("LINE {at}\n") } else { format!("line {at}\n") };
    (0..count).map(line).collect()
}

/// A window on a repository with changes in `a.txt` and `src/b.txt` and an untracked `src/new.txt`.
fn changed(name: &str) -> (Screen, Root) {
    let (a, b) = (numbered(60, &[]), numbered(10, &[]));
    let (screen, app) = repository(name, &[("a.txt", &a), ("src/b.txt", &b)]);
    let root = app.root().to_path_buf();
    std::fs::write(root.join("a.txt"), numbered(60, &[10, 40])).unwrap();
    std::fs::write(root.join("src/b.txt"), numbered(10, &[2])).unwrap();
    std::fs::write(root.join("src/new.txt"), numbered(8, &[])).unwrap();
    crate::testing::notice(&app, "a.txt");
    (screen, app)
}

/// Opens the diff of `path`, and waits until git has compared its files.
fn open(screen: &Screen, app: &mut Root, path: &str) -> Screenshot {
    let path = if path.is_empty() { app.root().into() } else { app.at(path) };
    until(screen, app, |app| app.extensions.git.diffs(&path));
    let Root { window, extensions, .. } = app;
    extensions.git.open_diff(window, &path);
    until(screen, app, |app| app.extensions.git.listed.is_some());
    frames(screen, app, vec![Vec::new()])
}

/// Finds the painted heading that starts with the file name `name`.
fn heading<'a>(shot: &'a Screenshot, name: &str) -> Option<&'a ui::testing::Text> {
    shot.texts.iter().find(|text| text.text.starts_with(name) && text.pos.x > 500.0)
}

fn has_line(shot: &Screenshot, line: &str) -> bool {
    shot.texts.iter().any(|text| text.text == line && text.pos.x > 640.0)
}

fn staged(app: &mut Root, name: &str) -> Option<bool> {
    let files = app.extensions.git.listed.as_ref().unwrap();
    files.1.iter().find(|file| file.path.ends_with(name)).unwrap().staged
}

#[test]
fn a_file_diff_opens_beside_the_code_and_hides_the_lines_far_from_a_change() {
    let (screen, mut app) = changed("diff-file");
    let shot = open(&screen, &mut app, "a.txt");
    assert_eq!(app.window.tabs.panes().len(), 2);
    assert_eq!(*app.window.tabs.active_path().unwrap(), app.at("a.txt"), "the code keeps the keys");
    assert!(shot.has("Diff: a.txt"), "{shot:?}");
    assert!(has_line(&shot, "LINE 10") && has_line(&shot, "line 10") && has_line(&shot, "line 13"));
    assert!(!has_line(&shot, "line 20") && shot.has("23 lines"), "{shot:?}");
    assert!(shot.has("Inline") && shot.has("Side by side"));
}

#[test]
fn a_file_diff_swaps_to_the_next_file_viewed() {
    let (screen, mut app) = changed("diff-follow");
    open(&screen, &mut app, "a.txt");
    app.open(&screen.ctx, &app.at("src/b.txt"), true);
    draw_until(&screen, &mut app, |shot| shot.has("Diff: b.txt") && has_line(shot, "LINE 2"));
}

#[test]
fn a_folder_diff_has_every_changed_file_and_scrolls_to_the_file_viewed() {
    let (screen, mut app) = changed("diff-folder");
    let shot = open(&screen, &mut app, "");
    assert!(heading(&shot, "a.txt").is_some() && heading(&shot, "b.txt").is_some(), "{shot:?}");
    let new = heading(&shot, "new.txt").expect("the untracked file");
    assert!(new.text.contains("Untracked"), "{new:?}");
    assert!(shot.has("5 lines"), "only the start of a new file shows: {shot:?}");
    app.open(&screen.ctx, &app.at("src/new.txt"), true);
    draw_until(&screen, &mut app, |shot| heading(shot, "new.txt").is_some_and(|h| h.pos.y < 80.0));
    assert!(matches!(app.extensions.git.diff.scope, Some(Scope::Folder(_))));
}

#[test]
fn a_click_on_a_heading_hides_its_file_and_another_shows_it_again() {
    let (screen, mut app) = changed("diff-fold");
    let shot = open(&screen, &mut app, "src");
    let at = heading(&shot, "b.txt").unwrap().rect.left_center() + egui::vec2(8.0, 0.0);
    let shot = frames(&screen, &mut app, vec![ui::testing::click(at), Vec::new()]);
    assert!(!has_line(&shot, "LINE 2") && !shot.has("11 lines"), "{shot:?}");
    assert!(heading(&shot, "b.txt").is_some(), "the heading stays: {shot:?}");
    let shot = frames(&screen, &mut app, vec![ui::testing::click(at), Vec::new()]);
    assert!(has_line(&shot, "LINE 2"), "{shot:?}");
}

#[test]
fn a_click_on_a_line_opens_the_file_there() {
    let (screen, mut app) = changed("diff-open");
    open(&screen, &mut app, "src");
    let shot = frames(&screen, &mut app, Vec::new());
    let line = shot.texts.iter().find(|t| t.text == "LINE 2" && t.pos.x > 640.0).unwrap();
    frames(&screen, &mut app, vec![ui::testing::click(line.rect.center()), Vec::new()]);
    let path = app.at("src/b.txt");
    until(&screen, &mut app, |app| {
        app.window.tabs.active_path() == Some(&path) && app.window.tabs.doc(&path).is_some()
    });
    frames(&screen, &mut app, vec![Vec::new(); 3]);
    let tab = app.window.tabs.tab(&path).unwrap();
    let doc = app.window.tabs.doc_of(tab).unwrap();
    assert_eq!(doc.text().char_to_line(tab.views.text.selection.1), 2);
}

#[test]
fn side_by_side_shows_the_old_line_left_of_the_new_one() {
    let (screen, mut app) = changed("diff-split");
    open(&screen, &mut app, "src/b.txt");
    let shot = click_on(&screen, &mut app, ui::icon::COLUMNS);
    drop(shot);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let place = |line: &str| {
        shot.texts.iter().find(|t| t.text == line && t.pos.x > 640.0).expect("a line").pos
    };
    let (old, new) = (place("line 2"), place("LINE 2"));
    assert!(old.x < new.x && (old.y - new.y).abs() < 1.0, "{old:?} {new:?}");
}

#[test]
fn staging_a_chunk_from_the_menu_changes_the_marks_the_counts_and_the_boxes_together() {
    let (screen, mut app) = changed("diff-stage");
    let root = app.root().to_path_buf();
    let shot = open(&screen, &mut app, "a.txt");
    let line = |shot: &Screenshot, text: &str| {
        let found = shot.texts.iter().find(|t| t.text == text && t.pos.x > 640.0);
        found.expect("a line").rect.center()
    };
    let shot = frames(&screen, &mut app, vec![right_click(line(&shot, "line 13")), Vec::new()]);
    assert!(
        shot.has("Copy") && !shot.has("Stage Chunk"),
        "an unchanged line has no chunk: {shot:?}"
    );
    frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Escape)], Vec::new()]);
    let shot = frames(&screen, &mut app, Vec::new());
    let shot = frames(&screen, &mut app, vec![right_click(line(&shot, "LINE 10")), Vec::new()]);
    frames(&screen, &mut app, vec![shot.click_top("Stage Chunk"), Vec::new()]);
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| {
        matches!(
            app.extensions.git.file_state(&path),
            Some(FileState::Changed { staged: 1, changes: 2, .. })
        )
    });
    // Every part reads the same state, so none of them lags a frame behind.
    let shot = frames(&screen, &mut app, Vec::new());
    assert_eq!(staged(&mut app, "a.txt"), None);
    assert!(shot.has("Staged 1/2"), "{shot:?}");
    let marks: Vec<bool> = app.extensions.git.changes(&path).iter().map(|c| c.staged).collect();
    assert_eq!(marks, [true, false]);
    let diff = git_in(&root, &["diff", "--cached", "-U0", "a.txt"]);
    assert!(diff.contains("+LINE 10") && !diff.contains("LINE 40"), "{diff}");
    let shot = frames(&screen, &mut app, vec![right_click(line(&shot, "LINE 10")), Vec::new()]);
    frames(&screen, &mut app, vec![shot.click_top("Unstage Chunk"), Vec::new()]);
    until(&screen, &mut app, |app| {
        matches!(app.extensions.git.file_state(&path), Some(FileState::Changed { staged: 0, .. }))
    });
    assert_eq!(git_in(&root, &["diff", "--cached"]), "");
}

/// Presses the box in the row of the sidebar that reads `name`.
fn tick(screen: &Screen, app: &mut Root, name: &str) {
    let shot = frames(screen, app, Vec::new());
    let row = shot.texts.iter().rfind(|t| t.text == name && t.pos.x < 240.0);
    let y = row.unwrap_or_else(|| panic!("{name} in {shot:?}")).rect.center().y;
    let boxes = screen.clickable();
    let square = boxes
        .iter()
        .rfind(|w| w.rect.y_range().contains(y) && w.rect.width() < 30.0 && w.rect.right() < 240.0);
    let at = square.expect("a box").rect.center();
    eprintln!(
        "BOX {at:?} {:?}",
        boxes
            .iter()
            .filter(|w| w.rect.y_range().contains(y) && w.rect.left() < 260.0)
            .map(|w| w.rect)
            .collect::<Vec<_>>()
    );
    frames(screen, app, vec![ui::testing::click(at), Vec::new()]);
}

#[test]
fn a_box_stages_a_file_and_a_new_file_moves_out_of_untracked() {
    let (screen, mut app) = changed("diff-boxes");
    let root = app.root().to_path_buf();
    let shot = open(&screen, &mut app, "");
    assert!(shot.has("TRACKED") && shot.has("UNTRACKED"), "{shot:?}");
    tick(&screen, &mut app, "new.txt");
    draw_until(&screen, &mut app, |shot| !shot.has("UNTRACKED"));
    assert_eq!(staged(&mut app, "new.txt"), Some(true));
    // The folder has one file staged and one not, so its box stages the rest.
    tick(&screen, &mut app, "src");
    until(&screen, &mut app, |app| staged(app, "b.txt") == Some(true));
    let names = git_in(&root, &["diff", "--cached", "--name-only"]);
    assert_eq!(names, "src/b.txt\nsrc/new.txt\n");
    tick(&screen, &mut app, "src");
    until(&screen, &mut app, |app| staged(app, "b.txt") == Some(false));
    assert_eq!(git_in(&root, &["diff", "--cached", "--name-only"]), "");
    draw_until(&screen, &mut app, |shot| shot.has("UNTRACKED"));
}

#[test]
fn staging_a_file_with_unsaved_changes_stages_the_text_that_the_diff_shows() {
    let (screen, mut app) = changed("diff-unsaved");
    let root = app.root().to_path_buf();
    open(&screen, &mut app, "a.txt");
    until(&screen, &mut app, |app| crate::testing::doc_text(app, "a.txt").contains("LINE 10"));
    app.text("a.txt").splice(0..6, "FIRST");
    frames(&screen, &mut app, Vec::new());
    tick(&screen, &mut app, "a.txt");
    until(&screen, &mut app, |app| staged(app, "a.txt") == Some(true));
    assert!(git_in(&root, &["show", ":a.txt"]).starts_with("FIRST\nline 1\n"));
    let disk = std::fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(disk.starts_with("line 0\n"), "the file on disk is left as it was");
}

#[test]
fn a_file_is_unstaged_in_a_repository_without_a_commit() {
    let root = crate::testing::folder("diff-unborn", &[("a.txt", "one\n")]);
    git_in(&root, &["init", "-q"]);
    git_in(&root, &["add", "."]);
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = crate::testing::app(&screen.ctx, root.clone());
    opened(&screen, &mut app, "a.txt");
    open(&screen, &mut app, "a.txt");
    assert_eq!(staged(&mut app, "a.txt"), Some(true));
    tick(&screen, &mut app, "a.txt");
    draw_until(&screen, &mut app, |shot| shot.has("UNTRACKED"));
    assert!(git_in(&root, &["status", "--porcelain"]).contains("?? a.txt"));
}

#[test]
fn the_sidebar_shows_the_changed_files_until_the_diff_closes_and_keeps_a_pick_of_files() {
    let (screen, mut app) = changed("diff-sidebar");
    open(&screen, &mut app, "a.txt");
    assert!(app.extensions.git.lists_changes(&app.window));
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(shot.has("Filter changed files"), "{shot:?}");
    click_on(&screen, &mut app, ui::icon::SIDEBAR);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.has("Hide Sidebar"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click_top("Files"), Vec::new()]);
    assert_eq!(app.extensions.git.diff.tree, Some(Sidebar::Files));
    assert!(frames(&screen, &mut app, Vec::new()).has("Filter files"));
    // The next diff that opens switches the tree again.
    open(&screen, &mut app, "src");
    assert!(app.extensions.git.lists_changes(&app.window));
    let diff = app.window.tabs.tab(DIFF).unwrap().id();
    app.ask_close_tab(diff);
    let shot = frames(&screen, &mut app, vec![Vec::new(); 2]);
    assert!(shot.has("Filter files"), "{shot:?}");
}

#[test]
fn a_change_on_disk_shows_in_the_diff_without_input() {
    let (screen, mut app) = changed("diff-disk");
    open(&screen, &mut app, "");
    let path = app.at("src/b.txt");
    assert!(app.window.tabs.doc(&path).is_none());
    std::fs::write(Path::new(&path), numbered(10, &[2, 7])).unwrap();
    crate::testing::notice(&app, "src/b.txt");
    draw_until(&screen, &mut app, |shot| {
        heading(shot, "b.txt").is_some_and(|heading| heading.text.contains("+2"))
    });
}

#[test]
fn a_drag_over_lines_selects_them_and_copy_takes_their_text() {
    let (screen, mut app) = changed("diff-copy");
    let shot = open(&screen, &mut app, "src/b.txt");
    let find = |line: &str| {
        shot.texts.iter().find(|t| t.text == line && t.pos.x > 640.0).expect("a line").rect
    };
    let (from, to) = (find("LINE 2").left_center(), find("line 3").right_center());
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let to = to + egui::vec2(4.0, 0.0);
    let events = vec![
        vec![egui::Event::PointerMoved(from), press(from, true)],
        vec![egui::Event::PointerMoved(from + egui::vec2(20.0, 4.0))],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
        vec![egui::Event::Copy],
    ];
    let mut copied = None;
    for events in events {
        let output = screen.output(events, |ui| app.draw(ui));
        copied = copied.or(output.commands.iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        }));
    }
    assert_eq!(copied.as_deref(), Some("LINE 2\nline 3"));
}

#[test]
fn an_open_diff_does_not_run_git_again_while_no_file_changes() {
    let (screen, mut app) = changed("diff-rest");
    open(&screen, &mut app, "");
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| {
        let repo = app.extensions.git.found(&path).unwrap();
        repo.state_query.is_none() && !repo.touched && !repo.stale
    });
    assert!(rests(&screen, &mut app, &path));
}

#[test]
fn a_diff_moves_to_its_own_window_and_still_follows_the_file_viewed() {
    let (screen, mut app) = changed("diff-popout");
    open(&screen, &mut app, "a.txt");
    let view = app.window.tabs.tab(DIFF).unwrap().id();
    assert!(app.window.pops_out(view));
    app.pop_out(&screen.ctx, view, None, None);
    frames(&screen, &mut app, vec![Vec::new()]);
    assert!(app.window.docks(view));
    assert!(app.extensions.git.lists_changes(&app.window), "the sidebar keeps the changed files");
    app.open(&screen.ctx, &app.at("src/b.txt"), true);
    let path = app.at("src/b.txt");
    until(&screen, &mut app, |app| {
        app.extensions.git.diff.scope == Some(Scope::File(path.clone()))
    });
    open(&screen, &mut app, "src");
    let diffs = app.window.tabs.iter().filter(|tab| tab.path() == DIFF).count();
    assert!(diffs == 1 && app.window.docks(view), "the diff that is open is used again");
}

#[test]
fn a_chunk_of_a_renamed_file_with_crlf_lines_stages_only_itself() {
    let text = numbered(30, &[]).replace('\n', "\r\n");
    // Git for Windows commits these lines with LF where no attribute says to keep them.
    let files = [(".gitattributes", "*.txt -text\n"), ("a.txt", "one\n"), ("old.txt", &text)];
    let (screen, mut app) = repository("diff-crlf", &files);
    let root = app.root().to_path_buf();
    git_in(&root, &["mv", "old.txt", "new name.txt"]);
    let edited = numbered(30, &[3, 20]).replace('\n', "\r\n");
    std::fs::write(root.join("new name.txt"), &edited).unwrap();
    crate::testing::notice(&app, "new name.txt");
    open(&screen, &mut app, "new name.txt");
    let file = |app: &Root| {
        let files = &app.extensions.git.listed.as_ref().unwrap().1;
        files.iter().find(|file| file.path.ends_with("new name.txt")).cloned()
    };
    until(&screen, &mut app, |app| file(app).is_some_and(|file| file.counts() == (2, 2)));
    let changed = file(&app).unwrap();
    let Root { window, extensions, .. } = &mut app;
    extensions.git.stage_chunk(window, &changed, 1);
    until(&screen, &mut app, |app| {
        file(app).is_some_and(|file| {
            file.staged.is_none() && {
                let read::Body::Lines(found) = &file.body else { return false };
                found.staged() == 1
            }
        })
    });
    let staged = git_in(&root, &["show", ":new name.txt"]);
    assert_eq!(staged, numbered(30, &[20]).replace('\n', "\r\n"));
    // The box takes the rename out of the index under both of its paths.
    let changed = file(&app).unwrap();
    let Root { window, extensions, .. } = &mut app;
    extensions.git.stage_files(window, &[&changed], false);
    until(&screen, &mut app, |app| file(app).is_some_and(|file| file.untracked()));
    assert_eq!(git_in(&root, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn a_deleted_file_and_a_binary_one_are_listed_and_staged() {
    let (screen, mut app) = changed("diff-deleted");
    let root = app.root().to_path_buf();
    std::fs::remove_file(root.join("src/b.txt")).unwrap();
    std::fs::write(root.join("a.txt"), b"a\0b").unwrap();
    crate::testing::notice(&app, "a.txt");
    crate::testing::notice(&app, "src/b.txt");
    // No tab has either file, so both are read from the disk.
    let tab = app.window.tabs.tab(&app.at("a.txt")).unwrap().id();
    app.ask_close_tab(tab);
    open(&screen, &mut app, "");
    draw_until(&screen, &mut app, |shot| shot.has("Binary file") && shot.has("b.txtsrc−10"));
    tick(&screen, &mut app, "b.txt");
    until(&screen, &mut app, |app| staged(app, "b.txt") == Some(true));
    assert_eq!(git_in(&root, &["diff", "--cached", "--name-status"]), "D\tsrc/b.txt\n");
}
