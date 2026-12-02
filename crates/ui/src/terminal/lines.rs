//! Line drawing and the pieces of tall brackets, drawn from the edges of their cells so that they meet across rows.

use egui::{Color32, Painter, Pos2, Rect, Stroke};

/// The weight of one arm of a line drawing character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

/// The arms of each character from U+2500 to U+257F.
///
/// Each nibble from the highest is the weight of the arm up, right, down and left, as 0 for none, 1 for light, 2 for
/// heavy and 3 for double.
#[rustfmt::skip]
const ARMS: [u16; 128] = [
    0x0101, 0x0202, 0x1010, 0x2020, 0x0101, 0x0202, 0x1010, 0x2020, // ─━│┃┄┅┆┇
    0x0101, 0x0202, 0x1010, 0x2020, 0x0110, 0x0210, 0x0120, 0x0220, // ┈┉┊┋┌┍┎┏
    0x0011, 0x0012, 0x0021, 0x0022, 0x1100, 0x1200, 0x2100, 0x2200, // ┐┑┒┓└┕┖┗
    0x1001, 0x1002, 0x2001, 0x2002, 0x1110, 0x1210, 0x2110, 0x1120, // ┘┙┚┛├┝┞┟
    0x2120, 0x2210, 0x1220, 0x2220, 0x1011, 0x1012, 0x2011, 0x1021, // ┠┡┢┣┤┥┦┧
    0x2021, 0x2012, 0x1022, 0x2022, 0x0111, 0x0112, 0x0211, 0x0212, // ┨┩┪┫┬┭┮┯
    0x0121, 0x0122, 0x0221, 0x0222, 0x1101, 0x1102, 0x1201, 0x1202, // ┰┱┲┳┴┵┶┷
    0x2101, 0x2102, 0x2201, 0x2202, 0x1111, 0x1112, 0x1211, 0x1212, // ┸┹┺┻┼┽┾┿
    0x2111, 0x1121, 0x2121, 0x2112, 0x2211, 0x1122, 0x1221, 0x2212, // ╀╁╂╃╄╅╆╇
    0x1222, 0x2122, 0x2221, 0x2222, 0x0101, 0x0202, 0x1010, 0x2020, // ╈╉╊╋╌╍╎╏
    0x0303, 0x3030, 0x0310, 0x0130, 0x0330, 0x0013, 0x0031, 0x0033, // ═║╒╓╔╕╖╗
    0x1300, 0x3100, 0x3300, 0x1003, 0x3001, 0x3003, 0x1310, 0x3130, // ╘╙╚╛╜╝╞╟
    0x3330, 0x1013, 0x3031, 0x3033, 0x0313, 0x0131, 0x0333, 0x1303, // ╠╡╢╣╤╥╦╧
    0x3101, 0x3303, 0x1313, 0x3131, 0x3333, 0x0110, 0x0011, 0x1001, // ╨╩╪╫╬╭╮╯
    0x1100, 0x0000, 0x0000, 0x0000, 0x0001, 0x1000, 0x0100, 0x0010, // ╰╱╲╳╴╵╶╷
    0x0002, 0x2000, 0x0200, 0x0020, 0x0201, 0x1020, 0x0102, 0x2010, // ╸╹╺╻╼╽╾╿
];

/// The directions of the arms, in the order of their nibbles in `ARMS`.
const UP: usize = 0;
const RIGHT: usize = 1;
const DOWN: usize = 2;
const LEFT: usize = 3;

/// Draws `ch` in `cell`, and whether `ch` is a line drawing character or a row of a tall bracket.
pub(super) fn draw(painter: &Painter, ch: char, cell: Rect, color: Color32) -> bool {
    let code = ch as u32;
    if !matches!(code, 0x2500..=0x257F | 0x239B..=0x23AD) {
        return false;
    }
    let pen = Pen::new(painter, cell, color);
    match code {
        0x239B..=0x23AD => pen.bracket(code),
        0x2571..=0x2573 => pen.diagonals(code),
        _ => {
            let nibbles = ARMS[(code - 0x2500) as usize];
            let arms: [Weight; 4] =
                std::array::from_fn(|d| match (nibbles >> (12 - 4 * d)) & 0xF {
                    1 => Weight::Light,
                    2 => Weight::Heavy,
                    3 => Weight::Double,
                    _ => Weight::None,
                });
            match code {
                0x2504..=0x250B | 0x254C..=0x254F => pen.dashes(code, arms),
                0x256D..=0x2570 => pen.arc(arms),
                _ => pen.arms(arms),
            }
        }
    }
    true
}

/// Draws in one cell whose edges are snapped to the pixels of the screen.
struct Pen<'a> {
    painter: &'a Painter,
    cell: Rect,
    color: Color32,
    pixels: f32,
    /// The width of a light line, in whole pixels.
    light: f32,
}

impl<'a> Pen<'a> {
    fn new(painter: &'a Painter, cell: Rect, color: Color32) -> Self {
        let pixels = painter.pixels_per_point();
        let snap = |v: f32| (v * pixels).round() / pixels;
        let cell = Rect::from_min_max(
            Pos2::new(snap(cell.left()), snap(cell.top())),
            Pos2::new(snap(cell.right()), snap(cell.bottom())),
        );
        let light = (cell.width() / 8.0 * pixels).round().max(1.0) / pixels;
        Self { painter, cell, color, pixels, light }
    }

    fn snap(&self, v: f32) -> f32 {
        (v * self.pixels).round() / self.pixels
    }

    fn fill(&self, rect: Rect) {
        if rect.is_positive() {
            self.painter.rect_filled(rect, 0.0, self.color);
        }
    }

    /// Measures a line of `weight` across its outer edges.
    fn width(&self, weight: Weight) -> f32 {
        match weight {
            Weight::None => 0.0,
            Weight::Light => self.light,
            Weight::Heavy => 2.0 * self.light,
            Weight::Double => 3.0 * self.light,
        }
    }

    /// Lists the bands that a line of `weight` through `middle` covers.
    ///
    /// A double line has two bands, the first nearer the cell's top or left.
    fn bands(&self, middle: f32, weight: Weight) -> Vec<(f32, f32)> {
        let start = self.snap(middle - self.width(weight) / 2.0);
        let l = self.light;
        match weight {
            Weight::None => vec![],
            Weight::Light => vec![(start, start + l)],
            Weight::Heavy => vec![(start, start + 2.0 * l)],
            Weight::Double => vec![(start, start + l), (start + 2.0 * l, start + 3.0 * l)],
        }
    }

    /// Snaps the cell's center to where a light line through it is centered.
    fn middle(&self) -> Pos2 {
        let (x, _) = self.bands(self.cell.center().x, Weight::Light)[0];
        let (y, _) = self.bands(self.cell.center().y, Weight::Light)[0];
        Pos2::new(x + self.light / 2.0, y + self.light / 2.0)
    }

    /// Fills the band `across` of the arm toward `d` out to the cell's edge.
    ///
    /// The band starts `inner` points short of the middle, or past the middle where `inner` is below zero.
    fn stroke(&self, d: usize, inner: f32, across: (f32, f32)) {
        let (c, cell) = (self.middle(), self.cell);
        let rect = match d {
            UP => Rect::from_x_y_ranges(across.0..=across.1, cell.top()..=self.snap(c.y - inner)),
            DOWN => {
                Rect::from_x_y_ranges(across.0..=across.1, self.snap(c.y + inner)..=cell.bottom())
            }
            RIGHT => {
                Rect::from_x_y_ranges(self.snap(c.x + inner)..=cell.right(), across.0..=across.1)
            }
            _ => Rect::from_x_y_ranges(cell.left()..=self.snap(c.x - inner), across.0..=across.1),
        };
        self.fill(rect);
    }

    /// Draws each arm from the middle to its edge, so that the arms join in the middle without a notch.
    fn arms(&self, arms: [Weight; 4]) {
        let c = self.middle();
        let l = self.light;
        for (d, &weight) in arms.iter().enumerate() {
            let across = if d % 2 == 0 { c.x } else { c.y };
            let (before, after) = ((d + 3) % 4, (d + 1) % 4);
            let opposite = arms[(d + 2) % 4];
            // The arms across this one, on the side nearer the top or the left first.
            let sides = if d % 2 == 0 { [LEFT, RIGHT] } else { [UP, DOWN] };
            let widest = self.width(arms[before]).max(self.width(arms[after])) / 2.0;
            let doubles = sides.map(|side| arms[side] == Weight::Double);
            match weight {
                Weight::None => {}
                Weight::Double => {
                    for (band, (side, other)) in
                        self.bands(across, weight).into_iter().zip([(0, 1), (1, 0)])
                    {
                        let inner = if doubles[side] {
                            0.5 * l
                        } else if opposite != Weight::None {
                            0.0
                        } else if doubles[other] {
                            -1.5 * l
                        } else {
                            -widest
                        };
                        self.stroke(d, inner, band);
                    }
                }
                _ => {
                    let inner = match doubles {
                        [false, false] => -widest,
                        _ if opposite != Weight::None => 0.0,
                        [true, true] => 0.5 * l,
                        _ => -1.5 * l,
                    };
                    for band in self.bands(across, weight) {
                        self.stroke(d, inner, band);
                    }
                }
            }
        }
    }

    /// Draws a dashed line with even gaps, also between cells.
    fn dashes(&self, code: u32, arms: [Weight; 4]) {
        let count = match code {
            0x2504..=0x2507 => 3,
            0x2508..=0x250B => 4,
            _ => 2,
        };
        let c = self.middle();
        let vertical = arms[UP] != Weight::None;
        let (weight, start, length) = match vertical {
            true => (arms[UP], self.cell.top(), self.cell.height()),
            false => (arms[RIGHT], self.cell.left(), self.cell.width()),
        };
        let slot = length / count as f32;
        for i in 0..count {
            let from = self.snap(start + slot * (i as f32 + 0.25));
            let to = self.snap(start + slot * (i as f32 + 0.75));
            for band in self.bands(if vertical { c.x } else { c.y }, weight) {
                self.fill(match vertical {
                    true => Rect::from_x_y_ranges(band.0..=band.1, from..=to),
                    false => Rect::from_x_y_ranges(from..=to, band.0..=band.1),
                });
            }
        }
    }

    /// Draws a rounded corner as a quarter circle between two straight arms.
    fn arc(&self, arms: [Weight; 4]) {
        let c = self.middle();
        let l = self.light;
        let radius = (self.cell.width().min(self.cell.height()) / 2.0).max(l);
        let x = if arms[RIGHT] != Weight::None { 1.0 } else { -1.0 };
        let y = if arms[DOWN] != Weight::None { 1.0 } else { -1.0 };
        let (vertical, horizontal) =
            (if y > 0.0 { DOWN } else { UP }, if x > 0.0 { RIGHT } else { LEFT });
        self.stroke(vertical, radius, self.bands(c.x, Weight::Light)[0]);
        self.stroke(horizontal, radius, self.bands(c.y, Weight::Light)[0]);
        let center = Pos2::new(c.x + x * radius, c.y + y * radius);
        // The ends reach a little into the straight arms, which hide where the curve's edge fades.
        let mut points = vec![Pos2::new(c.x, center.y + y * l)];
        points.extend((0..=16).map(|i| {
            let angle = std::f32::consts::FRAC_PI_2 * i as f32 / 16.0;
            Pos2::new(center.x - x * radius * angle.cos(), center.y - y * radius * angle.sin())
        }));
        points.push(Pos2::new(center.x + x * l, c.y));
        self.painter.line(points, Stroke::new(l, self.color));
    }

    fn diagonals(&self, code: u32) {
        let (cell, stroke) = (self.cell, Stroke::new(self.light, self.color));
        if code != 0x2572 {
            self.painter.line_segment([cell.left_bottom(), cell.right_top()], stroke);
        }
        if code != 0x2571 {
            self.painter.line_segment([cell.left_top(), cell.right_bottom()], stroke);
        }
    }

    /// Draws a row of a tall parenthesis, square bracket or curly bracket.
    fn bracket(&self, code: u32) {
        let index = code - 0x239B;
        // The rows come in threes, as the left's top, middle and bottom and then the right's.
        // The curly brackets share one run between their top and middle rows.
        let places = [Place::Top, Place::Middle, Place::Bottom];
        let (kind, place, right) = match index {
            0..=11 => (index / 6, places[(index % 3) as usize], index % 6 >= 3),
            12..=14 => (2, places[(index - 12) as usize], false),
            15 => (2, Place::Run, false),
            _ => (2, places[(index - 16) as usize], true),
        };
        let row = match kind {
            0 => paren(place),
            1 => square(place),
            _ => curly(place),
        };
        let (cell, l) = (self.cell, self.light);
        let flip = place == Place::Bottom;
        let outward = if right { -1.0 } else { 1.0 };
        let stem = if right { 1.0 - row.stem } else { row.stem };
        let band = self.bands(cell.left() + stem * cell.width(), Weight::Light)[0];
        let x = |dx: f32| band.0 + l / 2.0 + outward * dx * cell.width();
        let y = |v: f32| match flip {
            false => cell.top() + v * cell.height(),
            true => cell.bottom() - v * cell.height(),
        };
        for &(from, to) in &row.rules {
            let (a, b) = (self.snap(y(from)), self.snap(y(to)));
            self.fill(Rect::from_x_y_ranges(band.0..=band.1, a.min(b)..=a.max(b)));
        }
        if let Some((v, reach)) = row.bar {
            let top = if flip { self.snap(y(v)) - l } else { self.snap(y(v)) };
            let (a, b) = (band.0.min(self.snap(x(reach))), band.1.max(self.snap(x(reach))));
            self.fill(Rect::from_x_y_ranges(a..=b, top..=top + l));
        }
        for curve in &row.curves {
            let points = curve.iter().map(|&(dx, v)| Pos2::new(x(dx), y(v))).collect();
            self.painter.line(points, Stroke::new(l, self.color));
        }
    }
}

/// The place of a row in a tall bracket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Top,
    Middle,
    Bottom,
    /// A straight run between the top and the middle, or between the middle and the bottom.
    Run,
}

/// The shape of one row of a tall left bracket.
///
/// A height of zero is the cell's top. A bottom row is drawn upside down. A point of a curve is a distance from the stem toward the bracket's inside in
/// widths of the cell, and a height in heights of the cell.
struct BracketRow {
    /// The distance of the stem from the cell's left, in widths of the cell.
    stem: f32,
    /// The ranges of heights that the stem covers.
    rules: Vec<(f32, f32)>,
    /// The height of a bar across the row, and the distance that the bar reaches.
    bar: Option<(f32, f32)>,
    curves: Vec<Vec<(f32, f32)>>,
}

/// Samples a quarter of an ellipse around `center` between the angles `start` and `end`.
///
/// Zero is at the left of the center, and a quarter turn is above it.
fn ellipse(center: (f32, f32), radius: (f32, f32), start: f32, end: f32) -> Vec<(f32, f32)> {
    (0..=16)
        .map(|i| {
            let angle = start + (end - start) * i as f32 / 16.0;
            (center.0 - radius.0 * angle.cos(), center.1 - radius.1 * angle.sin())
        })
        .collect()
}

/// Shapes the row of a tall parenthesis at `place`.
fn paren(place: Place) -> BracketRow {
    let quarter = std::f32::consts::FRAC_PI_2;
    let (rules, curves) = match place {
        Place::Middle | Place::Run => (vec![(0.0, 1.0)], vec![]),
        // The curve rises from the stem at the foot of the cell to the tip at its top.
        _ => (vec![(0.85, 1.0)], vec![ellipse((0.5, 1.0), (0.5, 0.98), 0.0, quarter - 0.3)]),
    };
    BracketRow { stem: 0.35, rules, bar: None, curves }
}

/// Shapes the row of a tall square bracket at `place`.
fn square(place: Place) -> BracketRow {
    let (rules, bar) = match place {
        Place::Middle | Place::Run => (vec![(0.0, 1.0)], None),
        _ => (vec![(0.08, 1.0)], Some((0.08, 0.5))),
    };
    BracketRow { stem: 0.35, rules, bar, curves: vec![] }
}

/// Shapes the row of a tall curly bracket at `place`.
fn curly(place: Place) -> BracketRow {
    let quarter = std::f32::consts::FRAC_PI_2;
    let (rules, curves) = match place {
        // The hook curves from the stem in the middle of the cell up to the tip.
        Place::Top | Place::Bottom => {
            (vec![(0.5, 1.0)], vec![ellipse((0.4, 0.5), (0.4, 0.44), 0.0, quarter)])
        }
        // The point at the middle of the cell sticks out of the bracket.
        Place::Middle => (
            vec![(0.0, 0.1), (0.9, 1.0)],
            vec![
                ellipse((-0.4, 0.0), (-0.4, -0.5), 0.0, quarter),
                ellipse((-0.4, 1.0), (-0.4, 0.5), 0.0, quarter),
            ],
        ),
        Place::Run => (vec![(0.0, 1.0)], vec![]),
    };
    BracketRow { stem: 0.5, rules, bar: None, curves }
}
