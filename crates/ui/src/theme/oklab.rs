//! Colors in OKLab.

use egui::Color32;

/// Mixes `share` of `other` into `base` in OKLab.
///
/// A mix in OKLCH would turn a warm ground green on its way to blue.
pub(crate) fn mix_oklab(base: Color32, other: Color32, share: f32) -> Color32 {
    let lab = |c: Color32| oklab([c.r(), c.g(), c.b()].map(|v| to_linear(f32::from(v) / 255.0)));
    let (a, b) = (lab(base), lab(other));
    let mixed = from_oklab([0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * share));
    let [r, g, b] = mixed.map(|v| (from_linear(v).clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

pub(crate) fn to_linear(v: f32) -> f32 {
    if v.abs() <= 0.04045 { v / 12.92 } else { v.signum() * ((v.abs() + 0.055) / 1.055).powf(2.4) }
}

pub(crate) fn from_linear(v: f32) -> f32 {
    match v.abs() <= 0.003_130_8 {
        true => v * 12.92,
        false => v.signum() * (1.055 * v.abs().powf(1.0 / 2.4) - 0.055),
    }
}

pub(crate) fn times(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// Converts linear sRGB to OKLab by Björn Ottosson's matrices.
pub(crate) fn oklab(rgb: [f32; 3]) -> [f32; 3] {
    let lms = times(
        [
            [0.412_221_46, 0.536_332_55, 0.051_445_995],
            [0.211_903_5, 0.680_699_5, 0.107_396_96],
            [0.088_302_46, 0.281_718_85, 0.629_978_7],
        ],
        rgb,
    );
    times(
        [
            [0.210_454_26, 0.793_617_8, -0.004_072_047],
            [1.977_998_5, -2.428_592_2, 0.450_593_7],
            [0.025_904_037, 0.782_771_77, -0.808_675_77],
        ],
        lms.map(f32::cbrt),
    )
}

pub(crate) fn from_oklab(lab: [f32; 3]) -> [f32; 3] {
    let lms = times(
        [
            [1.0, 0.396_337_78, 0.215_803_76],
            [1.0, -0.105_561_346, -0.063_854_17],
            [1.0, -0.089_484_18, -1.291_485_5],
        ],
        lab,
    );
    times(
        [
            [4.076_741_7, -3.307_711_6, 0.230_969_94],
            [-1.268_438, 2.609_757_4, -0.341_319_38],
            [-0.004_196_086_3, -0.703_418_6, 1.707_614_7],
        ],
        lms.map(|v| v * v * v),
    )
}
