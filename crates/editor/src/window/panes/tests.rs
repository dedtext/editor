use egui::{Key, Modifiers};
use ui::testing::{Screen, key, press};

use crate::testing::{code_text_has_keys, frames, keyed, opened, retype, tab_at, until, window};
use crate::window::{Command, Effect, On, Root, Tab};

/// Presses `k` with the platform's command key and `modifiers`, and paints the frame after it.
fn pressed(screen: &Screen, app: &mut Root, k: Key, modifiers: Modifiers) {
    frames(screen, app, vec![vec![key(k, Modifiers::COMMAND | modifiers)], vec![]]);
}

/// Lists the file names of the tabs, pane by pane.
fn panes(app: &Root) -> Vec<Vec<(String, bool)>> {
    let tab = |t: &Tab| (crate::workspace::paths::name(&t.path).to_string(), t.preview_tab);
    app.tabs.panes().iter().map(|pane| pane.tabs.iter().map(tab).collect()).collect()
}

/// The tab that the pane at `at` shows.
fn active(app: &Root, at: usize) -> &Tab {
    app.tabs.panes()[at].active_tab().unwrap()
}

#[test]
fn split_right_opens_the_text_again_beside_on_one_document_and_gives_that_pane_the_keys() {
    let (screen, mut app) = window("split", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    assert_eq!(panes(&app), [[("a.txt".into(), false)], [("a.txt".into(), false)]]);
    assert_eq!(app.tabs.focused(), 1);
    assert_eq!(active(&app, 0).doc_id(), active(&app, 1).doc_id());
    retype(&mut app.window.tabs.text_mut(active(&app, 1).id()).unwrap(), "ab\n");
    assert_eq!(app.tabs.doc_of(active(&app, 0)).unwrap().text(), "ab\n");
    pressed(&screen, &mut app, Key::Num1, Modifiers::NONE);
    assert_eq!(app.tabs.focused(), 0);
}

#[test]
fn a_file_in_the_right_pane_offers_split_left_on_its_tab_and_in_its_text() {
    let (screen, mut app) = window("split-left", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    let shot = frames(&screen, &mut app, vec![vec![]]);
    let tab = tab_at(&shot, "a.txt", (screen.size.x * 0.5, f32::MAX));
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(tab), vec![]]);
    assert!(menu.has("Split Left") && !menu.has("Split Right"), "{menu:?}");
    frames(&screen, &mut app, vec![vec![press(Key::Escape)], vec![]]);
    let text = egui::pos2(screen.size.x * 0.8, screen.size.y * 0.5);
    let menu = frames(&screen, &mut app, vec![ui::testing::right_click(text), vec![]]);
    assert!(menu.has("Split Left") && !menu.has("Split Right"), "{menu:?}");
    frames(&screen, &mut app, vec![menu.click("Split Left"), vec![]]);
    assert_eq!(app.tabs.focused(), 0);
}

#[test]
fn split_right_and_the_keys_that_focus_a_pane_give_the_keys_to_the_text_that_it_shows() {
    let (screen, mut app) = window("split-keys", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    let (left, right) = (active(&app, 0).id(), active(&app, 1).id());
    until(&screen, &mut app, |_| code_text_has_keys(&screen, right));
    pressed(&screen, &mut app, Key::Num1, Modifiers::NONE);
    until(&screen, &mut app, |_| code_text_has_keys(&screen, left));
    assert!(!code_text_has_keys(&screen, right));
    pressed(&screen, &mut app, Key::Num2, Modifiers::NONE);
    until(&screen, &mut app, |_| code_text_has_keys(&screen, right));
    frames(&screen, &mut app, vec![vec![egui::Event::Text("b".into())]]);
    assert_eq!(app.tabs.doc_of(active(&app, 0)).unwrap().text(), "ba\n", "the right pane typed it");
}

#[test]
fn opening_in_the_other_pane_with_no_tab_open_opens_in_the_one_pane() {
    let (screen, mut app) = window("other-pane-empty", &[("a.txt", "a\n")]);
    let path = app.at("a.txt");
    app.apply(None, [Effect::OpenOtherPane { path: path.clone(), at: None }]);
    until(&screen, &mut app, |app| app.tabs.tab(&path).is_some());
    assert_eq!(panes(&app), [[("a.txt".into(), false)]]);
    assert_eq!(app.tabs.focused(), 0);
}

#[test]
fn closing_the_last_tab_of_a_pane_closes_the_pane() {
    let (screen, mut app) = window("split-close", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    pressed(&screen, &mut app, Key::W, Modifiers::NONE);
    assert_eq!(panes(&app), [[("a.txt".to_string(), false)]]);
    assert_eq!(app.tabs.focused(), 0);
}

#[test]
fn a_file_that_the_other_pane_shows_opens_again_in_the_focused_pane_on_its_document() {
    let (screen, mut app) = window("split-open", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "a.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    opened(&screen, &mut app, "b.txt");
    pressed(&screen, &mut app, Key::Num1, Modifiers::NONE);
    opened(&screen, &mut app, "b.txt");
    assert_eq!(active(&app, 0).path, app.at("b.txt"));
    assert_eq!(active(&app, 0).doc_id(), active(&app, 1).doc_id());
}

#[test]
fn a_tab_moves_to_the_other_pane_and_back_and_the_emptied_pane_closes() {
    let (screen, mut app) = window("split-move", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "a.txt");
    opened(&screen, &mut app, "b.txt");
    // Off macOS, egui-winit sets `ctrl` along with `command`.
    let across = Modifiers::COMMAND | Modifiers::CTRL;
    let across = if cfg!(target_os = "macos") { across } else { across | Modifiers::ALT };
    keyed(&screen, &mut app, &[Key::ArrowRight], across);
    assert_eq!(panes(&app), [[("a.txt".into(), false)], [("b.txt".into(), false)]]);
    assert_eq!(app.tabs.focused(), 1);
    keyed(&screen, &mut app, &[Key::ArrowLeft], across);
    assert_eq!(panes(&app), [[("a.txt".into(), false), ("b.txt".into(), false)]]);
}

#[test]
fn open_preview_shows_the_file_beside_in_a_preview_tab_that_follows_the_other_pane() {
    let files = [("notes.md", "# Notes\n"), ("rules.md", "# Rules\n"), ("a.txt", "a\n")];
    let (screen, mut app) = window("preview-follows", &files);
    opened(&screen, &mut app, "notes.md");
    pressed(&screen, &mut app, Key::V, Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Preview: notes.md") && shot.has("Notes"), "{shot:?}");
    let (label, eye) = (shot.find("Preview: notes.md").rect, shot.find(ui::icon::EYE).rect);
    assert!(eye.right() <= label.left() && (eye.center().y - label.center().y).abs() < 4.0);
    assert_eq!(panes(&app)[1], [("notes.md".to_string(), true)]);
    assert_eq!(app.tabs.focused(), 0, "the keys stay with the code");
    opened(&screen, &mut app, "rules.md");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Preview: rules.md") && shot.has("Rules"), "{shot:?}");
    assert!(!app.tabs.stale(active(&app, 1).id()));
    opened(&screen, &mut app, "a.txt");
    assert_eq!(panes(&app)[1], [("rules.md".to_string(), true)]);
    assert!(app.tabs.stale(active(&app, 1).id()), "a file without a rendered view fades it");
}

#[test]
fn a_preview_tab_has_no_unsaved_changes_and_does_not_hide_those_of_the_tab_that_it_follows() {
    let (screen, mut app) = window("preview-dirty", &[("notes.md", "# Notes\n")]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    retype(&mut app.text("notes.md"), "# Changed\n");
    assert!(!app.tabs.tab_dirty(active(&app, 1)));
    let shot = frames(&screen, &mut app, vec![vec![key(Key::W, Modifiers::COMMAND)], vec![]]);
    assert!(shot.has("Discard unsaved changes?"), "{shot:?}");
}

#[test]
fn the_palette_offers_split_right_and_open_preview_but_not_the_keys_that_move_between_panes() {
    let (screen, mut app) = window("split-palette", &[("notes.md", "# Notes\n")]);
    opened(&screen, &mut app, "notes.md");
    let palette = key(Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
    let shot =
        frames(&screen, &mut app, vec![vec![palette], vec![egui::Event::Text(">pane".into())]]);
    assert!(shot.has("Split Right") && !shot.has("Focus Left Pane"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(Key::Escape)]]);
}

#[test]
fn cmd_enter_in_go_to_file_opens_the_file_in_the_other_pane() {
    let (screen, mut app) = window("palette-beside", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "a.txt");
    let go = key(Key::P, Modifiers::COMMAND);
    let typed = egui::Event::Text("b.txt".into());
    let enter = key(Key::Enter, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![go], vec![typed], vec![enter], vec![]]);
    crate::testing::until(&screen, &mut app, |app| app.tabs.panes().len() == 2);
    assert_eq!(panes(&app), [[("a.txt".into(), false)], [("b.txt".into(), false)]]);
    assert_eq!(app.tabs.focused(), 1);
    let b = active(&app, 1).id();
    until(&screen, &mut app, |_| code_text_has_keys(&screen, b));
}

#[test]
fn a_right_click_in_a_rendered_view_offers_split_right_but_not_in_a_preview_tab() {
    let (screen, mut app) = window("view-menu", &[("notes.md", "# Notes\n\nSome words.\n")]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![]]);
    let words = shot.at("Some words.");
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(words), vec![]]);
    assert!(shot.has("Split Right"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(Key::Escape)], vec![]]);
    app.run_command(&screen.ctx, Command::ShowCode, On::Shown);
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    let rendered = shot.texts.iter().filter(|t| t.text == "Some words.");
    let words = rendered.max_by(|a, b| a.pos.x.total_cmp(&b.pos.x)).unwrap().rect.center();
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(words), vec![]]);
    assert!(!shot.has("Split Right"), "{shot:?}");
}

#[test]
fn a_tab_dragged_onto_the_other_panes_band_moves_there_before_the_tab_that_it_lands_on() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (screen, mut app) = window("drag-across", &files);
    opened(&screen, &mut app, "a.txt");
    opened(&screen, &mut app, "c.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    opened(&screen, &mut app, "b.txt");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    let middle = shot.rects().map(|r| r.rect.center().x).fold(0.0, f32::max) / 2.0;
    let from = tab_at(&shot, "a.txt", (0.0, f32::MAX));
    let to = tab_at(&shot, "b.txt", (middle.min(from.x + 1.0), f32::MAX));
    frames(&screen, &mut app, ui::testing::drag_frames(from, to));
    frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)], vec![]]);
    let right: Vec<(String, bool)> = ["c.txt", "a.txt", "b.txt"].map(|n| (n.into(), false)).into();
    assert_eq!(panes(&app), [vec![("c.txt".into(), false)], right]);
    assert_eq!(app.tabs.focused(), 1);
}

#[test]
fn a_tab_dragged_onto_the_right_half_of_the_page_opens_there_in_a_pane_of_its_own() {
    let (screen, mut app) = window("drag-split", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "a.txt");
    opened(&screen, &mut app, "b.txt");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    let from = tab_at(&shot, "b.txt", (0.0, f32::MAX));
    let page = screen.ctx.content_rect();
    let to = egui::pos2(page.right() - 150.0, page.center().y);
    frames(&screen, &mut app, ui::testing::drag_frames(from, to));
    frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)], vec![]]);
    assert_eq!(panes(&app), [[("a.txt".into(), false)], [("b.txt".into(), false)]]);
    assert_eq!(app.tabs.focused(), 1);
}

#[test]
fn an_undo_on_a_tab_that_renders_its_text_takes_back_edits_typed_in_a_tab_since_closed() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\"/></svg>\n";
    let (screen, mut app) = window("render-undo", &[("logo.svg", svg)]);
    opened(&screen, &mut app, "logo.svg");
    assert!(active(&app, 0).preview.is_some(), "an SVG opens as its image");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    let code = active(&app, 1).id();
    app.run_command(&screen.ctx, Command::ShowCode, On::View(code));
    retype(&mut app.window.tabs.text_mut(code).unwrap(), &svg.replace("10\"/>", "5\"/>"));
    pressed(&screen, &mut app, Key::W, Modifiers::NONE);
    assert_eq!(app.tabs.panes().len(), 1);
    assert!(app.tabs.tab_dirty(active(&app, 0)), "the image's tab shows the edit");
    pressed(&screen, &mut app, Key::Z, Modifiers::NONE);
    assert_eq!(app.tabs.doc_of(active(&app, 0)).unwrap().text(), svg);
    assert!(!app.tabs.tab_dirty(active(&app, 0)));
}

#[test]
fn a_right_click_in_an_image_offers_split_right_which_opens_the_image_beside() {
    let (screen, mut app) = window("split-image", &[]);
    let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255]));
    image.save(app.root().join("a.png")).unwrap();
    opened(&screen, &mut app, "a.png");
    let middle = egui::pos2(screen.size.x * 0.6, screen.size.y * 0.5);
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(middle), vec![]]);
    assert!(shot.has("Split Right"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("Split Right"), vec![]]);
    crate::testing::until(&screen, &mut app, |app| app.tabs.panes().len() == 2);
    assert_eq!(panes(&app), [[("a.png".into(), false)], [("a.png".into(), false)]]);
    assert_eq!(app.tabs.focused(), 1);
}

#[test]
fn show_variables_opens_a_tab_beside_that_follows_notebooks_and_not_a_markdown_file() {
    let files = [("a.py", "# %%\nx = 1\n"), ("b.py", "# %%\ny = 2\n"), ("notes.md", "# Notes\n")];
    let (screen, mut app) = window("variables-follows", &files);
    opened(&screen, &mut app, "a.py");
    let view = active(&app, 0).id();
    app.run_command(&screen.ctx, Command::ShowVariables, On::View(view));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Variables: a.py"), "{shot:?}");
    assert_eq!(panes(&app)[1], [("a.py".to_string(), true)]);
    assert_eq!(app.tabs.focused(), 0, "the keys stay with the notebook");
    opened(&screen, &mut app, "b.py");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Variables: b.py"), "{shot:?}");
    opened(&screen, &mut app, "notes.md");
    assert_eq!(panes(&app)[1], [("b.py".to_string(), true)]);
    assert!(app.tabs.stale(active(&app, 1).id()), "a file that is no notebook fades it");
    let view = app.tabs.panes()[0].active_tab().unwrap().id();
    assert!(!app.window.has_variables(view), "a Markdown file offers a Variables tab");
}

/// Adds `command` to Control off macOS like egui-winit.
fn control() -> Modifiers {
    if cfg!(target_os = "macos") { Modifiers::CTRL } else { Modifiers::CTRL | Modifiers::COMMAND }
}

fn focused_file(app: &Root) -> String {
    crate::workspace::paths::name(&active(app, app.tabs.focused()).path).to_string()
}

#[test]
fn each_key_of_next_tab_and_previous_tab_steps_through_the_focused_pane_and_wraps_at_the_ends() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (screen, mut app) = window("tab-steps", &files);
    files.iter().for_each(|(file, _)| opened(&screen, &mut app, file));
    let (next, previous) = match cfg!(target_os = "macos") {
        true => (
            vec![
                key(Key::Tab, control()),
                key(Key::CloseCurlyBracket, Modifiers::COMMAND | Modifiers::SHIFT),
                key(Key::ArrowRight, Modifiers::COMMAND | Modifiers::ALT),
            ],
            vec![
                key(Key::Tab, control() | Modifiers::SHIFT),
                key(Key::OpenCurlyBracket, Modifiers::COMMAND | Modifiers::SHIFT),
                key(Key::ArrowLeft, Modifiers::COMMAND | Modifiers::ALT),
            ],
        ),
        false => (
            vec![key(Key::Tab, control()), key(Key::PageDown, control())],
            vec![key(Key::Tab, control() | Modifiers::SHIFT), key(Key::PageUp, control())],
        ),
    };
    let mut seen = Vec::new();
    for press in next {
        frames(&screen, &mut app, vec![vec![press], vec![]]);
        seen.push(focused_file(&app));
    }
    for press in previous {
        frames(&screen, &mut app, vec![vec![press], vec![]]);
        seen.push(focused_file(&app));
    }
    let expected = match cfg!(target_os = "macos") {
        true => ["a.txt", "b.txt", "c.txt", "b.txt", "a.txt", "c.txt"].as_slice(),
        false => ["a.txt", "b.txt", "a.txt", "c.txt"].as_slice(),
    };
    assert_eq!(seen, expected);
    let view = active(&app, 0).id();
    until(&screen, &mut app, |_| code_text_has_keys(&screen, view));
}

#[test]
fn next_tab_stays_in_the_focused_pane() {
    let (screen, mut app) = window("tab-steps-pane", &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    opened(&screen, &mut app, "a.txt");
    pressed(&screen, &mut app, Key::Backslash, Modifiers::NONE);
    opened(&screen, &mut app, "b.txt");
    assert!(app.runs(Command::NextTab, On::Shown));
    frames(&screen, &mut app, vec![vec![key(Key::Tab, control())], vec![]]);
    assert_eq!((app.tabs.focused(), focused_file(&app)), (1, "a.txt".into()));
    pressed(&screen, &mut app, Key::Num1, Modifiers::NONE);
    assert!(!app.runs(Command::NextTab, On::Shown), "the left pane has one tab");
}

#[test]
fn reopen_closed_tab_opens_the_files_closed_latest_first_and_passes_over_one_open_again() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (screen, mut app) = window("reopen-tab", &files);
    assert!(!app.offers(Command::ReopenClosedTab, On::Shown));
    files.iter().for_each(|(file, _)| opened(&screen, &mut app, file));
    for _ in files {
        pressed(&screen, &mut app, Key::W, Modifiers::NONE);
    }
    assert!(app.tabs.iter().next().is_none());
    pressed(&screen, &mut app, Key::T, Modifiers::SHIFT);
    assert_eq!(panes(&app), [[("a.txt".into(), false)]]);
    opened(&screen, &mut app, "b.txt");
    pressed(&screen, &mut app, Key::T, Modifiers::SHIFT);
    assert_eq!(focused_file(&app), "c.txt");
    assert!(app.tabs.iter().all(|tab| !tab.transient));
    assert!(!app.offers(Command::ReopenClosedTab, On::Shown), "b.txt is open again");
}

#[test]
fn up_and_enter_in_the_menu_of_a_text_pick_its_last_row_and_leave_the_text_as_it_was() {
    let (screen, mut app) = window("menu-keys", &[("a.txt", "a\nb\nc\n")]);
    opened(&screen, &mut app, "a.txt");
    let view = active(&app, 0).id();
    let caret =
        |app: &Root| format!("{:?}", app.tabs.tab_by_id(view).unwrap().views.text.selection);
    let text = egui::pos2(screen.size.x * 0.6, screen.size.y * 0.5);
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(text), vec![]]);
    let before = caret(&app);
    assert!(shot.has("Split Right"), "{shot:?}");
    let up = vec![press(Key::ArrowUp)];
    frames(&screen, &mut app, vec![up, vec![press(Key::Enter)], vec![]]);
    until(&screen, &mut app, |app| app.tabs.panes().len() == 2);
    assert_eq!(caret(&app), before);
    assert_eq!(app.tabs.doc_of(active(&app, 0)).unwrap().text(), "a\nb\nc\n");
}

/// The bytes that the tab of `view` shows.
fn binary(app: &Root, view: crate::focus::ViewId) -> &crate::views::hex::Binary {
    let content = app.tabs.tab_by_id(view).unwrap().content.view();
    content.and_then(crate::views::file::downcast).unwrap()
}

/// Opens the PNG `name` of the window in the hex view and waits for its fields.
fn opened_bytes(screen: &Screen, app: &mut Root, name: &str) -> crate::focus::ViewId {
    opened(screen, app, name);
    let view = app.view(name);
    app.run_command(&screen.ctx, Command::ShowHex, On::View(view));
    until(screen, app, |app| app.window.has_fields(view));
    view
}

#[test]
fn the_fields_beside_the_bytes_follow_the_tab_and_share_its_selection() {
    let (screen, mut app) = window("fields-follow", &[]);
    for (name, data) in [("a.png", 100), ("b.png", 50)] {
        std::fs::write(app.root().join(name), dissect::testing::png(data)).unwrap();
    }
    let view = opened_bytes(&screen, &mut app, "a.png");
    app.run_command(&screen.ctx, Command::OpenStructure, On::View(view));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Structure: a.png") && shot.has("IHDR"), "{shot:?}");
    assert_eq!(panes(&app)[1], [("a.png".to_string(), true)]);
    assert_eq!(app.tabs.focused(), 0, "the keys stay with the bytes");
    let shot = frames(&screen, &mut app, vec![shot.click("IHDR"), vec![], vec![]]);
    assert_eq!(binary(&app, view).view.selection(binary(&app, view).len()), 0x08..0x21);
    assert!(shot.has("Width"), "a chunk picked opens");
    let bytes = app.tabs.tab_mut(view).unwrap().content.view_mut().unwrap();
    (bytes as &mut dyn std::any::Any)
        .downcast_mut::<crate::views::hex::Binary>()
        .unwrap()
        .view
        .select(0x11..0x12);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(shot.has("Width"), "the cursor's field opens the rows above it: {:?}", shot.texts());
    frames(&screen, &mut app, vec![shot.click("Height"), vec![], vec![]]);
    assert_eq!(binary(&app, view).view.selection(binary(&app, view).len()), 0x14..0x18);
    app.tabs.focus(0);
    opened_bytes(&screen, &mut app, "b.png");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Structure: b.png"), "{shot:?}");
}

#[test]
fn toggle_structure_marks_leaves_the_bytes_plain_and_still_offers_their_tab() {
    let (screen, mut app) = window("fields-toggle", &[]);
    std::fs::write(app.root().join("a.png"), dissect::testing::png(10)).unwrap();
    let view = opened_bytes(&screen, &mut app, "a.png");
    assert!(!binary(&app, view).view.plain);
    app.run_command(&screen.ctx, Command::ToggleStructureMarks, On::Shown);
    frames(&screen, &mut app, vec![vec![]]);
    assert!(binary(&app, view).view.plain);
    assert!(app.runs(Command::OpenStructure, On::View(view)));
}

#[test]
fn a_header_of_a_tar_reads_its_fields_once_its_row_opens_or_the_cursor_is_in_it() {
    let (screen, mut app) = window("fields-unread", &[]);
    std::fs::write(app.root().join("a.tar"), dissect::testing::tar(&["b.txt", "c.txt"])).unwrap();
    opened(&screen, &mut app, "a.tar");
    let view = app.view("a.tar");
    until(&screen, &mut app, |app| app.window.has_fields(view));
    // The cursor starts in the header of the first entry.
    until(&screen, &mut app, |app| !binary(app, view).field_is_unread(&[0, 0]));
    assert!(binary(&app, view).field_is_unread(&[1, 0]));
    app.run_command(&screen.ctx.clone(), Command::OpenStructure, On::View(view));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Mode") && shot.has("0644"), "{:?}", shot.texts());
    // A click on the caret opens a row without moving the cursor.
    let caret = |shot: &ui::testing::Screenshot, name: &str| shot.at(name) - egui::vec2(12.0, 0.0);
    let shot = frames(&screen, &mut app, ui::testing::click_frames(caret(&shot, "c.txt")).into());
    let header = shot.texts.iter().rfind(|text| text.text == "Header").unwrap();
    let at = header.pos + egui::vec2(-10.0, 4.0);
    frames(&screen, &mut app, ui::testing::click_frames(at).into());
    until(&screen, &mut app, |app| !binary(app, view).field_is_unread(&[1, 0]));
    assert_eq!(binary(&app, view).view.head, 0);
}

#[test]
fn the_arrows_move_the_selection_of_a_structure_tab_once_a_row_is_clicked() {
    let (screen, mut app) = window("fields-keys", &[]);
    std::fs::write(app.root().join("a.png"), dissect::testing::png(10)).unwrap();
    let view = opened_bytes(&screen, &mut app, "a.png");
    app.run_command(&screen.ctx.clone(), Command::OpenStructure, On::View(view));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    // The status line names the field first, so the row of the tree is the last text.
    frames(&screen, &mut app, vec![shot.click_top("Signature"), vec![], vec![]]);
    let mut selection_after = |key: Key| {
        frames(&screen, &mut app, vec![vec![ui::testing::press(key)], vec![], vec![]]);
        let bytes = binary(&app, view);
        bytes.view.selection(bytes.len())
    };
    assert_eq!(selection_after(Key::ArrowDown), 0x08..0x21, "the IHDR chunk");
    assert_eq!(selection_after(Key::ArrowRight), 0x08..0x21, "the row opens");
    assert_eq!(selection_after(Key::ArrowRight), 0x08..0x0C, "its length");
    assert_eq!(selection_after(Key::ArrowLeft), 0x08..0x21);
    assert_eq!(selection_after(Key::ArrowUp), 0..8);
    let whole = selection_after(Key::ArrowUp);
    assert_eq!(whole.start, 0, "the root");
    assert_eq!(selection_after(Key::ArrowDown), 0..8, "the row under the root");
}
