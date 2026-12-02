use super::{elided, one_line};
use crate::fixtures::WINDOW;
use crate::testing::Screen;

#[test]
fn an_elided_line_never_puts_a_space_before_its_ellipsis() {
    let screen = Screen::new(WINDOW);
    let text = "Missing input box and focus";
    screen.draw(Vec::new(), |ui| {
        let format = egui::text::TextFormat::simple(
            egui::FontId::proportional(13.0),
            ui.visuals().text_color(),
        );
        let full = one_line(ui, text, format.clone()).size().x;
        let lines: Vec<String> = (1..(full - 2.0) as usize)
            .map(|width| elided(ui, text, format.clone(), width as f32))
            .map(|galley| {
                galley.rows.iter().flat_map(|row| row.row.glyphs.iter()).map(|g| g.chr).collect()
            })
            .collect();
        assert!(lines.iter().any(|line| line == "Missing input box and…"), "{lines:?}");
        for line in &lines {
            assert!(line.ends_with('…') && !line.trim_end_matches('…').ends_with(' '), "{line:?}");
        }
    });
}
