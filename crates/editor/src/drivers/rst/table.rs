//! The grid tables and simple tables of reStructuredText.
//!
//! A docstring's rewrite and a file's rewrite both read their tables here, and a Markdown file reads its grid tables.

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Whether `line` is a border of a grid table, as in `+-----+=====+`.
fn grid_border(line: &str) -> bool {
    let line = line.trim_end();
    line.len() >= 3
        && line.starts_with('+')
        && line.ends_with('+')
        && line.chars().all(|c| matches!(c, '+' | '-' | '=' | ':'))
        && line.contains(['-', '='])
}

/// Splits a simple table's border of `mark`, as in `=====  =====`, into the starts of at least two columns.
fn simple_columns(line: &str, mark: char) -> Option<Vec<usize>> {
    let chars: Vec<char> = line.trim_end().chars().collect();
    if chars.first() != Some(&mark) || !chars.iter().all(|&c| c == mark || c == ' ') {
        return None;
    }
    let starts: Vec<usize> = (0..chars.len())
        .filter(|&at| chars[at] == mark && (at == 0 || chars[at - 1] == ' '))
        .collect();
    (starts.len() >= 2).then_some(starts)
}

/// Writes the rows of a table as the lines of a CommonMark table.
pub(crate) fn pipe_table(rows: &[Vec<String>]) -> Vec<String> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let row = |cells: &[String]| {
        let cells = (0..columns)
            .map(|at| cells.get(at).map_or("", |cell| cell.as_str()).replace('|', "\\|"));
        format!("| {} |", cells.collect::<Vec<_>>().join(" | "))
    };
    let mut lines = Vec::with_capacity(rows.len() + 1);
    if let Some((header, body)) = rows.split_first() {
        lines.push(row(header));
        lines.push(format!("|{}", " --- |".repeat(columns)));
        lines.extend(body.iter().map(|cells| row(cells)));
    }
    lines
}

/// Reads the grid table or simple table that starts `lines`.
///
/// The result is the table's rows, the first being the header, and the count of the table's lines.
/// A table without a header row takes its first row as its header.
/// A grid table without a last border ends at its last row.
pub(crate) fn table(
    lines: &[&str],
    cell: &mut dyn FnMut(&str) -> String,
) -> Option<(Vec<Vec<String>>, usize)> {
    let first = lines.first()?.trim_end();
    let (rows, used) = if grid_border(first) {
        grid(lines)?
    } else {
        let columns = simple_columns(first, '=')?;
        simple(lines, &columns)?
    };
    let rows = rows
        .into_iter()
        .map(|row| row.into_iter().map(|lines| cell(&lines.join(" "))).collect())
        .collect();
    Some((rows, used))
}

/// Reads the grid table that starts `lines` as [`table`] does.
///
/// A simple table has no place in Markdown, where a line of `=` under a paragraph makes the paragraph a heading.
pub(crate) fn grid_table(
    lines: &[&str],
    cell: &mut dyn FnMut(&str) -> String,
) -> Option<(Vec<Vec<String>>, usize)> {
    grid_border(lines.first()?).then(|| table(lines, cell)).flatten()
}

/// The rows of each column's lines of a table.
type Rows = Vec<Vec<Vec<String>>>;

/// Reads a grid table.
fn grid(lines: &[&str]) -> Option<(Rows, usize)> {
    let border: Vec<char> = lines[0].trim_end().chars().collect();
    let bounds: Vec<usize> = (0..border.len()).filter(|&at| border[at] == '+').collect();
    let columns = bounds.len() - 1;
    let (mut rows, mut header) = (Rows::new(), 0);
    let mut row: Option<Vec<Vec<String>>> = None;
    let mut used = 1;
    for line in &lines[1..] {
        let line = line.trim_end();
        if !line.starts_with(['+', '|']) {
            break;
        }
        used += 1;
        if grid_border(line) {
            rows.extend(row.take());
            if line.contains('=') {
                header = rows.len();
            }
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let cells = row.get_or_insert_with(|| vec![Vec::new(); columns]);
        let mut column = 0;
        while column < columns {
            // A cell spans the columns up to the next bound that a bar or a corner marks in this line.
            let end = (column + 1..=columns)
                .find(|&next| chars.get(bounds[next]).is_none_or(|c| matches!(c, '|' | '+')))
                .unwrap_or(columns);
            let start = (bounds[column] + 1).min(chars.len());
            let text: String = chars[start..bounds[end].min(chars.len())].iter().collect();
            let text = text.trim();
            if !text.is_empty() && !text.chars().all(|c| matches!(c, '-' | '=')) {
                cells[column].push(text.to_string());
            }
            column = end;
        }
    }
    rows.extend(row);
    if rows.is_empty() {
        return None;
    }
    Some((headed(rows, header), used))
}

/// Reads a simple table.
///
/// The table ends at a border that a blank line or the end of the text follows.
/// A border between the first border and the last ends the header.
/// A row whose first column is blank goes on with the row before.
fn simple(lines: &[&str], columns: &[usize]) -> Option<(Rows, usize)> {
    let last = (1..lines.len()).find(|&at| {
        simple_columns(lines[at], '=').is_some() && lines.get(at + 1).is_none_or(|line| blank(line))
    })?;
    let (mut rows, mut header) = (Rows::new(), 0);
    for line in &lines[1..last] {
        if blank(line) || simple_columns(line, '-').is_some() {
            continue;
        }
        if simple_columns(line, '=').is_some() {
            header = rows.len();
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let texts: Vec<String> = (0..columns.len())
            .map(|at| {
                let start = columns[at].min(chars.len());
                let end = columns.get(at + 1).map_or(chars.len(), |&end| end.min(chars.len()));
                chars[start..end].iter().collect::<String>().trim().to_string()
            })
            .collect();
        let goes_on = texts[0].is_empty() && !rows.is_empty();
        if !goes_on {
            rows.push(vec![Vec::new(); columns.len()]);
        }
        let row = rows.last_mut()?;
        for (cell, text) in row.iter_mut().zip(texts) {
            if !text.is_empty() {
                cell.push(text);
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    Some((headed(rows, header), last + 1))
}

/// Joins the first `header` rows of `rows` into one header row, and keeps `rows` as they are for a header of one row or none.
fn headed(mut rows: Rows, header: usize) -> Rows {
    if header > 1 {
        let joined = (0..rows[0].len())
            .map(|column| rows[..header].iter().flat_map(|row| row[column].clone()).collect())
            .collect();
        rows.splice(..header, [joined]);
    }
    rows
}
