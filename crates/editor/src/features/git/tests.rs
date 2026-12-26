use std::path::Path;

use ui::testing::{Screen, press};

use super::*;
use crate::filetype::Kind;
use crate::testing::{app, draw_until, folder, frames, opened, serve, soon, until};
use crate::window::On;

/// Runs `git` with `args` in `root` as a test's own author.
fn git_output(root: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git")
        .args(["-c", "user.name=Mira Chen", "-c", "user.email=mira@example.com"])
        .args(["-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap()
}

/// Runs `git` with `args` in `root` as a test's own author, and gives what it printed.
pub(super) fn git_in(root: &Path, args: &[&str]) -> String {
    let output = git_output(root, args);
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A window on a repository of `files` that opens `a.txt` once git has found it.
pub(super) fn repository(name: &str, files: &[(&str, &str)]) -> (Screen, Root) {
    let root = folder(name, files);
    git_in(&root, &["init", "-q"]);
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-qm", "Start the notes"]);
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, root);
    until(&screen, &mut app, |app| app.extensions.tree.walked.is_some());
    let path = app.at("a.txt");
    opened(&screen, &mut app, "a.txt");
    until(&screen, &mut app, |app| app.extensions.git.state(&path).is_some());
    (screen, app)
}

#[test]
fn conflicts_are_found_by_their_whole_runs_of_markers() {
    let text =
        "a\n<<<<<<< HEAD\nours\n||||||| base\nold\n=======\ntheirs\n>>>>>>> feat\nb\n<<<<<<< x\n";
    assert_eq!(conflicts(text), [Conflict { start: 1, middle: 5, end: 7, base: Some(3) }]);
    assert_eq!(conflicts("=======\n>>>>>>> x\n"), []);
}

#[test]
fn accepting_takes_one_side_or_both_and_leaves_the_base_out() {
    let lines =
        ["<<<<<<< HEAD", "ours", "||||||| base", "old", "=======", "theirs", ">>>>>>> feat"];
    let conflict = Conflict { start: 0, middle: 4, end: 6, base: Some(2) };
    assert_eq!(accepted(&lines, &conflict, 0), ["ours"]);
    assert_eq!(accepted(&lines, &conflict, 1), ["theirs"]);
    assert_eq!(accepted(&lines, &conflict, 2), ["ours", "theirs"]);
}

#[test]
fn the_status_line_shows_the_branch_after_git_answers() {
    let (screen, mut app) = repository("git-branch", &[("a.txt", "one\n")]);
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(shot.has("main"), "{shot:?}");
}

#[test]
fn the_status_line_shows_the_branch_of_the_folder_while_no_file_is_open() {
    let root = folder("git-branch-folder", &[("a.txt", "one\n")]);
    git_in(&root, &["init", "-q"]);
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-qm", "Start the notes"]);
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, root);
    assert!(app.window.tabs.active_path().is_none());
    draw_until(&screen, &mut app, |shot| shot.has("main"));
    assert!(app.has_branch());
}

#[test]
fn the_palette_offers_the_commands_of_a_diff_only_on_a_changed_file() {
    let (screen, mut app) = repository("git-palette", &[("a.txt", "one\n")]);
    let commands = ["Open Diff", "Next Change", "Previous Change", "Discard Changes in File"];
    let palette = |app: &mut Root| {
        app.extensions.palette.start(">", None);
        frames(&screen, app, vec![vec![], vec![]])
    };
    let shot = palette(&mut app);
    assert!(shot.has("Go to Line…") && !commands.iter().any(|name| shot.has(name)), "{shot:?}");
    app.extensions.palette.open = false;
    std::fs::write(app.root().join("a.txt"), "two\n").unwrap();
    until(&screen, &mut app, |app| app.has_diff() && app.has_unstaged());
    let shot = palette(&mut app);
    assert!(commands.iter().all(|name| shot.has(name)), "{shot:?}");
}

#[cfg(unix)]
#[test]
fn the_status_line_shows_the_branch_of_a_terminals_folder() {
    let (screen, mut app) = repository("git-branch-terminal", &[("a.txt", "one\n")]);
    app.run_command(&screen.ctx, crate::window::Command::NewTerminal, On::Shown);
    let path = app.window.tabs.active_path().cloned().unwrap_or_default();
    assert!(crate::features::terminal::owns(&path));
    draw_until(&screen, &mut app, |shot| shot.has("main"));
    assert!(app.has_branch());
}

#[test]
fn a_repository_whose_find_answers_a_frame_before_it_ends_is_kept() {
    let (screen, mut app) = repository("git-early", &[("a.txt", "one\n")]);
    let (path, root) = (app.at("a.txt"), app.root().to_path_buf());
    let (git, found) =
        (&mut app.extensions.git, (root.clone(), root.join(".git"), root.join(".git")));
    (git.folders, git.repos) = Default::default();
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let work = Work::start(&screen.ctx, None, move |job| {
        job.send(Some(found));
        _ = ended.recv();
        Ok(())
    });
    git.finding.insert(root.clone(), Some(work));
    soon(|| {
        git.take_found(&screen.ctx);
        git.folders.contains_key(&root)
    });
    drop(end);
    until(&screen, &mut app, |app| app.extensions.git.finding.is_empty());
    assert!(app.extensions.git.tracks(&path));
}

#[test]
fn the_branch_starts_the_line_without_a_server_and_stands_under_the_editors_left_side_with_one() {
    let (screen, mut app) = repository("git-server", &[("a.txt", "one\n"), ("b.rs", "\n")]);
    let bare = frames(&screen, &mut app, Vec::new()).at("main").x;
    assert!(bare < 40.0, "{bare}");
    serve(&screen, &mut app, Kind::Rust, &["sleep", "60"]);
    opened(&screen, &mut app, "b.rs");
    draw_until(&screen, &mut app, |shot| shot.has("main") && shot.starts("rust-analyzer"));
    let shot = frames(&screen, &mut app, Vec::new());
    let served = shot.at("main").x;
    assert!((240.0..=270.0).contains(&served), "{served}");
    assert!(shot.text_starting("rust-analyzer").pos.x < 240.0, "{shot:?}");
    let edge = egui::pos2(239.0, 300.0);
    frames(&screen, &mut app, ui::testing::drag_frames(edge, edge + egui::vec2(60.0, 0.0)));
    let shot = frames(&screen, &mut app, Vec::new());
    assert!((shot.at("main").x - served - 60.0).abs() < 2.0, "{} {served}", shot.at("main").x);
}

#[test]
fn a_file_outside_a_repository_shows_no_branch_and_offers_no_switch() {
    let (screen, mut app) = crate::testing::opened_in("git-none", &[("a.txt", "one\n")], "a.txt");
    let shot = frames(&screen, &mut app, vec![Vec::new(); 3]);
    assert!(!shot.has("main"), "{shot:?}");
    assert!(!app.runs(Command::SwitchBranch, On::Shown));
    for command in [Command::SwitchBranch, Command::NextChange, Command::DiscardChanges] {
        assert!(!app.offers(command, On::Shown), "{command:?}");
    }
}

#[test]
fn a_commit_made_outside_the_editor_shows_without_input() {
    let (screen, mut app) = repository("git-outside", &[("a.txt", "one\n")]);
    let path = app.at("a.txt");
    app.text("a.txt").splice(0..3, "ONE");
    until(&screen, &mut app, |app| !app.extensions.git.changes(&path).is_empty());
    std::fs::write(&path, "ONE\n").unwrap();
    git_in(app.root(), &["commit", "-qam", "outside"]);
    until(&screen, &mut app, |app| app.extensions.git.changes(&path).is_empty());
}

#[test]
fn a_push_made_outside_the_editor_clears_the_commits_ahead_without_input() {
    let (screen, mut app) = repository("git-push", &[("a.txt", "one\n")]);
    let (path, root) = (app.at("a.txt"), app.root().to_path_buf());
    let remote = folder("git-push-remote", &[]);
    git_in(&remote, &["init", "-q", "--bare"]);
    git_in(&root, &["remote", "add", "origin", &FilePath::from(remote.as_path())]);
    git_in(&root, &["push", "-qu", "origin", "main"]);
    git_in(&root, &["commit", "-q", "--allow-empty", "-m", "Add a line"]);
    let ahead = |app: &Root| app.extensions.git.state(&path).map(|state| state.status.ahead);
    until(&screen, &mut app, |app| ahead(app) == Some(1));
    // The watch has to know the upstream's ref before the push for the push to be what it finds.
    std::thread::sleep(POLL * 2);
    frames(&screen, &mut app, Vec::new());
    git_in(&root, &["push", "-q"]);
    until(&screen, &mut app, |app| ahead(app) == Some(0));
}

#[test]
fn a_remote_not_named_origin_is_found_for_a_branch_with_and_without_an_upstream() {
    let (screen, mut app) = repository("git-remote", &[("a.txt", "one\n")]);
    let (path, root) = (app.at("a.txt"), app.root().to_path_buf());
    let url = |name: &str| format!("https://github.com/o/{name}.git");
    for name in ["private", "github"] {
        git_in(&root, &["remote", "add", name, &url(name)]);
    }
    let remote = |app: &Root| app.extensions.git.state(&path).and_then(|s| s.remote.clone());
    until(&screen, &mut app, |app| remote(app) == Some(url("private")));
    git_in(&root, &["config", "branch.main.remote", "github"]);
    until(&screen, &mut app, |app| remote(app) == Some(url("github")));
}

#[test]
fn edits_are_found_as_hunks_against_the_index() {
    let (screen, mut app) = repository("git-hunks", &[("a.txt", "one\ntwo\nthree\n")]);
    let path = app.at("a.txt");
    app.text("a.txt").splice(4..7, "TWO\nmore");
    until(&screen, &mut app, |app| !app.extensions.git.changes(&path).is_empty());
    let hunks = Arc::clone(&app.extensions.git.bases[&path].hunks);
    assert_eq!(*hunks, [Hunk { old: 1..2, new: 1..3 }]);
    assert!(app.runs(Command::NextChange, On::Shown));
}

#[test]
fn discarding_puts_back_the_index_and_undo_brings_the_changes_back() {
    let (screen, mut app) = repository("git-discard", &[("a.txt", "one\ntwo\n")]);
    let path = app.at("a.txt");
    app.text("a.txt").splice(0..3, "ONE");
    until(&screen, &mut app, |app| !app.extensions.git.changes(&path).is_empty());
    assert!(app.runs(Command::DiscardChanges, On::Shown));
    app.run_command(&screen.ctx, Command::DiscardChanges, On::Shown);
    let shot = frames(&screen, &mut app, vec![Vec::new(); 2]);
    assert!(shot.has("Discard changes?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Discard")]);
    assert_eq!(crate::testing::doc_text(&app, "a.txt"), "one\ntwo\n");
    app.text("a.txt").undo(false);
    assert_eq!(crate::testing::doc_text(&app, "a.txt"), "ONE\ntwo\n");
}

#[test]
fn a_branch_picked_from_switch_branch_is_checked_out() {
    let (screen, mut app) = repository("git-switch", &[("a.txt", "one\n")]);
    git_in(app.root(), &["branch", "spike"]);
    app.run_command(&screen.ctx, Command::SwitchBranch, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("spike"));
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::Text("spike".into())]]);
    assert!(shot.has(ui::icon::CHECK) || shot.has("spike"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    let root = app.root().to_path_buf();
    until(&screen, &mut app, |_| git_in(&root, &["branch", "--show-current"]).trim() == "spike");
    draw_until(&screen, &mut app, |shot| shot.has("spike"));
}

#[test]
fn a_remotes_branch_is_followed_where_another_remote_has_one_of_the_same_name() {
    let (screen, mut app) = repository("git-switch-remote", &[("a.txt", "one\n")]);
    let root = app.root().to_path_buf();
    for name in ["github", "private"] {
        git_in(&root, &["remote", "add", name, &format!("https://github.com/o/{name}.git")]);
        git_in(&root, &["update-ref", &format!("refs/remotes/{name}/spike"), "HEAD"]);
    }
    let current = || git_in(&root, &["branch", "--show-current"]).trim().to_string();
    let switch = |app: &mut Root, branch: &str| {
        app.extensions.git.list_branches(&screen.ctx, &root);
        until(&screen, app, |app| app.extensions.git.branches.is_some());
        app.extensions.git.switch(&screen.ctx, &root, branch);
        until(&screen, app, |app| app.extensions.git.switching.is_none());
    };
    switch(&mut app, "private/spike");
    assert_eq!(current(), "spike");
    assert_eq!(git_in(&root, &["config", "branch.spike.remote"]).trim(), "private");
    switch(&mut app, "main");
    assert_eq!(current(), "main");
    switch(&mut app, "private/spike");
    assert_eq!(current(), "spike");
}

#[cfg(unix)]
/// Opens a repository and starts a switch to `spike` that a hook blocks.
fn switching(name: &str) -> (Screen, Root, std::path::PathBuf) {
    let (screen, mut app) = repository(name, &[("a.txt", "one\n")]);
    let root = app.root().to_path_buf();
    git_in(&root, &["branch", "spike"]);
    let hooks = root.join(".git/slow");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    let test = std::process::id();
    let wait = format!("while [ ! -e .git/go ]; do kill -0 {test} || exit 1; sleep 0.05; done");
    std::fs::write(&hook, format!("#!/bin/sh\n{wait}\n")).unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git_in(&root, &["config", "core.hooksPath", &crate::workspace::paths::native(&hooks)]);
    app.extensions.git.switch(&screen.ctx, &root, "spike");
    draw_until(&screen, &mut app, |shot| shot.has("Switching to spike"));
    (screen, app, root)
}

#[cfg(unix)]
#[test]
fn a_slow_switch_shows_where_it_goes_until_it_ends_and_refuses_another() {
    let (screen, mut app, root) = switching("git-slow-switch");
    app.extensions.git.switch(&screen.ctx, &root, "main");
    std::fs::write(root.join(".git/go"), "").unwrap();
    draw_until(&screen, &mut app, |shot| shot.has("spike"));
    assert!(app.extensions.git.switching.is_none());
    assert_eq!(git_in(&root, &["branch", "--show-current"]).trim(), "spike");
}

#[cfg(unix)]
#[test]
fn a_click_on_a_switch_that_runs_asks_to_stop_it() {
    let (screen, mut app, _) = switching("git-stop-switch");
    let shot = frames(&screen, &mut app, Vec::new());
    let shot = frames(&screen, &mut app, vec![shot.click("Switching to spike"), Vec::new()]);
    assert!(shot.has("Stop switching to `spike`?"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Stop"), Vec::new()]);
    assert!(app.extensions.git.switching.is_none());
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(!shot.has("Switching to spike"), "{shot:?}");
}

#[test]
fn the_caret_lines_commit_shows_its_author() {
    let (screen, mut app) = repository("git-blame", &[("a.txt", "one\ntwo\n")]);
    draw_until(&screen, &mut app, |shot| shot.has("Mira Chen · just now"));
}

/// Puts the caret at `at` in `a.txt`.
fn caret_at(app: &mut Root, at: usize) {
    app.text("a.txt").set_selection((at, at));
}

#[test]
fn the_commit_stays_in_every_frame_as_the_caret_moves_and_the_text_is_edited() {
    let (screen, mut app) = repository("git-steady", &[("a.txt", "one\ntwo\nthree\n")]);
    draw_until(&screen, &mut app, |shot| shot.has("Mira Chen · just now"));
    for at in [4, 8, 0] {
        caret_at(&mut app, at);
        let shot = frames(&screen, &mut app, Vec::new());
        assert!(shot.starts("Mira Chen"), "{at}: {:?}", shot.texts());
    }
    app.text("a.txt").splice(0..0, "new\n");
    caret_at(&mut app, 4);
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(shot.starts("Mira Chen"), "{shot:?}");
    caret_at(&mut app, 0);
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(!shot.starts("Mira Chen"), "{shot:?}");
    let path = app.at("a.txt");
    assert!(app.extensions.git.bases[&path].blaming.is_none());
}

#[test]
fn a_commit_outside_the_editor_gives_its_lines_their_new_commit() {
    let (screen, mut app) = repository("git-reblame", &[("a.txt", "one\ntwo\n")]);
    draw_until(&screen, &mut app, |shot| shot.starts("Mira Chen"));
    let before = app.extensions.git.noted.clone().unwrap();
    std::fs::write(app.at("a.txt"), "ONE\ntwo\n").unwrap();
    let root = app.root().to_path_buf();
    git_in(&root, &["commit", "-qam", "Again"]);
    caret_at(&mut app, 0);
    let head = git_in(&root, &["rev-parse", "HEAD"]);
    until(&screen, &mut app, |app| {
        app.extensions.git.noted.as_ref().is_some_and(|blame| blame.hash == head.trim())
    });
    caret_at(&mut app, 4);
    frames(&screen, &mut app, Vec::new());
    assert_eq!(app.extensions.git.noted.as_ref(), Some(&before));
}

#[test]
fn a_file_past_the_diff_size_is_neither_compared_nor_blamed() {
    let (screen, mut app) =
        repository("git-large", &[("a.txt", "one\n"), ("b.txt", "one\ntwo\nthree\n")]);
    app.shared.limits.diff_size = 8;
    opened(&screen, &mut app, "b.txt");
    frames(&screen, &mut app, vec![Vec::new(); 3]);
    let path = app.at("b.txt");
    assert!(app.extensions.git.state(&path).is_some());
    assert!(!app.extensions.git.bases.contains_key(&path));
}

#[test]
fn a_conflict_is_counted_and_its_file_counts_no_diagnostics() {
    let (screen, mut app) = repository("git-conflict", &[("a.txt", "one\n")]);
    let root = app.root().to_path_buf();
    git_in(&root, &["switch", "-qc", "feat"]);
    std::fs::write(root.join("a.txt"), "feat\n").unwrap();
    git_in(&root, &["commit", "-qam", "Feat"]);
    git_in(&root, &["switch", "-q", "main"]);
    std::fs::write(root.join("a.txt"), "main\n").unwrap();
    git_in(&root, &["commit", "-qam", "Main"]);
    let merged = git_output(&root, &["merge", "feat"]);
    assert!(!merged.status.success());
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| app.extensions.git.conflicted().any(|(p, _)| *p == path));
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(shot.has("Merging"), "{shot:?}");
}

#[test]
fn the_code_view_marks_the_changes_and_a_revert_puts_back_the_index() {
    let (screen, mut app) = repository("git-marks", &[("a.txt", "one\ntwo\nthree\n")]);
    app.text("a.txt").splice(4..7, "TWO");
    let path = app.at("a.txt");
    let changes = |app: &Root| app.extensions.git.bases.get(&path).map(|b| Arc::clone(&b.changes));
    until(&screen, &mut app, |app| changes(app).is_some_and(|c| !c.is_empty()));
    let changes = changes(&app).unwrap();
    assert_eq!(
        *changes,
        [ui::code::Change { lines: 1..2, old: vec!["two".into()], staged: false }]
    );
    let view = app.view("a.txt");
    let Root { window, extensions, .. } = &mut app;
    extensions.git.revert(window, view, 0);
    assert_eq!(crate::testing::doc_text(&app, "a.txt"), "one\ntwo\nthree\n");
}

#[test]
fn a_revert_below_accents_replaces_only_its_own_lines() {
    let (screen, mut app) = repository("git-accents", &[("a.txt", "éé\ntwo\né\n")]);
    app.text("a.txt").splice(5..8, "TWO");
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| {
        app.extensions.git.bases.get(&path).is_some_and(|b| !b.changes.is_empty())
    });
    let view = app.view("a.txt");
    let Root { window, extensions, .. } = &mut app;
    extensions.git.revert(window, view, 0);
    assert_eq!(crate::testing::doc_text(&app, "a.txt"), "éé\ntwo\né\n");
}

#[test]
fn a_branch_line_without_counts_reads_as_neither_ahead_nor_behind() {
    let counts = |printed: &str| {
        let status = parse::status(printed);
        (status.ahead, status.behind)
    };
    assert_eq!(counts("# branch.ab +2 -1\0"), (2, 1));
    assert_eq!(counts("# branch.ab \0"), (0, 0));
}

#[test]
fn a_click_on_a_conflicts_key_offers_to_accept_a_side() {
    let (screen, mut app) = repository("git-accept", &[("a.txt", "one\n")]);
    let root = app.root().to_path_buf();
    // Git for Windows writes the conflict with CRLF, as this setting makes every git do.
    git_in(&root, &["config", "core.autocrlf", "true"]);
    git_in(&root, &["switch", "-qc", "feat"]);
    std::fs::write(root.join("a.txt"), "feat é\n").unwrap();
    git_in(&root, &["commit", "-qam", "Feat"]);
    git_in(&root, &["switch", "-q", "main"]);
    std::fs::write(root.join("a.txt"), "main é\n").unwrap();
    git_in(&root, &["commit", "-qam", "Main"]);
    let merged = git_output(&root, &["merge", "feat"]);
    assert!(!merged.status.success());
    crate::testing::notice(&app, "a.txt");
    draw_until(&screen, &mut app, |shot| {
        shot.has(ui::icon::GIT_DIFF) && shot.starts("<<<<<<< HEAD")
    });
    let shot = frames(&screen, &mut app, Vec::new());
    frames(&screen, &mut app, vec![shot.click_top(ui::icon::GIT_DIFF)]);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.has("Accept Incoming"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click_top("Accept Incoming")]);
    assert_eq!(crate::testing::doc_text(&app, "a.txt"), "feat é\r\n");
}

/// Waits until the state in git of `file` is `expected`.
fn until_state(screen: &Screen, app: &mut Root, file: &str, expected: Option<FileState>) {
    let path = app.at(file);
    let mut last = None;
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        until(screen, app, |app| {
            last = app.extensions.git.file_state(&path);
            last == expected
        });
    }));
    assert!(found.is_ok(), "{file} stayed at {last:?} and not {expected:?}");
}

/// Expects counts with `staged` of the `changes` staged.
fn counts(added: usize, removed: usize, (staged, changes): (usize, usize)) -> Option<FileState> {
    Some(FileState::Changed { added, removed, staged, changes })
}

#[test]
fn a_file_counts_its_changes_since_the_last_commit_and_marks_those_that_are_staged() {
    let (screen, mut app) = repository("git-staged", &[("a.txt", "one\ntwo\nthree\nfour\n")]);
    let root = app.root().to_path_buf();
    until_state(&screen, &mut app, "a.txt", None);
    app.text("a.txt").splice(0..3, "ONE");
    until_state(&screen, &mut app, "a.txt", counts(1, 1, (0, 1)));
    std::fs::write(root.join("a.txt"), "ONE\ntwo\nthree\nfour\n").unwrap();
    git_in(&root, &["add", "a.txt"]);
    until_state(&screen, &mut app, "a.txt", counts(1, 1, (1, 1)));
    app.text("a.txt").splice(14..18, "FOUR");
    until_state(&screen, &mut app, "a.txt", counts(2, 2, (1, 2)));
    let marks: Vec<_> = app.extensions.git.changes(&app.at("a.txt")).to_vec();
    let marks: Vec<_> = marks.into_iter().map(|c| (c.lines, c.staged)).collect();
    assert_eq!(marks, [(0..1, true), (3..4, false)]);
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(shot.has("+2") && shot.has("−2") && shot.has("Staged 1/2"), "{shot:?}");
    assert!(shot.at("main").x < shot.at("+2").x);
}

#[test]
fn a_new_file_is_untracked_without_marks_until_it_is_staged() {
    let (screen, mut app) = repository("git-untracked", &[("a.txt", "one\n")]);
    let root = app.root().to_path_buf();
    std::fs::write(root.join("new.txt"), "one\ntwo\n").unwrap();
    crate::testing::notice(&app, "new.txt");
    opened(&screen, &mut app, "new.txt");
    until_state(&screen, &mut app, "new.txt", Some(FileState::Untracked));
    assert!(app.extensions.git.changes(&app.at("new.txt")).is_empty());
    assert!(frames(&screen, &mut app, Vec::new()).has("Untracked"));
    git_in(&root, &["add", "new.txt"]);
    until_state(&screen, &mut app, "new.txt", counts(2, 0, (1, 1)));
    assert!(app.extensions.git.changes(&app.at("new.txt")).is_empty());
}

#[test]
fn a_file_in_conflict_says_so_in_the_status_line() {
    let (screen, mut app) = repository("git-conflict-state", &[("a.txt", "one\n")]);
    let root = app.root().to_path_buf();
    git_in(&root, &["switch", "-qc", "feat"]);
    std::fs::write(root.join("a.txt"), "feat\n").unwrap();
    git_in(&root, &["commit", "-qam", "Feat"]);
    git_in(&root, &["switch", "-q", "main"]);
    std::fs::write(root.join("a.txt"), "main\n").unwrap();
    git_in(&root, &["commit", "-qam", "Main"]);
    assert!(!git_output(&root, &["merge", "feat"]).status.success());
    until_state(&screen, &mut app, "a.txt", Some(FileState::Conflict));
    assert!(frames(&screen, &mut app, Vec::new()).has("Conflict"));
}

/// Whether git does not run in the repository of `path` for longer than the wait between two looks.
pub(super) fn rests(screen: &Screen, app: &mut Root, path: &str) -> bool {
    let query_time = |app: &Root| app.extensions.git.found(path).map(|repo| repo.asked_at);
    // The notice of the files that the test wrote can come late and runs git once more.
    (0..2).any(|_| {
        let before = query_time(app);
        let end = Instant::now() + POLL + Duration::from_millis(300);
        while Instant::now() < end {
            frames(screen, app, Vec::new());
            std::thread::sleep(Duration::from_millis(20));
        }
        query_time(app) == before
    })
}

#[test]
fn git_does_not_run_again_while_no_file_changes() {
    let (screen, mut app) = repository("git-rest", &[("a.txt", "one\n")]);
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| {
        let git = &app.extensions.git;
        git.found(&path).is_some_and(|repo| repo.state_query.is_none() && !repo.touched)
    });
    assert!(rests(&screen, &mut app, &path));
}
