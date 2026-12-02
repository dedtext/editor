//! The annotation of a mark drawn on a page, and the appearance stream that draws it.
//!
//! A line is a `/Line`, and an arrow a `/Line` with an open arrow at its end. A rectangle is a `/Square`, an oval a
//! `/Circle`, and any other stroke an `/Ink`. A reader that does not draw an annotation's kind by itself still draws its
//! appearance, which draws the mark as the editor does.

use egui::{Color32, Pos2, Rect};
use ui::sketch::{Mark, Shape};

use super::object::{Dict, Object, set, write_dict};

/// Writes the annotation of `mark` on the page `page`.
///
/// The object `look` is the annotation's appearance.
pub(super) fn dict(mark: &Mark, look: u32, page: (u32, u16)) -> Object {
    let style = mark.style;
    let lined = style.stroke.a() > 0;
    let mut dict = Dict::new();
    set(&mut dict, b"Type", name(b"Annot"));
    let kind: &[u8] = match &mark.shape {
        Shape::Line(..) | Shape::Arrow(..) => b"Line",
        Shape::Rect(_) => b"Square",
        Shape::Oval(_) => b"Circle",
        Shape::Ink(_) | Shape::Figure(_) => b"Ink",
    };
    set(&mut dict, b"Subtype", name(kind));
    set(&mut dict, b"Rect", rect(bounds(mark)));
    set(&mut dict, b"P", Object::Ref(page.0, page.1));
    // The flag that prints the annotation.
    set(&mut dict, b"F", Object::Number(b"4".to_vec()));
    set(&mut dict, b"C", if lined { color(style.stroke) } else { Object::Array(Vec::new()) });
    let width = if lined { style.width } else { 0.0 };
    let border = vec![(b"W".to_vec(), number(width)), (b"S".to_vec(), name(b"S"))];
    set(&mut dict, b"BS", Object::Dict(border));
    match &mark.shape {
        Shape::Line(a, b) | Shape::Arrow(a, b) => {
            set(
                &mut dict,
                b"L",
                Object::Array(vec![number(a.x), number(a.y), number(b.x), number(b.y)]),
            );
            if matches!(mark.shape, Shape::Arrow(..)) {
                set(&mut dict, b"LE", Object::Array(vec![name(b"None"), name(b"OpenArrow")]));
            }
        }
        Shape::Rect(_) | Shape::Oval(_) => {
            if let Some(fill) = style.fill.filter(|fill| fill.a() > 0) {
                set(&mut dict, b"IC", color(fill));
            }
        }
        Shape::Ink(_) | Shape::Figure(_) => {
            let line = |path: &ui::sketch::Path| {
                Object::Array(path.points.iter().flat_map(|p| [number(p.x), number(p.y)]).collect())
            };
            set(&mut dict, b"InkList", Object::Array(mark.paths().iter().map(line).collect()));
        }
    }
    let appearances = vec![(b"N".to_vec(), Object::Ref(look, 0))];
    set(&mut dict, b"AP", Object::Dict(appearances));
    Object::Dict(dict)
}

/// Writes the body of a stream object that draws `mark`.
///
/// The form's box is the annotation's rectangle, so the form draws in the page's own space.
pub(super) fn appearance(mark: &Mark) -> Vec<u8> {
    let style = mark.style;
    let mut drawing = String::from("q\n");
    let lined = style.stroke.a() > 0 && style.width > 0.0;
    if lined {
        drawing += &format!("{} w {} RG\n", text(style.width), components(style.stroke));
    }
    let fill = style.fill.filter(|fill| fill.a() > 0);
    if let Some(fill) = fill {
        drawing += &format!("{} rg\n", components(fill));
    }
    for path in mark.paths() {
        let mut outline = String::new();
        for (at, p) in path.points.iter().enumerate() {
            let verb = if at == 0 { "m" } else { "l" };
            outline += &format!("{} {} {verb}\n", text(p.x), text(p.y));
        }
        if path.closed {
            outline += "h\n";
        }
        if path.filled && fill.is_some() {
            drawing += &format!("{outline}f\n");
        }
        if lined {
            // Round ends and joins, as the editor draws an open line.
            let ends = if path.closed { "0 J 0 j" } else { "1 J 1 j" };
            drawing += &format!("{ends}\n{outline}S\n");
        }
    }
    drawing += "Q\n";
    let mut dict = Dict::new();
    set(&mut dict, b"Type", name(b"XObject"));
    set(&mut dict, b"Subtype", name(b"Form"));
    set(&mut dict, b"BBox", rect(bounds(mark)));
    set(&mut dict, b"Length", Object::Number(drawing.len().to_string().into_bytes()));
    let mut out = Vec::new();
    write_dict(&dict, &mut out);
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(drawing.as_bytes());
    out.extend_from_slice(b"endstream");
    out
}

/// The rectangle that the mark draws in.
///
/// A rectangle's or an oval's line is centered on its outline, so half of the line lies outside the shape.
fn bounds(mark: &Mark) -> Rect {
    match &mark.shape {
        Shape::Rect(r) | Shape::Oval(r) => r.expand(mark.style.width / 2.0),
        _ => mark.bounds(),
    }
}

fn rect(r: Rect) -> Object {
    let corners = [r.min, r.max];
    Object::Array(corners.iter().flat_map(|p: &Pos2| [number(p.x), number(p.y)]).collect())
}

fn color(c: Color32) -> Object {
    Object::Array([c.r(), c.g(), c.b()].map(|k| number(f32::from(k) / 255.0)).to_vec())
}

/// Writes the color's components from 0 to 1 for an operator of a content stream.
fn components(c: Color32) -> String {
    [c.r(), c.g(), c.b()].map(|k| text(f32::from(k) / 255.0)).join(" ")
}

fn name(name: &[u8]) -> Object {
    Object::Name(name.to_vec())
}

fn number(value: f32) -> Object {
    Object::Number(text(value).into_bytes())
}

/// Writes `value` as a PDF number with at most three decimals and without trailing zeros.
fn text(value: f32) -> String {
    let written = format!("{value:.3}");
    let trimmed = written.trim_end_matches('0').trim_end_matches('.');
    match trimmed {
        "-0" | "" => "0".into(),
        _ => trimmed.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_short_and_never_as_negative_zero() {
        assert_eq!(text(1.5), "1.5");
        assert_eq!(text(2.0), "2");
        assert_eq!(text(-0.0001), "0");
        assert_eq!(text(0.12345), "0.123");
    }
}
