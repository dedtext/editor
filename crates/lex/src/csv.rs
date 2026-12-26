//! The rows and fields of CSV text.

use std::borrow::Cow;

/// A field of a CSV line that [`field`] scans.
pub(crate) struct Field {
    /// The end of a quoted field's quotes.
    pub(crate) quote: Option<usize>,
    /// The end of the field.
    pub(crate) end: usize,
    /// Whether its quote is still open at the line's end.
    pub(crate) open: bool,
}

/// Reads the field of the line `text` that starts at `from`.
///
/// A quote opens a field only at its start, and a doubled quote inside one stands for a quote.
pub(crate) fn field(text: &[u8], sep: u8, from: usize, quoted: bool) -> Field {
    let (mut at, mut open) = (from, quoted || text.get(from) == Some(&b'"'));
    if !open {
        let end = text[at..].iter().position(|b| *b == sep).map_or(text.len(), |n| at + n);
        return Field { quote: None, end, open };
    }
    at += usize::from(!quoted);
    while at < text.len() && open {
        open = text[at] != b'"' || text.get(at + 1) == Some(&b'"');
        at += if open && text[at] == b'"' { 2 } else { 1 };
    }
    let end = if open { at } else { field(text, sep, at, false).end };
    Field { quote: Some(at), end, open }
}

/// Splits the CSV `text` into rows of their fields' values.
///
/// A quoted field is its text between the quotes, a doubled quote read as one and a line break kept, then any text
/// after its closing quote. An unquoted field is trimmed.
pub fn rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row) = (Vec::new(), Vec::new());
    fields(text, |field, ends| {
        row.push(field.into_owned());
        if ends {
            rows.push(std::mem::take(&mut row));
        }
    });
    rows
}

/// Calls `each` with every field of the CSV `text` in order.
///
/// The values are those of [`rows`]. A value is borrowed from `text`, unless a doubled quote or a line break
/// inside quotes makes the value a copy.
pub fn fields<'t>(text: &'t str, mut each: impl FnMut(Cow<'t, str>, bool)) {
    fields_from(text, b',', true, |field, ends, _| each(field, ends));
}

/// Calls `each` with every field of `text` and the start of its row.
///
/// A row always starts at the start of a line. Where `ended` is false, more text follows `text`, so a row whose quotes
/// are still open at its end is unfinished. Its open field is then not given, and the row's first byte is returned.
pub fn fields_from<'t>(
    text: &'t str,
    sep: u8,
    ended: bool,
    mut each: impl FnMut(Cow<'t, str>, bool, usize),
) -> Option<usize> {
    // The value of a quoted field so far, where its quotes span lines.
    let (mut value, mut quoted) = (String::new(), false);
    // The byte that the row being read starts at, and whether the next field starts a row.
    let (mut row, mut fresh) = (0, true);
    for line in text.lines() {
        let mut at = 0;
        while quoted || !line.is_empty() {
            if fresh {
                (row, fresh) = (line.as_ptr() as usize - text.as_ptr() as usize, false);
            }
            let field = field(line.as_bytes(), sep, at, quoted);
            let found = match field.quote {
                Some(quote) => {
                    let start = at + usize::from(!quoted);
                    let inner = if field.open { quote } else { quote - 1 };
                    let unquoted = unescaped(&line[start..inner]);
                    quoted = field.open;
                    if quoted {
                        value.push_str(&unquoted);
                        value.push('\n');
                        break;
                    }
                    let after = &line[quote..field.end];
                    match value.is_empty() && after.is_empty() {
                        true => unquoted,
                        false => Cow::Owned(std::mem::take(&mut value) + &unquoted + after),
                    }
                }
                None => match value.is_empty() {
                    true => Cow::Borrowed(line[at..field.end].trim_ascii()),
                    false => {
                        Cow::Owned(std::mem::take(&mut value) + line[at..field.end].trim_ascii())
                    }
                },
            };
            let ends = field.end == line.len();
            each(found, ends, row);
            if ends {
                fresh = true;
                break;
            }
            at = field.end + 1;
        }
    }
    if quoted && !ended {
        return Some(row);
    }
    if quoted {
        value.pop();
        each(Cow::Owned(value), true, row);
    }
    None
}

/// Unescapes the text of a quoted field between its quotes, reading each doubled quote as one.
fn unescaped(text: &str) -> Cow<'_, str> {
    match text.contains("\"\"") {
        true => Cow::Owned(text.replace("\"\"", "\"")),
        false => Cow::Borrowed(text),
    }
}
