//! What an output draws in place of its text.
//!
//! A table is read from Jupyter's table schema, `application/vnd.dataresource+json`, which the kernel gives for a pandas
//! data frame. A notebook that Jupyter saved has only the HTML of a data frame, which is read where it is the plain
//! table that pandas writes.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde_json::Value;
use ui::table::Cell;

use super::saved::joined;
use crate::filetype::Kind;
use crate::views::output::{OutputImage, OutputMath, OutputMedia, OutputTable, Rich};

/// The MIME type of Jupyter's table schema.
const TABLE_SCHEMA: &str = "application/vnd.dataresource+json";
/// The most places after the point that a column of decimals is written with.
const PRECISION: usize = 6;

impl Rich {
    /// Returns what the rich output `output` draws.
    ///
    /// Returns none where the output has none of these, or where the math cannot be read, so that the text shows.
    pub(crate) fn from_output(output: &Arc<Value>, at: usize) -> Option<Rich> {
        if let Some(image) = OutputImage::from_output(output, at) {
            return Some(Rich::Image(image));
        }
        if let Some(table) = OutputTable::from_output(output, at) {
            return Some(Rich::Table(Arc::new(table)));
        }
        if let Some(media) = OutputMedia::from_output(output, at) {
            return Some(Rich::Media(media));
        }
        let data = &output["data"];
        let math = (Kind::Tex.filetype().output_math?)(&joined(data.get("text/latex")?))?;
        let plain = joined(&data["text/plain"]).into();
        Some(Rich::Math(OutputMath { at, math: math.into(), plain }))
    }
}

/// The kinds of image that a cell's output may have, in the order that one is chosen where it has several.
const IMAGE_KINDS: [&str; 6] =
    ["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp", "image/svg+xml"];

/// The most bytes of an image's base64 that are decoded to read its size.
const HEAD_BASE64: usize = 64 << 10;

impl OutputImage {
    /// Extracts the image of the rich output `output`.
    pub(crate) fn from_output(output: &Arc<Value>, at: usize) -> Option<OutputImage> {
        let data = &output["data"];
        let (kind, value) = IMAGE_KINDS.iter().find_map(|kind| Some((*kind, data.get(*kind)?)))?;
        let hash = match value {
            Value::String(text) => egui::util::hash((kind, text.as_str())),
            _ => egui::util::hash((kind, joined(value))),
        };
        let width =
            output["metadata"][kind]["width"].as_f64().filter(|w| *w > 0.0).map(|w| w as f32);
        let pixels = (kind != "image/svg+xml").then(|| head_size(value)).flatten();
        let output = Arc::clone(output);
        let source = Arc::new(move || source(&output["data"][kind], kind));
        Some(OutputImage { at, width, pixels, hash, source })
    }
}

impl OutputMedia {
    /// Extracts the first clip of the HTML of the rich output `output`.
    ///
    /// IPython's `Audio` and `Video` and matplotlib's animations write such HTML.
    pub(crate) fn from_output(output: &Arc<Value>, at: usize) -> Option<OutputMedia> {
        let html = joined(output["data"].get("text/html")?);
        if !html.contains("<audio") && !html.contains("<video") {
            return None;
        }
        let (media, address) = ui::code::first_media(&html)?;
        let hash = egui::util::hash(&html);
        let embedded = address.starts_with("data:");
        let about = embedded.then(|| crate::media::clips::about_data(&address)).flatten();
        let output = Arc::clone(output);
        let source = Arc::new(move || {
            let html = joined(output["data"].get("text/html")?);
            ui::code::first_media(&html).map(|(_, address)| address)
        });
        let link = (!embedded).then_some(address);
        Some(OutputMedia { at, media, link, about: about.map(Into::into), hash, source })
    }
}

/// Encodes the image `value` of the MIME type `kind` as a `data:` address.
///
/// Nbformat keeps the base64 of a raster image but the text of an SVG.
fn source(value: &Value, kind: &str) -> String {
    use base64::Engine as _;
    let joined = joined(value);
    let encoded = match kind {
        "image/svg+xml" => base64::engine::general_purpose::STANDARD.encode(joined),
        _ => joined.chars().filter(|c| !c.is_whitespace()).collect(),
    };
    format!("data:{kind};base64,{encoded}")
}

/// Reads the size in pixels of the raster image whose base64 is `value` from the head of its bytes.
fn head_size(value: &Value) -> Option<egui::Vec2> {
    use base64::Engine as _;
    let lines: Vec<&str> = match value {
        Value::String(text) => vec![text],
        Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
        _ => return None,
    };
    let chars = lines.iter().flat_map(|line| line.chars()).filter(|c| !c.is_whitespace());
    let head: String = chars.take(HEAD_BASE64).collect();
    let whole = head.get(..head.len() / 4 * 4)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(whole).ok()?;
    let (width, height) = dissect::magic::size(&bytes)?;
    Some(egui::vec2(width as f32, height as f32))
}

/// The parts of a table as they are read.
struct Read {
    heads: Vec<Vec<String>>,
    labels: Option<Vec<String>>,
    rows: Vec<Vec<Cell<'static>>>,
    whole: Option<String>,
}

impl OutputTable {
    /// Extracts the table of the rich output `output`.
    pub(crate) fn from_output(output: &Value, at: usize) -> Option<OutputTable> {
        let data = &output["data"];
        let read = match data.get(TABLE_SCHEMA) {
            Some(resource) => schema(resource, &output["metadata"][TABLE_SCHEMA]),
            None => html(&joined(data.get("text/html")?)),
        }?;
        let mut hasher = std::hash::DefaultHasher::new();
        (&read.heads, &read.labels, &read.whole).hash(&mut hasher);
        for cell in read.rows.iter().flatten() {
            match cell {
                Cell::Label(text) => (0, text).hash(&mut hasher),
                Cell::Figure(text) => (1, text).hash(&mut hasher),
                Cell::Empty => 2.hash(&mut hasher),
                Cell::Constant(text) => (3, text).hash(&mut hasher),
            }
        }
        let Read { heads, labels, rows, whole } = read;
        Some(OutputTable { at, heads, labels, rows, whole, hash: hasher.finish() })
    }
}

/// Reads a table from the table schema `resource`.
///
/// Its `metadata` from the kernel gives the size of the whole frame and where rows are left out. The fields of its
/// primary key name the rows, and the others are its columns.
fn schema(resource: &Value, metadata: &Value) -> Option<Read> {
    let fields = resource["schema"]["fields"].as_array()?;
    let keys: Vec<&str> = (resource["schema"]["primaryKey"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    let columns: Vec<(&str, &str)> = (fields.iter())
        .filter_map(|field| Some((field["name"].as_str()?, field["type"].as_str().unwrap_or(""))))
        .filter(|(name, _)| !keys.contains(name))
        .collect();
    let records = resource["data"].as_array()?;
    let mut rows: Vec<Vec<Cell<'static>>> = vec![Vec::with_capacity(columns.len()); records.len()];
    for &(name, kind) in &columns {
        let values: Vec<&Value> = records.iter().map(|record| &record[name]).collect();
        for (row, cell) in rows.iter_mut().zip(cells(&values, kind)) {
            row.push(cell);
        }
    }
    let mut labels = (!keys.is_empty()).then(|| {
        let name = |record: &Value| {
            let parts = keys.iter().map(|key| text(&record[*key]).unwrap_or_default());
            parts.collect::<Vec<_>>().join(", ")
        };
        records.iter().map(name).collect::<Vec<_>>()
    });
    let count = |key: &str| metadata[key].as_u64().map(|n| n as usize);
    if let Some(gap) = count("gap").filter(|&gap| gap <= rows.len()) {
        rows.insert(gap, vec![Cell::Empty; columns.len()]);
        match &mut labels {
            Some(labels) => labels.insert(gap, "⋮".to_string()),
            None => labels = count("rows").map(|all| numbered(rows.len(), gap, all)),
        }
    }
    let whole = match (count("rows"), count("columns")) {
        (Some(all), Some(width)) if all > records.len() || width > columns.len() => {
            Some(size(all, width))
        }
        _ => None,
    };
    // A frame of grouped columns has flat names in its schema, and their levels in its metadata.
    let levels =
        metadata["column_levels"].as_array().filter(|levels| levels.len() == columns.len());
    let path = |level: &Value| {
        level.as_array().map(|parts| parts.iter().filter_map(text).collect::<Vec<_>>())
    };
    let heads = match levels.map(|levels| levels.iter().map(path).collect::<Option<Vec<_>>>()) {
        Some(Some(paths)) => paths,
        _ => columns.iter().map(|(name, _)| vec![name.to_string()]).collect(),
    };
    Some(Read { heads, labels, rows, whole })
}

/// Formats a column of `values` into cells in the style of pandas.
///
/// Its decimals are written to the same places, and its times without the parts that are zero. A value of a number or
/// a time is a figure, and any other is a label.
fn cells(values: &[&Value], kind: &str) -> Vec<Cell<'static>> {
    let figure = matches!(kind, "integer" | "number" | "datetime" | "duration");
    let places = (values.iter())
        .filter_map(|value| value.as_f64().filter(|_| value.is_f64()))
        .filter(|n| n.is_finite())
        .map(|n| decimals(n).min(PRECISION))
        .max();
    let one = |value: &&Value| match (value, places) {
        (Value::Null, _) => Cell::Empty,
        (Value::Number(n), Some(places)) if n.is_f64() => {
            Cell::Figure(format!("{:.places$}", n.as_f64().unwrap_or(f64::NAN)).into())
        }
        (Value::Number(n), _) => Cell::Figure(n.to_string().into()),
        _ => match (text(value), figure) {
            (Some(text), true) if kind == "datetime" => Cell::Figure(time(&text).into()),
            (Some(text), true) => Cell::Figure(text.into()),
            (Some(text), false) => Cell::Label(text.into()),
            (None, _) => Cell::Empty,
        },
    };
    values.iter().map(one).collect()
}

/// The ISO time `iso`, such as `2024-01-01T09:30:00.000`, in pandas' display, such as `2024-01-01 09:30:00`.
fn time(iso: &str) -> String {
    let iso = iso.strip_suffix(".000").unwrap_or(iso);
    match iso.split_once('T') {
        Some((date, "00:00:00")) => date.to_string(),
        Some((date, clock)) => format!("{date} {clock}"),
        None => iso.to_string(),
    }
}

/// The places after the point in the shortest decimal that is `n`.
fn decimals(n: f64) -> usize {
    let written = format!("{n}");
    written.split_once('.').map_or(0, |(_, after)| after.len())
}

/// Formats a value of a table in Python's notation.
fn text(value: &Value) -> Option<String> {
    Some(match value {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    })
}

/// Describes the size of a whole frame in pandas' words.
fn size(rows: usize, columns: usize) -> String {
    let quantity = crate::window::quantity;
    format!("{} × {}", quantity(rows, "row"), quantity(columns, "column"))
}

/// Reads a table from the HTML of a data frame.
///
/// Its merged cells are spread over the columns and rows that they span. The header rows give a column's path of
/// headings, and the header cells that start each body row name the row. A cell that reads as a number is a figure.
/// The size of the whole frame comes from pandas' paragraph after the table or polars' shape before it.
fn html(html: &str) -> Option<Read> {
    let start = html.find("<table")?;
    let tag = &html[start..start + html[start..].find('>')?];
    if !tag.contains("dataframe") && !tag.contains("id=\"T_") {
        return None;
    }
    let end = start + html[start..].find("</table>")?;
    let (head, body) = html[start..end].split_once("<tbody")?;
    let head = grid(elements(head, "tr").iter().map(|row| row_cells(row)).collect());
    let body = grid(elements(body, "tr").iter().map(|row| row_cells(row)).collect());
    let index = body.first().map_or(0, |row| row.iter().take_while(|cell| cell.header).count());
    // A header row of plain cells is polars' row of types, and one empty past the index is pandas' row of the index's
    // names, neither of which heads a column.
    let heading = |row: &&Vec<Spread>| {
        row.iter().any(|cell| cell.header)
            && row.iter().skip(index).any(|cell| !cell.text.is_empty())
    };
    let levels: Vec<&Vec<Spread>> = head.iter().filter(heading).collect();
    let width = body.iter().map(Vec::len).max().unwrap_or(0).saturating_sub(index);
    let heads: Vec<Vec<String>> = (0..width)
        .map(|c| {
            levels
                .iter()
                .map(|level| level.get(index + c).map_or("", |cell| &cell.text).to_string())
                .collect()
        })
        .collect();
    // The row of `...` or `…` where pandas or polars left rows out is the gap of a table schema, whose gutter shows `⋮`.
    let gap = |row: &Vec<Spread>| row.iter().all(|cell| cell.text == "..." || cell.text == "…");
    let labels = (index > 0).then(|| {
        let label = |row: &Vec<Spread>| match gap(row) {
            true => "⋮".to_string(),
            false => {
                row.iter().take(index).map(|cell| cell.text.as_str()).collect::<Vec<_>>().join(", ")
            }
        };
        body.iter().map(label).collect()
    });
    let rows = (body.iter())
        .map(|row| {
            let skipped = gap(row);
            let cell = |spread: &Spread| match spread.text.as_str() {
                _ if skipped => Cell::Empty,
                "" => Cell::Empty,
                text if numeric(text) => Cell::Figure(text.to_string().into()),
                text => Cell::Label(text.to_string().into()),
            };
            row.iter().skip(index).map(cell).collect()
        })
        .collect();
    let paragraph = elements(&html[end..], "p").into_iter().next();
    let paragraph = paragraph.map(|p| unescape(&strip_tags(&p)).trim().to_string());
    let shape =
        elements(&html[..start], "small").into_iter().next().and_then(|small| polars_shape(&small));
    let gap_at = body.iter().position(gap);
    let labels = match (labels, gap_at, shape) {
        (None, Some(at), Some((all, _))) => Some(numbered(body.len(), at, all)),
        (labels, ..) => labels,
    };
    let shape = shape.filter(|_| gap_at.is_some()).map(|(all, width)| size(all, width));
    let whole = paragraph.filter(|p| !p.is_empty()).or(shape);
    Some(Read { heads, labels, rows, whole })
}

/// A cell of an HTML table at its place in the grid.
#[derive(Debug, Clone)]
struct Spread {
    header: bool,
    text: String,
}

/// The most columns that HTML lets a merged cell span.
const COLSPAN_MOST: usize = 1000;

/// Spreads a table's `rows` into a grid.
fn grid(rows: Vec<Vec<(Spread, usize, usize)>>) -> Vec<Vec<Spread>> {
    // The cells that span down from the rows above, by column, with the rows that they still cover.
    let mut below: Vec<Option<(Spread, usize)>> = Vec::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut placed: Vec<Spread> = Vec::new();
        let take_below = |placed: &mut Vec<Spread>, below: &mut Vec<Option<(Spread, usize)>>| {
            while let Some(Some((cell, left))) = below.get_mut(placed.len()) {
                placed.push(cell.clone());
                *left -= 1;
                if *left == 0 {
                    below[placed.len() - 1] = None;
                }
            }
        };
        for (cell, across, down) in row {
            take_below(&mut placed, &mut below);
            for _ in 0..across.clamp(1, COLSPAN_MOST) {
                if down > 1 {
                    below.resize(below.len().max(placed.len() + 1), None);
                    below[placed.len()] = Some((cell.clone(), down - 1));
                }
                placed.push(cell.clone());
            }
        }
        take_below(&mut placed, &mut below);
        out.push(placed);
    }
    out
}

/// Whether `text` reads as a number, such as `1,234.5`, `12.5%`, `$1,200` or `NaN`.
fn numeric(text: &str) -> bool {
    let bare: String =
        text.chars().filter(|c| !matches!(c, ',' | '%' | '$' | '€' | '£' | '¥' | ' ')).collect();
    !bare.is_empty() && bare.parse::<f64>().is_ok()
}

/// Parses the counts of rows and columns in polars' `shape: (rows, columns)`.
fn polars_shape(small: &str) -> Option<(usize, usize)> {
    let inner = small.trim().strip_prefix("shape: (")?.strip_suffix(')')?;
    let (rows, columns) = inner.split_once(',')?;
    let count = |n: &str| n.trim().replace('_', "").parse::<usize>().ok();
    Some((count(rows)?, count(columns)?))
}

/// Names `row_count` rows of an unindexed frame of `all` rows.
fn numbered(row_count: usize, gap: usize, all: usize) -> Vec<String> {
    let after = row_count.saturating_sub(gap + 1);
    let place = |k: usize| match k {
        k if k < gap => (k + 1).to_string(),
        k if k == gap => "⋮".to_string(),
        k => (all - after + k - gap).to_string(),
    };
    (0..row_count).map(place).collect()
}

/// Collects the insides of the elements `name` of `html` in order, such as the rows of a table's body.
fn elements(html: &str, name: &str) -> Vec<String> {
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    let mut found = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(&open) {
        let after = &rest[at + open.len()..];
        // The name may start a longer one, as `<th` starts `<thead`.
        if !after.starts_with(['>', ' ', '\n', '\t']) {
            rest = after;
            continue;
        }
        let Some(inside) = after.find('>').map(|n| &after[n + 1..]) else { break };
        let end = inside.find(&close).unwrap_or(inside.len());
        found.push(inside[..end].to_string());
        rest = &inside[end..];
    }
    found
}

/// Parses the cells of the table row `row`.
fn row_cells(row: &str) -> Vec<(Spread, usize, usize)> {
    let mut found = Vec::new();
    let mut rest = row;
    loop {
        let th = rest.find("<th");
        let td = rest.find("<td");
        let (at, header) = match (th, td) {
            (Some(th), Some(td)) => (th.min(td), th < td),
            (Some(th), None) => (th, true),
            (None, Some(td)) => (td, false),
            (None, None) => return found,
        };
        let name = if header { "th" } else { "td" };
        let tag = rest[at..].split('>').next().unwrap_or_default();
        let span = |attribute: &str| {
            let value = tag.split(&format!("{attribute}=\"")).nth(1)?.split('"').next()?;
            value.parse::<usize>().ok()
        };
        let inside = elements(&rest[at..], name).into_iter().next().unwrap_or_default();
        let text = unescape(&strip_tags(&inside)).trim().to_string();
        found.push((
            Spread { header, text },
            span("colspan").unwrap_or(1),
            span("rowspan").unwrap_or(1),
        ));
        let close = format!("</{name}>");
        rest = rest[at..].find(&close).map_or("", |end| &rest[at + end + close.len()..]);
    }
}

/// `html` without its tags.
fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

/// `text` with the entities that pandas and polars write replaced by their characters.
fn unescape(text: &str) -> String {
    (text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'"))
        .replace("&nbsp;", " ")
        .replace("&hellip;", "…")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests;
