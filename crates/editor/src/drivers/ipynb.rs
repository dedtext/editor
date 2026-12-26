//! A Jupyter notebook.
//!
//! Reading turns each cell into a `# %%` marker and its lines, and saving turns the text back into the cells of the
//! file on disk. A saved cell keeps the id, metadata and outputs of the cell on disk with its kind and source. Where
//! none has them, the saved cell keeps the id and metadata of the same kind of cell at its place, not the outputs.

use std::hash::BuildHasher;

use lex::notebook::CellKind;
use serde_json::{Map, Value, json};

use crate::filetype::{Codec, Outputs};

/// The codec of a Jupyter notebook.
pub(crate) static CODEC: Codec =
    Codec { extension: "ipynb", decode, encode: notebook, server_text: served };

/// The percent text `text` as a language server is given it.
///
/// A line that starts with `%` or `!` after its indent is not Python, so its chars become spaces. So does the whole
/// body of a cell whose magic is in another language, such as `%%latex`. Every line keeps its length.
fn served(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let blank = |out: &mut String, line: &str| {
        let content = line.trim_end_matches(['\n', '\r']);
        // A char counts as many spaces as its UTF-16 units.
        content.chars().for_each(|c| out.extend(std::iter::repeat_n(' ', c.len_utf16())));
        out.push_str(&line[content.len()..]);
    };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // Whether the lines are the body of a cell in another language, until the next marker.
    let mut foreign = false;
    for (k, line) in lines.iter().enumerate() {
        if lex::notebook::marker(line.trim_end_matches(['\n', '\r'])).is_some() {
            let body: String = lines[k + 1..lines.len().min(k + 3)].concat();
            foreign =
                crate::features::notebook::magic::parse(&body).is_some_and(|magic| magic.foreign());
            out.push_str(line);
            continue;
        }
        match foreign || line.trim_start().starts_with(['%', '!']) {
            true => blank(&mut out, line),
            false => out.push_str(line),
        }
    }
    out
}

/// Reads the percent text of the notebook `json`.
fn decode(json: &str) -> Result<String, String> {
    if json.trim().is_empty() {
        return Ok("# %%\n".to_string());
    }
    let notebook: Value =
        serde_json::from_str(json).map_err(|e| format!("is not a notebook: {e}"))?;
    to_percent(&notebook).map_err(|why| format!("is not a notebook: {why}"))
}

/// Converts the parsed notebook `notebook` to the percent format.
fn to_percent(notebook: &Value) -> Result<String, String> {
    let cells = notebook.get("cells").and_then(Value::as_array).ok_or("it has no cells")?;
    let mut text = String::new();
    for cell in cells {
        if !text.is_empty() {
            text.push('\n');
        }
        let kind = kind(cell);
        text.push_str("# %%");
        let title = cell.pointer("/metadata/title").and_then(Value::as_str).unwrap_or("");
        if !title.trim().is_empty() && !title.contains(['\n', '\r']) {
            text.extend([" ", title.trim()]);
        }
        text.push_str(match kind {
            CellKind::Code => "\n",
            CellKind::Markdown => " [markdown]\n",
            CellKind::Raw => " [raw]\n",
        });
        let source = source(cell);
        if source.is_empty() {
            continue;
        }
        for line in source.strip_suffix('\n').unwrap_or(&source).split('\n') {
            let line = match kind {
                CellKind::Code => line.to_string(),
                _ if line.is_empty() => "#".to_string(),
                _ => format!("# {line}"),
            };
            text.extend([escaped(&line).as_str(), "\n"]);
        }
    }
    Ok(if text.is_empty() { "# %%\n".to_string() } else { text })
}

/// Converts the percent text `text` to a notebook.
///
/// `original` is the notebook on disk, whose metadata the result keeps, or anything else where there is none. Where
/// the editor ran it, `outputs` gives each code cell's count, outputs and metadata, and a cell without them has none.
fn notebook(text: &str, original: &str, outputs: Option<&Outputs>) -> String {
    let mut notebook = match serde_json::from_str(original) {
        Ok(Value::Object(notebook)) => notebook,
        _ => Map::new(),
    };
    let old = match notebook.remove("cells") {
        Some(Value::Array(cells)) => cells,
        _ => Vec::new(),
    };
    notebook.entry("metadata").or_insert_with(|| {
        json!({
            "kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"},
            "language_info": {"name": "python"},
        })
    });
    notebook.entry("nbformat").or_insert(json!(4));
    notebook.entry("nbformat_minor").or_insert(json!(5));
    // Cell ids are required from nbformat 4.5 on, and not allowed before it.
    let ids = notebook["nbformat"].as_u64() > Some(4)
        || notebook["nbformat"].as_u64() == Some(4)
            && notebook["nbformat_minor"].as_u64() >= Some(5);
    let cells = split(text);
    let mut used = vec![false; old.len()];
    let mut matches = vec![None; cells.len()];
    for (k, (cell_kind, text, _)) in cells.iter().enumerate() {
        let same = |j: usize| kind(&old[j]) == *cell_kind && trimmed(&source(&old[j])) == *text;
        if let Some(j) = (0..old.len()).find(|&j| !used[j] && same(j)) {
            (used[j], matches[k]) = (true, Some((j, true)));
        }
    }
    for (k, (cell_kind, ..)) in cells.iter().enumerate() {
        if matches[k].is_none() && old.get(k).is_some_and(|c| !used[k] && kind(c) == *cell_kind) {
            (used[k], matches[k]) = (true, Some((k, false)));
        }
    }
    let random = std::collections::hash_map::RandomState::new();
    let cells =
        cells.into_iter().zip(matches).enumerate().map(|(k, ((cell_kind, text, title), found))| {
            let mut cell = match found.map(|(j, _)| &old[j]) {
                Some(Value::Object(cell)) => cell.clone(),
                _ => Map::new(),
            };
            let current = found.is_some_and(|(_, current)| current);
            let name = match cell_kind {
                CellKind::Code => "code",
                CellKind::Markdown => "markdown",
                CellKind::Raw => "raw",
            };
            cell.insert("cell_type".into(), json!(name));
            if ids && !cell.get("id").is_some_and(Value::is_string) {
                let id = random.hash_one((k, &text)) as u32;
                cell.insert("id".into(), json!(format!("{id:08x}")));
            }
            let metadata = cell.entry("metadata").or_insert_with(|| json!({}));
            if let Some(metadata) = metadata.as_object_mut() {
                match title.is_empty() {
                    true => metadata.remove("title"),
                    false => metadata.insert("title".into(), json!(title)),
                };
            }
            let ran = outputs.map(|outputs| outputs.cells.get(k).cloned().flatten());
            match (cell_kind, ran) {
                (CellKind::Code, Some(Some(Value::Object(mut ran)))) => {
                    for key in ["execution_count", "outputs"] {
                        cell.insert(key.into(), ran.remove(key).unwrap_or(Value::Null));
                    }
                    let metadata = cell.entry("metadata").or_insert_with(|| json!({}));
                    if let (Some(metadata), Some(ded)) =
                        (metadata.as_object_mut(), ran["metadata"].get("ded"))
                    {
                        metadata.insert("ded".into(), ded.clone());
                    }
                }
                (CellKind::Code, Some(_)) => {
                    cell.insert("execution_count".into(), Value::Null);
                    cell.insert("outputs".into(), json!([]));
                    if let Some(metadata) = cell.get_mut("metadata").and_then(Value::as_object_mut)
                    {
                        metadata.remove("ded");
                    }
                }
                (CellKind::Code, None) if !current => {
                    cell.insert("execution_count".into(), Value::Null);
                    cell.insert("outputs".into(), json!([]));
                }
                (CellKind::Code, None) => {
                    cell.entry("execution_count").or_insert(Value::Null);
                    cell.entry("outputs").or_insert_with(|| json!([]));
                }
                _ => {
                    cell.remove("execution_count");
                    cell.remove("outputs");
                }
            }
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            cell.insert("source".into(), json!(lines));
            Value::Object(cell)
        });
    notebook.insert("cells".into(), Value::Array(cells.collect()));
    if let Some(metadata) = notebook.get_mut("metadata").and_then(Value::as_object_mut) {
        match outputs.map(|outputs| outputs.metadata.clone()) {
            Some(Some(ded)) => _ = metadata.insert("ded".into(), ded),
            Some(None) => _ = metadata.remove("ded"),
            None => {}
        }
    }
    let pretty = serde_json::to_string_pretty(&Value::Object(notebook)).unwrap_or_default();
    // Jupyter indents by one space, and a string holds no raw line break, so the spaces that start a line indent it.
    let mut out = String::with_capacity(pretty.len() + 1);
    for line in pretty.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        out.extend([&line[indent / 2..], "\n"]);
    }
    out
}

/// The kind, source and title of each cell of the percent text `text`.
///
/// A source runs from the line after the marker to the next head, without the blank lines that end it.
fn split(text: &str) -> Vec<(CellKind, String, String)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let found = lex::notebook::cells(text);
    if found.is_empty() {
        return vec![(CellKind::Code, trimmed(text), String::new())];
    }
    let mut cells = Vec::new();
    for (k, (marker, _, kind, title)) in found.iter().enumerate() {
        let to = found.get(k + 1).map_or(lines.len(), |(_, head, ..)| head.start);
        let lines = lines[marker.map_or(0, |m| m + 1)..to.max(marker.map_or(0, |m| m + 1))].iter();
        let lines: Vec<String> = lines.map(|line| unescaped(line).to_string()).collect();
        let source = match kind {
            CellKind::Code => lines.join("\n"),
            _ => prose(&lines),
        };
        cells.push((*kind, trimmed(&source), title.clone()));
    }
    cells
}

/// Writes a Markdown or raw cell of `lines` as text, each line commented, or all in one triple-quoted string.
fn prose(lines: &[String]) -> String {
    let body = lines.join("\n");
    let inner = body.trim();
    for quote in ["\"\"\"", "'''"] {
        if let Some(inner) = inner.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return inner.trim_matches('\n').to_string();
        }
    }
    let line = |l: &String| l.strip_prefix("# ").or(l.strip_prefix('#')).unwrap_or(l).to_string();
    lines.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// Escapes the line `line` of a cell with a `# ` where it would otherwise read as a marker.
fn escaped(line: &str) -> String {
    match lex::notebook::marker(line) {
        Some(_) => format!("# {line}"),
        None => line.to_string(),
    }
}

/// Restores the line `line` of a cell as [`escaped`] found it.
fn unescaped(line: &str) -> &str {
    let row = line.strip_suffix('\r').unwrap_or(line);
    match row.strip_prefix("# ").filter(|rest| lex::notebook::marker(rest).is_some()) {
        Some(_) => &line[2..],
        None => line,
    }
}

/// `source` without the blank lines that end it.
fn trimmed(source: &str) -> String {
    let mut lines: Vec<&str> = source.split('\n').collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Reads the kind of the notebook cell `cell`.
fn kind(cell: &Value) -> CellKind {
    match cell.get("cell_type").and_then(Value::as_str) {
        Some("markdown") => CellKind::Markdown,
        Some("raw") => CellKind::Raw,
        _ => CellKind::Code,
    }
}

/// Reads the source of the notebook cell `cell`.
fn source(cell: &Value) -> String {
    match cell.get("source") {
        Some(Value::String(source)) => source.clone(),
        Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::file::decode as read;
    use crate::testing::file;

    const NOTEBOOK: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "a1",
   "metadata": {},
   "source": [
    "# Title\n",
    "\n",
    "Some *prose*."
   ]
  },
  {
   "cell_type": "code",
   "execution_count": 1,
   "id": "b2",
   "metadata": {
    "tags": [
     "setup"
    ]
   },
   "outputs": [
    {
     "name": "stdout",
     "output_type": "stream",
     "text": [
      "1\n"
     ]
    }
   ],
   "source": [
    "x = 1\n",
    "print(x)"
   ]
  },
  {
   "cell_type": "code",
   "execution_count": 2,
   "id": "c3",
   "metadata": {
    "title": "Load"
   },
   "outputs": [
    {
     "data": {
      "text/plain": [
       "2"
      ]
     },
     "execution_count": 2,
     "metadata": {},
     "output_type": "execute_result"
    }
   ],
   "source": "x + 1"
  }
 ],
 "metadata": {
  "kernelspec": {
   "display_name": "Python 3",
   "language": "python",
   "name": "python3"
  }
 },
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

    const PERCENT: &str = "# %% [markdown]\n# # Title\n#\n# Some *prose*.\n\n# %%\nx = 1\nprint(x)\n\n# %% Load\nx + 1\n";

    fn parsed_cells(json: &str) -> Vec<Value> {
        serde_json::from_str::<Value>(json).unwrap()["cells"].as_array().unwrap().clone()
    }

    #[test]
    fn a_notebook_reads_as_the_percent_format_with_a_marker_for_each_cell() {
        assert_eq!(decode(NOTEBOOK).unwrap(), PERCENT);
    }

    #[test]
    fn a_notebook_saved_without_an_edit_is_written_as_jupyter_wrote_it() {
        let text = NOTEBOOK.replace("\"source\": \"x + 1\"", "\"source\": [\n    \"x + 1\"\n   ]");
        assert_eq!(notebook(PERCENT, NOTEBOOK, None), text);
    }

    #[test]
    fn an_edited_cell_loses_its_outputs_and_keeps_its_id_while_the_others_keep_theirs() {
        let edited = PERCENT.replace("x + 1", "x + 2");
        let cells = parsed_cells(&notebook(&edited, NOTEBOOK, None));
        assert_eq!(cells[1]["outputs"][0]["text"][0], "1\n");
        assert_eq!(cells[1]["metadata"]["tags"][0], "setup");
        assert_eq!(cells[2]["id"], "c3");
        assert_eq!(cells[2]["source"], json!(["x + 2"]));
        assert_eq!(
            (&cells[2]["outputs"], &cells[2]["execution_count"]),
            (&json!([]), &Value::Null)
        );
    }

    #[test]
    fn a_moved_cell_keeps_its_outputs_and_a_new_cell_gets_an_id_of_its_own() {
        let moved = "# %% Load\nx + 1\n\n# %%\nx = 1\nprint(x)\n\n# %%\nnew = 3\n";
        let cells = parsed_cells(&notebook(moved, NOTEBOOK, None));
        let ids: Vec<_> = cells.iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(&ids[..2], ["c3", "b2"]);
        assert_eq!(ids[2].len(), 8);
        assert_eq!(cells[0]["outputs"][0]["data"]["text/plain"][0], "2");
        assert_eq!(cells[2]["metadata"], json!({}));
    }

    #[test]
    fn outputs_without_metadata_clear_the_cells_that_have_none_and_the_notebooks_own() {
        let mut original: Value = serde_json::from_str(NOTEBOOK).unwrap();
        original["metadata"]["ded"] = json!({"last_run": 1.0});
        original["cells"][1]["metadata"]["ded"] = json!({"ran": "1"});
        let ran = json!({"execution_count": 7, "outputs": [], "metadata": {"ded": {"ran": "2"}}});
        let outputs = Outputs { cells: vec![None, None, Some(ran)], metadata: None };
        let saved = notebook(PERCENT, &original.to_string(), Some(&outputs));
        let saved: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved["metadata"].get("ded"), None);
        assert_eq!(saved["cells"][1]["execution_count"], Value::Null);
        assert_eq!(saved["cells"][1]["outputs"], json!([]));
        assert_eq!(saved["cells"][1]["metadata"], json!({"tags": ["setup"]}));
        assert_eq!(saved["cells"][2]["execution_count"], 7);
        assert_eq!(saved["cells"][2]["metadata"]["ded"], json!({"ran": "2"}));
    }

    #[test]
    fn a_line_that_reads_as_a_marker_stays_in_its_cell_through_a_save() {
        let json = r#"{"cells": [
        {"cell_type": "code", "metadata": {}, "outputs": [], "source": "a = 1\n# %% not a cell\nb = 2"},
        {"cell_type": "markdown", "metadata": {}, "source": "%% also not\ntext"}
    ], "metadata": {}, "nbformat": 4, "nbformat_minor": 4}"#;
        let text = decode(json).unwrap();
        assert_eq!(lex::notebook::cells(&text).len(), 2);
        let cells = parsed_cells(&notebook(&text, json, None));
        assert_eq!(cells[0]["source"], json!(["a = 1\n", "# %% not a cell\n", "b = 2"]));
        assert_eq!(cells[1]["source"], json!(["%% also not\n", "text"]));
        assert!(cells[0].get("id").is_none(), "nbformat 4.4 does not allow ids");
    }

    #[test]
    fn an_empty_file_opens_as_one_code_cell_and_saves_as_a_notebook() {
        assert_eq!(decode("").unwrap(), "# %%\n");
        let saved: Value = serde_json::from_str(&notebook("# %%\nprint(1)\n", "", None)).unwrap();
        assert_eq!((&saved["nbformat"], &saved["nbformat_minor"]), (&json!(4), &json!(5)));
        assert_eq!(saved["metadata"]["kernelspec"]["name"], "python3");
        assert_eq!(saved["cells"][0]["source"], json!(["print(1)"]));
    }

    #[test]
    fn a_file_that_is_not_a_notebook_fails_to_read_with_why() {
        assert!(decode("{\"cells\": 1}").unwrap_err().contains("no cells"));
        assert!(decode("not json").is_err());
    }

    #[test]
    fn a_magic_or_shell_line_is_served_as_spaces_of_its_length_and_other_lines_as_they_are() {
        let text = "# %%\n%matplotlib inline\n  !pip install x\r\nimport numpy as np\n%%time 😀";
        let blank = |n| " ".repeat(n);
        let expected =
            format!("# %%\n{}\n{}\r\nimport numpy as np\n{}", blank(18), blank(16), blank(9));
        assert_eq!(super::served(text), expected);
    }

    #[test]
    fn a_notebook_read_with_a_byte_order_mark_keeps_its_wide_characters_and_its_outputs() {
        let source = "é".repeat(20_000);
        let notebook = json!({"cells": [{"cell_type": "code", "execution_count": 1, "metadata": {},
        "source": [source], "outputs": [{"output_type": "stream", "name": "stdout", "text": "1\n"}]}],
        "metadata": {}, "nbformat": 4, "nbformat_minor": 5});
        let bytes =
            [crate::document::BOM.to_string().into_bytes(), notebook.to_string().into_bytes()];
        let file = file("wide.ipynb", &bytes.concat());
        assert_eq!(read(&file, "wide.ipynb").unwrap().0, format!("# %%\n{source}\n"));
        assert_eq!(crate::features::notebook::saved::read_file(&file, true).records[0].count, 1);
    }

    #[test]
    fn a_blank_notebook_is_one_empty_cell_and_one_that_is_not_utf8_is_not_text() {
        let blank = file("blank.ipynb", b" \n\t\n");
        let (text, bom) = read(&blank, "blank.ipynb").unwrap();
        assert_eq!((text.as_str(), bom), ("# %%\n", false));
        let mut bytes = br#"{"cells": [{"cell_type": "code", "source": ""#.to_vec();
        bytes.extend([b'a'; 10_000]);
        bytes.extend(b"\xff\"}]}");
        let binary = file("binary.ipynb", &bytes);
        let why = read(&binary, "binary.ipynb").unwrap_err();
        assert!(why.ends_with(crate::document::doc::NOT_TEXT), "{why}");
        let broken = file("broken.ipynb", b"{\"cells\": [");
        assert!(
            read(&broken, "broken.ipynb")
                .unwrap_err()
                .starts_with("`broken.ipynb` is not a notebook: ")
        );
    }

    #[test]
    fn a_cell_in_another_language_is_served_as_spaces_and_python_magic_keeps_its_code() {
        let text = "# %%\n%%latex\n\\frac{1}{2}\n\n# %%\n%%time\nx = 1\n# %%\n%%sql\nselect 1\n# %%\ny = 2\n";
        let served = super::served(text);
        let expected = "# %%\n       \n           \n\n# %%\n      \nx = 1\n# %%\n     \n        \n# %%\ny = 2\n";
        assert_eq!(served, expected);
        assert_eq!(served.len(), text.len());
    }
}
