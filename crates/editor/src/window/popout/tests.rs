use egui::{Key, Modifiers};
use ui::testing::key;

use crate::testing::{frames, opened, window};
use crate::window::{Command, On, Root, Tab};

/// Lists the file names of the tabs, pane by pane.
fn panes(app: &Root) -> Vec<Vec<(String, bool)>> {
    let tab = |t: &Tab| (crate::workspace::paths::name(&t.path).to_string(), t.preview_tab);
    app.tabs.panes().iter().map(|pane| pane.tabs.iter().map(tab).collect()).collect()
}

/// Lists the file names of the popped-out tabs.
fn popped(app: &Root) -> Vec<String> {
    let popped = app.tabs.iter().filter(|t| app.tabs.popout_of(t.id()).is_some());
    popped.map(|t| crate::workspace::paths::name(&t.path).to_string()).collect()
}

/// Opens `path` and its Preview tab in the other pane, then pops the Preview tab out and draws the new window.
fn popped_preview(
    screen: &ui::testing::Screen,
    app: &mut Root,
    path: &str,
) -> crate::focus::ViewId {
    opened(screen, app, path);
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    let preview = app.tabs.panes()[1].active_tab().unwrap().id();
    assert!(app.runs(Command::PopOutTab, On::View(preview)));
    app.run_command(&screen.ctx, Command::PopOutTab, On::View(preview));
    frames(screen, app, vec![vec![]]);
    preview
}

#[test]
fn pop_out_tab_moves_a_preview_into_a_window_of_its_own_that_follows_the_code() {
    let files = [("notes.md", "# Notes\n"), ("rules.md", "# Rules\n")];
    let (screen, mut app) = window("popout-follows", &files);
    let preview = popped_preview(&screen, &mut app, "notes.md");
    assert_eq!(panes(&app), [[("notes.md".to_string(), false)]], "the emptied pane closes");
    assert_eq!(popped(&app), ["notes.md"]);
    assert_eq!(app.tabs.focused(), 0, "the keys stay with the code");
    assert!(!app.runs(Command::PopOutTab, On::View(preview)));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Preview: notes.md") && shot.has("Notes"), "{shot:?}");
    opened(&screen, &mut app, "rules.md");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert_eq!(popped(&app), ["rules.md"]);
    assert!(shot.has("Preview: rules.md") && shot.has("Rules"), "{shot:?}");
    let view = app.tabs.iter().find(|t| app.tabs.popout_of(t.id()).is_some()).unwrap().id();
    assert!(!app.tabs.stale(view));
}

#[test]
fn a_popped_out_tab_follows_the_pane_with_the_keys_unless_that_pane_shows_a_linked_tab() {
    let files = [("a.md", "# A\n"), ("b.md", "# B\n")];
    let (screen, mut app) = window("popout-led", &files);
    popped_preview(&screen, &mut app, "a.md");
    frames(&screen, &mut app, vec![vec![key(Key::Backslash, Modifiers::COMMAND)], vec![]]);
    assert_eq!(app.tabs.focused(), 1);
    opened(&screen, &mut app, "b.md");
    assert_eq!(popped(&app), ["b.md"]);
    frames(&screen, &mut app, vec![vec![key(Key::Num1, Modifiers::COMMAND)], vec![]]);
    frames(&screen, &mut app, vec![vec![]]);
    assert_eq!(popped(&app), ["a.md"]);
}

#[test]
fn dock_tab_brings_a_popped_out_tab_back_beside_the_code_and_leaves_the_keys() {
    let (screen, mut app) = window("popout-dock", &[("notes.md", "# Notes\n")]);
    let preview = popped_preview(&screen, &mut app, "notes.md");
    assert!(app.runs(Command::DockTab, On::View(preview)));
    app.run_command(&screen.ctx, Command::DockTab, On::View(preview));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert_eq!(panes(&app), [[("notes.md".into(), false)], [("notes.md".into(), true)]]);
    assert!(popped(&app).is_empty());
    assert_eq!(app.tabs.focused(), 0);
    assert!(shot.has("Preview: notes.md"), "{shot:?}");
    assert!(!app.runs(Command::DockTab, On::View(preview)));
}

#[test]
fn closing_a_popped_out_tab_closes_its_window_and_keeps_the_panes() {
    let (screen, mut app) = window("popout-close", &[("notes.md", "# Notes\n")]);
    let preview = popped_preview(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::CloseTab, On::View(preview));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(popped(&app).is_empty() && app.tabs.popouts().is_empty());
    assert_eq!(panes(&app), [[("notes.md".to_string(), false)]]);
    assert!(!shot.has("Preview: notes.md"), "{shot:?}");
}

#[test]
fn a_split_with_a_tab_popped_out_keeps_the_popped_out_pane_last() {
    let (screen, mut app) = window("popout-split", &[("a.txt", "a\n"), ("notes.md", "# N\n")]);
    popped_preview(&screen, &mut app, "notes.md");
    opened(&screen, &mut app, "a.txt");
    frames(&screen, &mut app, vec![vec![key(Key::Backslash, Modifiers::COMMAND)], vec![]]);
    assert_eq!(app.tabs.panes().len(), 2);
    assert_eq!(app.tabs.popouts().iter().map(|(at, _)| *at).collect::<Vec<_>>(), [2]);
    frames(&screen, &mut app, vec![vec![key(Key::W, Modifiers::COMMAND)], vec![]]);
    assert_eq!(app.tabs.panes().len(), 1);
    assert_eq!(app.tabs.popouts().iter().map(|(at, _)| *at).collect::<Vec<_>>(), [1]);
    assert_eq!(popped(&app), ["notes.md"]);
}

#[test]
fn open_preview_with_a_preview_popped_out_brings_that_window_forward_and_opens_no_other() {
    let files = [("a.md", "# A\n"), ("b.md", "# B\n")];
    let (screen, mut app) = window("popout-raise", &files);
    popped_preview(&screen, &mut app, "a.md");
    opened(&screen, &mut app, "b.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    let viewport = app.tabs.popouts()[0].1.viewport;
    assert_eq!(app.tabs.raising, Some(viewport));
    assert_eq!(panes(&app), [[("a.md".to_string(), false), ("b.md".to_string(), false)]]);
    assert_eq!(popped(&app), ["b.md"]);
    frames(&screen, &mut app, vec![vec![]]);
    assert_eq!(app.tabs.raising, None);
}

#[test]
fn a_popped_out_tab_is_kept_with_its_view_place_and_size_and_pops_out_again_once_its_file_loads() {
    use crate::system::state::{LinkedView, PoppedTab};
    let (screen, mut app) = window("popout-keep", &[("notes.md", "# Notes\n"), ("a.txt", "a\n")]);
    popped_preview(&screen, &mut app, "notes.md");
    let popped_tabs = app.window.popped_tabs();
    assert_eq!(popped_tabs.iter().map(|p| p.view).collect::<Vec<_>>(), [LinkedView::Preview]);
    let (screen, mut app) = window("popout-restore", &[("notes.md", "# Notes\n")]);
    let restored =
        PoppedTab { view: LinkedView::Preview, at: Some([100, 120]), size: Some([500, 400]) };
    super::arrive(app.window.id, vec![restored]);
    opened(&screen, &mut app, "notes.md");
    frames(&screen, &mut app, vec![vec![], vec![]]);
    assert_eq!(panes(&app), [[("notes.md".to_string(), false)]]);
    assert_eq!(popped(&app), ["notes.md"]);
    let popout = app.tabs.popouts()[0].1;
    assert_eq!(
        (popout.at, popout.size),
        (Some(egui::pos2(100.0, 120.0)), egui::vec2(500.0, 400.0))
    );
    assert_eq!(app.window.popped_tabs()[0].view, LinkedView::Preview);
}

#[test]
fn a_kept_tab_whose_file_has_no_such_view_stays_closed() {
    use crate::system::state::{LinkedView, PoppedTab};
    let (screen, mut app) = window("popout-unoffered", &[("a.txt", "a\n")]);
    super::arrive(
        app.window.id,
        vec![PoppedTab { view: LinkedView::Variables, ..PoppedTab::default() }],
    );
    opened(&screen, &mut app, "a.txt");
    frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(popped(&app).is_empty());
    assert_eq!(panes(&app), [[("a.txt".to_string(), false)]]);
}

#[test]
fn a_file_of_the_window_is_found_while_a_popped_out_pane_draws() {
    let (screen, mut app) = window("popout-finds", &[("notes.md", "# Notes\n")]);
    popped_preview(&screen, &mut app, "notes.md");
    let path = app.at("notes.md");
    app.tabs.draw_popout(1);
    assert!(app.tabs.popped());
    assert!(app.tabs.tab(&path).is_some_and(|tab| !tab.preview_tab));
}
