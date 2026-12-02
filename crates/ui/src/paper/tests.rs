use egui::epaint::Shape;

use super::*;
use crate::fixtures::draw_sized;
use crate::testing::{self, Screenshot};

fn text(text: &str) -> Span {
    Span::Text(text.to_string(), Face::default())
}

/// A typesetter that gives every piece of math a box 20 by 10 points.
fn boxes(ctx: &egui::Context, _: &str, _: bool, _: f32) -> Result<Figure, String> {
    let scale = ctx.pixels_per_point();
    let size = [(20.0 * scale) as usize, (10.0 * scale) as usize];
    let image = egui::ColorImage::filled(size, Color32::WHITE);
    let image = ctx.load_texture("box", image, egui::TextureOptions::LINEAR);
    Ok(Figure { image, depth: 0.2 })
}

/// Draws a paper of only `block` on a page of `size`.
fn drawn(size: Vec2, block: Block) -> Screenshot {
    let mut paper = Paper::new(vec![block]);
    draw_sized(size, |ui| paper.show(ui, &mut boxes, &mut |_, _| ImageState::Unshown))
}

fn images(shot: &Screenshot) -> Vec<Rect> {
    let rect = |clipped: &egui::epaint::ClippedShape| match &clipped.shape {
        Shape::Rect(rect) if rect.fill_texture_id() != egui::TextureId::default() => {
            Some(rect.rect)
        }
        Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
            Some(Rect::from_points(&mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>()))
        }
        _ => None,
    };
    shot.shapes.iter().filter_map(rect).collect()
}

#[test]
fn a_justified_line_reaches_the_right_of_the_column_and_the_last_line_does_not() {
    let rows = |count: usize| {
        let spans = vec![text(&"word ".repeat(count))];
        let shot = drawn(egui::vec2(400.0, 900.0), Block::Paragraph { spans, indent: false });
        let mut rows: Vec<Vec<Rect>> = Vec::new();
        for text in shot.texts {
            match rows.last_mut() {
                Some(row) if row[0].top() == text.rect.top() => row.push(text.rect),
                _ => rows.push(vec![text.rect]),
            }
        }
        rows
    };
    // Words enough for two full lines and one more on the last line.
    let across = rows(40)[0].len();
    let rows = rows(across * 2 + 1);
    let end = |row: &Vec<Rect>| row.iter().map(|rect| rect.right()).fold(0.0, f32::max);
    assert!((end(&rows[0]) - 400.0).abs() < 1.0, "the first line ends at {}", end(&rows[0]));
    assert!(end(&rows[2]) < 100.0, "the last line ends at {}", end(&rows[2]));
}

#[test]
fn inline_math_sits_on_the_baseline_of_the_text_beside_it() {
    let spans = vec![text("Let "), Span::Math("x".into()), text(" be")];
    let shot = drawn(egui::vec2(400.0, 300.0), Block::Paragraph { spans, indent: false });
    let [image] = images(&shot)[..] else { panic!("{:?}", shot.shapes) };
    let word = shot.find("Let");
    let baseline = word.pos.y + baseline(&shot.text_shape("Let").galley);
    let image_baseline = image.bottom() - image.height() * 0.2;
    let (text, math) = (baseline, image_baseline);
    assert!((text - math).abs() < 1.0, "text at {text}, math at {math}");
}

#[test]
fn math_that_cannot_be_typeset_shows_its_source_in_the_danger_color() {
    let spans = vec![text("See "), Span::Math("\\SI{3}".into())];
    let mut paper = Paper::new(vec![Block::Paragraph { spans, indent: false }]);
    let mut failing =
        |_: &egui::Context, _: &str, _: bool, _: f32| Err("unknown command".to_string());
    let shot = draw_sized(egui::vec2(400.0, 300.0), |ui| {
        paper.show(ui, &mut failing, &mut |_, _| ImageState::Unshown)
    });
    assert!(testing::is_danger(shot.find("\\SI{3}").color), "{shot:?}");
}

#[test]
fn a_numbered_display_is_centered_with_its_number_at_the_right() {
    let display = Block::Display { math: "x".into(), number: Some("3".into()) };
    let shot = drawn(egui::vec2(400.0, 300.0), display);
    let [image] = images(&shot)[..] else { panic!("{:?}", shot.shapes) };
    let number = shot.find("(3)").rect.right();
    assert!((image.center().x - 200.0).abs() < 1.0, "the math is centered at {}", image.center().x);
    assert!((number - 400.0).abs() < 1.0, "the number ends at {number}");
}

#[test]
fn a_paper_out_of_view_draws_only_the_blocks_in_view() {
    let paragraph =
        |n: usize| Block::Paragraph { spans: vec![text(&format!("Paragraph{n}"))], indent: true };
    let mut paper = Paper::new((0..300).map(paragraph).collect());
    let screen = testing::Screen::new(egui::vec2(400.0, 300.0));
    let shot = screen.draw(Vec::new(), |ui| {
        egui::ScrollArea::vertical()
            .show(ui, |ui| paper.show(ui, &mut boxes, &mut |_, _| ImageState::Unshown));
    });
    assert!(shot.has("Paragraph0") && !shot.has("Paragraph299"), "{shot:?}");
}

#[test]
fn a_slanted_or_strong_letter_is_set_in_the_math_alphanumerics() {
    let slanted = Face { slanted: true, ..Face::default() };
    let strong = Face { strong: true, ..Face::default() };
    let both = Face { strong: true, slanted: true, ..Face::default() };
    assert_eq!(['a', 'h', '1', '.'].map(|c| styled(c, slanted)), ['𝑎', 'ℎ', '1', '.']);
    assert_eq!(['A', 'z', '7'].map(|c| styled(c, strong)), ['𝐀', '𝐳', '𝟕']);
    assert_eq!(styled('h', both), '𝒉');
}

#[test]
fn a_paper_wider_than_its_measure_keeps_its_column_at_the_left() {
    let spans = vec![text(&"word ".repeat(200))];
    let texts = drawn(egui::vec2(1400.0, 900.0), Block::Paragraph { spans, indent: false }).texts;
    let left = texts.iter().map(|t| t.rect.left()).fold(f32::INFINITY, f32::min);
    let right = texts.iter().map(|t| t.rect.right()).fold(0.0, f32::max);
    assert!(left < 10.0, "the column starts at {left}");
    assert!(right - left <= MEASURE * PAPER + 1.0, "the column is {} wide", right - left);
}

#[test]
fn a_graphic_at_half_the_column_is_centered_and_one_that_does_not_show_is_its_name_in_a_frame() {
    let graphic = |source: &str, extent| Block::Graphic { source: source.into(), extent };
    let blocks =
        vec![graphic("plot", Extent::Column(0.5)), graphic("diagram.pdf", Extent::Natural)];
    let mut paper = Paper::new(blocks);
    let texture = egui::TextureId::User(7);
    let shot = draw_sized(egui::vec2(400.0, 900.0), |ui| {
        paper.show(ui, &mut boxes, &mut |_, name| match name {
            "plot" => ImageState::Ready(texture, Vec2::new(300.0, 100.0)),
            _ => ImageState::Unshown,
        });
    });
    let plot = images(&shot)[0];
    assert!((plot.width() - 200.0).abs() < 1.0 && (plot.height() - 200.0 / 3.0).abs() < 1.0);
    assert!((plot.center().x - 200.0).abs() < 1.0, "{plot:?}");
    assert!(shot.has("diagram.pdf"), "{shot:?}");
}
