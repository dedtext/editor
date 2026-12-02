use std::cell::Cell;

use egui::Event;

use super::*;
use crate::fixtures::WINDOW;
use crate::testing::{Screen, press, right_click};

const LINES: [(&str, &str); 2] = [("Open…", "⌘O"), ("New Buffer", "⌘N")];

fn lines() -> Vec<(&'static str, String)> {
    LINES.iter().map(|(name, key)| (*name, key.to_string())).collect()
}

const FOLDERS: [Recent; 2] = [
    Recent { kind: Kind::Folders, name: "api + web", path: "~/src", tint: None },
    Recent { kind: Kind::Folder, name: "editor", path: "~/src", tint: Some(theme::Hue::Blue) },
];
const FILES: [Recent; 1] =
    [Recent { kind: Kind::File(None), name: "notes.md", path: "~", tint: None }];

const MENU: &[&[menu::Action<char>]] = &[&[
    menu::Action {
        value: 'c',
        glyph: None,
        label: "Copy Path",
        muted: false,
        waiting: false,
        shortcut: None,
    },
    menu::Action {
        value: 'r',
        glyph: None,
        label: "Reveal in Finder",
        muted: false,
        waiting: false,
        shortcut: None,
    },
]];

fn sections() -> [Section<'static, char>; 2] {
    [
        Section { heading: "Recent Folders", recents: &FOLDERS, menu: MENU },
        Section { heading: "Recent Files", recents: &FILES, menu: MENU },
    ]
}

#[test]
fn the_recent_folders_stand_under_the_commands_and_above_the_files_in_dense_rows() {
    let screen = Screen::new(WINDOW);
    let shot = screen.draw(Vec::new(), |ui| _ = welcome(ui, &lines(), &sections(), true));
    let (open, folders, files) =
        (shot.find("Open…").rect, shot.find("Recent Folders").rect, shot.find("Recent Files").rect);
    let (api, editor, notes) =
        (shot.find("api + web").rect, shot.find("editor").rect, shot.find("notes.md").rect);
    assert!(open.bottom() < folders.top() && folders.bottom() < api.top(), "{shot:?}");
    assert!(editor.bottom() < files.top() && files.bottom() < notes.top(), "{shot:?}");
    let pitch = editor.center().y - api.center().y;
    assert!((pitch - 22.0).abs() < 0.5, "a row is a tree row tall: {pitch}");
}

#[test]
fn a_pick_names_its_section_among_all_of_them_where_an_empty_one_is_left_out() {
    let screen = Screen::new(WINDOW);
    let sections = [
        Section { heading: "Recent Folders", recents: &[], menu: MENU },
        Section { heading: "Recent Files", recents: &FILES, menu: MENU },
    ];
    let picked = Cell::new(None);
    let add = |ui: &mut Ui| {
        picked.set(welcome(ui, &lines(), &sections, true).or(picked.take()));
    };
    screen.draw(Vec::new(), add);
    let notes = screen.draw(Vec::new(), add).find("notes.md").rect;
    screen.click(notes.center(), add);
    assert_eq!(picked.take(), Some(Pick::Open(1, 0)));
}

#[test]
fn a_section_without_a_row_is_left_out_and_the_page_is_as_narrow_as_its_commands() {
    let screen = Screen::new(WINDOW);
    let empty = [Section::<char> { heading: "Recent Folders", recents: &[], menu: &[] }];
    let shot = screen.draw(Vec::new(), |ui| _ = welcome(ui, &lines(), &empty, true));
    assert!(!shot.has("Recent Folders"));
    let bare =
        Screen::new(WINDOW).draw(Vec::new(), |ui| _ = welcome::<char>(ui, &lines(), &[], true));
    assert_eq!(shot.find("Open…").rect, bare.find("Open…").rect);
}

#[test]
fn a_click_on_a_row_opens_it_and_a_click_on_its_cross_removes_it() {
    let screen = Screen::new(WINDOW);
    let picked = Cell::new(None);
    let add = |ui: &mut Ui| {
        picked.set(welcome(ui, &lines(), &sections(), true).or(picked.take()));
    };
    let notes = screen.draw(Vec::new(), add).find("notes.md").rect;
    screen.click(notes.center(), add);
    assert_eq!(picked.take(), Some(Pick::Open(1, 0)));
    let hovered = screen.draw(vec![Event::PointerMoved(notes.center())], add);
    assert!(!hovered.has("~"), "the path gives way to the cross under the pointer");
    let cross = hovered.texts.iter().find(|t| t.text == icon::X).expect("a cross").rect.center();
    screen.click(cross, add);
    assert_eq!(picked.take(), Some(Pick::Remove(1, 0)));
}

#[test]
fn a_row_that_leaves_recenters_the_page_on_the_frame_that_it_leaves() {
    let screen = Screen::new(WINDOW);
    screen.draw(Vec::new(), |ui| _ = welcome(ui, &lines(), &sections(), true));
    let fewer = [Section { heading: "Recent Folders", recents: &FOLDERS[..1], menu: MENU }];
    let shot = screen.draw(Vec::new(), |ui| _ = welcome(ui, &lines(), &fewer, true));
    let fresh = Screen::new(WINDOW).draw(Vec::new(), |ui| _ = welcome(ui, &lines(), &fewer, true));
    assert_eq!(shot.find("Open…").rect, fresh.find("Open…").rect);
}

#[test]
fn a_heading_lines_up_with_the_rows_names_and_its_hairline_starts_on_the_edge_of_the_commands() {
    let screen = Screen::new(WINDOW);
    let shot = screen.draw(Vec::new(), |ui| _ = welcome(ui, &lines(), &sections(), true));
    let (folders, api) = (shot.find("Recent Folders").rect, shot.find("api + web").rect);
    assert!((folders.left() - api.left()).abs() < 1.0, "{folders:?} {api:?}");
    let edge = shot.find("Open…").rect.left();
    let row = |points: &[egui::Pos2; 2]| (points[0].y - folders.center().y).abs() < 2.0;
    let lines: Vec<_> =
        shot.segments().filter(|(points, _)| row(points)).map(|(p, _)| *p).collect();
    let lead = lines
        .iter()
        .any(|p| (p[0].x.min(p[1].x) - edge).abs() < 1.0 && p[0].x.max(p[1].x) < folders.left());
    let after = lines.iter().any(|p| p[0].x.min(p[1].x) > folders.right());
    assert!(lead && after, "{lines:?} around {folders:?} from {edge}");
}

#[test]
fn a_right_click_on_a_row_opens_its_sections_menu_and_a_pick_names_the_row_and_the_action() {
    let screen = Screen::new(WINDOW);
    let picked = Cell::new(None);
    let add = |ui: &mut Ui| {
        picked.set(welcome(ui, &lines(), &sections(), true).or(picked.take()));
    };
    screen.draw(Vec::new(), add);
    let editor = screen.draw(Vec::new(), add).find("editor").rect.center();
    screen.draw(right_click(editor), add);
    let menu = screen.draw(Vec::new(), add);
    assert!(menu.has("Copy Path"), "{menu:?}");
    assert_eq!(picked.take(), None, "a right click opens nothing");
    screen.click(menu.find("Reveal in Finder").rect.center(), add);
    assert_eq!(picked.take(), Some(Pick::Menu(0, 1, 'r')));
}

#[test]
fn a_launchers_keys_line_up_in_a_column_with_their_modifiers_right_aligned_against_it() {
    let screen = Screen::new(WINDOW);
    let lines =
        [("New", "⌘N".to_string()), ("Open", "⌘O".to_string()), ("Palette", "⇧⌘P".to_string())];
    let shot = screen.draw(Vec::new(), |ui| {
        welcome::<()>(ui, &lines, &[], true);
    });
    let (n, o, p) = (shot.find("N").rect, shot.find("O").rect, shot.find("P").rect);
    assert!(n.left() == o.left() && o.left() == p.left(), "{shot:?}");
    let ends: Vec<f32> = ["⌘", "⇧⌘"].iter().map(|m| shot.find(m).rect.right()).collect();
    assert!((ends[0] - ends[1]).abs() < 0.01 && (ends[0] - n.left()).abs() < 0.01, "{shot:?}");
}

#[test]
fn a_tinted_row_bands_in_its_workspaces_ground_and_a_path_stands_in_as_far_as_a_glyph() {
    let screen = Screen::new(WINDOW);
    let inset = Cell::new(0.0);
    let shot = screen.draw(Vec::new(), |ui| {
        inset.set(glyph_inset(ui, &theme(ui)));
        _ = welcome(ui, &lines(), &sections(), true);
    });
    let tinted = theme::Theme::from_visuals(&screen.ctx.global_style().visuals)
        .tinted(theme::Hue::Blue, theme::Share::Half)
        .bg;
    let bands: Vec<_> = shot.rects().filter(|r| r.fill == tinted).map(|r| r.rect).collect();
    let editor = shot.find("editor").rect;
    assert_eq!(bands.len(), 1, "only the tinted row bands at rest: {bands:?}");
    assert!(bands[0].contains(editor.center()), "{bands:?} {editor:?}");
    let row = |r: &egui::Rect| (r.center().y - editor.center().y).abs() < 1.0;
    let path = shot.texts.iter().filter(|t| t.text == "~/src").map(|t| t.rect).find(row).unwrap();
    assert!(
        inset.get() > 0.0 && (bands[0].right() - inset.get() - path.right()).abs() < 1.0,
        "{path:?} {bands:?}"
    );
}

#[test]
fn a_chosen_tinted_row_deepens_its_own_hue_instead_of_the_selection() {
    let screen = Screen::new(WINDOW);
    let draw = |ui: &mut Ui| _ = welcome(ui, &lines(), &sections(), true);
    screen.draw(Vec::new(), draw);
    let shot = screen.draw(vec![press(Key::ArrowDown)], draw);
    let plain = theme::Theme::from_visuals(&screen.ctx.global_style().visuals);
    let deep = plain.hue_band(theme::Hue::Blue, true);
    let editor = shot.find("editor").rect;
    let bands: Vec<_> = shot.rects().filter(|r| r.fill == deep).map(|r| r.rect).collect();
    assert_eq!(bands.len(), 1, "{bands:?}");
    assert!(bands[0].contains(editor.center()), "{bands:?} {editor:?}");
}

fn picks_from_keys(
    screen: &Screen,
    sections: &[Section<char>],
    keys: bool,
    presses: &[Key],
) -> Vec<Pick<char>> {
    let picked = std::cell::RefCell::new(Vec::new());
    let add = |ui: &mut Ui| picked.borrow_mut().extend(welcome(ui, &lines(), sections, keys));
    screen.draw(Vec::new(), add);
    for &key in presses {
        screen.draw(vec![press(key)], add);
    }
    picked.into_inner()
}

#[test]
fn enter_opens_the_first_recent_place_of_a_page_that_has_one() {
    let screen = Screen::new(WINDOW);
    assert_eq!(picks_from_keys(&screen, &sections(), true, &[Key::Enter]), [Pick::Open(0, 0)]);
}

#[test]
fn the_arrows_move_through_the_commands_and_on_into_the_recent_places() {
    let screen = Screen::new(WINDOW);
    let (down, up, enter) = (Key::ArrowDown, Key::ArrowUp, Key::Enter);
    let presses = [down, down, enter, up, up, up, enter, up, up, enter];
    let picks = picks_from_keys(&screen, &sections(), true, &presses);
    assert_eq!(picks, [Pick::Open(1, 0), Pick::Command(1), Pick::Command(0)]);
}

#[test]
fn a_page_without_a_recent_place_chooses_no_row_until_an_arrow_chooses_the_first_command() {
    let screen = Screen::new(WINDOW);
    let empty = [Section::<char> { heading: "Recent Folders", recents: &[], menu: MENU }];
    let presses = [Key::Enter, Key::ArrowDown, Key::Enter];
    assert_eq!(picks_from_keys(&screen, &empty, true, &presses), [Pick::Command(0)]);
}

#[test]
fn up_on_a_page_without_a_recent_place_chooses_the_last_command() {
    let screen = Screen::new(WINDOW);
    let empty = [Section::<char> { heading: "Recent Folders", recents: &[], menu: MENU }];
    let presses = [Key::ArrowUp, Key::Enter];
    assert_eq!(picks_from_keys(&screen, &empty, true, &presses), [Pick::Command(1)]);
}

#[test]
fn a_page_without_the_keys_leaves_the_arrows_and_enter() {
    let screen = Screen::new(WINDOW);
    let presses = [Key::ArrowDown, Key::Enter];
    assert_eq!(picks_from_keys(&screen, &sections(), false, &presses), []);
}

#[test]
fn the_pointer_brings_the_band_to_the_row_that_it_moves_over() {
    let screen = Screen::new(WINDOW);
    let picked = Cell::new(None);
    let add = |ui: &mut Ui| {
        picked.set(welcome(ui, &lines(), &sections(), true).or(picked.take()));
    };
    screen.draw(Vec::new(), add);
    let open = screen.draw(Vec::new(), add).find("Open…").rect.center();
    screen.draw(vec![Event::PointerMoved(open)], add);
    screen.draw(vec![Event::PointerMoved(open + Vec2::new(1.0, 0.0))], add);
    screen.draw(vec![press(Key::ArrowDown)], add);
    screen.draw(vec![press(Key::Enter)], add);
    assert_eq!(picked.take(), Some(Pick::Command(1)));
}
