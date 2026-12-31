use egui::Modifiers;
use ui::testing::Screen;

use crate::system::work;
use crate::testing::{
    app, bare, click_on, draw_until, folder, frames, ground, keyed, opened, selection, soon, until,
};
use crate::window::{Command, On, Root};
use crate::workspace::FilePath;

/// Matches `query` in `text` as the file `a.txt`.
fn find_hits(query: &ui::code::Query, text: &str, stored: usize) -> crate::features::search::Hits {
    let regex = query.pattern().unwrap();
    let stored = std::sync::atomic::AtomicUsize::new(stored);
    crate::features::search::hits("a.txt", None, text, (query, &regex), &stored)
}

#[test]
fn a_match_is_placed_by_line_and_char_with_the_lines_around_it() {
    let query = ui::code::Query { text: "née".into(), ..Default::default() };
    let found = find_hits(&query, "a\nb\nc\nnée x NÉE\r\nd\ne\nf\n", 0);
    assert_eq!(found.total, 2);
    assert_eq!((found.hits[1].start, found.hits[1].end), ((3, 6), (3, 9)));
    assert_eq!(found.hits[1].text, "NÉE");
    let lines: Vec<(usize, &str)> = found.lines.iter().map(|(n, l)| (*n, l.as_str())).collect();
    assert_eq!(lines, [(2, "c"), (3, "née x NÉE"), (4, "d")]);
}

#[test]
fn a_search_counts_every_match_but_stores_at_most_max_hits_of_all_files() {
    let query = ui::code::Query { text: "x".into(), ..Default::default() };
    let text = "x\n".repeat(crate::features::search::MAX_HITS + 10);
    let first = find_hits(&query, &text, 0);
    assert_eq!(
        (first.total, first.hits.len()),
        (crate::features::search::MAX_HITS + 10, crate::features::search::MAX_HITS)
    );
    let second = find_hits(&query, "x x\n", crate::features::search::MAX_HITS + 10);
    assert_eq!((second.total, second.hits.len(), second.lines.len()), (2, 0, 0));
}

#[test]
fn a_replacement_fills_in_the_groups_of_a_regular_expression_from_its_line() {
    let query = ui::code::Query { text: r"\b(\w+)_id\b".into(), regex: true, ..Default::default() };
    let found = find_hits(&query, "let user_id = group_id;\n", 0);
    let regex = query.pattern().unwrap();
    let replaced: Vec<String> = (found.hits.iter())
        .map(|hit| crate::features::search::replacement(&found, hit, (&query, &regex), "${1}Id"))
        .collect();
    assert_eq!(replaced, ["userId", "groupId"]);
}

#[test]
fn a_search_reads_open_files_and_leaves_out_ignored_filtered_and_binary_ones() {
    let files = [
        (".gitignore", "target/\n"),
        ("a.txt", "foo\n"),
        ("target/b.txt", "foo\n"),
        ("c.bin", "foo\0\n"),
        ("d.md", "foo\n"),
        ("src/e.txt", "foo\n"),
        ("g.txt", "foo\n"),
    ];
    let root = folder("search-corpus", &files);
    let mut listing = crate::workspace::files::Listing::default();
    listing.add(
        crate::workspace::files::list(&root, usize::MAX, &|| false).unwrap(),
        &FilePath::from(&root),
    );
    let at = |path| FilePath::from(root.join(path));
    let (a, e) = (at("a.txt"), at("src/e.txt"));
    // An open file past the largest searched is left out, rather than read as it is on disk.
    let large = "foo\n".repeat(crate::features::search::LARGEST as usize / 4 + 1);
    let open =
        [(a.clone(), (3, ropey::Rope::from("foo foo\n"))), (at("g.txt"), (4, large.into()))].into();
    let folders = vec![root.clone()];
    let corpus = crate::features::search::Corpus {
        folders,
        walked: listing.files,
        opened: Default::default(),
        open,
    };
    let query = ui::code::Query { text: "foo".into(), ..Default::default() };
    let mut work = work::Work::start(&egui::Context::default(), None, move |job| {
        crate::features::search::search(&corpus, &query, "!*.md", job)
    });
    let mut found = Vec::new();
    soon(|| {
        found.extend(work.take().into_iter().flatten());
        work.outcome().is_some()
    });
    found.sort_by(|a, b| a.path.cmp(&b.path));
    let files: Vec<_> = found.iter().map(|h| (h.path.as_str(), h.version, h.total)).collect();
    assert_eq!(files, [(a.as_str(), Some(3), 2), (e.as_str(), None, 1)]);
}

/// A window on a folder of `files` with the walk done.
fn workspace(name: &str, files: &[(&str, &str)]) -> (Screen, Root) {
    let screen = Screen::new(egui::vec2(1000.0, 600.0));
    let mut app = app(&screen.ctx, folder(name, files));
    draw_until(&screen, &mut app, |shot| shot.has("c.txt"));
    (screen, app)
}

/// The files of a workspace in which `foo` matches three times in two files.
const FOO: [(&str, &str); 3] =
    [("a.txt", "alpha\nfoo bar\n"), ("src/b.txt", "foo\nfoo\n"), ("c.txt", "nothing\n")];

/// Presses ⇧⌘F, types `query`, and paints until the search counts `matches` in `files`.
fn find_everywhere(screen: &Screen, app: &mut Root, query: &str, (matches, files): (usize, usize)) {
    let find = ui::testing::key(egui::Key::F, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(screen, app, vec![vec![find], vec![egui::Event::Text(query.into())]]);
    until(screen, app, |app| app.extensions.search.counts() == Some((matches, files)));
}

/// Presses ⇧⌘H, types `text`, and confirms that it replaces every match.
fn replace_everywhere(screen: &Screen, app: &mut Root, text: &str) {
    let replace = ui::testing::key(egui::Key::H, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(screen, app, vec![vec![replace], vec![egui::Event::Text(text.into())]]);
    click_on(screen, app, "Replace all");
    click_on(screen, app, "Replace");
}

#[test]
fn find_in_workspace_lists_the_matches_of_each_file_and_the_tree_shows_only_their_files() {
    let (screen, mut app) = workspace("find-workspace", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Find: foo") && shot.has("a.txt") && shot.has("b.txt"));
    // The search's tab leads with a magnifying glass where a file's tab has the file's glyph.
    let (label, lens) = (shot.find("Find: foo").rect, ui::icon::MAGNIFYING_GLASS);
    let leads = |t: &&ui::testing::Text| {
        t.text == lens && (t.rect.center().y - label.center().y).abs() < 4.0
    };
    assert!(shot.texts.iter().filter(leads).any(|t| t.rect.right() <= label.left()), "{shot:?}");
    assert!(!shot.has("c.txt"), "the tree shows a file without matches");
    assert!(shot.has("alpha\nfoo bar"), "an excerpt leaves out the line before its match");
}

#[test]
fn the_arrows_move_through_the_tree_of_find_in_workspace_and_escape_goes_back_to_its_query() {
    let (screen, mut app) = workspace("find-tree-keys", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    let focus = ui::testing::key(egui::Key::E, Modifiers::COMMAND | Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![focus]]);
    let selected = ground(&shot, "src");
    assert!(selected.is_some(), "the first row under the header is selected");
    let shot = keyed(&screen, &mut app, &[egui::Key::ArrowDown], Modifiers::NONE);
    assert_eq!(ground(&shot, "b.txt"), selected);
    assert_ne!(ground(&shot, "src"), selected);
    let escape = vec![ui::testing::key(egui::Key::Escape, Modifiers::NONE)];
    frames(&screen, &mut app, vec![escape, vec![egui::Event::Text("d".into())]]);
    // The query takes the focus with its text selected, as ⇧⌘F gives it, so the key replaces it.
    draw_until(&screen, &mut app, |shot| shot.has("Find: d"));
}

#[test]
fn a_click_on_a_file_in_the_tree_of_find_in_workspace_scrolls_its_page_to_the_file() {
    let names: Vec<String> = (0..12).map(|k| format!("f{k:02}.txt")).collect();
    let mut files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "foo\n")).collect();
    files.push(("c.txt", "nothing\n"));
    let (screen, mut app) = workspace("find-tree-click", &files);
    find_everywhere(&screen, &mut app, "foo", (12, 12));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count("f11.txt"), 1, "the page shows the last file before the click");
    click_on(&screen, &mut app, "f11.txt");
    draw_until(&screen, &mut app, |shot| shot.count("f11.txt") == 2);
    assert_eq!(
        app.tabs.active_path().map(FilePath::as_str),
        Some(crate::features::search::workspace::SEARCH)
    );
}

#[test]
fn f4_steps_the_page_through_each_match_and_wraps_to_the_first_without_opening_a_file() {
    let (screen, mut app) = workspace("find-step", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    opened(&screen, &mut app, "c.txt");
    for count in ["1 of 3", "2 of 3", "3 of 3", "1 of 3"] {
        screen.draw(vec![ui::testing::key(egui::Key::F4, Modifiers::NONE)], |ui| app.draw(ui));
        draw_until(&screen, &mut app, |shot| shot.has(count));
        assert_eq!(
            app.tabs.active_path().map(FilePath::as_str),
            Some(crate::features::search::workspace::SEARCH)
        );
    }
    assert!(app.tabs.doc(&app.at("a.txt")).is_none());
}

#[test]
fn the_keys_of_the_bar_step_back_and_forth_through_the_matches() {
    let (screen, mut app) = workspace("find-step-keys", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    draw_until(&screen, &mut app, |shot| shot.has("3 matches"));
    click_on(&screen, &mut app, ui::icon::ARROW_UP);
    draw_until(&screen, &mut app, |shot| shot.has("3 of 3"));
    click_on(&screen, &mut app, ui::icon::ARROW_DOWN);
    draw_until(&screen, &mut app, |shot| shot.has("1 of 3"));
}

#[test]
fn a_click_on_a_match_in_a_notebook_shown_as_cells_selects_it_and_scrolls_to_it() {
    let notebook: String = (0..300)
        .map(|n| match n {
            250 => "# %% Cell 250\nneedle = 250\n".to_string(),
            n => format!("# %% Cell {n}\nx = {n}\n"),
        })
        .collect();
    let start = notebook.find("needle").unwrap();
    let (screen, mut app) = workspace("find-cells", &[("n.py", &notebook), ("c.txt", "")]);
    find_everywhere(&screen, &mut app, "needle", (1, 1));
    click_on(&screen, &mut app, "502");
    until(&screen, &mut app, |app| {
        app.tabs.doc(&app.at("n.py")).is_some()
            && selection(app, &app.at("n.py")) == (start, start + 6)
    });
    draw_until(&screen, &mut app, |shot| shot.has("needle = 250"));
}

#[test]
fn replace_all_edits_an_open_file_unsaved_writes_a_closed_one_and_leaves_one_that_changed() {
    let files = [("a.txt", "foo = 1\n"), ("b.txt", "x foo\n"), ("c.txt", "foo\n")];
    let (screen, mut app) = workspace("find-replace", &files);
    opened(&screen, &mut app, "a.txt");
    find_everywhere(&screen, &mut app, "foo", (3, 3));
    let replace = ui::testing::key(egui::Key::H, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![replace], vec![egui::Event::Text("bar".into())]]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("foobar = 1"), "the excerpt previews the replacement");
    assert_eq!(
        shot.find("foo").pos.x,
        shot.find("bar").pos.x,
        "the replacement starts where the query does"
    );
    let confirm = frames(&screen, &mut app, vec![shot.click("Replace all")]);
    assert!(confirm.has("Replace 3 matches in 3 files?"));
    std::fs::write(app.root().join("c.txt"), "bar foo\n").unwrap();
    frames(&screen, &mut app, vec![confirm.click("Replace")]);
    draw_until(&screen, &mut app, |shot| shot.has("Replaced in 1 file"));
    let mut doc = app.text("a.txt");
    assert_eq!((doc.text().to_string().as_str(), doc.dirty()), ("bar = 1\n", true));
    doc.undo(false);
    assert_eq!(doc.text(), "foo = 1\n");
    assert_eq!(std::fs::read_to_string(app.root().join("b.txt")).unwrap(), "x bar\n");
    assert_eq!(std::fs::read_to_string(app.root().join("c.txt")).unwrap(), "bar foo\n");
    draw_until(&screen, &mut app, |shot| shot.starts("These files changed since the search"));
}

#[test]
fn replace_all_in_a_closed_notebook_edits_the_text_of_a_cell_and_not_the_output_of_another() {
    let output = serde_json::json!({"output_type": "stream", "name": "stdout", "text": ["foo\n"]});
    let cell = |id: &str, source: &str, outputs: serde_json::Value| {
        serde_json::json!({
            "cell_type": "code", "id": id, "metadata": {}, "execution_count": null,
            "outputs": outputs, "source": [source],
        })
    };
    let cells = [
        cell("a", "foo = 1", serde_json::json!([])),
        cell("b", "print(1)", serde_json::json!([output])),
    ];
    let notebook =
        serde_json::json!({"cells": cells, "metadata": {}, "nbformat": 4, "nbformat_minor": 5});
    let files = [("n.ipynb", notebook.to_string()), ("c.txt", String::new())];
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let (screen, mut app) = workspace("find-replace-notebook", &files);
    find_everywhere(&screen, &mut app, "foo", (1, 1));
    replace_everywhere(&screen, &mut app, "bar");
    draw_until(&screen, &mut app, |shot| shot.has("Replaced in 1 file"));
    let written = std::fs::read_to_string(app.root().join("n.ipynb")).unwrap();
    let written: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(written["cells"][0]["source"], serde_json::json!(["bar = 1"]), "{written}");
    assert_eq!(written["cells"][1]["outputs"], serde_json::json!([output]), "{written}");
}

#[test]
fn find_in_workspace_searches_the_open_files_of_a_window_without_a_folder() {
    let files = [("a.txt", "foo\n"), ("lib/b.txt", "foo foo\n"), ("c.txt", "foo\n")];
    let outside = folder("find-loose", &files);
    let (screen, mut app) = bare(&outside);
    for name in ["a.txt", "lib/b.txt"] {
        app.open_sent(&screen.ctx, &outside.join(name));
    }
    // A tab is named before its file is read, and the search counts only the files that are read.
    until(&screen, &mut app, |app| app.tabs.docs().count() == 2);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
}

#[test]
fn find_in_workspace_opens_the_find_bar_where_one_file_is_open_without_a_folder() {
    let outside = folder("find-one", &[("a.txt", "foo bar foo\n")]);
    let (screen, mut app) = bare(&outside);
    app.open_sent(&screen.ctx, &outside.join("a.txt"));
    draw_until(&screen, &mut app, |shot| shot.has("foo bar foo"));
    click_on(&screen, &mut app, "foo bar foo");
    let find = ui::testing::key(egui::Key::F, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![find], vec![], vec![egui::Event::Text("foo".into())]]);
    draw_until(&screen, &mut app, |shot| shot.has("2 matches") || shot.has("1 of 2"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Find: foo"), "{shot:?}");
}

#[test]
fn the_tree_filter_narrows_the_files_that_find_in_workspace_searches() {
    let files = [("a.txt", "foo\n"), ("c.txt", "foo\n"), ("src/b.txt", "foo\n")];
    let (screen, mut app) = workspace("find-filter", &files);
    find_everywhere(&screen, &mut app, "foo", (3, 3));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    for events in ui::testing::click_frames(shot.at("Filter files")) {
        screen.draw(events, |ui| app.draw(ui));
    }
    screen.draw(vec![egui::Event::Text("!src".into())], |ui| app.draw(ui));
    until(&screen, &mut app, |app| app.extensions.search.counts() == Some((2, 2)));
}

/// The files of a workspace in which `foo` matches once in a tracked file and once in each file of ignored folders.
const IGNORED: [(&str, &str); 6] = [
    (".gitignore", "forks/\n"),
    ("c.txt", "foo\n"),
    ("z.txt", ""),
    ("forks/notes/one.md", "foo\n"),
    ("forks/notes/two.md", "foo\n"),
    ("forks/shut/three.md", "foo\n"),
];

/// Lists the files with matches by their paths inside the workspace.
fn found_files(app: &Root) -> Vec<String> {
    let results = &app.extensions.search.searching.as_ref().unwrap().results;
    results.iter().map(|found| app.window.relative(&found.path).to_owned()).collect()
}

#[test]
fn find_in_workspace_searches_the_files_of_an_ignored_folder_that_shows_an_open_file() {
    let (screen, mut app) = workspace("find-open-ignored", &IGNORED);
    find_everywhere(&screen, &mut app, "foo", (1, 1));
    opened(&screen, &mut app, "forks/notes/one.md");
    find_everywhere(&screen, &mut app, "foo", (3, 3));
    assert_eq!(found_files(&app), ["c.txt", "forks/notes/one.md", "forks/notes/two.md"]);
}

#[test]
fn an_ignored_folder_that_closes_is_searched_until_the_next_find_in_workspace() {
    let (screen, mut app) = workspace("find-shut-ignored", &IGNORED);
    opened(&screen, &mut app, "forks/notes/one.md");
    find_everywhere(&screen, &mut app, "foo", (3, 3));
    opened(&screen, &mut app, "z.txt");
    until(&screen, &mut app, |app| app.extensions.tree.contents.is_empty());
    frames(&screen, &mut app, vec![]);
    let searching = app.extensions.search.searching.as_ref().unwrap();
    assert!(!searching.outdated, "the search started again");
    assert_eq!(found_files(&app).len(), 3);
    // The file of the tab left open is still searched.
    find_everywhere(&screen, &mut app, "foo", (2, 2));
    assert_eq!(found_files(&app), ["c.txt", "forks/notes/one.md"]);
}

#[test]
fn replace_all_leaves_out_ignored_files_until_one_is_brought_back() {
    let (screen, mut app) = workspace("replace-ignored", &IGNORED);
    opened(&screen, &mut app, "forks/notes/one.md");
    find_everywhere(&screen, &mut app, "foo", (3, 3));
    let replace = ui::testing::key(egui::Key::H, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![replace], vec![egui::Event::Text("bar".into())]]);
    click_on(&screen, &mut app, "Replace all");
    draw_until(&screen, &mut app, |shot| shot.has("Replace 1 match in 1 file?"));
    frames(&screen, &mut app, vec![vec![ui::testing::key(egui::Key::Escape, Modifiers::NONE)]]);
    let two = app.at("forks/notes/two.md");
    app.extensions.search.searching.as_mut().unwrap().toggle(&two, None);
    click_on(&screen, &mut app, "Replace all");
    draw_until(&screen, &mut app, |shot| shot.has("Replace 2 matches in 2 files?"));
    click_on(&screen, &mut app, "Replace");
    until(&screen, &mut app, |app| {
        let read = |path: &str| std::fs::read_to_string(app.root().join(path)).unwrap();
        read("forks/notes/two.md") == "bar\n" && read("c.txt") == "bar\n"
    });
    assert_eq!(app.text("forks/notes/one.md").text(), "foo\n");
}

#[test]
fn a_line_brought_back_in_a_file_left_out_leaves_out_its_other_lines() {
    let (screen, mut app) = workspace("replace-line", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    let path = app.at("src/b.txt");
    let searching = app.extensions.search.searching.as_mut().unwrap();
    searching.toggle(&path, None);
    searching.toggle(&path, Some(1));
    let found = searching.results.iter().find(|found| found.path == path).unwrap();
    let lines: Vec<usize> = searching.included(found).map(|hit| hit.start.0).collect();
    assert_eq!(lines, [1]);
}

#[test]
fn a_search_without_matches_says_so_in_the_bar_and_in_the_middle_of_the_page() {
    let files = [("a.txt", "foo\n"), ("c.txt", "nothing\n")];
    let (screen, mut app) = workspace("find-none", &files);
    find_everywhere(&screen, &mut app, "absent", (0, 0));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let query = shot.find("absent").pos.y;
    let heights: Vec<f32> =
        (shot.texts.iter()).filter(|t| t.text == "No matches").map(|t| t.pos.y - query).collect();
    assert!(matches!(heights[..], [bar, page] if bar.abs() < 10.0 && page > 100.0), "{heights:?}");
    find_everywhere(&screen, &mut app, "foo", (1, 1));
    draw_until(&screen, &mut app, |shot| shot.has("1 match"));
}

#[test]
fn a_new_query_keeps_the_last_results_on_the_page_until_its_own_arrive() {
    let files = [("a.txt", "foo\nfoobar\n"), ("c.txt", "nothing\n")];
    let (screen, mut app) = workspace("find-keep", &files);
    find_everywhere(&screen, &mut app, "foo", (2, 1));
    let mut shot = screen.draw(vec![egui::Event::Text("b".into())], |ui| app.draw(ui));
    soon(|| {
        assert!(shot.has("foo\nfoobar") && !shot.has("No matches"), "{shot:?}");
        shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        app.extensions.search.counts() == Some((1, 1))
    });
}

#[test]
fn a_running_search_keeps_the_last_results_for_the_quiet_time_and_then_merges_at_the_refresh() {
    use std::time::{Duration, Instant};

    use crate::features::search::workspace::Searching;
    use crate::system::Limits;
    let limits = Limits::default();
    let (now, long_ago) = (Instant::now(), Instant::now() - Duration::from_secs(60));
    let searching = |outdated, started, merged| {
        let mut searching = Searching::default();
        (searching.outdated, searching.started, searching.merged) = (outdated, started, merged);
        searching
    };
    assert!(searching(true, Some(now), None).wait(&limits) > limits.refresh);
    assert!(searching(true, Some(long_ago), None).wait(&limits).is_zero());
    let merging = searching(false, Some(long_ago), Some(now)).wait(&limits);
    assert!(!merging.is_zero() && merging <= limits.refresh);
    assert!(searching(false, Some(long_ago), Some(long_ago)).wait(&limits).is_zero());
}

/// Replaces `foo` with `bar` in a workspace where `a.txt` is open and `b.txt` is not, and shows `a.txt` again.
fn replaced(name: &str) -> (Screen, Root) {
    let files = [("a.txt", "foo = 1\n"), ("b.txt", "x foo\n"), ("c.txt", "\n")];
    let (screen, mut app) = workspace(name, &files);
    opened(&screen, &mut app, "a.txt");
    find_everywhere(&screen, &mut app, "foo", (2, 2));
    replace_everywhere(&screen, &mut app, "bar");
    draw_until(&screen, &mut app, |shot| shot.has("Replaced in 1 file"));
    opened(&screen, &mut app, "a.txt");
    (screen, app)
}

/// Clicks the text `line` of the file shown and presses ⌘Z there.
fn undone_in(screen: &Screen, app: &mut Root, line: &str) -> ui::testing::Screenshot {
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(screen, app, vec![shot.click(line)]);
    keyed(screen, app, &[egui::Key::Z], Modifiers::COMMAND)
}

#[test]
fn undo_in_a_file_that_a_replace_changed_takes_back_the_whole_change_once_chosen() {
    let (screen, mut app) = replaced("undo-replace-all");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    frames(&screen, &mut app, vec![shot.click("bar = 1")]);
    let title = crate::window::bar::queue(&screen.ctx, |q| q.undo_titles[0].clone());
    assert_eq!(title, "Undo Replace in Workspace");
    let shot = undone_in(&screen, &mut app, "bar = 1");
    assert!(shot.has("Undo Replace in Workspace?") && shot.has("Undo in 2 files"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Undo in 2 files")]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "foo = 1\n");
    assert_eq!(std::fs::read_to_string(app.root().join("b.txt")).unwrap(), "x foo\n");
}

#[test]
fn only_this_file_takes_back_its_part_and_the_tree_then_undoes_the_rest() {
    let (screen, mut app) = replaced("undo-replace-one");
    let shot = undone_in(&screen, &mut app, "bar = 1");
    frames(&screen, &mut app, vec![shot.click("Only this file")]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "foo = 1\n");
    assert_eq!(std::fs::read_to_string(app.root().join("b.txt")).unwrap(), "x bar\n");
    let (explorer, mut files) = app.files();
    explorer.focus_tree(&mut files);
    keyed(&screen, &mut app, &[egui::Key::Z], Modifiers::COMMAND);
    assert_eq!(std::fs::read_to_string(app.root().join("b.txt")).unwrap(), "x foo\n");
}

#[test]
fn undo_in_the_only_file_that_a_replace_changed_takes_it_back_without_asking() {
    let files = [("a.txt", "foo = 1\n"), ("c.txt", "\n")];
    let (screen, mut app) = workspace("undo-replace-single", &files);
    opened(&screen, &mut app, "a.txt");
    find_everywhere(&screen, &mut app, "foo", (1, 1));
    replace_everywhere(&screen, &mut app, "bar");
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| app.tabs.doc(&path).unwrap().text() == "bar = 1\n");
    opened(&screen, &mut app, "a.txt");
    let shot = undone_in(&screen, &mut app, "bar = 1");
    assert!(!shot.has("Undo Replace in Workspace?"), "{shot:?}");
    assert_eq!(app.tabs.doc(&path).unwrap().text(), "foo = 1\n");
    assert!(app.window.workspace.name(false).is_none(), "the tree has nothing left to undo");
}

#[test]
fn a_part_taken_back_alone_and_made_again_is_undone_without_asking_and_leaves_the_rest() {
    let (screen, mut app) = replaced("undo-replace-again");
    let path = app.at("a.txt");
    let shot = undone_in(&screen, &mut app, "bar = 1");
    frames(&screen, &mut app, vec![shot.click("Only this file")]);
    app.text(&path).undo(true);
    let shot = undone_in(&screen, &mut app, "bar = 1");
    assert!(!shot.has("Undo Replace in Workspace?"), "{shot:?}");
    assert_eq!(app.tabs.doc(&path).unwrap().text(), "foo = 1\n");
    assert!(app.window.workspace.name(false).is_some(), "the tree can still undo `b.txt`");
}

#[test]
fn an_undo_across_files_takes_back_the_step_of_an_open_file_renamed_since() {
    let (screen, mut app) = replaced("undo-replace-renamed");
    let (old, new) = (app.at("a.txt"), app.at("d.txt"));
    crate::testing::rename(&old, &new);
    app.renamed(&screen.ctx, &old, &new);
    let shot = undone_in(&screen, &mut app, "bar = 1");
    let shot = frames(&screen, &mut app, vec![shot.click("Undo in 2 files")]);
    assert!(!shot.has("Could not undo Replace in Workspace"), "{shot:?}");
    assert_eq!(app.tabs.doc(&new).unwrap().text(), "foo = 1\n");
    assert_eq!(std::fs::read_to_string(app.root().join("b.txt")).unwrap(), "x foo\n");
}

#[test]
fn an_undo_across_files_refuses_with_a_toast_that_names_a_file_changed_since() {
    let (screen, mut app) = replaced("undo-replace-changed");
    std::fs::write(app.root().join("b.txt"), "x bar baz\n").unwrap();
    let shot = undone_in(&screen, &mut app, "bar = 1");
    let shot = frames(&screen, &mut app, vec![shot.click("Undo in 2 files")]);
    assert!(shot.has("Could not undo Replace in Workspace"), "{shot:?}");
    assert!(shot.texts().join(" ").contains("`b.txt` changed since"), "{shot:?}");
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "bar = 1\n");
}

#[test]
fn an_undo_across_files_rewrites_a_file_whose_tab_closed_after_it_was_saved() {
    let (screen, mut app) = replaced("undo-replace-closed");
    let path = app.at("a.txt");
    keyed(&screen, &mut app, &[egui::Key::S], Modifiers::COMMAND);
    until(&screen, &mut app, |app| !app.tabs.doc(&path).unwrap().dirty());
    app.window.close_tab(app.view(&path));
    let (explorer, mut files) = app.files();
    explorer.focus_tree(&mut files);
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![undo]]);
    let shot = frames(&screen, &mut app, vec![shot.click("Undo")]);
    assert!(!shot.has("Could not undo Replace in Workspace"), "{shot:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "foo = 1\n");
    assert_eq!(std::fs::read_to_string(app.root().join("b.txt")).unwrap(), "x foo\n");
    opened(&screen, &mut app, "a.txt");
    let mut doc = app.text(&path);
    doc.undo(true);
    assert_eq!(doc.text(), "bar = 1\n");
}

#[test]
fn the_excerpts_of_a_file_have_a_mark_between_them_that_is_a_line_tall() {
    use crate::features::search::workspace::{Part, parts};
    let query = ui::code::Query { text: "x".into(), ..Default::default() };
    let split = find_hits(&query, &format!("x\n{}x\n", "a\n".repeat(6)), 0);
    let expected = [(2, Part::Excerpt(0..2)), (1, Part::Skip), (2, Part::Excerpt(6..8))];
    assert_eq!(parts(&split), expected);
}

#[test]
fn a_window_that_shows_the_results_of_find_in_workspace_stays_idle() {
    let (screen, mut app) = workspace("rest-find", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_window_whose_query_of_find_in_workspace_has_the_focus_stays_idle() {
    let (screen, mut app) = workspace("rest-find-focused", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn the_bar_shows_the_steps_through_matches_only_while_find_in_workspace_is_open() {
    let (screen, mut app) = workspace("find-steps-shown", &FOO);
    let commands = [crate::window::Command::NextMatch, crate::window::Command::PreviousMatch];
    assert!(!commands.iter().any(|&c| app.offers(c, crate::window::On::Shown)));
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    assert!(commands.iter().all(|&c| app.offers(c, crate::window::On::Shown)));
}

/// Pops the tab of Find in Workspace out and draws the new window.
fn popped_search(screen: &Screen, app: &mut Root) -> crate::focus::ViewId {
    let view = app.tabs.active().unwrap();
    assert!(app.runs(Command::PopOutTab, On::View(view)));
    app.run_command(&screen.ctx, Command::PopOutTab, On::View(view));
    frames(screen, app, vec![vec![]]);
    assert!(app.tabs.popout_of(view).is_some());
    view
}

#[test]
fn a_match_pressed_in_popped_out_find_in_workspace_opens_in_the_window_that_the_tab_left() {
    let (screen, mut app) = workspace("find-popout-open", &FOO);
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    let view = popped_search(&screen, &mut app);
    draw_until(&screen, &mut app, |shot| shot.has("alpha\nfoo bar"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Find: foo") && shot.has("c.txt"), "the tree shows every file again");
    click_on(&screen, &mut app, "alpha\nfoo bar");
    let path = app.at("a.txt");
    until(&screen, &mut app, |app| app.tabs.doc(&path).is_some());
    assert_eq!(app.tabs.active_path(), Some(&path));
    let [(_, popout)] = app.tabs.popouts()[..] else { panic!("one tab is popped out") };
    assert_eq!(app.tabs.popped_out()[0].0.id(), view);
    assert_eq!(app.tabs.popped_out()[0].1, popout);
}

#[test]
fn find_in_workspace_raises_its_popped_out_window_and_docks_in_the_only_pane() {
    let (screen, mut app) = workspace("find-popout-raise", &FOO);
    opened(&screen, &mut app, "c.txt");
    find_everywhere(&screen, &mut app, "foo", (3, 2));
    let view = popped_search(&screen, &mut app);
    let shown = app.at("c.txt");
    app.run_command(&screen.ctx, Command::FindInWorkspace, On::Shown);
    assert_eq!(app.tabs.raising, Some(app.tabs.popouts()[0].1.viewport));
    assert_eq!(app.tabs.active_path(), Some(&shown));
    app.run_command(&screen.ctx, Command::NextMatch, On::Shown);
    assert_eq!(app.tabs.active_path(), Some(&shown));
    app.run_command(&screen.ctx, Command::DockTab, On::View(view));
    assert_eq!((app.tabs.panes().len(), app.tabs.active()), (1, Some(view)));
}
