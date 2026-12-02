//! The colors and weights that a program's output asks for by escape codes.
//!
//! A style stays set on later lines until a code resets the style, so a [`Reader`] carries the style across lines.
//! Only the codes that select a style are read. Every other escape, such as one that moves the cursor or names a
//! window, is dropped, and a link keeps its text.
//!
//! A line keeps only the text after its last `\r` that is followed by text, as a terminal would.

use std::ops::Range;

/// A color that a code selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// One of the 16 colors that a terminal's palette names.
    Ansi(u8),
    Rgb(u8, u8, u8),
}

/// The style in which a span of text is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Whether its colors swap, so that the text sits on a ground of its own color.
    pub inverse: bool,
}

/// A span of the plain text that is drawn in a style other than the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Run {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

impl Run {
    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }
}

/// The style that the lines read so far leave set.
#[derive(Debug, Default)]
pub struct Reader {
    style: Style,
}

impl Reader {
    /// Splits the line `raw` into its plain text and the styled runs of that text.
    pub fn line(&mut self, raw: &str) -> (String, Vec<Run>) {
        let mut line = Line::default();
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let final_byte = loop {
                            match chars.next() {
                                Some(c @ '\x20'..='\x3f') => params.push(c),
                                Some(c @ '\x40'..='\x7e') => break Some(c),
                                _ => break None,
                            }
                        };
                        // A private sequence, such as `ESC[?25l`, starts its parameters with one of `<=>?`.
                        let private = params.starts_with(['<', '=', '>', '?']);
                        if final_byte == Some('m') && !private {
                            self.select(&params);
                        }
                    }
                    // A string such as a window's title or a link's target, which ends at BEL or at `ESC \`.
                    Some(']' | 'P' | 'X' | '^' | '_') => {
                        while let Some(c) = chars.next() {
                            if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                                break;
                            }
                        }
                    }
                    // A choice of character set names the set in the character after it.
                    Some('(' | ')' | '*' | '+' | '-' | '.' | '/' | '#' | '%') => {
                        chars.next();
                    }
                    _ => {}
                },
                '\r' => line.returned = true,
                '\t' => line.push(c, self.style),
                c if c.is_control() => {}
                c => line.push(c, self.style),
            }
        }
        (line.text, line.runs)
    }

    /// Applies the parameters of an `ESC[...m` code.
    fn select(&mut self, params: &str) {
        let mut groups = params.split(';').map(|group| {
            group.split(':').map(|n| n.parse::<u16>().unwrap_or(0)).collect::<Vec<u16>>()
        });
        let style = &mut self.style;
        while let Some(group) = groups.next() {
            let code = group.first().copied().unwrap_or(0);
            match code {
                0 => *style = Style::default(),
                1 => style.bold = true,
                2 => style.dim = true,
                3 => style.italic = true,
                4 => style.underline = group.get(1).is_none_or(|&kind| kind > 0),
                7 => style.inverse = true,
                9 => style.strike = true,
                21 => style.underline = true,
                22 => (style.bold, style.dim) = (false, false),
                23 => style.italic = false,
                24 => style.underline = false,
                27 => style.inverse = false,
                29 => style.strike = false,
                30..=37 => style.fg = Some(Color::Ansi((code - 30) as u8)),
                39 => style.fg = None,
                40..=47 => style.bg = Some(Color::Ansi((code - 40) as u8)),
                49 => style.bg = None,
                90..=97 => style.fg = Some(Color::Ansi((code - 90 + 8) as u8)),
                100..=107 => style.bg = Some(Color::Ansi((code - 100 + 8) as u8)),
                38 | 48 | 58 => {
                    let color = match group.len() {
                        1 => {
                            extended(&mut groups.by_ref().map(|g| g.first().copied().unwrap_or(0)))
                        }
                        // The colon form may hold a color space before the red, as in `38:2::255:0:0`.
                        6 if group[1] == 2 => {
                            extended(&mut [2, group[3], group[4], group[5]].into_iter())
                        }
                        _ => extended(&mut group[1..].iter().copied()),
                    };
                    match code {
                        38 => style.fg = color,
                        48 => style.bg = color,
                        // An underline's own color is not drawn, so its code is read only to skip its numbers.
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
}

/// Reads a color from the numbers after a `38` or `48`.
///
/// They are `5` and an index of 256, or `2` and its red, green and blue.
fn extended(numbers: &mut dyn Iterator<Item = u16>) -> Option<Color> {
    let mut next = || numbers.next().map(|n| n.min(255) as u8);
    match next()? {
        5 => Some(indexed(next()?)),
        2 => Some(Color::Rgb(next()?, next()?, next()?)),
        _ => None,
    }
}

/// Converts `index` of the 256 colors that `38;5` selects to a color.
pub fn indexed(index: u8) -> Color {
    let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
    match index {
        0..16 => Color::Ansi(index),
        16..232 => {
            let i = index - 16;
            Color::Rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => {
            let gray = 8 + 10 * (index - 232);
            Color::Rgb(gray, gray, gray)
        }
    }
}

/// The text of a line as it is read, and its styled runs.
#[derive(Default)]
struct Line {
    text: String,
    runs: Vec<Run>,
    /// Whether a carriage return came since the last character, so that the next character starts the line again.
    returned: bool,
}

impl Line {
    fn push(&mut self, c: char, style: Style) {
        if std::mem::take(&mut self.returned) {
            self.text.clear();
            self.runs.clear();
        }
        let start = self.text.len();
        self.text.push(c);
        let end = self.text.len();
        if style == Style::default() {
            return;
        }
        match self.runs.last_mut() {
            Some(run) if run.end == start && run.style == style => run.end = end,
            _ => self.runs.push(Run { start, end, style }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, Reader, Style};

    /// Reads `lines` in turn into their plain text and their styled runs.
    fn read(lines: &[&str]) -> (Vec<String>, Vec<String>) {
        let mut reader = Reader::default();
        let (mut texts, mut runs) = (Vec::new(), Vec::new());
        for (k, raw) in lines.iter().enumerate() {
            let (text, styled) = reader.line(raw);
            runs.extend(
                styled.iter().map(|run| format!("{k} {:?} {:?}", &text[run.range()], run.style)),
            );
            texts.push(text);
        }
        (texts, runs)
    }

    fn fg(color: Color) -> Style {
        Style { fg: Some(color), ..Style::default() }
    }

    #[test]
    fn plain_text_has_no_runs() {
        assert_eq!(read(&["hello\tworld"]), (vec!["hello\tworld".to_string()], vec![]));
    }

    #[test]
    fn a_color_and_bold_hold_until_reset() {
        let (texts, runs) = read(&["\x1b[1m\x1b[92m   Compiling\x1b[0m editor v0.1.0"]);
        assert_eq!(texts, ["   Compiling editor v0.1.0"]);
        let style = Style { bold: true, ..fg(Color::Ansi(10)) };
        assert_eq!(runs, [format!("0 \"   Compiling\" {style:?}")]);
    }

    #[test]
    fn a_style_carries_to_the_next_line_until_a_code_resets_it() {
        let (texts, runs) = read(&["\x1b[31mone", "two\x1b[39m three"]);
        assert_eq!(texts, ["one", "two three"]);
        let red = fg(Color::Ansi(1));
        assert_eq!(runs, [format!("0 \"one\" {red:?}"), format!("1 \"two\" {red:?}")]);
    }

    #[test]
    fn each_attribute_turns_on_and_off_by_its_own_code() {
        let (_, runs) = read(&["\x1b[2;3;4;7;9ma\x1b[22;23;24;27;29mb"]);
        let style = Style {
            dim: true,
            italic: true,
            underline: true,
            inverse: true,
            strike: true,
            ..Style::default()
        };
        assert_eq!(runs, [format!("0 \"a\" {style:?}")]);
    }

    #[test]
    fn an_empty_parameter_resets_as_zero_does() {
        let (_, runs) = read(&["\x1b[31ma\x1b[mb\x1b[31;mc"]);
        assert_eq!(runs, [format!("0 \"a\" {:?}", fg(Color::Ansi(1)))]);
    }

    #[test]
    fn backgrounds_and_bright_colors_name_the_palette() {
        let (_, runs) = read(&["\x1b[30;42m PASS \x1b[0m \x1b[94;101mx"]);
        let pass = Style { fg: Some(Color::Ansi(0)), bg: Some(Color::Ansi(2)), ..Style::default() };
        let x = Style { fg: Some(Color::Ansi(12)), bg: Some(Color::Ansi(9)), ..Style::default() };
        assert_eq!(runs, [format!("0 \" PASS \" {pass:?}"), format!("0 \"x\" {x:?}")]);
    }

    #[test]
    fn an_indexed_color_is_the_palette_below_16_and_the_cube_or_the_grays_above() {
        let (_, runs) = read(&["\x1b[38;5;9ma\x1b[38;5;196mb\x1b[38;5;244mc\x1b[48;5;16md"]);
        let d = Style {
            fg: Some(Color::Rgb(128, 128, 128)),
            bg: Some(Color::Rgb(0, 0, 0)),
            ..Style::default()
        };
        assert_eq!(
            runs,
            [
                format!("0 \"a\" {:?}", fg(Color::Ansi(9))),
                format!("0 \"b\" {:?}", fg(Color::Rgb(255, 0, 0))),
                format!("0 \"c\" {:?}", fg(Color::Rgb(128, 128, 128))),
                format!("0 \"d\" {d:?}"),
            ]
        );
    }

    #[test]
    fn a_true_color_is_read_with_semicolons_or_colons() {
        let (_, runs) = read(&["\x1b[38;2;1;2;3ma\x1b[38:2::4:5:6mb\x1b[38:2:7:8:9mc"]);
        let colors = [(1, 2, 3, "a"), (4, 5, 6, "b"), (7, 8, 9, "c")];
        let expected =
            colors.map(|(r, g, b, s)| format!("0 \"{s}\" {:?}", fg(Color::Rgb(r, g, b))));
        assert_eq!(runs, expected);
    }

    #[test]
    fn an_underline_color_is_skipped_with_its_numbers() {
        let (_, runs) = read(&["\x1b[58;5;3;31ma"]);
        assert_eq!(runs, [format!("0 \"a\" {:?}", fg(Color::Ansi(1)))]);
    }

    #[test]
    fn a_carriage_return_keeps_only_the_text_after_it() {
        let (texts, runs) = read(&["\x1b[32m 10%\r 50%\x1b[0m\r100% done", "kept\r"]);
        assert_eq!(texts, ["100% done", "kept"]);
        assert_eq!(runs, Vec::<String>::new());
    }

    #[test]
    fn erasing_moving_the_cursor_and_private_modes_are_dropped() {
        let (texts, _) = read(&["\x1b[?25l\x1b[2K\x1b[1Aa\x1b[Kb\x1b[?25h"]);
        assert_eq!(texts, ["ab"]);
    }

    #[test]
    fn a_link_keeps_its_text_and_drops_its_target() {
        let (texts, _) = read(&["see \x1b]8;;https://example.com\x1b\\docs\x1b]8;;\x07 here"]);
        assert_eq!(texts, ["see docs here"]);
    }

    #[test]
    fn a_character_set_choice_and_other_controls_are_dropped() {
        let (texts, _) = read(&["\x1b(Ba\x07b\x08c\x1b="]);
        assert_eq!(texts, ["abc"]);
    }

    #[test]
    fn a_sequence_cut_off_at_the_end_of_the_line_drops_the_rest() {
        let (texts, _) = read(&["ok\x1b[31", "\x1b"]);
        assert_eq!(texts, ["ok", ""]);
    }

    #[test]
    fn multibyte_text_keeps_its_runs_on_char_boundaries() {
        let (texts, runs) = read(&["→ \x1b[33mwarnung: größe\x1b[0m ✓"]);
        assert_eq!(texts, ["→ warnung: größe ✓"]);
        assert_eq!(runs, [format!("0 \"warnung: größe\" {:?}", fg(Color::Ansi(3)))]);
    }
}
