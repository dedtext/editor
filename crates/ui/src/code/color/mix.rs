//! A `color-mix()` of two colors, such as `color-mix(in oklch, #3a7bd5, black 20%)`.
//!
//! The result is clipped to sRGB. A mixer rewrites the shares and the space in place, and keeps the rest as written.

use std::ops::Range;

use super::{Css, checkers, control, gradient, marker, number, percent};
use crate::theme::oklab::{from_linear, from_oklab, oklab, times, to_linear};
use crate::theme::{self, HINT};
use egui::{Stroke, Ui, vec2};

/// A space that a mix interpolates in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::code) enum Space {
    Srgb,
    SrgbLinear,
    Oklab,
    Oklch,
    Lab,
    Lch,
    Hsl,
    Hwb,
    Xyz,
}

/// The spaces that a mixer offers.
pub(in crate::code) const OFFERED: [Space; 3] = [Space::Srgb, Space::Oklab, Space::Oklch];

impl Space {
    fn read(word: &str) -> Option<Space> {
        Some(match word.to_ascii_lowercase().as_str() {
            "srgb" => Space::Srgb,
            "srgb-linear" => Space::SrgbLinear,
            "oklab" => Space::Oklab,
            "oklch" => Space::Oklch,
            "lab" => Space::Lab,
            "lch" => Space::Lch,
            "hsl" => Space::Hsl,
            "hwb" => Space::Hwb,
            "xyz" | "xyz-d65" => Space::Xyz,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Space::Srgb => "srgb",
            Space::SrgbLinear => "srgb-linear",
            Space::Oklab => "oklab",
            Space::Oklch => "oklch",
            Space::Lab => "lab",
            Space::Lch => "lch",
            Space::Hsl => "hsl",
            Space::Hwb => "hwb",
            Space::Xyz => "xyz",
        }
    }

    /// Locates the hue among the coordinates, or gives none in a space without one.
    fn hue(self) -> Option<usize> {
        match self {
            Space::Oklch | Space::Lch => Some(2),
            Space::Hsl | Space::Hwb => Some(0),
            _ => None,
        }
    }

    /// Whether the hue of the coordinates `c` has no meaning.
    fn powerless(self, c: [f32; 3]) -> bool {
        match self {
            Space::Oklch => c[1] < 2e-4,
            Space::Lch => c[1] < 0.01,
            Space::Hsl => c[1] < 1e-4,
            Space::Hwb => c[1] + c[2] >= 0.9999,
            _ => false,
        }
    }

    /// The coordinates in this space of the sRGB channels `rgb` from 0 to 1.
    fn coordinates(self, rgb: [f32; 3]) -> [f32; 3] {
        let linear = rgb.map(to_linear);
        match self {
            Space::Srgb => rgb,
            Space::SrgbLinear => linear,
            Space::Oklab => oklab(linear),
            Space::Oklch => polar(oklab(linear)),
            Space::Lab => lab(d65_to_d50(xyz(linear))),
            Space::Lch => polar(lab(d65_to_d50(xyz(linear)))),
            Space::Hsl => hsl(rgb),
            Space::Hwb => {
                let [h, _, _] = hsl(rgb);
                let (high, low) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
                [h, low, 1.0 - high]
            }
            Space::Xyz => xyz(linear),
        }
    }

    /// Converts the coordinates `c` to sRGB channels that may lie outside 0 to 1.
    fn srgb(self, c: [f32; 3]) -> [f32; 3] {
        let gamma = |linear: [f32; 3]| linear.map(from_linear);
        match self {
            Space::Srgb => c,
            Space::SrgbLinear => gamma(c),
            Space::Oklab => gamma(from_oklab(c)),
            Space::Oklch => gamma(from_oklab(cartesian(c))),
            Space::Lab => gamma(from_xyz(d50_to_d65(from_lab(c)))),
            Space::Lch => gamma(from_xyz(d50_to_d65(from_lab(cartesian(c))))),
            Space::Hsl => from_hsl(c),
            Space::Hwb => {
                let [h, w, b] = c;
                if w + b >= 1.0 {
                    return [w / (w + b); 3];
                }
                from_hsl([h, 1.0, 0.5]).map(|v| v * (1.0 - w - b) + w)
            }
            Space::Xyz => gamma(from_xyz(c)),
        }
    }
}

/// Which way round the hue circle a mix in a space with a hue goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::code) enum Way {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

/// A color's share as written in a mix.
pub(in crate::code) type Share = Option<(Range<usize>, f32)>;

/// The byte ranges of the parts of a `color-mix()` in its text.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::code) struct Parts {
    pub space: Space,
    pub space_bytes: Range<usize>,
    pub way: Way,
    /// The hue's way with the space before it, such as ` longer hue`.
    pub way_bytes: Option<Range<usize>>,
    pub colors: [Range<usize>; 2],
    pub shares: [Share; 2],
    /// The byte after its closing parenthesis.
    pub end: usize,
}

/// Splits the `color-mix()` that starts `text` into parts, ignoring any text after it.
pub(in crate::code) fn parts(text: &str) -> Option<Parts> {
    const NAME: &str = "color-mix(";
    if !text.get(..NAME.len())?.eq_ignore_ascii_case(NAME) {
        return None;
    }
    let close = closing(text, NAME.len() - 1)?;
    let mut commas = Vec::new();
    let mut depth = 0;
    for (k, b) in text.bytes().enumerate().take(close).skip(NAME.len()) {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => commas.push(k),
            _ => {}
        }
    }
    let [first, second] = commas[..] else { return None };
    let words = words(text, NAME.len()..first);
    let (way, way_bytes) = match &words[..] {
        [_, _] => (Way::Shorter, None),
        [_, space, way, hue] if text[hue.clone()].eq_ignore_ascii_case("hue") => {
            let way = match text[way.clone()].to_ascii_lowercase().as_str() {
                "shorter" => Way::Shorter,
                "longer" => Way::Longer,
                "increasing" => Way::Increasing,
                "decreasing" => Way::Decreasing,
                _ => return None,
            };
            (way, Some(space.end..hue.end))
        }
        _ => return None,
    };
    if !text[words[0].clone()].eq_ignore_ascii_case("in") {
        return None;
    }
    let space = Space::read(&text[words[1].clone()])?;
    if way_bytes.is_some() && space.hue().is_none() {
        return None;
    }
    let [(first_color, first_share), (second_color, second_share)] =
        [first + 1..second, second + 1..close].map(|bytes| share(text, bytes));
    Some(Parts {
        space,
        space_bytes: words[1].clone(),
        way,
        way_bytes,
        colors: [first_color?, second_color?],
        shares: [first_share, second_share],
        end: close + 1,
    })
}

/// Matches the parenthesis at byte `open` of `text` to the byte that closes it, within a few lines' length.
fn closing(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (k, b) in text.bytes().enumerate().skip(open).take(400) {
        match b {
            b'(' => depth += 1,
            b')' if depth == 1 => return Some(k),
            b')' => depth -= 1,
            b'\n' => return None,
            _ => {}
        }
    }
    None
}

/// Splits the bytes `bytes` of `text` into words at the spaces outside parentheses.
fn words(text: &str, bytes: Range<usize>) -> Vec<Range<usize>> {
    let (mut found, mut depth, mut start) = (Vec::new(), 0, None);
    for k in bytes.clone() {
        let b = text.as_bytes()[k];
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        match (b.is_ascii_whitespace() && depth == 0, start) {
            (true, Some(from)) => {
                found.push(from..k);
                start = None;
            }
            (false, None) => start = Some(k),
            _ => {}
        }
    }
    found.extend(start.map(|from| from..bytes.end));
    found
}

/// The color and the share of a color's argument in `bytes` of `text`, such as `black 20%` or `20% black`.
fn share(text: &str, bytes: Range<usize>) -> (Option<Range<usize>>, Share) {
    let words = words(text, bytes);
    let percent = |w: &Range<usize>| {
        let value = number(text[w.clone()].strip_suffix('%')?)?;
        (0.0..=100.0).contains(&value).then_some((w.clone(), value / 100.0))
    };
    let (Some(first), Some(last)) = (words.first(), words.last()) else { return (None, None) };
    let span = |words: &[Range<usize>]| Some(words.first()?.start..words.last()?.end);
    match (words.len() > 1).then(|| (percent(first), percent(last))) {
        Some((Some(share), _)) => (span(&words[1..]), Some(share)),
        Some((None, Some(share))) => (span(&words[..words.len() - 1]), Some(share)),
        _ => (span(&words), None),
    }
}

/// A mix's colors with the share of the second and the color space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::code) struct Mixer {
    pub inputs: [Css; 2],
    /// The second color's share from 0 to 1.
    pub share: f32,
    /// The factor that the opacity is multiplied by.
    pub scale: f32,
    pub space: Space,
    pub way: Way,
}

impl Mixer {
    /// Reads the mix that `parts` of `text` writes, resolving colors with `color`.
    pub fn read(text: &str, parts: &Parts, color: &dyn Fn(&str) -> Option<Css>) -> Option<Mixer> {
        let [first, second] = parts.colors.clone().map(|bytes| color(&text[bytes]));
        let (share, scale) = match parts.shares.clone().map(|s| s.map(|(_, v)| v)) {
            [None, None] => (0.5, 1.0),
            [Some(p), None] => (1.0 - p, 1.0),
            [None, Some(p)] => (p, 1.0),
            [Some(p), Some(q)] if p + q > 0.0 => (q / (p + q), (p + q).min(1.0)),
            _ => return None,
        };
        let (space, way) = (parts.space, parts.way);
        Some(Mixer { inputs: [first?, second?], share, scale, space, way })
    }

    pub fn result(&self) -> Css {
        mixed(self.inputs, self.share, self.space, self.way, self.scale)
    }
}

/// `inputs` mixed with `share` of the second in `space`, its hue going `way`, and its opacity scaled by `scale`.
fn mixed(inputs: [Css; 2], share: f32, space: Space, way: Way, scale: f32) -> Css {
    let [mut a, mut b] = inputs.map(|c| space.coordinates(c.rgb.map(|v| f32::from(v) / 255.0)));
    let [alpha_a, alpha_b] = inputs.map(|c| c.alpha);
    let hue = space.hue();
    if let Some(h) = hue {
        match (space.powerless(a), space.powerless(b)) {
            (true, false) => a[h] = b[h],
            (false, true) => b[h] = a[h],
            _ => {}
        }
        let (mut from, mut to) = (a[h].rem_euclid(360.0), b[h].rem_euclid(360.0));
        let turn = to - from;
        match way {
            Way::Shorter if turn > 180.0 => from += 360.0,
            Way::Shorter if turn < -180.0 => to += 360.0,
            Way::Longer if 0.0 < turn && turn < 180.0 => from += 360.0,
            Way::Longer if -180.0 < turn && turn <= 0.0 => to += 360.0,
            Way::Increasing if to < from => to += 360.0,
            Way::Decreasing if from < to => from += 360.0,
            _ => {}
        }
        (a[h], b[h]) = (from, to);
    }
    // The coordinates other than the hue are premultiplied by the opacity, as CSS mixes them.
    let alpha = alpha_a + (alpha_b - alpha_a) * share;
    let mut c = [0.0; 3];
    for k in 0..3 {
        c[k] = match hue == Some(k) {
            true => a[k] + (b[k] - a[k]) * share,
            false => {
                let mixed = a[k] * alpha_a + (b[k] * alpha_b - a[k] * alpha_a) * share;
                if alpha > 0.0 { mixed / alpha } else { mixed }
            }
        };
    }
    let rgb = space.srgb(c).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Css { rgb, alpha: (alpha * scale).clamp(0.0, 1.0) }
}

/// The `color-mix()` that starts `text` with a new share and space.
///
/// It writes the shares that were written, or else only the second's where the mix is no longer even. Two shares keep
/// their sum. A space without a hue drops the hue's way.
pub(in crate::code) fn remixed(text: &str, share: f32, space: Space) -> Option<String> {
    let parts = parts(text)?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    if space != parts.space {
        edits.push((parts.space_bytes.clone(), space.name().to_string()));
        if let Some(bytes) = parts.way_bytes.clone().filter(|_| space.hue().is_none()) {
            edits.push((bytes, String::new()));
        }
    }
    let whole = |v: f32| (v * 100.0).round() / 100.0;
    let mut set = |written: &Share, value: f32| {
        if let Some((bytes, _)) = written.clone().filter(|(_, old)| whole(*old) != whole(value)) {
            edits.push((bytes, percent(value)));
        }
    };
    match parts.shares.clone() {
        [Some((_, p)), Some((_, q))] => {
            let second = whole(share * (p + q));
            set(&parts.shares[0], p + q - second);
            set(&parts.shares[1], second);
        }
        [Some(_), None] => set(&parts.shares[0], 1.0 - whole(share)),
        [None, Some(_)] => set(&parts.shares[1], whole(share)),
        [None, None] if whole(share) != 0.5 => {
            let at = parts.colors[1].end;
            edits.push((at..at, format!(" {}", percent(whole(share)))));
        }
        [None, None] => {}
    }
    edits.sort_by_key(|(bytes, _)| std::cmp::Reverse(bytes.start));
    let mut written = text[..parts.end].to_string();
    for (bytes, put) in edits {
        written.replace_range(bytes, &put);
    }
    Some(written)
}

/// Shows a mixer of `mixer` as wide as `ui`, and answers whether it changed.
///
/// Its first row is each color's swatch and share, with the result between them. Under it is a strip from the first
/// color to the second, mixed in the space, where the share is placed, and then a choice of the space.
pub(in crate::code) fn show(ui: &mut Ui, mixer: &mut Mixer) -> bool {
    let t = theme::theme(ui);
    let before = *mixer;
    let width = ui.available_width();
    ui.spacing_mut().item_spacing.y = t.gap;
    let (row, _) = ui.allocate_exact_size(vec2(width, t.row), egui::Sense::hover());
    let painter = ui.painter().clone();
    let side = t.row * 0.7;
    let font = egui::FontId::monospace(HINT);
    for (k, align) in [(0, egui::Align2::LEFT_CENTER), (1, egui::Align2::RIGHT_CENTER)] {
        let edge = if k == 0 { row.left_center() } else { row.right_center() };
        let square = align.anchor_size(edge, vec2(side, side));
        super::swatch(&painter, &t, square, mixer.inputs[k].color32(), false);
        let words = percent(if k == 0 { 1.0 - mixer.share } else { mixer.share });
        let gap =
            if k == 0 { vec2(side + t.gap * 0.5, 0.0) } else { vec2(-side - t.gap * 0.5, 0.0) };
        painter.text(edge + gap, align, words, font.clone(), t.muted);
    }
    let result = egui::Rect::from_center_size(row.center(), vec2(t.row * 3.0, side));
    super::swatch(&painter, &t, result, mixer.result().color32(), false);
    let strip = control(ui, vec2(width, t.row * 0.6), |x, _| mixer.share = x);
    let translucent = mixer.inputs.iter().any(|c| c.alpha < 1.0) || mixer.scale < 1.0;
    if translucent {
        checkers(&painter, &t, strip);
    }
    let Mixer { inputs, space, way, scale, .. } = *mixer;
    gradient(&painter, strip, |x, _| mixed(inputs, x, space, way, scale).color32());
    painter.rect_stroke(strip, 0.0, Stroke::new(1.0, t.line), egui::StrokeKind::Outside);
    let at = egui::pos2(egui::lerp(strip.x_range(), mixer.share), strip.center().y);
    marker(&painter, at, mixer.result().color32());
    let names: Vec<&str> = OFFERED.iter().map(|space| space.name()).collect();
    let mut chosen = OFFERED.iter().position(|s| *s == mixer.space).unwrap_or(usize::MAX);
    if crate::button::segmented_words(ui, "space", &mut chosen, &names).changed() {
        mixer.space = OFFERED[chosen];
        mixer.way = if mixer.space.hue().is_some() { mixer.way } else { Way::Shorter };
    }
    *mixer != before
}

/// The lightness, chroma and hue in degrees of a lightness and two opposing axes.
fn polar([l, a, b]: [f32; 3]) -> [f32; 3] {
    [l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0)]
}

fn cartesian([l, c, h]: [f32; 3]) -> [f32; 3] {
    let h = h.to_radians();
    [l, c * h.cos(), c * h.sin()]
}

/// The CIE XYZ under D65 of linear sRGB.
fn xyz(rgb: [f32; 3]) -> [f32; 3] {
    times(
        [
            [0.412_390_8, 0.357_584_33, 0.180_480_8],
            [0.212_639, 0.715_168_7, 0.072_192_32],
            [0.019_330_818, 0.119_194_78, 0.950_532_14],
        ],
        rgb,
    )
}

fn from_xyz(xyz: [f32; 3]) -> [f32; 3] {
    times(
        [
            [3.240_97, -1.537_383_2, -0.498_610_76],
            [-0.969_243_6, 1.875_967_5, 0.041_555_06],
            [0.055_630_08, -0.203_976_96, 1.056_971_5],
        ],
        xyz,
    )
}

/// XYZ under D65 adapted to D50 by the Bradford transform.
fn d65_to_d50(xyz: [f32; 3]) -> [f32; 3] {
    times(
        [
            [1.047_929_8, 0.022_946_794, -0.050_192_23],
            [0.029_627_815, 0.990_434_5, -0.017_073_825],
            [-0.009_243_058, 0.015_055_145, 0.751_874_3],
        ],
        xyz,
    )
}

fn d50_to_d65(xyz: [f32; 3]) -> [f32; 3] {
    times(
        [
            [0.955_473_4, -0.023_098_537, 0.063_259_31],
            [-0.028_369_706, 1.009_995_5, 0.021_041_399],
            [0.012_314_002, -0.020_507_697, 1.330_366],
        ],
        xyz,
    )
}

/// The white point of D50.
const D50: [f32; 3] = [0.964_22, 1.0, 0.825_21];

const EPSILON: f32 = 216.0 / 24389.0;

const KAPPA: f32 = 24389.0 / 27.0;

fn lab(xyz: [f32; 3]) -> [f32; 3] {
    let f = |t: f32| if t > EPSILON { t.cbrt() } else { (KAPPA * t + 16.0) / 116.0 };
    let [x, y, z] = [0, 1, 2].map(|k| f(xyz[k] / D50[k]));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn from_lab([l, a, b]: [f32; 3]) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (a / 500.0 + fy, fy - b / 200.0);
    let cube = |f: f32| if f * f * f > EPSILON { f * f * f } else { (116.0 * f - 16.0) / KAPPA };
    let y = if l > KAPPA * EPSILON { fy * fy * fy } else { l / KAPPA };
    [cube(fx) * D50[0], y * D50[1], cube(fz) * D50[2]]
}

/// The hue in degrees, the saturation and the lightness from 0 to 1 of sRGB channels from 0 to 1.
pub(super) fn hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let (chroma, l) = (high - low, (high + low) / 2.0);
    if chroma <= 0.0 {
        return [0.0, 0.0, l];
    }
    let s = chroma / (1.0 - (2.0 * l - 1.0).abs());
    let hue = match high {
        h if h == r => ((g - b) / chroma).rem_euclid(6.0),
        h if h == g => (b - r) / chroma + 2.0,
        _ => (r - g) / chroma + 4.0,
    };
    [hue * 60.0, s, l]
}

/// The sRGB channels from 0 to 1 of a hue in degrees with a saturation and a lightness from 0 to 1.
pub(super) fn from_hsl([hue, s, l]: [f32; 3]) -> [f32; 3] {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let chroma = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let channel = |n: f32| {
        let k = (n + hue.rem_euclid(360.0) / 30.0) % 12.0;
        l - chroma / 2.0 * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [channel(0.0), channel(8.0), channel(4.0)]
}
