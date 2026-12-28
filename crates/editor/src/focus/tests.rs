use super::{Focused, PendingFocus, UndoTarget};
use egui::{Key, Modifiers};
use ui::testing::{key, press};

use crate::testing::{code_text_has_keys, draw_until, frames, opened, opened_in, tab_at, until};

#[test]
fn nothing_open_leaves_the_keys_to_the_page() {
    let ctx = egui::Context::default();
    assert_eq!(Focused::find(&ctx, false, false), Focused::Page);
    assert_eq!(Focused::find(&ctx, false, true), Focused::Tree);
}

#[test]
fn a_focused_widget_takes_the_keys_from_the_tree() {
    let ctx = egui::Context::default();
    ctx.memory_mut(|m| m.request_focus(super::code_text(crate::focus::ViewId::next())));
    assert_eq!(Focused::find(&ctx, false, true), Focused::Widget);
    super::unfocus_widgets(&ctx);
    assert_eq!(Focused::find(&ctx, false, true), Focused::Tree);
}

#[test]
fn the_palette_takes_the_keys_from_the_tree() {
    let ctx = egui::Context::default();
    assert_eq!(Focused::find(&ctx, true, true), Focused::Palette);
}

#[test]
fn an_undo_goes_to_the_workspace_from_the_tree_and_from_a_page_without_history() {
    use crate::focus::PageHistory::{Image, Nothing, Text};
    assert_eq!(Focused::Tree.undo_target(Image), UndoTarget::Workspace);
    assert_eq!(Focused::Page.undo_target(Nothing), UndoTarget::Workspace);
    assert_eq!(Focused::Page.undo_target(Image), UndoTarget::Image);
    assert_eq!(Focused::Page.undo_target(Text), UndoTarget::Text);
    assert_eq!(Focused::Widget.undo_target(Text), UndoTarget::Widget);
    assert_eq!(Focused::Palette.undo_target(Image), UndoTarget::Widget);
}

#[test]
fn keys_moved_to_a_tab_wait_for_its_view() {
    let (a, b) = (crate::focus::ViewId::next(), crate::focus::ViewId::next());
    let (ctx, mut focus) = (egui::Context::default(), PendingFocus::default());
    focus.move_to(Some(a));
    assert!(!focus.takes(&ctx, b));
    assert!(focus.takes(&ctx, a));
    assert!(!focus.takes(&ctx, a));
    focus.move_to(Some(a));
    focus.keep_for(Some(b));
    assert!(!focus.takes(&ctx, a));
}

#[test]
fn the_status_line_states_the_lines_that_a_text_selects() {
    let (screen, mut app) = opened_in("summary", &[("a.txt", "ab\ncd\n")], "a.txt");
    app.text("a.txt").set_selection((0, 4));
    draw_until(&screen, &mut app, |shot| shot.has("Line 2, Column 2 (2 lines)"));
    app.text("a.txt").set_selection((3, 4));
    draw_until(&screen, &mut app, |shot| shot.has("Line 2, Column 2 (1 char)"));
}

#[test]
fn clicking_the_tab_of_a_text_gives_the_text_the_keys() {
    let (screen, mut app) = opened_in("tab-keys", &[("a.txt", "a\n"), ("b.txt", "b\n")], "a.txt");
    opened(&screen, &mut app, "b.txt");
    let (a, b) = (app.view("a.txt"), app.view("b.txt"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let tab = tab_at(&shot, "a.txt", (0.0, f32::MAX));
    frames(&screen, &mut app, ui::testing::click_frames(tab).into());
    until(&screen, &mut app, |_| code_text_has_keys(&screen, a));
    frames(&screen, &mut app, vec![vec![egui::Event::Text("z".into())]]);
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "za\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let tab = tab_at(&shot, "b.txt", (0.0, f32::MAX));
    frames(&screen, &mut app, ui::testing::click_frames(tab).into());
    until(&screen, &mut app, |_| code_text_has_keys(&screen, b));
}

#[test]
fn a_tab_shown_in_place_of_a_closed_one_takes_the_keys_from_the_page() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (screen, mut app) = opened_in("close-keys", &files, "a.txt");
    opened(&screen, &mut app, "b.txt");
    opened(&screen, &mut app, "c.txt");
    let (a, b) = (app.view("a.txt"), app.view("b.txt"));
    app.focus_pane(0);
    let c = app.view("c.txt");
    until(&screen, &mut app, |_| code_text_has_keys(&screen, c));
    frames(&screen, &mut app, vec![vec![key(Key::W, Modifiers::COMMAND)]]);
    until(&screen, &mut app, |_| code_text_has_keys(&screen, b));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let pos = tab_at(&shot, "b.txt", (0.0, f32::MAX));
    let middle = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Middle,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let click = vec![vec![egui::Event::PointerMoved(pos)], vec![middle(true)], vec![middle(false)]];
    frames(&screen, &mut app, click);
    assert!(!app.tabs.contains(&app.at("b.txt")));
    until(&screen, &mut app, |_| code_text_has_keys(&screen, a));
}

#[test]
fn closing_a_tab_leaves_the_keys_with_the_tree_or_the_filter() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
    let (screen, mut app) = opened_in("close-tree-keys", &files, "a.txt");
    opened(&screen, &mut app, "b.txt");
    opened(&screen, &mut app, "c.txt");
    let close = || vec![vec![key(Key::W, Modifiers::COMMAND)], vec![], vec![], vec![]];
    let (explorer, mut tree) = app.files();
    explorer.focus_tree(&mut tree);
    frames(&screen, &mut app, vec![vec![]]);
    frames(&screen, &mut app, close());
    assert!(!app.tabs.contains(&app.at("c.txt")));
    assert_eq!(app.focused(&screen.ctx), Focused::Tree);
    let filter = app.extensions.tree.filter_id.unwrap();
    screen.ctx.memory_mut(|m| m.request_focus(filter));
    frames(&screen, &mut app, vec![vec![]]);
    frames(&screen, &mut app, close());
    assert!(!app.tabs.contains(&app.at("b.txt")));
    assert!(screen.ctx.memory(|m| m.has_focus(filter)));
}

#[test]
fn a_file_picked_in_go_to_file_takes_the_keys() {
    let files = [("a.txt", "a\n"), ("b.txt", "b\n")];
    let (screen, mut app) = opened_in("palette-keys", &files, "a.txt");
    let go = key(Key::P, Modifiers::COMMAND);
    let typed = egui::Event::Text("b.txt".into());
    frames(&screen, &mut app, vec![vec![go], vec![typed], vec![press(Key::Enter)], vec![]]);
    until(&screen, &mut app, |app| app.tabs.contains(&app.at("b.txt")));
    let b = app.view("b.txt");
    until(&screen, &mut app, |_| code_text_has_keys(&screen, b));
}
