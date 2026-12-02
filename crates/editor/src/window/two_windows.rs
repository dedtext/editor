use crate::testing::{Pair, Which, doc_text, soon};
use crate::window::TabContent;

/// Opens `path` in the window `which` of `pair` and draws until it is read.
fn open(pair: &mut Pair, which: Which, path: &str) {
    let ctx = pair.screen.ctx.clone();
    let app = pair.window(which);
    let path = app.at(path);
    app.open(&ctx, &path, true);
    soon(|| {
        pair.draw();
        let app = pair.window(which);
        !matches!(app.tabs.tab(&path).unwrap().content, TabContent::Loading(..))
    });
}

#[test]
fn two_windows_in_one_context_each_draw_their_own_folder() {
    let mut pair = Pair::new("two-folders", &[("first.txt", "")], &[("second.txt", "")]);
    let (first, second) = pair.draw();
    assert!(first.has("first.txt") && !first.has("second.txt"), "{first:?}");
    assert!(second.has("second.txt") && !second.has("first.txt"), "{second:?}");
}

#[test]
fn typing_reaches_only_the_window_that_has_the_keyboard() {
    let mut pair = Pair::new("two-typing", &[("a.txt", "one")], &[("a.txt", "two")]);
    open(&mut pair, Which::First, "a.txt");
    open(&mut pair, Which::Second, "a.txt");
    pair.focus_code(Which::Second, "a.txt");
    pair.draw_to(Which::Second, vec![egui::Event::Text("x".into())]);
    pair.draw();
    assert_eq!(doc_text(&pair.first, "a.txt"), "one");
    assert_eq!(doc_text(&pair.second, "a.txt"), "xtwo");
}

#[test]
fn typing_reaches_a_newer_window_after_a_menu_closed_in_an_older_one() {
    let mut pair = Pair::new("two-menu", &[("a.txt", "one")], &[("b.txt", "two")]);
    open(&mut pair, Which::First, "a.txt");
    open(&mut pair, Which::Second, "b.txt");
    // The first window has drawn more passes than the second, as one that opened long before has.
    (0..50).for_each(|_| _ = pair.pass(Which::First, Vec::new()));
    let text = pair.pass(Which::First, Vec::new()).at("one");
    pair.pass(Which::First, ui::testing::right_click(text));
    assert!(pair.pass(Which::First, Vec::new()).has("Paste"), "the menu is open");
    pair.pass(Which::First, vec![ui::testing::press(egui::Key::Escape)]);
    pair.pass(Which::First, Vec::new());
    assert!(!pair.pass(Which::First, Vec::new()).has("Paste"), "the menu closed");
    pair.focus_code(Which::Second, "b.txt");
    pair.draw_to(Which::Second, vec![egui::Event::Text("x".into())]);
    assert_eq!(doc_text(&pair.second, "b.txt"), "xtwo");
}

#[test]
fn find_opens_only_in_the_window_where_it_was_pressed() {
    let mut pair = Pair::new("two-find", &[("a.txt", "one")], &[("a.txt", "two")]);
    open(&mut pair, Which::First, "a.txt");
    pair.focus_code(Which::First, "a.txt");
    open(&mut pair, Which::Second, "a.txt");
    pair.focus_code(Which::Second, "a.txt");
    let find = ui::testing::key(egui::Key::F, egui::Modifiers::COMMAND);
    pair.draw_to(Which::Second, vec![find]);
    let (first, second) = pair.draw();
    assert!(!first.has("No matches"), "{first:?}");
    assert!(second.has("No matches"), "{second:?}");
}

#[test]
fn the_window_with_the_keys_publishes_the_tables_and_the_other_does_not_take_them_back() {
    use crate::window::settings_files::publisher;
    let mut pair = Pair::new("two-publish", &[], &[]);
    pair.draw();
    assert_eq!(publisher(), Some(pair.first.id));
    // The second window has no drafts, so the tables already come from what it would publish.
    assert!(pair.second.window.shared.settings.published_here());
    pair.focused = Which::Second;
    pair.draw();
    assert_eq!(publisher(), Some(pair.second.id));
    pair.draw();
    assert_eq!(publisher(), Some(pair.second.id));
}

#[test]
fn closing_one_window_records_it_and_leaves_the_other_open() {
    use crate::window::{Command, On};
    let mut pair = Pair::new("two-close", &[("a.txt", "one")], &[("b.txt", "two")]);
    open(&mut pair, Which::First, "a.txt");
    open(&mut pair, Which::Second, "b.txt");
    pair.second.close();
    assert!(pair.second.runs(Command::ReopenClosedWindow, On::Shown));
    let (first, _) = pair.draw();
    assert!(first.has("one"), "{first:?}");
    assert!(pair.first.tabs.tab(&pair.first.at("a.txt")).is_some());
}

/// Counts the rects of `shot` filled with the ground of `hue`.
fn tinted(pair: &Pair, shot: &ui::testing::Screenshot, hue: ui::Hue) -> usize {
    let t = ui::Theme::from_visuals(&pair.screen.ctx.global_style().visuals);
    let grounds = [t.tinted(hue, ui::Share::Full).bg, t.tinted(hue, ui::Share::Half).bg];
    shot.rects().filter(|rect| grounds.contains(&rect.fill)).count()
}

#[test]
fn two_windows_with_folders_tint_the_head_of_the_sidebar_and_the_status_line() {
    let mut pair = Pair::new("two-tint", &[("a.txt", "")], &[("b.txt", "")]);
    let (first, second) = pair.draw();
    assert_eq!(tinted(&pair, &first, ui::Hue::Blue), 2);
    assert_eq!(tinted(&pair, &second, ui::Hue::Blue), 2);
    let folder = pair.first.folders[0].clone();
    assert_eq!(
        pair.first.extensions.recents.history.state().tints.get(&folder),
        Some(&crate::system::state::Tint::Given(ui::Hue::Blue))
    );
}

#[test]
fn a_lone_window_draws_no_tint() {
    let (screen, mut app) = crate::testing::window("lone-tint", &[("a.txt", "")]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let t = ui::Theme::from_visuals(&screen.ctx.global_style().visuals);
    let shares = [ui::Share::Full, ui::Share::Half];
    let grounds: Vec<_> = ui::Hue::TINTS
        .iter()
        .flat_map(|&hue| shares.map(|share| t.tinted(hue, share).bg))
        .collect();
    assert!(shot.rects().all(|rect| !grounds.contains(&rect.fill)));
    assert!(app.extensions.recents.history.state().tints.is_empty());
}
