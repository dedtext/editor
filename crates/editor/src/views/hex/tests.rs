use egui::Modifiers;
use ui::testing::{Screen, press};

use super::*;
use crate::system::work;
use crate::testing::{
    backed_up, draw_until, file, frames, going_to, notice, opened, opened_in, retype, until, window,
};
use crate::window::Root;
use ui::code::Query;

fn searched(bytes: &[u8], (query, hex): (Query, bool)) -> Result<Matches, String> {
    let path = file("a.bin", bytes);
    let regex = pattern(&query, hex)?;
    search(&path, bytes.len() as u64, &regex, None)
}

fn query(text: &str, hex: bool) -> (Query, bool) {
    (Query { text: text.into(), case: true, ..Query::default() }, hex)
}

#[test]
fn the_forms_of_a_copy_write_the_same_bytes() {
    let bytes = b"/lib";
    assert_eq!(written(Form::Hex, bytes), "2F 6C 69 62");
    assert_eq!(written(Form::Text, bytes), "/lib");
    assert_eq!(written(Form::C, bytes), "{ 0x2f, 0x6c, 0x69, 0x62 }");
    assert_eq!(written(Form::Rust, bytes), "[0x2f, 0x6c, 0x69, 0x62]");
    assert_eq!(written(Form::Base64, bytes), "L2xpYg==");
}

#[test]
fn an_array_of_more_than_sixteen_bytes_is_written_sixteen_to_a_line() {
    let bytes: Vec<u8> = (0..20).collect();
    let rust = written(Form::Rust, &bytes);
    let lines: Vec<&str> = rust.lines().collect();
    assert_eq!(lines.len(), 4, "{rust}");
    assert_eq!(lines[0], "[");
    assert!(lines[1].starts_with("    0x00, 0x01,") && lines[1].ends_with("0x0f,"), "{rust}");
    assert_eq!(lines[3], "]");
    assert!(written(Form::C, &bytes).starts_with("{\n    0x00"));
}

#[test]
fn a_hex_query_finds_bytes_spaced_any_way_and_question_marks_match_any_byte() {
    let bytes = b"\x00GNU\x00..GNU\x00..GXU\x00";
    let found = searched(bytes, query("47 4E 55 00", true)).unwrap();
    assert_eq!(found.ranges, vec![1..5, 7..11]);
    let found = searched(bytes, query("47??5500", true)).unwrap();
    assert_eq!(found.total, 3);
}

#[test]
fn a_hex_query_that_is_not_pairs_of_digits_is_refused() {
    for wrong in ["4", "4G", "", "47 4"] {
        assert!(pattern(&query(wrong, true).0, true).is_err(), "{wrong:?}");
    }
}

#[test]
fn a_text_query_ignores_case_unless_asked_and_may_be_a_regular_expression() {
    let bytes = b"GNU gnu Gnu";
    let mut find = query("gnu", false);
    find.0.case = false;
    assert_eq!(searched(bytes, find.clone()).unwrap().total, 3);
    find.0.case = true;
    assert_eq!(searched(bytes, find.clone()).unwrap().total, 1);
    find.0.regex = true;
    find.0.text = "[Gg]n[uU]".into();
    assert_eq!(searched(bytes, find.clone()).unwrap().total, 2);
    find.0.text = "(".into();
    assert!(pattern(&find.0, false).is_err());
}

#[test]
fn a_search_finds_a_match_across_two_chunks_once() {
    let mut bytes = vec![0u8; (CHUNK * 3) as usize];
    let at = CHUNK as usize - 2;
    bytes[at..at + 4].copy_from_slice(b"ABCD");
    // A match in the overlap of the first chunk is found only by the second chunk.
    let next = 2 * CHUNK as usize + 3;
    bytes[next..next + 4].copy_from_slice(b"ABCD");
    let found = searched(&bytes, query("ABCD", false)).unwrap();
    assert_eq!(found.ranges, vec![at as u64..at as u64 + 4, next as u64..next as u64 + 4]);
    assert!(found.done);
}

#[test]
fn a_search_keeps_at_most_its_cap_of_matches_and_counts_them_all() {
    let bytes = vec![b'x'; MAX_MATCHES * 2];
    let found = searched(&bytes, query("x", false)).unwrap();
    assert_eq!((found.ranges.len(), found.total), (MAX_MATCHES, MAX_MATCHES as u64 * 2));
}

#[test]
fn a_sample_names_the_class_of_most_of_its_bytes_and_its_entropy() {
    let zeros = sampled(&[0; 64]);
    assert_eq!((zeros.class, zeros.entropy), (Class::Null, 0.0));
    let every: Vec<u8> = (0..=255).collect();
    let random = sampled(&every);
    assert_eq!(random.class, Class::High);
    assert!((random.entropy - 1.0).abs() < 1e-5, "{}", random.entropy);
    assert_eq!(sampled(b"plain text, mostly").class, Class::Printable);
}

/// Builds a 64-bit ELF shared object head for x86-64, then a string and padding.
fn elf() -> Vec<u8> {
    let mut bytes = b"\x7fELF\x02\x01\x01\x00".to_vec();
    bytes.extend([0; 8]);
    bytes.extend([0x03, 0x00, 0x3e, 0x00, 0x01, 0x00, 0x00, 0x00]);
    bytes.resize(0x40, 0);
    bytes.extend(b"/lib64/ld-linux-x86-64.so.2\0");
    bytes.resize(0x100, 0);
    bytes
}

/// A window on a folder whose file `path` contains `bytes` and is open.
fn binary_window(name: &str, path: &str, bytes: &[u8]) -> (Screen, Root) {
    let (screen, mut app) = window(name, &[]);
    std::fs::write(app.root().join(path), bytes).unwrap();
    opened(&screen, &mut app, path);
    (screen, app)
}

#[test]
fn a_binary_file_opens_as_its_bytes_with_its_format_and_place_in_the_status_line() {
    let (screen, mut app) = binary_window("hex-open", "a.bin", &elf());
    assert!(shows_bytes(&mut app, "a.bin"));
    draw_until(&screen, &mut app, |shot| shot.starts("7F 45 4C 46 02 01 01 00"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.starts("ELF shared object"), "{shot:?}");
    assert!(shot.has("Offset 0x0 (0)") && !shot.has("changed"), "{shot:?}");
}

#[test]
fn the_status_line_reads_field_offset_codemap_and_format_and_a_click_cycles_the_codemap() {
    let (screen, mut app) = binary_window("hex-status", "a.bin", &elf());
    let is_trail = |text: &str| text.contains(" › ");
    draw_until(&screen, &mut app, |shot| shot.texts().into_iter().any(is_trail));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let texts = shot.texts();
    let trail = texts.iter().find(|text| is_trail(text)).unwrap();
    let format = texts.iter().find(|text| text.starts_with("ELF shared object")).unwrap();
    let places = [*trail, "Offset 0x0 (0)", "Codemap: Auto", *format].map(|t| shot.find(t).pos.x);
    assert!(places.is_sorted(), "{places:?} {texts:?}");
    for (mode, next) in [("Auto", "Entropy"), ("Entropy", "Class"), ("Class", "Auto")] {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let at = shot.find(&format!("Codemap: {mode}")).pos + egui::vec2(4.0, 6.0);
        let shot = frames(&screen, &mut app, vec![ui::testing::click(at), vec![]]);
        assert!(shot.has(&format!("Codemap: {next}")), "{shot:?}");
    }
}

#[test]
fn a_file_whose_bytes_past_its_start_are_not_text_opens_as_its_bytes() {
    let mut bytes = vec![b'a'; 20 << 10];
    bytes.push(0xff);
    let (_, mut app) = binary_window("hex-late", "a.bin", &bytes);
    assert!(shows_bytes(&mut app, "a.bin"));
}

#[test]
fn cmd_colon_goes_to_an_offset_of_a_binary_file() {
    let (screen, mut app) = binary_window("hex-go", "a.bin", &elf());
    let shot = frames(&screen, &mut app, going_to("0x40"));
    assert!(shot.has("0x40") && shot.has("64 · 25% through the file"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)]]);
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Offset 0x40 (64)"), "{shot:?}");
}

#[test]
fn a_copy_of_a_binary_files_selection_writes_hex_and_its_menu_writes_the_other_forms() {
    let (screen, mut app) = binary_window("hex-copy", "a.bin", &elf());
    frames(&screen, &mut app, going_to("0x40"));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    let shift_right = ui::testing::key(egui::Key::ArrowRight, Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![shift_right.clone(), shift_right.clone(), shift_right]]);
    let output = screen.output(vec![egui::Event::Copy], |ui| app.draw(ui));
    let copied = egui::OutputCommand::CopyText("2F 6C 69 62".into());
    assert!(output.commands.contains(&copied), "{:?}", output.commands);
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.has("Copied 4 bytes"), "{shot:?}");
    assert!(shot.has("0x40–0x43 (4 bytes)"), "{shot:?}");
    let row = shot.texts().into_iter().find(|w| w.starts_with("2F 6C 69 62")).unwrap().to_string();
    // The row's text starts with the bytes selected, which a right click keeps selected.
    let menu = frames(
        &screen,
        &mut app,
        vec![ui::testing::right_click(shot.find(&row).pos + egui::vec2(4.0, 6.0))],
    );
    let output = screen.output(menu.click_top("Copy as Base64"), |ui| app.draw(ui));
    let copied = egui::OutputCommand::CopyText("L2xpYg==".into());
    assert!(output.commands.contains(&copied), "{:?}", output.commands);
}

/// Whether the tab of `path` in `app` shows the bytes of its file.
fn shows_bytes(app: &mut Root, path: &str) -> bool {
    let path = app.at(path);
    app.tabs
        .tab(&path)
        .unwrap()
        .content
        .view()
        .and_then(crate::views::file::downcast::<super::Binary>)
        .is_some()
}

#[test]
fn a_notebook_that_is_not_text_shows_its_bytes() {
    let (_, mut app) = binary_window("hex-notebook", "a.ipynb", b"{\"cells\": [\xff\xfe]}");
    assert!(shows_bytes(&mut app, "a.ipynb"));
}

#[test]
fn a_heic_photo_opens_as_an_image_on_macos_and_as_its_bytes_elsewhere() {
    let (screen, mut app) = binary_window("hex-heic", "a.heic", b"\0\0\0\x18ftypheic\0\0\0\0");
    let macos = cfg!(target_os = "macos");
    // ImageIO cannot decode a header without a photo, so the image view says why.
    draw_until(&screen, &mut app, |shot| !macos || shot.starts("Could not show `a.heic`"));
    assert_eq!(shows_bytes(&mut app, "a.heic"), !macos);
}

#[test]
fn a_text_whose_file_turns_binary_shows_its_bytes_unless_it_has_unsaved_edits() {
    let (screen, mut app) = opened_in("hex-turned", &[("a.txt", "a\n"), ("b.txt", "b\n")], "b.txt");
    retype(&mut app.text("b.txt"), "typed b\n");
    opened(&screen, &mut app, "a.txt");
    for path in ["a.txt", "b.txt"] {
        std::fs::write(app.root().join(path), b"\x7fELF\x02\x01\x01\0\0\0").unwrap();
        notice(&app, path);
    }
    until(&screen, &mut app, |app| shows_bytes(app, "a.txt"));
    draw_until(&screen, &mut app, |shot| shot.starts("7F 45 4C 46"));
    let b = app.tabs.doc(&app.at("b.txt")).unwrap();
    assert!(b.text() == "typed b\n" && b.dirty());
}

#[test]
fn a_text_whose_file_turns_binary_shows_its_bytes_in_each_tab_of_it() {
    let (screen, mut app) = opened_in("hex-turned-twice", &[("a.txt", "a\n")], "a.txt");
    app.another_tab("a.txt");
    std::fs::write(app.root().join("a.txt"), b"\x7fELF\x02\x01\x01\0\0\0").unwrap();
    notice(&app, "a.txt");
    until(&screen, &mut app, |app| shows_bytes(app, "a.txt"));
    let binary = |tab: &crate::window::Tab| {
        tab.content.view().and_then(crate::views::file::downcast::<Binary>).is_some()
    };
    assert!(app.tabs.iter().all(binary));
}

#[test]
fn a_backup_of_a_file_that_is_no_longer_text_is_restored_as_unsaved_text() {
    let name =
        "views::hex::tests::a_backup_of_a_file_that_is_no_longer_text_is_restored_as_unsaved_text";
    if !work::testing::isolated(name) {
        return;
    }
    let (screen, mut app) = window("restore-binary", &[("a.txt", "a\n")]);
    opened(&screen, &mut app, "a.txt");
    retype(&mut app.text("a.txt"), "typed a\n");
    backed_up(&screen, &mut app, &["typed a\n"]);
    let root = app.root().to_path_buf();
    // A crash ends the window without `on_exit`.
    drop(app);
    std::fs::write(root.join("a.txt"), b"\0\xff").unwrap();
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = crate::testing::app(&screen.ctx, root.clone());
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("a.txt")).is_some());
    let a = app.tabs.doc(&app.at("a.txt")).unwrap();
    assert!(a.text() == "typed a\n" && a.dirty());
}

#[test]
fn a_binary_files_row_and_tab_bear_01_in_the_color_of_a_txt_files_mark() {
    let (screen, mut app) = window("binary-tag", &[("notes.txt", "notes\n")]);
    std::fs::write(app.root().join("ls"), elf()).unwrap();
    notice(&app, "ls");
    draw_until(&screen, &mut app, |shot| shot.has("01"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count("01"), 1, "{shot:?}");
    assert_eq!(shot.find("01").color, shot.find("txt").color);
    opened(&screen, &mut app, "ls");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count("01"), 2, "the row and the tab: {:?}", shot.texts());
}

#[test]
fn a_binary_certificates_row_and_tab_bear_a_certificates_tag_rather_than_01() {
    let (screen, mut app) = window("binary-cer", &[]);
    std::fs::write(app.root().join("site.cer"), b"\x30\x82\x01\x0a\x02\x82\x01\x01\x00\xff")
        .unwrap();
    // The walk after the first may have ended before the write, and the watcher may never see it.
    notice(&app, "site.cer");
    opened(&screen, &mut app, "site.cer");
    assert!(shows_bytes(&mut app, "site.cer"));
    // The tree lists the file once the walk that the notice starts ends, which may be a frame after the file opens.
    draw_until(&screen, &mut app, |shot| shot.count(ui::icon::CERTIFICATE) == 2);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("01"), "{shot:?}");
}

#[test]
fn a_window_that_shows_the_bytes_of_a_binary_file_stays_idle() {
    let (screen, mut app) = binary_window("rest-hex", "a.bin", &elf());
    draw_until(&screen, &mut app, |shot| shot.starts("7F 45 4C 46 02 01 01 00"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

/// Opens `bytes` in a window, puts the cursor on the byte at `at` and types `typed` there.
fn typed_over(name: &str, bytes: &[u8], at: &str, typed: &str) -> (Screen, Root) {
    let (screen, mut app) = binary_window(name, "a.bin", bytes);
    draw_until(&screen, &mut app, |shot| shot.starts("7F 45 4C 46"));
    frames(&screen, &mut app, going_to(at));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![], vec![]]);
    frames(&screen, &mut app, vec![vec![egui::Event::Text(typed.into())]]);
    (screen, app)
}

fn binary<'a>(app: &'a Root, path: &str) -> &'a Binary {
    let tab = app.tabs.tab(&app.at(path)).unwrap();
    tab.content.view().and_then(crate::views::file::downcast::<Binary>).unwrap()
}

#[test]
fn digits_typed_over_a_binary_files_bytes_are_unsaved_until_a_save_writes_them_in_place() {
    let (screen, mut app) = typed_over("hex-overwrite", &elf(), "0x40", "4142");
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(shot.starts("41 42 69 62"), "{shot:?}");
    assert!(shot.has("2 bytes changed") && shot.has("ABib64/ld-linux-"), "{shot:?}");
    let tab = app.tabs.tab(&app.at("a.bin")).unwrap().id();
    assert!(binary(&app, "a.bin").dirty() && app.tabs.dirty(tab));
    let path = app.root().join("a.bin");
    assert_eq!(std::fs::read(&path).unwrap(), elf());
    let save = ui::testing::key(egui::Key::S, Modifiers::COMMAND);
    frames(&screen, &mut app, vec![vec![save]]);
    until(&screen, &mut app, |app| !binary(app, "a.bin").saving());
    let mut expected = elf();
    expected[0x40..0x42].copy_from_slice(b"AB");
    assert_eq!(std::fs::read(&path).unwrap(), expected);
    let shot = frames(&screen, &mut app, vec![vec![]]);
    assert!(!binary(&app, "a.bin").dirty() && !shot.has("changed"), "{shot:?}");
}

#[test]
fn an_undo_takes_back_both_digits_of_a_byte_and_a_redo_makes_them_again() {
    let (screen, mut app) = typed_over("hex-undo", &elf(), "0x40", "41");
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![undo]]);
    assert!(shot.starts("2F 6C 69 62"), "{shot:?}");
    assert!(!binary(&app, "a.bin").dirty());
    assert!(shot.has("Offset 0x40 (64)"), "the cursor goes back to the byte: {:?}", shot.texts());
    let redo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![redo]]);
    assert!(shot.starts("41 6C 69 62") && binary(&app, "a.bin").dirty(), "{shot:?}");
}

#[test]
fn a_byte_typed_back_to_the_files_byte_is_no_longer_changed() {
    let (_, app) = typed_over("hex-typed-back", &elf(), "0x40", "2F");
    assert!(!binary(&app, "a.bin").dirty());
}

#[test]
fn a_copy_of_bytes_typed_over_writes_the_bytes_shown() {
    let (screen, mut app) = typed_over("hex-copy-typed", &elf(), "0x40", "41");
    let shift_left = ui::testing::key(egui::Key::ArrowLeft, Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![shift_left]]);
    let output = screen.output(vec![egui::Event::Copy], |ui| app.draw(ui));
    let copied = egui::OutputCommand::CopyText("41 6C".into());
    assert!(output.commands.contains(&copied), "{:?}", output.commands);
}

#[test]
fn overwrite_writes_each_run_of_bytes_in_place_and_keeps_the_files_length() {
    let path = file("a.bin", b"abcdefgh");
    overwrite(&path, &[(1, b'X'), (2, b'Y'), (6, b'Z')]).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"aXYdefZh");
}

#[test]
fn backspace_gives_a_byte_back_its_byte_in_the_file_and_an_undo_types_it_again() {
    let (screen, mut app) = typed_over("hex-backspace", &elf(), "0x40", "4142");
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Backspace)]]);
    assert!(shot.starts("41 6C 69 62") && shot.has("1 byte changed"), "{shot:?}");
    assert!(shot.has("Offset 0x41 (65)"), "{shot:?}");
    let undo = ui::testing::key(egui::Key::Z, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![undo]]);
    assert!(shot.starts("41 42 69 62") && shot.has("2 bytes changed"), "{shot:?}");
}

#[test]
fn a_selection_shows_its_values_beside_the_sidebar_at_the_default_window_size() {
    let (screen, mut app) = binary_window("hex-values", "a.bin", &elf());
    draw_until(&screen, &mut app, |shot| shot.starts("7F 45 4C 46"));
    frames(&screen, &mut app, going_to("0x40"));
    let shot = frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    assert!(!shot.has("Little-endian"), "{shot:?}");
    let extend = || ui::testing::key(egui::Key::ArrowRight, Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![extend()], vec![]]);
    assert!(shot.has("27,695") && shot.has("12,140"), "{shot:?}");
    assert!(!shot.has("u32"), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![vec![extend(), extend()], vec![]]);
    assert!(shot.has("u32") && !shot.has("u64"), "{shot:?}");
}
