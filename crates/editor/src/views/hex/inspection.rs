//! The values of each type that the bytes selected in a hex view can be.

use ui::hex::{Cell, Value};

use crate::window::{thousands, utc};

/// The most chars of a value. A date with a time has as many.
const WIDEST: usize = 19;

/// What stands in for bytes that are not a value of the type, or for a second byte order that a type does not have.
const NONE: Cell = Cell::Note("—");

/// Reads `lead` as each type that fits in a selection of `count` bytes.
///
/// `lead` is the first 8 bytes of the selection, or all of a shorter one.
pub(super) fn values(lead: &[u8], count: u64) -> Vec<Value> {
    let mut values = Vec::new();
    let mut add = |name, little, big| values.push(Value { name, little, big });
    if let Some(bytes) = lead.first_chunk::<2>() {
        let [first, second] = bytes;
        let (rest, note) =
            if count > 2 { (" …", Cell::Note("first 2 bytes")) } else { ("", NONE) };
        add("Binary", Cell::Value(format!("{first:08b} {second:08b}{rest}")), note);
    }
    if let Some(&byte) = lead.first() {
        add("u8 · i8", Cell::Value(format!("{byte} · {}", byte as i8)), NONE);
    }
    if let Some(&bytes) = lead.first_chunk() {
        let [little, big] = [u16::from_le_bytes(bytes), u16::from_be_bytes(bytes)];
        add("u16", integer(little.into()), integer(big.into()));
    }
    let four = lead.first_chunk::<4>().copied();
    let eight = lead.first_chunk::<8>().copied();
    let word = four.map(|bytes| [u32::from_le_bytes(bytes), u32::from_be_bytes(bytes)]);
    let long = eight.map(|bytes| [u64::from_le_bytes(bytes), u64::from_be_bytes(bytes)]);
    if let Some([little, big]) = word {
        add("u32", integer(little.into()), integer(big.into()));
    }
    if let Some([little, big]) = long {
        add("u64", integer(little), integer(big));
    }
    if let Some(words) = word {
        let [little, big] = words.map(|bits| {
            let value = f32::from_bits(bits);
            float(value.into(), value.to_string(), format!("{value:.3e}"))
        });
        add("f32", little, big);
    }
    if let Some(longs) = long {
        let [little, big] = longs.map(|bits| {
            let value = f64::from_bits(bits);
            float(value, value.to_string(), format!("{value:.3e}"))
        });
        add("f64", little, big);
    }
    let utf8 = lead.utf8_chunks().next().and_then(|chunk| chunk.valid().chars().next());
    add("UTF-8", char_cell(utf8), NONE);
    if lead.len() >= 2 {
        let [little, big] = [u16::from_le_bytes, u16::from_be_bytes].map(|unit| {
            let units = lead.as_chunks::<2>().0.iter().map(|&pair| unit(pair));
            char_cell(char::decode_utf16(units).next().and_then(Result::ok))
        });
        add("UTF-16", little, big);
    }
    if let Some(words) = word {
        let [little, big] = words.map(|code| char_cell(char::from_u32(code)));
        add("UTF-32", little, big);
        let [little, big] = words
            .map(|seconds| Cell::Value(utc(seconds.into()).trim_end_matches(" UTC").to_string()));
        add("Unix time", little, big);
    }
    values
}

/// Writes `n` in decimal, or in hexadecimal where its decimal is too wide.
fn integer(n: u64) -> Cell {
    let decimal = thousands(n as usize);
    Cell::Value(if decimal.len() <= WIDEST { decimal } else { format!("0x{n:X}") })
}

/// Picks `plain` for a `value` that it writes briefly, or else `scientific`.
fn float(value: f64, plain: String, scientific: String) -> Cell {
    let brief = value == 0.0 || !value.is_finite() || (1e-4..1e15).contains(&value.abs());
    if brief && plain.len() <= WIDEST {
        return Cell::Value(plain);
    }
    let signed = scientific.contains("e-");
    Cell::Value(if signed { scientific } else { scientific.replace('e', "e+") })
}

/// Shows `c`, or a dash where the bytes are not a char.
fn char_cell(c: Option<char>) -> Cell {
    c.map_or(NONE, Cell::Char)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(bytes: &[u8], name: &str) -> [String; 2] {
        let lead = &bytes[..bytes.len().min(8)];
        let values = values(lead, bytes.len() as u64);
        let value = values.into_iter().find(|v| v.name == name).unwrap();
        [value.little, value.big].map(|cell| match cell {
            Cell::Value(words) => words,
            Cell::Char(c) => c.to_string(),
            Cell::Note(words) => words.to_string(),
        })
    }

    fn names(count: usize) -> Vec<&'static str> {
        values(&vec![0; count.min(8)], count as u64).into_iter().map(|v| v.name).collect()
    }

    #[test]
    fn only_types_that_fit_in_the_selection_have_a_row() {
        let two = ["Binary", "u8 · i8", "u16", "UTF-8", "UTF-16"];
        assert_eq!(names(2), two);
        assert_eq!(names(3), two);
        let four = ["u32", "f32", "UTF-32", "Unix time"];
        assert!(four.iter().all(|name| names(4).contains(name)), "{:?}", names(4));
        assert!(!names(7).contains(&"u64") && !names(7).contains(&"f64"));
        assert!(names(8).contains(&"u64") && names(8).contains(&"f64"));
        assert_eq!(names(8), names(1000));
    }

    #[test]
    fn numbers_and_times_are_read_in_both_byte_orders() {
        let bytes = [0x60, 0x10, 0, 0, 0, 0, 0, 0];
        assert_eq!(row(&bytes, "Binary"), ["01100000 00010000 …", "first 2 bytes"]);
        assert_eq!(row(&bytes[..2], "Binary"), ["01100000 00010000", "—"]);
        assert_eq!(row(&bytes, "u8 · i8"), ["96 · 96", "—"]);
        assert_eq!(row(&[0xFF, 0], "u8 · i8"), ["255 · -1", "—"]);
        assert_eq!(row(&bytes, "u16"), ["4,192", "24,592"]);
        assert_eq!(row(&bytes, "u32"), ["4,192", "1,611,661,312"]);
        assert_eq!(row(&bytes, "u64"), ["4,192", "0x6010000000000000"]);
        assert_eq!(row(&bytes, "f32"), ["5.874e-42", "4.151e+19"]);
        assert_eq!(row(&bytes, "f64"), ["2.071e-320", "5.363e+154"]);
        assert_eq!(row(&bytes, "Unix time"), ["1970-01-01 01:09:52", "2021-01-26 11:41:52"]);
        assert_eq!(row(&1.5f32.to_le_bytes(), "f32")[0], "1.5");
        assert_eq!(row(&f32::NAN.to_le_bytes(), "f32")[0], "NaN");
    }

    #[test]
    fn a_char_is_read_in_each_encoding_and_bytes_that_are_not_one_show_a_dash() {
        assert_eq!(row(b"`\x10", "UTF-8"), ["`", "—"]);
        assert_eq!(row("é".as_bytes(), "UTF-8")[0], "é");
        assert_eq!(row(b"\xC3\x28", "UTF-8")[0], "—");
        assert_eq!(row(b"a\0", "UTF-16"), ["a", "\u{6100}"]);
        assert_eq!(row(b"a\0\0\0", "UTF-32"), ["a", "—"]);
        // A surrogate is a char only with its pair.
        assert_eq!(row(&[0x3D, 0xD8, 0x00, 0xDE], "UTF-16")[0], "😀");
        assert_eq!(row(&[0x3D, 0xD8], "UTF-16")[0], "—");
    }

    #[test]
    fn no_value_is_wider_than_its_column() {
        for seed in 0..5000u64 {
            let bytes = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_le_bytes();
            for value in values(&bytes, 9) {
                for cell in [value.little, value.big] {
                    if let Cell::Value(words) = cell {
                        assert!(words.chars().count() <= WIDEST, "{}: {words}", value.name);
                    }
                }
            }
        }
    }
}
