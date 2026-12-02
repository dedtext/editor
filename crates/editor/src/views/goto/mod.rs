//! The places that `:` in the palette goes to in the file shown.
//!
//! A query names a place in one of these ways:
//!
//!   - a number, which counts lines and rows from 1 and bytes from 0;
//!   - a number after `+` or `-`, which counts from the caret;
//!   - `end`, or `end-` and a number, which counts back from the last place.
//!
//! A line may be followed by `:` and a column. A byte's number is hexadecimal where it starts with `0x` or ends with
//! `h`, and decimal otherwise. A place past either end goes to the nearest end.

pub(crate) mod going;

#[cfg(test)]
mod tests;

/// The unit of the places of the file shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    Line,
    Row,
    Byte,
}

impl Unit {
    /// Names what the palette goes to.
    pub(crate) fn placeholder(self) -> &'static str {
        match self {
            Unit::Line => "Go to line",
            Unit::Row => "Go to row",
            Unit::Byte => "Go to offset",
        }
    }

    /// Lists the forms of a query.
    pub(crate) fn forms(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Unit::Line => &[
                ("42", "a line"),
                ("42:7", "a line and a column"),
                ("+10", "down from the caret"),
                ("-10", "up from the caret"),
                ("end", "the last line"),
            ],
            Unit::Row => {
                &[("42", "a row"), ("end", "the last row"), ("end-10", "back from the last row")]
            }
            Unit::Byte => &[
                ("0x3a08", "an offset in hexadecimal"),
                ("14856", "an offset in decimal"),
                ("+0x40", "forward from the cursor"),
                ("-16", "back from the cursor"),
                ("end-0x10", "back from the end"),
            ],
        }
    }

    /// The note for a query that does not name a place.
    pub(crate) fn invalid(self) -> &'static str {
        match self {
            Unit::Line => "Not a line, such as 42 or 42:7",
            Unit::Row => "Not a row, such as 42",
            Unit::Byte => "Not an offset, such as 0x3a08 or 14856",
        }
    }
}

/// A zero-based place that a query resolved to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) at: u64,
    /// The column of a line where the query gave one.
    pub(crate) column: Option<u64>,
    /// Whether the query named a place past either end.
    pub(crate) clamped: bool,
}

/// The place from which a number in a query counts.
enum From {
    Start,
    Caret(bool),
    End,
}

/// The place that `query` names among `count` places of `unit`.
pub(crate) fn resolve(query: &str, unit: Unit, caret: u64, count: u64) -> Option<Place> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let lower = query.to_ascii_lowercase();
    let (from, rest) = match lower.as_str() {
        q if q.starts_with('+') => (From::Caret(true), &q[1..]),
        q if q.starts_with('-') => (From::Caret(false), &q[1..]),
        "end" => (From::End, "0"),
        q if q.starts_with("end-") => (From::End, &q[4..]),
        q => (From::Start, q),
    };
    // Only an absolute line names a column, since a column after a step down from the caret would read oddly.
    let (number, column) = match (unit, &from, rest.split_once(':')) {
        (Unit::Line, From::Start, Some((line, column))) => (line, Some(column)),
        (_, _, Some(_)) => return None,
        _ => (rest, None),
    };
    if matches!(from, From::Caret(_)) && unit == Unit::Row {
        return None;
    }
    let number = parse(number, unit)?;
    let column = match column {
        Some(column) => Some(column.trim().parse::<u64>().ok()?.saturating_sub(1)),
        None => None,
    };
    let last = count.saturating_sub(1) as i128;
    // Lines and rows are counted from 1 in a query and from 0 in a place.
    let start = if unit == Unit::Byte { number as i128 } else { number as i128 - 1 };
    let target = match from {
        From::Start => start,
        From::Caret(forward) => {
            caret as i128 + if forward { number as i128 } else { -(number as i128) }
        }
        From::End => last - number as i128,
    };
    let at = target.clamp(0, last);
    Some(Place { at: at as u64, column, clamped: at != target })
}

/// Parses the number `text` of a query of `unit`.
fn parse(text: &str, unit: Unit) -> Option<u64> {
    let text = text.trim();
    let hex = text.strip_prefix("0x").or_else(|| text.strip_suffix('h'));
    match hex.filter(|_| unit == Unit::Byte) {
        Some(digits) if !digits.is_empty() => u64::from_str_radix(digits, 16).ok(),
        Some(_) => None,
        None if text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok(),
        None => None,
    }
}
