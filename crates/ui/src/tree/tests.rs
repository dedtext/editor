use egui::{Event, Rect, Ui, Vec2, pos2, vec2};

use crate::fixtures::{
    FILE, WINDOW, circles, drawn_theme, plain_band, plain_row, plain_words, terminal_tab,
};
use crate::testing::{Screen, Screenshot};
use crate::*;

fn counts(counts: [usize; 3]) -> tree::Marks {
    tree::Marks { counts, ..Default::default() }
}

#[test]
fn a_chain_of_folders_has_only_its_slashes_subtle_unless_it_is_ignored() {
    let screen = Screen::new(WINDOW);
    let folder = tree::Entry::Folder { open: Some(false) };
    let ignored = tree::Marks { ignored: true, ..Default::default() };
    let shot = screen.draw(Vec::new(), |ui| {
        plain_row(ui, 0, folder, "a/b/c", Default::default());
        plain_row(ui, 0, folder, "x/y", ignored);
    });
    let sections = |name: &str| {
        let job = &shot.text_shape(name).galley.job;
        testing::sections(job).map(|(text, f)| (text.to_string(), f.color)).collect::<Vec<_>>()
    };
    let t = drawn_theme(&screen.ctx);
    let name_color = sections("a/b/c")[0].1;
    assert_ne!(name_color, t.subtle);
    let chain =
        [("a", name_color), ("/", t.subtle), ("b", name_color), ("/", t.subtle), ("c", name_color)];
    assert_eq!(sections("a/b/c"), chain.map(|(text, color)| (text.to_string(), color)));
    assert!(sections("x/y").iter().all(|(_, color)| *color == t.subtle));
}

#[test]
fn a_diff_tag_is_a_plus_in_success_and_a_minus_in_danger_in_a_tags_letters() {
    let screen = Screen::new(WINDOW);
    let tagged = |mark, name: &str| {
        let entry = tree::Entry::File { tag: Some(tree::Tag { mark, hue: Hue::Green }) };
        screen.draw(Vec::new(), |ui| {
            plain_row(ui, 1, entry, name, Default::default());
        })
    };
    let diff = tagged(tree::Mark::Diff, "fix.diff");
    let rb = tagged(tree::Mark::Text("rb"), "notes.rb");
    let letters = &rb.text_shape("rb").galley.job.sections[0].format.font_id;
    let sections = &diff.text_shape("+\u{2013}").galley.job.sections;
    let formats: Vec<_> = sections.iter().map(|s| (s.format.color, &s.format.font_id)).collect();
    let t = drawn_theme(&screen.ctx);
    assert_eq!(formats, [(t.success, letters), (t.danger, letters)]);
}

#[test]
fn a_locked_folder_bears_a_lock_and_its_note_starts_at_the_glyphs_of_its_files() {
    let screen = Screen::new(WINDOW);
    let shot = screen.draw(Vec::new(), |ui| {
        let folder = tree::Entry::Folder { open: Some(true) };
        let locked = tree::Marks { locked: true, ..Default::default() };
        plain_row(ui, 0, folder, "shut", locked);
        tree::entry_note(ui, 1, "Permission denied");
        plain_row(ui, 1, FILE, "a.txt", Default::default());
    });
    let count = |glyph: &str| shot.texts().iter().filter(|text| **text == glyph).count();
    assert_eq!((count(crate::icon::LOCK_SIMPLE), count(crate::icon::FILE)), (1, 1));
    let left = |text: &str| shot.find(text).pos.x;
    assert!((left("Permission denied") - left(crate::icon::FILE)).abs() < 5.0);
    assert!(left("Permission denied") < left("a.txt"));
}

#[test]
fn an_active_tree_row_is_raised_apart_from_a_selected_one_tinted_with_the_accent() {
    let screen = Screen::new(WINDOW);
    let shot = screen.draw(Vec::new(), |ui| {
        tree::entry(ui, tree::Highlight::Active, 0, FILE, "shown.py", Default::default());
        tree::entry(
            ui,
            tree::Highlight::Selected { active: false },
            0,
            FILE,
            "selected.py",
            Default::default(),
        );
    });
    let t = drawn_theme(&screen.ctx);
    let fills: Vec<_> = shot.rects().map(|r| r.fill).collect();
    assert!(fills.contains(&t.raised()), "the shown file's band: {fills:?}");
    assert!(fills.contains(&t.accent.gamma_multiply(0.18)), "the selected row's band: {fills:?}");
}

#[test]
fn an_active_tree_rows_glyph_is_in_the_color_of_its_tabs_glyph_even_while_selected() {
    use crate::tree::Highlight;
    let screen = Screen::new(WINDOW);
    let row = |highlight| {
        let shot = screen.draw(Vec::new(), |ui| {
            tree::entry(ui, highlight, 0, FILE, "a.py", Default::default());
        });
        shot.find(icon::FILE).color
    };
    let tab = screen.draw(Vec::new(), |ui| {
        let tab = band::Tab { label: "a.py", file: Some(FILE), ..Default::default() };
        plain_band(ui, &mut 0, &[tab], band::Over::Code);
    });
    let tab = tab.find(icon::FILE).color;
    let muted = drawn_theme(&screen.ctx).muted;
    assert_ne!(tab, muted);
    assert_eq!(row(Highlight::Active), tab);
    assert_eq!(row(Highlight::Selected { active: true }), tab);
    assert_eq!(row(Highlight::Selected { active: false }), muted);
    assert_eq!(row(Highlight::None), muted);
}

#[test]
fn a_tree_row_squiggles_failures_under_its_name_and_counts_warnings_and_conflicts() {
    let shot = Screen::new(WINDOW).draw(Vec::new(), |ui| {
        plain_row(ui, 0, FILE, "clean.py", Default::default());
        let folder = tree::Entry::Folder { open: Some(true) };
        plain_row(ui, 1, folder, "failing", counts([3, 1, 0]));
        plain_row(ui, 1, FILE, "marked.py", counts([0, 0, 4]));
        button::tally(ui, "none", &[], button::TallyKind::Errors);
        button::tally(ui, "errors", &[button::Finding::default(); 2], button::TallyKind::Errors);
    });
    let texts = plain_words(&shot);
    assert_eq!(texts, ["clean.py", "1", "failing", "4", "marked.py", "2"], "{texts:?}");
    let t = Theme::dark();
    let danger = egui::epaint::ColorMode::Solid(t.danger);
    let squiggles = shot.paths().filter(|path| path.stroke.color == danger).count();
    assert_eq!(squiggles, 1, "the folder with errors is squiggled");
}

#[test]
fn a_deleted_file_is_struck_through_and_only_unsaved_typing_ends_in_a_dot() {
    let screen = Screen::new(WINDOW);
    let shot = screen.draw(Vec::new(), |ui| {
        let folder = tree::Entry::Folder { open: Some(false) };
        plain_row(ui, 0, folder, "lib", Default::default());
        let removed = tree::Marks { removed: true, ..Default::default() };
        plain_row(ui, 1, FILE, "gone.py", removed);
        let unsaved = tree::Marks { unsaved: true, ..Default::default() };
        plain_row(ui, 1, FILE, "typing.py", unsaved);
    });
    let gone = shot.text_shape("gone.py").galley.job.sections[0].format.clone();
    assert_eq!(gone.strikethrough.width, 1.0);
    assert_eq!(gone.strikethrough.color, gone.color);
    assert_eq!(gone.color, drawn_theme(&screen.ctx).muted);
    assert_eq!(shot.text_shape("typing.py").galley.job.sections[0].format.strikethrough.width, 0.0);
    assert_eq!(circles(&shot).len(), 1);
}

#[test]
fn a_tree_rows_cut_name_is_clipped_at_the_pane_and_whole_past_it_under_the_pointer() {
    let (screen, name) = (Screen::new(WINDOW), "a_name_far_too_long_for_its_pane.py");
    let row = |ui: &mut Ui| {
        ui.set_clip_rect(ui.max_rect().with_max_x(120.0));
        plain_row(ui, 0, FILE, name, Default::default());
    };
    let at = |events| screen.draw(events, row).find(name).clone();
    let (rest, lit) = (at(Vec::new()), at(vec![Event::PointerMoved(pos2(60.0, 10.0))]));
    assert!(rest.clip.right() <= 120.0 && lit.clip.right() > lit.rect.right(), "{rest:?} {lit:?}");
}

#[test]
fn a_tag_narrower_than_two_letters_is_centered_where_two_letters_are() {
    use crate::tree::{Mark, Tag};
    let screen = Screen::new(vec2(400.0, 400.0));
    let shot = screen.draw(Vec::new(), |ui| {
        for (y, mark) in [(50.0, Mark::Text("rs")), (90.0, Mark::Text("c"))] {
            let t = theme(ui);
            let cell = Rect::from_center_size(pos2(50.0, y), Vec2::splat(t.cell()));
            let ink = crate::glyph::glyph(ui, cell, icon::FILE, crate::theme::SMALL, t.muted);
            crate::tree::tag(ui, ink, Tag { mark, hue: Hue::Blue }, t.bg);
        }
    });
    let center = |text: &str| {
        let shape = shot.text_shape(text);
        (crate::glyph::ink(&shape.galley).translate(shape.pos.to_vec2())).center().x
    };
    assert!((center("rs") - center("c")).abs() < 0.5, "{} and {}", center("rs"), center("c"));
}

#[test]
fn a_dirty_tabs_row_ends_its_folder_before_its_dot() {
    let screen = Screen::new(WINDOW);
    let row = |dirty| {
        let tab = band::Tab { label: "mod.rs", folder: "lexer", dirty, ..Default::default() };
        screen.draw(Vec::new(), |ui| _ = tree::tab_row(ui, &tab, false))
    };
    let dot = |shot: &Screenshot| shot.circles().next().map(|dot| dot.center.x - dot.radius);
    assert_eq!(dot(&row(false)), None);
    let dirty = row(true);
    assert!(dirty.find("lexer").rect.right() < dot(&dirty).expect("a dot"), "{dirty:?}");
}

#[test]
fn a_hidden_terminals_row_draws_its_ring_and_its_hourglass_in_accent_and_a_shown_ones_muted() {
    let screen = Screen::new(WINDOW);
    let t = drawn_theme(&screen.ctx);
    let showing = band::Showing::Hidden { heat: 0.0 };
    let row = |glyph| {
        screen.draw(Vec::new(), |ui| _ = tree::tab_row(ui, &terminal_tab(glyph, showing), false))
    };
    let ring = row(icon::CIRCLE_NOTCH);
    let accent = egui::epaint::ColorMode::Solid(t.accent);
    assert!(ring.paths().any(|path| path.stroke.color == accent), "the ring is not accent");
    let sand = row(icon::HOURGLASS);
    assert!(
        sand.texts.iter().any(|text| [
            icon::HOURGLASS_HIGH,
            icon::HOURGLASS_MEDIUM,
            icon::HOURGLASS_LOW
        ]
        .contains(&text.text.as_str())
            && text.color == t.accent),
        "{:?}",
        sand.texts
    );
    let idle = row(icon::TERMINAL_WINDOW);
    assert_eq!(idle.find(icon::TERMINAL_WINDOW).color, t.muted);
    let shown = screen.draw(Vec::new(), |ui| {
        let showing = band::Showing::InPane;
        _ = tree::tab_row(ui, &terminal_tab(icon::CIRCLE_NOTCH, showing), true)
    });
    let muted = egui::epaint::ColorMode::Solid(t.muted);
    assert!(shown.paths().any(|path| path.stroke.color == muted), "a shown ring is not muted");
}

#[test]
fn a_terminal_row_mixes_its_heat_of_accent_into_its_symbol() {
    let screen = Screen::new(WINDOW);
    let t = drawn_theme(&screen.ctx);
    let row = |heat| {
        let showing = band::Showing::Hidden { heat };
        let drawn =
            screen.draw(Vec::new(), |ui| _ = tree::tab_row(ui, &terminal_tab("◐", showing), false));
        drawn.find("◐").color
    };
    assert_eq!(row(1.0), t.accent);
    assert_eq!(row(0.0), t.muted);
    let half = row(0.5);
    assert!(half != t.accent && half != t.muted, "{half:?}");
}

#[test]
fn a_changed_files_row_shows_its_counts_before_its_box_and_senses_each_apart() {
    let row = crate::tree::Changed {
        name: "mod.rs",
        entry: crate::tree::ChangedEntry::Tracked,
        nested: true,
        counts: (5, 2),
        staged: None,
        active: false,
    };
    let clicked = |at: fn(&Screenshot) -> egui::Pos2| {
        let screen = Screen::new(egui::vec2(240.0, 60.0));
        let mut clicked = (false, false);
        let mut draw = |events| {
            screen.draw(events, |ui| {
                let (row, tick) = crate::tree::changed(ui, &row);
                clicked = (clicked.0 || row.clicked(), clicked.1 || tick.clicked());
            })
        };
        let shot = draw(Vec::new());
        assert!(shot.find("+5").rect.right() < shot.find("−2").rect.left(), "{shot:?}");
        let at = at(&shot);
        crate::testing::click_frames(at).into_iter().for_each(|events| _ = draw(events));
        clicked
    };
    assert_eq!(clicked(|shot| shot.find("mod.rs").rect.center()), (true, false));
    let past = |shot: &Screenshot| shot.find("−2").rect.right_center() + egui::vec2(12.0, 0.0);
    assert_eq!(clicked(past), (false, true));
}
