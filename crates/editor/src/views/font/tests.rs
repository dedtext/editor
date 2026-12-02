use skrifa::outline::{DrawSettings, OutlinePen};
use ui::testing::Screen;

use super::*;
use crate::testing::{draw_until, notice, opened, opened_in, until, window};

const TTF: &[u8] = include_bytes!("sample.ttf");

/// The text of every command that a pen is given.
#[derive(Default)]
struct Commands(Vec<String>);

impl OutlinePen for Commands {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("M{x},{y}"));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("L{x},{y}"));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.push(format!("Q{cx},{cy},{x},{y}"));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.push(format!("C{a},{b},{c},{d},{x},{y}"));
    }
    fn close(&mut self) {
        self.0.push("Z".into());
    }
}

/// The outline, advance and side bearing of each glyph of the font `data`.
fn drawn(data: &[u8]) -> Vec<(Vec<String>, Option<f32>, Option<f32>)> {
    let font = FontRef::new(data).unwrap();
    let outlines = font.outline_glyphs();
    let size = skrifa::instance::Size::unscaled();
    let location = skrifa::instance::LocationRef::default();
    let metrics = font.glyph_metrics(size, location);
    let count = font.metrics(size, location).glyph_count;
    (0..count)
        .map(|id| {
            let id = skrifa::GlyphId::new(id);
            let mut pen = Commands::default();
            outlines
                .get(id)
                .unwrap()
                .draw(DrawSettings::unhinted(size, location), &mut pen)
                .unwrap();
            (pen.0, metrics.advance_width(id), metrics.left_side_bearing(id))
        })
        .collect()
}

fn unpacked(bytes: &[u8]) -> Vec<u8> {
    match &bytes[..4] {
        b"wOFF" => woff::woff(bytes).unwrap(),
        _ => woff::woff2(bytes).unwrap(),
    }
}

#[test]
fn a_woff_font_draws_each_glyph_as_its_truetype_font_does() {
    let woff = unpacked(include_bytes!("sample.woff"));
    assert_eq!(drawn(&woff), drawn(TTF));
}

#[test]
fn a_woff2_font_draws_each_glyph_and_composite_as_its_truetype_font_does() {
    let woff2 = unpacked(include_bytes!("sample.woff2"));
    assert_eq!(drawn(&woff2), drawn(TTF));
}

#[test]
fn a_woff2_font_with_transformed_metrics_has_the_advances_and_bearings_of_its_truetype_font() {
    let woff2 = unpacked(include_bytes!("sample-hmtx.woff2"));
    assert_eq!(drawn(&woff2), drawn(TTF));
}

#[test]
fn a_damaged_font_is_an_error_and_never_a_panic() {
    for packed in [&include_bytes!("sample.woff")[..], &include_bytes!("sample.woff2")[..]] {
        for end in (0..packed.len()).step_by(7) {
            assert!(Font::new(packed[..end].to_vec()).is_err(), "cut at {end}");
        }
        for at in (0..packed.len()).step_by(3) {
            let mut flipped = packed.to_vec();
            flipped[at] ^= 0xA5;
            _ = Font::new(flipped);
        }
    }
    assert!(Font::new(b"not a font at all".to_vec()).is_err());
}

#[test]
fn a_font_is_named_and_described_by_its_tables() {
    let font = Font::new(include_bytes!("sample.woff2").to_vec()).unwrap();
    assert_eq!(font.title, "JetBrains Mono Regular");
    assert_eq!(font.facts, "WOFF2 · 14 glyphs · Weight 100–800, default 400 · 1,000 units per em");
    let mut chars: Vec<char> = "0Aa{}Åéñ".chars().collect();
    chars.sort_unstable();
    assert_eq!(font.chars, chars);
    assert_eq!(font.sample, font.chars.iter().collect::<String>());
    assert!(font.name.starts_with(PREFIX));
}

#[test]
fn a_font_shows_as_a_specimen_and_leaves_egui_once_its_tab_closes() {
    let (screen, mut app) = window("font", &[]);
    std::fs::write(app.root().join("a.woff2"), include_bytes!("sample.woff2")).unwrap();
    let added = |screen: &Screen| {
        let fonts =
            screen.ctx.fonts(|f| f.definitions().font_data.keys().cloned().collect::<Vec<_>>());
        fonts.iter().filter(|name| name.starts_with("font-view:")).count()
    };
    opened(&screen, &mut app, "a.woff2");
    draw_until(&screen, &mut app, |shot| shot.has("JetBrains Mono Regular"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("00E9") && shot.starts("WOFF2 · 14 glyphs"), "{shot:?}");
    assert_eq!(added(&screen), 1);
    screen.draw(vec![ui::testing::key(egui::Key::W, egui::Modifiers::COMMAND)], |ui| app.draw(ui));
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(added(&screen), 0);
}

#[test]
fn a_click_on_a_char_of_a_font_copies_it_and_says_so() {
    let (screen, mut app) = window("font-copy", &[]);
    std::fs::write(app.root().join("a.woff2"), include_bytes!("sample.woff2")).unwrap();
    opened(&screen, &mut app, "a.woff2");
    draw_until(&screen, &mut app, |shot| shot.has("00E9"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let at = shot.at("00E9");
    let hover = vec![egui::Event::PointerMoved(at)];
    screen.draw(hover.clone(), |ui| app.draw(ui));
    screen.draw(hover, |ui| app.draw(ui));
    let output = screen.output(ui::testing::click(at), |ui| app.draw(ui));
    let copied =
        output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "é"));
    assert!(copied, "{:?}", output.commands);
    draw_until(&screen, &mut app, |shot| shot.starts("Copied"));
}

#[test]
fn a_font_that_could_not_be_read_shows_once_its_file_changes_and_egui_keeps_only_its_latest_read() {
    let (screen, mut app) = opened_in("font-reloaded", &[("a.woff2", "not a font")], "a.woff2");
    draw_until(&screen, &mut app, |shot| shot.starts("Could not show `a.woff2`"));
    let sample = include_bytes!("sample.woff2");
    std::fs::write(app.root().join("a.woff2"), sample).unwrap();
    notice(&app, "a.woff2");
    draw_until(&screen, &mut app, |shot| shot.has("JetBrains Mono Regular"));
    let name = |app: &mut crate::window::Root| {
        let view = app.tabs.tab(&app.at("a.woff2")).unwrap().content.view();
        view.and_then(crate::views::file::downcast::<Font>)
            .map_or(String::new(), |f| f.name.clone())
    };
    let first = name(&mut app);
    std::fs::write(app.root().join("a.woff2"), [&sample[..], b" "].concat()).unwrap();
    notice(&app, "a.woff2");
    until(&screen, &mut app, |app| name(app) != first);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let fonts = screen.ctx.fonts(|f| f.definitions().font_data.keys().cloned().collect::<Vec<_>>());
    let added: Vec<_> = fonts.iter().filter(|name| name.starts_with("font-view:")).collect();
    assert_eq!(added, [&name(&mut app)]);
}

#[test]
fn a_font_that_cannot_be_read_says_why_in_its_tab() {
    let (screen, mut app) = opened_in("bad-font", &[("a.ttf", "not a font")], "a.ttf");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.starts("Could not show `a.ttf`: unreadable font"), "{shot:?}");
}

#[test]
fn a_window_that_shows_a_font_stays_idle() {
    let (screen, mut app) = window("rest-font", &[]);
    std::fs::write(app.root().join("a.ttf"), TTF).unwrap();
    opened(&screen, &mut app, "a.ttf");
    crate::testing::assert_window_idle(&screen, &mut app);
}
