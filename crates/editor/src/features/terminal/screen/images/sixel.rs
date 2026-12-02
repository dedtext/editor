//! Decodes a Sixel image into pixels.
//!
//! A pixel that the image does not paint is transparent, whatever the image's choice of background.

/// The most color registers that an image may set.
const REGISTERS: usize = 1024;

/// The 16 colors of a VT340.
///
/// An image uses these colors until it sets its own.
const VT340: [[u8; 3]; 16] = [
    [0, 0, 0],
    [51, 51, 204],
    [204, 36, 36],
    [51, 204, 51],
    [204, 51, 204],
    [51, 204, 204],
    [204, 204, 51],
    [120, 120, 120],
    [69, 69, 69],
    [87, 87, 153],
    [153, 69, 69],
    [87, 153, 87],
    [153, 87, 153],
    [87, 153, 153],
    [153, 153, 87],
    [204, 204, 204],
];

/// The pixels of a decoded image.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pixels {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// Decodes the string of a Sixel image that starts after the `P`.
///
/// It is none where the image is empty or its pixels would take more than `limit` bytes.
pub(crate) fn decode(string: &[u8], limit: usize) -> Option<Pixels> {
    let start = string.iter().position(|&byte| byte == b'q')? + 1;
    let mut painter = Painter::new(limit);
    let mut bytes = string[start..].iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => {
                let size = numbers(&mut bytes);
                if let [_, _, width, height, ..] = size[..] {
                    painter.reserve(width, height)?;
                }
            }
            b'#' => {
                let color = numbers(&mut bytes);
                painter.color(&color);
            }
            b'!' => {
                let count = numbers(&mut bytes).first().copied().unwrap_or(1).max(1);
                if let Some(&sixel) = bytes.peek().filter(|byte| (b'?'..=b'~').contains(byte)) {
                    bytes.next();
                    painter.paint(sixel - b'?', count)?;
                }
            }
            b'$' => painter.x = 0,
            b'-' => {
                painter.x = 0;
                painter.band += 1;
            }
            b'?'..=b'~' => painter.paint(byte - b'?', 1)?,
            _ => {}
        }
    }
    painter.finish()
}

/// Reads the width and height that a Sixel image gives in raster attributes before its data.
///
/// It is none where the image does not give both.
pub(crate) fn size(string: &[u8]) -> Option<(u32, u32)> {
    let start = string.iter().position(|&byte| byte == b'q')? + 1;
    let mut bytes = string.get(start..)?.strip_prefix(b"\"")?.iter().copied().peekable();
    match numbers(&mut bytes)[..] {
        [_, _, width, height, ..] if width > 0 && height > 0 => Some((width, height)),
        _ => None,
    }
}

/// Reads the numbers parted by `;` that come next.
fn numbers(bytes: &mut std::iter::Peekable<impl Iterator<Item = u8>>) -> Vec<u32> {
    let mut numbers = vec![0u32];
    while let Some(&byte) = bytes.peek() {
        match byte {
            b'0'..=b'9' => {
                if let Some(last) = numbers.last_mut() {
                    *last = last.saturating_mul(10).saturating_add(u32::from(byte - b'0'));
                }
            }
            b';' => numbers.push(0),
            _ => break,
        }
        bytes.next();
    }
    numbers
}

/// The canvas and pen of a decoder. The canvas grows as the image paints.
struct Painter {
    palette: Vec<[u8; 3]>,
    color: usize,
    x: usize,
    /// The band of six rows that the image paints now.
    band: usize,
    width: usize,
    height: usize,
    /// The least width and height that the image requests.
    reserved: (usize, usize),
    rgba: Vec<u8>,
    limit: usize,
}

impl Painter {
    fn new(limit: usize) -> Painter {
        let mut palette = vec![[0, 0, 0]; REGISTERS];
        palette[..16].copy_from_slice(&VT340);
        Painter {
            palette,
            color: 0,
            x: 0,
            band: 0,
            width: 0,
            height: 0,
            reserved: (0, 0),
            rgba: Vec::new(),
            limit,
        }
    }

    fn reserve(&mut self, width: u32, height: u32) -> Option<()> {
        self.reserved = (width as usize, height as usize);
        self.grow(width as usize, height as usize)
    }

    /// Picks a color, and sets it first where the command gives its system and value.
    fn color(&mut self, numbers: &[u32]) {
        let register = numbers.first().map_or(0, |&n| n as usize) % REGISTERS;
        self.color = register;
        let [_, system, a, b, c] = numbers[..] else { return };
        let percent = |n: u32| (n.min(100) * 255 / 100) as u8;
        self.palette[register] = match system {
            1 => hls(a, b, c),
            2 => [percent(a), percent(b), percent(c)],
            _ => return,
        };
    }

    /// Paints the six pixels of `bits` at the column `count` times.
    ///
    /// The lowest bit is the top pixel of the band.
    fn paint(&mut self, bits: u8, count: u32) -> Option<()> {
        let count = count as usize;
        let top = self.band * 6;
        if bits != 0 {
            let rows = 6 - bits.leading_zeros().saturating_sub(2) as usize;
            self.grow(self.x + count, top + rows)?;
            let [r, g, b] = self.palette[self.color];
            for bit in 0..6 {
                if bits & (1 << bit) == 0 {
                    continue;
                }
                let row = (top + bit) * self.width;
                for x in self.x..self.x + count {
                    let at = (row + x) * 4;
                    self.rgba[at..at + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
        }
        self.x += count;
        Some(())
    }

    /// Grows the canvas to at least `width` by `height`, and is none past the limit.
    fn grow(&mut self, width: usize, height: usize) -> Option<()> {
        let (width, height) = (width.max(self.width), height.max(self.height));
        if (width, height) == (self.width, self.height) {
            return Some(());
        }
        if width.checked_mul(height)?.checked_mul(4)? > self.limit {
            return None;
        }
        let mut rgba = vec![0; width * height * 4];
        for row in 0..self.height {
            let from = row * self.width * 4;
            rgba[row * width * 4..][..self.width * 4]
                .copy_from_slice(&self.rgba[from..from + self.width * 4]);
        }
        (self.rgba, self.width, self.height) = (rgba, width, height);
        Some(())
    }

    fn finish(mut self) -> Option<Pixels> {
        self.grow(self.reserved.0, self.reserved.1)?;
        if self.width == 0 || self.height == 0 {
            return None;
        }
        Some(Pixels {
            width: u32::try_from(self.width).ok()?,
            height: u32::try_from(self.height).ok()?,
            rgba: self.rgba,
        })
    }
}

/// Converts a color of the HLS system to RGB.
///
/// The hue is in degrees with blue at 0, as on a VT340, and the others are percentages.
fn hls(hue: u32, lightness: u32, saturation: u32) -> [u8; 3] {
    let (l, s) = (lightness.min(100) as f32 / 100.0, saturation.min(100) as f32 / 100.0);
    // A VT340 puts blue at 0 degrees, where the usual wheel puts red, so the hue turns by 240 degrees.
    let h = ((hue % 360 + 240) % 360) as f32 / 360.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round() as u8
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn a_band_paints_each_set_bit_in_the_chosen_color_and_leaves_the_rest_clear() {
        // Red in percent, then a column with the top and the third pixel, then two full columns.
        let pixels = decode(b"0;1;0q#1;2;100;0;0#1D!2~", 1 << 20).unwrap();
        assert_eq!((pixels.width, pixels.height), (3, 6));
        let at = |x: usize, y: usize| &pixels.rgba[(y * 3 + x) * 4..][..4];
        assert_eq!(at(0, 0), [255, 0, 0, 255]);
        assert_eq!(at(0, 1), [0, 0, 0, 0]);
        assert_eq!(at(0, 2), [255, 0, 0, 255]);
        assert_eq!(at(2, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn a_new_band_starts_six_rows_down_and_the_raster_size_is_kept() {
        let pixels = decode(b"q\"1;1;4;14#2;2;0;100;0~-~", 1 << 20).unwrap();
        assert_eq!((pixels.width, pixels.height), (4, 14));
        assert_eq!(&pixels.rgba[(6 * 4) * 4..][..4], [0, 255, 0, 255]);
    }

    #[test]
    fn an_image_past_the_limit_is_not_decoded() {
        assert_eq!(decode(b"q!5000~", 100), None);
        assert_eq!(decode(b"q", 100), None);
    }
}
