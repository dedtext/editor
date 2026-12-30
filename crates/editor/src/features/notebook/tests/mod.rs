use std::env::consts::EXE_SUFFIX;
use std::time::{Duration, Instant};

use egui::Modifiers;
use serde_json::json;
use ui::RunState;
use ui::code::Edits;
use ui::testing::{Screen, Screenshot, press, wheel};

use super::cells::*;
use super::*;
use crate::document::{Doc, Text, TextView};
use crate::features::notebook::cells::PREVIEW as CELLS;
use crate::features::notebook::session::Session;
use crate::system::Limits;
use crate::system::work;
use crate::testing::{
    cell_text, click_on, completing, doc_text, dot_and_pick, draw_until, folder, frames,
    image_sizes, keyed, logged, opened, opened_in, picked, retype, selection, sent, until, window,
};

mod images;
#[cfg(unix)]
mod python;
mod variables;

/// Measures the chars of `cell` that its block shows.
fn copied(text: &Rope, cell: &Cell, caret: Option<usize>) -> Range<usize> {
    let body: Vec<char> = chars(text, cell.body.clone()).chars().collect();
    let at = caret.filter(|at| cell.body.contains(at)).map(|at| at - cell.body.start);
    let first = body.iter().position(|c| *c == '\n').filter(|_| !cell.head.is_empty());
    let blank = first.filter(|&n| body[..n].iter().all(|c| c.is_whitespace()));
    let start = blank.filter(|&n| at.is_none_or(|at| at > n + 1)).map_or(0, |n| n + 1);
    let mut end = body.len();
    while end > at.unwrap_or(0).max(start) && body[end - 1].is_whitespace() {
        end -= 1;
    }
    let breaks = (end..body.len()).filter(|&i| body[i] == '\n');
    end = breaks.rev().nth(HIDDEN_BLANK_LINES + 1).map_or(end, |n| n + 1);
    cell.body.start + start..cell.body.start + end
}

#[test]
fn the_chars_that_a_block_shows_are_those_that_a_copy_of_its_body_gave() {
    let texts = [
        "# %% A\nx = 1\n\n\n\n\n# %% B\n  \ny = 2\n# %% C\n\n\n",
        "x = 0\n# %%\n\n\n\n\n\n# %% [markdown]\n# é 😀 notes\n\n\n# %% D\nz = 3",
        "# %% Only\n",
        "# %% Blank first\n   \n\n\nprint(1)\n\n\n\n\n",
    ];
    for text in texts {
        let rope = Rope::from(text);
        for cell in cells(&rope) {
            let carets = std::iter::once(None).chain((0..=rope.len_chars()).map(Some));
            for caret in carets {
                assert_eq!(
                    editable(&rope, &cell, caret),
                    copied(&rope, &cell, caret),
                    "{text:?} {caret:?}"
                );
            }
        }
    }
}

// Typing the quotes that open a docstring merged every later cell into the one being typed in.
#[test]
fn typing_a_docstring_in_a_cell_keeps_the_cells_after_it() {
    let text =
        "# %% A\nx = 1\n# %% B\ny = 2\n# %% [markdown]\n# notes\n# %% C\nz = \"\"\"doc\"\"\"\n";
    let mut doc = crate::document::Doc::new("a.py", Rope::from(text), Default::default());
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let titles =
        |cells: &[Cell]| cells.iter().map(|c| (c.kind, c.title.clone())).collect::<Vec<_>>();
    let before = titles(doc.cells());
    let at = text.find("x = 1").unwrap();
    doc.splice(at..at, "\"\"\"");
    assert_eq!(titles(doc.cells()), before);
    assert_eq!(before.len(), 4);
}

/// Applies the splices `edits` to `text` in order.
fn applied(text: &str, edits: &Edits) -> String {
    let mut text = text.to_string();
    edits.iter().for_each(|(range, put)| text.replace_range(range.clone(), put));
    text
}

#[test]
fn merging_a_cell_drops_its_marker_and_the_blank_lines_around_it() {
    let text = "# %% A\nx = 1\n\n\n# %% B\n\ny = 2\n\n# %% C\nz = 3\n";
    let rope = Rope::from(text);
    let (edits, at) = joined(&rope, &cells(&rope), 1);
    assert_eq!(applied(text, &edits), "# %% A\nx = 1\ny = 2\n\n# %% C\nz = 3\n");
    assert_eq!(at, text.find("\n\n\n").unwrap() + 1);
    let lead = "x = 0\n# %% B\ny = 2\n";
    let rope = Rope::from(lead);
    assert_eq!(applied(lead, &joined(&rope, &cells(&rope), 1).0), "x = 0\ny = 2\n");
}

#[test]
fn a_cell_turned_into_markdown_comments_its_lines_and_turned_back_uncomments_them() {
    let text = "# %% Setup tags=[\"a\"]\nx = 1\n\ny = 2\n\n# %% B\n";
    let rope = Rope::from(text);
    let (edits, _) = rekinded(&rope, &cells(&rope)[0], CellKind::Markdown, None);
    let markdown = applied(text, &edits);
    assert_eq!(markdown, "# %% Setup [markdown] tags=[\"a\"]\n# x = 1\n#\n# y = 2\n\n# %% B\n");
    let rope = Rope::from(markdown.as_str());
    let (edits, at) = rekinded(&rope, &cells(&rope)[0], CellKind::Code, None);
    assert_eq!(applied(&markdown, &edits), text);
    assert_eq!(at.0, text.find("x = 1").unwrap());
}

#[test]
fn a_docstring_turned_into_code_keeps_its_quotes() {
    let text = "# %% [markdown]\n\"\"\"Notes\"\"\"\n";
    let rope = Rope::from(text);
    let (edits, _) = rekinded(&rope, &cells(&rope)[0], CellKind::Code, None);
    assert_eq!(applied(text, &edits), "# %%\n\"\"\"Notes\"\"\"\n");
}

/// The file's text after typing each of `edits` in turn in the view of `file`, and the view after them.
fn typed_in(file: &str, edits: &[(Range<usize>, &str)]) -> (String, String) {
    let mut lines = MarkdownLines::new(file);
    let mut text = file.to_string();
    for (bytes, put) in edits {
        let typed = lines.edits(&vec![(bytes.clone(), put.to_string())]);
        text = applied(&text, &typed);
    }
    assert_eq!(text, String::from(&lines.file));
    (text, String::from(&lines.view))
}

#[test]
fn a_markdown_cell_is_typed_in_without_the_marks_that_comment_its_lines() {
    let lines = MarkdownLines::new("# One\n#\n# Two");
    assert_eq!(String::from(&lines.view), "One\n\nTwo");
    assert_eq!((lines.to_file(5), lines.to_view(10), lines.to_view(7)), (10, 5, 4));
    let enter = typed_in("# One\n#\n# Two", &[(3..3, "\n"), (4..4, "x")]);
    assert_eq!(enter, ("# One\n# x\n#\n# Two".to_string(), "One\nx\n\nTwo".to_string()));
    let joined = typed_in("# One\n#\n# Two", &[(3..4, ""), (3..4, "")]);
    assert_eq!(joined, ("# OneTwo".to_string(), "OneTwo".to_string()));
}

#[test]
fn a_line_of_a_markdown_cell_that_gains_text_gains_a_whole_mark() {
    let (file, view) = typed_in("# One\n\n#\n", &[(4..4, "a"), (6..6, "b")]);
    assert_eq!((file.as_str(), view.as_str()), ("# One\n# a\n# b\n", "One\na\nb\n"));
}

#[test]
fn turning_a_code_cell_into_markdown_shows_the_same_text() {
    let text = "# %%\n# Squares\n\nThe first few squares.\n";
    let rope = Rope::from(text);
    let (edits, _) = rekinded(&rope, &cells(&rope)[0], CellKind::Markdown, None);
    let rope = Rope::from(applied(text, &edits));
    let cell = &cells(&rope)[0];
    let view = MarkdownLines::new(&chars(&rope, editable(&rope, cell, None))).view;
    assert_eq!(String::from(&view), "# Squares\n\nThe first few squares.");
}

#[test]
fn a_run_shows_its_time_after_its_first_second_in_seconds_then_minutes() {
    let label = |secs: f64| running_label(std::time::Duration::from_secs_f64(secs));
    assert_eq!(label(0.9), None);
    assert_eq!(label(1.2).as_deref(), Some("1s"));
    assert_eq!(label(59.9).as_deref(), Some("59s"));
    assert_eq!(label(65.0).as_deref(), Some("1m 05s"));
    assert_eq!(label(3725.0).as_deref(), Some("62m 05s"));
}

#[test]
fn a_cell_moved_past_a_folded_section_passes_the_whole_of_it() {
    let text = "# %% A\nx = 1\n# %% B\ny = 2\n# %%\nz = 3\n# %% C\nw = 4";
    let rope = Rope::from(text);
    let cells = cells(&rope);
    let caret = text.find("x = 1").unwrap();
    // A past the folded section B, which runs through the untitled cell after it.
    let (edits, at, starts) = relocated(&rope, &cells, 0..1, 3, (caret, caret)).unwrap();
    let down = "# %% B\ny = 2\n# %%\nz = 3\n# %% A\nx = 1\n# %% C\nw = 4";
    assert_eq!(applied(text, &edits), down);
    assert_eq!((at.0, starts), (down.find("x = 1").unwrap(), vec![down.find("# %% A").unwrap()]));
}

#[test]
fn a_folded_heading_moves_with_its_section() {
    let text = "# %% A\nx = 1\n# %% B\ny = 2\n# %%\nz = 3\n# %% C\nw = 4";
    let rope = Rope::from(text);
    let cells = cells(&rope);
    // The folded section B above A, and C, the last, above it without a line end of its own.
    let (edits, _, starts) = relocated(&rope, &cells, 1..3, 0, (0, 0)).unwrap();
    assert_eq!(applied(text, &edits), "# %% B\ny = 2\n# %%\nz = 3\n# %% A\nx = 1\n# %% C\nw = 4");
    assert_eq!(starts, [0, "# %% B\ny = 2\n".len()]);
    let (edits, ..) = relocated(&rope, &cells, 3..4, 1, (0, 0)).unwrap();
    assert_eq!(applied(text, &edits), "# %% A\nx = 1\n# %% C\nw = 4\n# %% B\ny = 2\n# %%\nz = 3\n");
    // The section B to the end, past a last cell without a line end.
    let (edits, ..) = relocated(&rope, &cells, 1..3, 4, (0, 0)).unwrap();
    assert_eq!(applied(text, &edits), "# %% A\nx = 1\n# %% C\nw = 4\n# %% B\ny = 2\n# %%\nz = 3\n");
}

#[test]
fn the_caret_enters_the_cell_below_at_its_start_and_the_cell_above_at_its_end() {
    let text = "# %% A\nx = 1\n\n# %% B\ny = 2\n";
    let rope = Rope::from(text);
    let cells = cells(&rope);
    assert_eq!(neighbor(&rope, &cells, 0, true), Some((1, text.find("y = 2").unwrap())));
    assert_eq!(neighbor(&rope, &cells, 1, false), Some((0, text.find("x = 1").unwrap() + 5)));
    assert_eq!(neighbor(&rope, &cells, 0, false), None);
    assert_eq!(neighbor(&rope, &cells, 1, true), None);
}

#[test]
fn a_deleted_cells_line_goes_before_the_first_code_cell_that_starts_at_or_past_its_line() {
    let text = "# %% A\nx = 1\n# %% [markdown]\n# notes\n# %% B\ny = 2\n";
    let rope = Rope::from(text);
    let cells = cells(&rope);
    assert_eq!(ghost_place(&rope, &cells, 0), 0);
    assert_eq!(ghost_place(&rope, &cells, 2), 2);
    assert_eq!(ghost_place(&rope, &cells, 5), 2);
    assert_eq!(ghost_place(&rope, &cells, 6), cells.len());
}

#[test]
fn a_block_keeps_only_the_ranges_inside_it_moved_to_start_where_it_starts() {
    let ranges = [0..2, 4..6, 5..9, 9..10];
    assert_eq!(local(&ranges, &(4..9)), [0..2, 1..5]);
    assert!(local(&ranges, &(10..12)).is_empty());
}

#[test]
fn a_restored_cell_puts_back_its_marker_and_code_before_the_cell_or_at_the_end() {
    let text = "# %% A\nx = 1\n";
    let rope = Rope::from(text);
    let cells = cells(&rope);
    let (edits, at) = restored(&rope, &cells, 0, ("", "y = 2\n\n"));
    assert_eq!(applied(text, &edits), "# %%\ny = 2\n\n# %% A\nx = 1\n");
    assert_eq!(at, "# %%\n".len());
    let (edits, at) = restored(&rope, &cells, 1, ("# %% Load", "y = 2"));
    assert_eq!(applied(text, &edits), "# %% A\nx = 1\n\n# %% Load\ny = 2\n");
    assert_eq!(at, "# %% A\nx = 1\n\n# %% Load\n".len());
}

#[test]
fn only_a_cell_with_a_marker_moves_and_never_above_the_lines_before_the_first_marker() {
    let rope = Rope::from("import math\n# %% A\nx = 1\n# %% B\ny = 2\n");
    let cells = cells(&rope);
    assert_eq!(moves(&cells, 0), (false, false, false));
    assert_eq!(moves(&cells, 1), (true, false, true));
    assert_eq!(moves(&cells, 2), (true, true, false));
}

#[test]
fn nothing_moves_above_the_lines_before_the_first_marker() {
    let text = "import math\n# %% A\nx = 1\n";
    let rope = Rope::from(text);
    assert!(relocated(&rope, &cells(&rope), 1..2, 0, (0, 0)).is_none());
}

#[test]
fn a_saved_output_of_html_without_an_image_shows_its_text_and_keeps_its_html() {
    let output = serde_json::json!({
        "output_type": "execute_result", "execution_count": 1, "metadata": {},
        "data": {"text/html": "<table></table>", "text/plain": ["   a\n", "0  1"]},
    });
    let cell = saved_cell("df", std::slice::from_ref(&output));
    let parts = saved::read_notebook(&ipynb(json!([cell]))).records[0].parts.clone();
    let execution = session::Execution::restored((1, 0, 0), (RunState::Passed, None), parts);
    assert_eq!(execution.output.text, "   a\n0  1");
    assert!(execution.output.rich.is_empty());
    assert_eq!(
        saved::record(&execution, "df", Path::new("/")).json()["outputs"],
        serde_json::json!([output])
    );
}

#[test]
fn picking_a_language_writes_its_magic_first_and_python_or_markdown_takes_it_out() {
    let picked = |text: &str, kind: CellKind, language: Option<&str>| {
        let rope = Rope::from(text);
        let (edits, at) = rekinded(&rope, &cells(&rope)[0], kind, language);
        let after = applied(text, &edits);
        let caret = after.chars().take(at.0).collect::<String>();
        (after, caret)
    };
    let (latex, caret) = picked("# %%\nx^2\n", CellKind::Code, Some("latex"));
    assert_eq!((latex.as_str(), caret.as_str()), ("# %%\n%%latex\nx^2\n", "# %%\n%%latex\n"));
    assert_eq!(picked(&latex, CellKind::Code, Some("bash")).0, "# %%\n%%bash\nx^2\n");
    assert_eq!(picked(&latex, CellKind::Code, None).0, "# %%\nx^2\n");
    assert_eq!(picked(&latex, CellKind::Markdown, None).0, "# %% [markdown]\n# x^2\n");
    assert_eq!(
        picked("# %% [markdown]\n# a\n", CellKind::Code, Some("html")).0,
        "# %%\n%%html\na\n"
    );
    assert_eq!(
        picked("# %%\n%%time\nx = 1\n", CellKind::Code, Some("bash")).0,
        "# %%\n%%bash\n%%time\nx = 1\n"
    );
}

#[test]
fn a_cells_block_leaves_out_a_bare_magic_that_the_picker_names_and_shows_one_with_arguments() {
    let text = "# %%\n%%latex\nx^2\n# %%\n%%bash --out result\necho\n# %%\n%%time\ny = 1\n";
    let rope = Rope::from(text);
    let blocks: Vec<String> =
        cells(&rope).iter().map(|cell| chars(&rope, editable(&rope, cell, None))).collect();
    assert_eq!(blocks, ["x^2", "%%bash --out result\necho", "%%time\ny = 1"]);
}

#[test]
fn a_cell_that_closes_or_moves_the_output_of_the_kernel_leaves_the_next_cells_output_whole() {
    let text = "# %%\nimport os\nos.close(1)\n\n# %%\nprint('after a close')\n\n# %%\nos.dup2(os.open(os.devnull, os.O_WRONLY), 1)\n\n# %%\nprint('after a move')\n";
    let (_, notebook, doc) = ran_all("recapture", text);
    let overlay = notebook.overlay(&doc, doc.cells()).unwrap();
    let states: Vec<_> = overlay.marks.iter().map(|m| m.as_ref().map(|m| m.state)).collect();
    assert!(states.iter().all(|state| *state == Some(RunState::Passed)), "{states:?}");
    let printed = printed(&notebook, &doc);
    assert!(
        printed.contains(&(1, "after a close".into()))
            && printed.contains(&(3, "after a move".into())),
        "{printed:?}"
    );
}

#[test]
fn a_notebook_run_attributes_output_and_its_failure_to_cells() {
    let text = "# %%\nx = 1\nprint('first', x)\n\n# %% Second\nprint('second')\nraise ValueError('boom')\n";
    let (_, notebook, doc) = ran_all("notebook", text);
    assert_eq!(doc.cells().len(), 2);
    let overlay = notebook.overlay(&doc, doc.cells()).unwrap();
    assert_eq!(overlay.marks[1].as_ref().unwrap().state, RunState::Failed);
    let output = overlay.printed[1].as_ref().unwrap();
    let (head, tail) = output.text.split_once("  File ").unwrap();
    assert_eq!(head, "second\nTraceback (most recent call last):\n");
    assert!(tail.ends_with("n.py\", line 7, in <module>\n    raise ValueError('boom')"), "{tail}");
    let found = notebook.diagnostics(&doc).into_iter().map(|f| (f.start, f.end, ()));
    let regions = doc.regions(doc.version(), found, false);
    assert_eq!(regions.len(), 1);
    let failed: String = text.chars().skip(regions[0].0.start).take(regions[0].0.len()).collect();
    assert_eq!(failed, "raise ValueError('boom')");
}

#[test]
fn an_idle_notebook_that_read_no_files_does_not_ask_to_repaint() {
    let (_, mut notebook, doc) = ran_all("notebook-idle", "# %%\nx = 1\n");
    assert_idle(&mut notebook, &doc);
}

/// Checks that `notebook` stops asking for frames.
fn assert_idle(notebook: &mut NotebookSessions, doc: &Doc) {
    let egui = egui::Context::default();
    let mut frame = || {
        let out = egui.run_ui(egui::RawInput::default(), |ui| {
            notebook.pump(ui.ctx(), |id| (id == doc.id()).then_some(doc));
        });
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    // egui follows its first frames with another at once.
    assert!((0..10).any(|_| frame() > Duration::ZERO));
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(frame(), Duration::MAX);
}

/// Lists the status of each code cell of `doc` in `notebook`, such as `[2] stale`.
fn statuses(notebook: &NotebookSessions, doc: &Doc) -> Vec<String> {
    let overlay = notebook.overlay(doc, doc.cells()).unwrap();
    let status = |mark: &Option<crate::features::notebook::Mark>| match mark {
        Some(mark) if mark.status().ends_with('s') && !mark.status().ends_with(" stale") => {
            mark.status().split(' ').next().unwrap_or_default().to_string()
        }
        Some(mark) => mark.status(),
        None => "-".to_string(),
    };
    overlay.marks.iter().map(status).collect()
}

/// Reads the state of the mark of cell `k` of `doc` in `notebook`.
fn state(notebook: &NotebookSessions, doc: &Doc, k: usize) -> RunState {
    notebook.overlay(doc, doc.cells()).unwrap().marks[k].as_ref().unwrap().state
}

thread_local! {
    static CONTEXT: egui::Context = {
        let ctx = egui::Context::default();
        let limits = work::Limits { stop_grace: Duration::from_millis(300), ..Default::default() };
        work::set_limits(&ctx, limits);
        ctx
    };
}

/// Returns the context that a notebook's test pumps with.
fn context() -> egui::Context {
    CONTEXT.with(egui::Context::clone)
}

/// Runs every cell of `text` from `root` until the run ends, and returns the notebook with its doc.
fn run(root: &Path, text: &str) -> (NotebookSessions, Doc) {
    let (mut notebook, doc) = (NotebookSessions::default(), doc(text));
    started(&mut notebook, root, &doc, (None, Mode::All));
    finished(&mut notebook, &doc);
    (notebook, doc)
}

/// Runs every cell of `text` in a fresh folder named `name`.
fn ran_all(name: &str, text: &str) -> (std::path::PathBuf, NotebookSessions, Doc) {
    let root = folder(name, &[("n.py", text)]);
    let (notebook, doc) = run(&root, text);
    (root, notebook, doc)
}

/// Starts `notebook` running the cell `k` of `doc` by `mode`.
fn started(
    notebook: &mut NotebookSessions,
    root: &Path,
    doc: &Doc,
    (k, mode): (Option<usize>, Mode),
) {
    notebook.run(&Limits::default(), (root, None), (doc.path(), doc, doc.cells()), (k, mode));
}

/// Runs cell `k` of `doc` by `mode` from `root` in `notebook`, and pumps `notebook` until the run ends.
fn ran(notebook: &mut NotebookSessions, root: &Path, doc: &Doc, (k, mode): (usize, Mode)) {
    started(notebook, root, doc, (Some(k), mode));
    finished(notebook, doc);
}

/// Pumps `notebook` until the run of `doc` ends.
fn finished(notebook: &mut NotebookSessions, doc: &Doc) {
    pumped(notebook, doc, |n, d| !n.running(d.id()));
}

/// Pumps `notebook` and gives `doc` what it ran until `done` is true.
fn synced(
    notebook: &mut NotebookSessions,
    root: &Path,
    doc: &mut Doc,
    done: impl Fn(&NotebookSessions, &Doc) -> bool,
) {
    let start = Instant::now();
    while !done(notebook, doc) {
        assert!(start.elapsed() < Duration::from_secs(60));
        notebook.pump(&context(), |_| None);
        let ctx = (&context(), &Limits::default());
        notebook.sync(ctx, |_| root.to_path_buf(), std::iter::once(&mut *doc));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A fresh folder named `name` with `text` at `n.py`.
fn fresh(name: &str, text: &str) -> (std::path::PathBuf, NotebookSessions, Doc) {
    (folder(name, &[("n.py", text)]), NotebookSessions::default(), doc(text))
}

/// Makes a notebook's doc of `text` at `n.py`.
fn doc(text: &str) -> Doc {
    Doc::new("n.py", text.into(), None)
}

/// Pumps `notebook` until `done` is true.
fn pumped(
    notebook: &mut NotebookSessions,
    doc: &Doc,
    done: impl Fn(&NotebookSessions, &Doc) -> bool,
) {
    let start = Instant::now();
    loop {
        notebook.pump(&context(), |id| (id == doc.id()).then_some(doc));
        if done(notebook, doc) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the run did not finish in time");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_sections_run_runs_its_cells_and_what_they_need_but_not_the_cells_after_it() {
    let text = "# %%\nx = 1\n# %% A\nw = 0\n# %%\ny = x\n# %% B\nz = 3\n";
    let (root, mut notebook, doc) = fresh("notebook-section", text);
    let through = Mode::Section(doc.cells()[2].id);
    ran(&mut notebook, &root, &doc, (1, through));
    assert_eq!(statuses(&notebook, &doc), ["[1]", "[2]", "[3]", "-"]);
}

#[test]
fn a_cell_added_above_a_run_keeps_each_output_under_its_own_cell() {
    let text = "# %% One\nprint('one')\n\n# %% Two\nprint('two')\n";
    let (_, notebook, mut doc) = ran_all("notebook-moved", text);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    doc.splice(0..0, "# %% Zero\nx = 0\n\n");
    let printed = printed(&notebook, &doc);
    assert_eq!(printed, [(1, "one".to_string()), (2, "two".to_string())]);
}

#[test]
fn a_cell_runs_after_the_cells_that_it_needs_and_not_the_others() {
    let text = "# %%\nx = 1\n# %%\ny = 2\nprint('y')\n# %%\nprint('x is', x)\n";
    let (root, mut notebook, doc) = fresh("notebook-needed", text);
    ran(&mut notebook, &root, &doc, (2, Mode::Needed));
    assert_eq!(printed(&notebook, &doc), [(2, "x is 1".to_string())]);
    assert_eq!(statuses(&notebook, &doc), ["[1]", "-", "[2]"]);
}

#[test]
fn a_cell_run_by_itself_reads_the_names_that_the_kernel_already_has() {
    let text = "# %%\nimport os\nx = os.getpid()\n# %%\nprint(x == os.getpid())\n";
    let (root, mut notebook, doc) = fresh("notebook-only", text);
    ran(&mut notebook, &root, &doc, (0, Mode::Only));
    ran(&mut notebook, &root, &doc, (1, Mode::Only));
    assert_eq!(printed(&notebook, &doc), [(1, "True".to_string())]);
    assert_eq!(statuses(&notebook, &doc), ["[1]", "[2]"]);
}

#[test]
fn an_edited_cell_makes_its_readers_stale_and_runs_again_before_them() {
    let text = "# %%\nx = 1\n# %%\ny = x + 1\n# %%\nprint(y)\n";
    let (root, mut notebook, mut doc) = ran_all("notebook-stale", text);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    assert_eq!(statuses(&notebook, &doc), ["[1]", "[2]", "[3]"]);
    let at = text.find('1').unwrap();
    doc.splice(at..at + 1, "5");
    pumped(&mut notebook, &doc, |n, d| statuses(n, d)[2] == "[3] stale");
    assert_eq!(statuses(&notebook, &doc), ["[1] edited", "[2] stale", "[3] stale"]);
    let overlay = notebook.overlay(&doc, doc.cells()).unwrap();
    let cause = &overlay.marks[1].as_ref().unwrap().cause;
    assert_eq!(cause, &[("x".to_string(), Some(doc.cells()[0].id))]);
    ran(&mut notebook, &root, &doc, (2, Mode::Needed));
    assert_eq!(printed(&notebook, &doc)[0], (2, "6".to_string()));
    assert_eq!(statuses(&notebook, &doc), ["[4]", "[5]", "[6]"]);
}

#[test]
fn a_comment_or_spacing_typed_in_a_cell_does_not_make_it_edited() {
    let text = "# %%\nx = 1\n# %%\nprint(x)\n";
    let (_, mut notebook, mut doc) = ran_all("notebook-comment", text);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let at = text.find("x = 1").unwrap() + "x = 1".len();
    doc.splice(at..at, "  # one");
    doc.splice(at - 3..at - 2, "  =");
    pumped(&mut notebook, &doc, |_, _| true);
    assert_eq!(statuses(&notebook, &doc), ["[1]", "[2]"]);
}

#[test]
fn a_cell_that_rebinds_a_name_runs_its_supplier_again_rather_than_twice_on_its_own_value() {
    let text = "# %%\ndf = 1\n# %%\ndf = df + 1\n# %%\nprint(df)\n";
    let (root, mut notebook, doc) = ran_all("notebook-rebind", text);
    ran(&mut notebook, &root, &doc, (1, Mode::Needed));
    ran(&mut notebook, &root, &doc, (2, Mode::Needed));
    assert_eq!(printed(&notebook, &doc), [(2, "2".to_string())]);
    assert_eq!(statuses(&notebook, &doc), ["[4]", "[5]", "[6]"]);
}

#[test]
fn a_change_through_a_name_binds_it_for_the_cells_that_read_it() {
    let text = "# %%\nitems = []\n# %%\nitems.append(1)\n# %%\nprint(items)\n";
    let (root, mut notebook, doc) = fresh("notebook-mutate", text);
    ran(&mut notebook, &root, &doc, (2, Mode::Needed));
    assert_eq!(printed(&notebook, &doc), [(2, "[1]".to_string())]);
}

#[test]
fn clear_ends_python_and_starts_the_counts_over() {
    let text = "# %%\nx = 1\n# %%\nprint(x)\n";
    let (root, mut notebook, doc) = ran_all("notebook-clear", text);
    notebook.clear(doc.id());
    assert!(!notebook.shows(doc.id()));
    ran(&mut notebook, &root, &doc, (1, Mode::Only));
    assert_eq!(state(&notebook, &doc, 1), RunState::Failed);
    assert_eq!(statuses(&notebook, &doc), ["-", "[1]"]);
}

#[test]
fn run_all_starts_a_new_python_without_the_names_of_a_deleted_cell() {
    let text = "# %%\nhidden = 1\n# %%\nprint(hidden)\n";
    let (root, mut notebook, mut doc) = ran_all("notebook-run-all", text);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    doc.splice(0..text.find("# %%\nprint").unwrap(), "");
    started(&mut notebook, &root, &doc, (None, Mode::All));
    finished(&mut notebook, &doc);
    assert_eq!(state(&notebook, &doc, 0), RunState::Failed);
}

#[test]
fn a_run_asked_for_while_one_goes_waits_for_it() {
    let text = "# %%\nimport time\ntime.sleep(0.5)\n# %%\nprint('after')\n";
    let (root, mut notebook, doc) = fresh("notebook-queue", text);
    started(&mut notebook, &root, &doc, (Some(0), Mode::Only));
    started(&mut notebook, &root, &doc, (Some(1), Mode::Only));
    pumped(&mut notebook, &doc, |n, d| statuses(n, d)[0].starts_with("[*]"));
    assert_eq!(statuses(&notebook, &doc)[1], "[*] waiting");
    finished(&mut notebook, &doc);
    assert_eq!(printed(&notebook, &doc), [(1, "after".to_string())]);
}

#[test]
fn the_status_line_names_the_cell_running_and_then_the_version_of_python() {
    let text = "# %% Slow\nimport time\ntime.sleep(1.2)\n";
    let (root, mut notebook, doc) = fresh("notebook-activity", text);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    let activity = |n: &NotebookSessions| n.python_status(&doc).map(|s| s.words);
    pumped(&mut notebook, &doc, |n, _| {
        activity(n).is_some_and(|(before, ..)| before == "Running ")
    });
    assert_eq!(activity(&notebook).unwrap().1, "Slow");
    // The time is in parentheses after the name, from its first second on.
    pumped(&mut notebook, &doc, |n, _| activity(n).is_some_and(|(_, _, after)| after == " (1s)"));
    finished(&mut notebook, &doc);
    let (before, ..) = activity(&notebook).unwrap();
    assert!(before.starts_with("Python 3."), "{before}");
}

#[test]
fn stop_takes_the_place_of_run_all_and_clear_removes_the_output() {
    let text = "# %%\nimport time\nprint('hello')\ntime.sleep(100)\n";
    let (screen, mut app) = opened_notebook("notebook-controls", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let slot = shot.at("Run All");
    screen.draw(shot.click("Run All"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Stop") && shot.has("hello"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Run All") && (shot.at("Stop").y - slot.y).abs() < 1.0);
    screen.draw(shot.click("Stop"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Run All"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(enabled(&screen, &shot, "Clear"));
    screen.draw(shot.click("Clear"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| !shot.has("hello"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!enabled(&screen, &shot, "Clear"), "nothing is left to clear");
}

#[test]
fn running_one_notebook_keeps_the_output_of_another() {
    let files = [("a.py", "# %%\nprint('alpha')\n"), ("b.py", "# %%\nprint('beta')\n")];
    let (screen, mut app) = opened_in("notebook-two-runs", &files, "a.py");
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.has("alpha") && shot.has("Run All"));
    opened(&screen, &mut app, "b.py");
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.has("beta") && shot.has("Run All"));
    opened(&screen, &mut app, "a.py");
    draw_until(&screen, &mut app, |shot| shot.has("alpha") && !shot.has("beta"));
    opened(&screen, &mut app, "b.py");
    draw_until(&screen, &mut app, |shot| shot.has("beta") && !shot.has("alpha"));
}

#[test]
fn stop_is_drawn_in_the_danger_color() {
    let text = "# %%\nimport time\ntime.sleep(100)\n";
    let (screen, mut app) = opened_notebook("notebook-stop-color", text);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.has("Stop"));
    let mut danger = egui::Color32::PLACEHOLDER;
    let shot = screen.draw(Vec::new(), |ui| (danger = ui::theme(ui).danger, app.draw(ui)).1);
    assert_eq!(shot.find("Stop").color, danger);
    screen.draw(shot.click("Stop"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Run All"));
}

#[test]
fn run_cell_runs_the_cell_that_has_the_caret_after_the_cells_that_it_needs() {
    let text = "# %%\nx = 'two'\nprint('one')\n# %%\nprint(x)\n# %%\nprint('three')\n";
    let (screen, mut app) = opened_notebook("notebook-run-cell", text);
    let at = text.find("print(x)").unwrap();
    app.text("n.py").set_selection((at, at));
    click_on(&screen, &mut app, "Run Cell");
    draw_until(&screen, &mut app, |shot| shot.has("two") && !shot.has("Stop"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("one") && !shot.has("three"), "{shot:?}");
}

#[test]
fn a_selected_markdown_cell_keeps_its_text_after_a_click_outside_the_cells() {
    let text = "# %% [markdown]\n# Some *notes*\n\n# %%\nvalue = 1\n";
    let (screen, mut app) = opened_notebook("notebook-markdown-selected", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Some notes"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Some *notes*"));
    let below = shot.find("value = 1").rect.left_bottom() + egui::vec2(0.0, 200.0);
    screen.draw(ui::testing::click(below), |ui| app.draw(ui));
    for _ in 0..3 {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("Some *notes*"), "{shot:?}");
    }
}

#[test]
fn down_at_the_end_of_a_cell_selects_the_next_and_up_at_its_start_goes_back() {
    let text = "# %%\nvalue = 1\n\n# %% [markdown]\n# Some *notes*\n";
    let (screen, mut app) = opened_notebook("notebook-arrows", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let end = shot.find("value = 1").rect.right_center() + egui::vec2(40.0, 0.0);
    screen.draw(ui::testing::click(end), |ui| app.draw(ui));
    screen.draw(vec![ui::testing::press(egui::Key::ArrowDown)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Some *notes*"));
    let at = text.find("# Some").unwrap();
    assert_eq!(selection(&app, &app.at("n.py")), (at, at));
    screen.draw(vec![ui::testing::press(egui::Key::ArrowUp)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| !shot.has("Some *notes*"));
    let at = text.find("value = 1").unwrap() + "value = 1".len();
    assert_eq!(selection(&app, &app.at("n.py")), (at, at));
}

#[test]
fn a_notebook_cell_shows_its_keys_once_typed_in_and_not_under_the_pointer() {
    let text = "# %%\nvalue = 1\n";
    let (screen, mut app) = opened_notebook("notebook-keys", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let hover = vec![egui::Event::PointerMoved(shot.at("value = 1"))];
    let shot = screen.draw(hover, |ui| app.draw(ui));
    // The status line names the file's language, and the cell's picker names its own once it shows.
    assert_eq!(shot.count("Python"), 1, "{shot:?}");
    screen.draw(shot.click("value = 1"), |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count("Python"), 2, "{shot:?}");
}

#[test]
fn a_cell_in_another_language_hides_its_magic_behind_the_picker_which_rewrites_it() {
    let text = "# %%\n%%latex\nx^2\n";
    let (screen, mut app) = opened_notebook("notebook-magic", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("x^2") && !shot.has("%%latex"), "{shot:?}");
    screen.draw(shot.click("x^2"), |ui| app.draw(ui));
    click_on(&screen, &mut app, "LaTeX");
    click_on(&screen, &mut app, "Bash");
    draw_until(&screen, &mut app, |_| true);
    assert_eq!(doc_text(&app, "n.py"), "# %%\n%%bash\nx^2\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Bash") && !shot.has("%%bash"), "{shot:?}");
}

#[test]
fn the_add_cell_box_shows_under_the_pointer_and_adds_a_code_cell_on_a_click() {
    let text = "# %%\nx = 1\n";
    let (screen, mut app) = opened_notebook("notebook-add-cell", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let label = shot.find("Add Cell").rect;
    assert!(label.top() > shot.find("x = 1").rect.bottom(), "{shot:?}");
    assert_eq!(shot.find("Add Cell").color, egui::Color32::TRANSPARENT);
    let hover = vec![egui::Event::PointerMoved(label.center())];
    let shot = screen.draw(hover, |ui| app.draw(ui));
    assert!(ui::testing::is_muted(shot.find("Add Cell").color));
    // Far from its words, at the left of the box.
    let left = egui::pos2(shot.find("x = 1").rect.left(), label.center().y);
    screen.draw(ui::testing::click(left), |ui| app.draw(ui));
    let kinds: Vec<_> =
        app.tabs.doc(&app.at("n.py")).unwrap().cells().iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [lex::notebook::CellKind::Code, lex::notebook::CellKind::Code]);
}

#[test]
fn a_code_cells_menu_runs_the_cell_alone_and_sets_its_delete_apart() {
    let text = "# %%\nvalue = 1\n\n# %%\nother = 2\n";
    let (screen, mut app) = opened_notebook("notebook-code-menu", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(ui::testing::right_click(shot.at("value = 1")), |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Run Cell") && shot.count("Run All") == 1, "{shot:?}");
    let row = |label: &str| shot.find(label).rect.top();
    let step = row("Move Cell Down") - row("Move Cell Up");
    let parted = row("Delete Cell") - row("Merge Cell Below");
    assert!(parted > step + 1.0, "the delete is {parted} under the merge, a row is {step}");
}

#[test]
fn a_right_click_on_a_markdown_cell_offers_its_cell_actions_and_merges_it() {
    let text = "# %% [markdown]\n# One\n\n# %% [markdown]\n# Two\n";
    let (screen, mut app) = opened_notebook("notebook-menu", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(ui::testing::right_click(shot.at("Two")), |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    for label in
        ["Move Cell Up", "Move Cell Down", "Merge Cell Above", "Merge Cell Below", "Delete Cell"]
    {
        assert!(shot.has(label), "{label} {:?}", shot.texts());
    }
    screen.draw(shot.click("Merge Cell Above"), |ui| app.draw(ui));
    assert_eq!(doc_text(&app, "n.py"), "# %% [markdown]\n# One\n# Two\n");
}

/// Returns what each cell of `doc` last printed in `notebook`.
fn printed(notebook: &NotebookSessions, doc: &Doc) -> Vec<(usize, String)> {
    let Some(overlay) = notebook.overlay(doc, doc.cells()) else { return Vec::new() };
    let printed = overlay.printed.into_iter().enumerate();
    printed.filter_map(|(k, output)| Some((k, output?.text.clone()))).collect()
}

#[cfg(unix)]
#[test]
fn stop_interrupts_the_cell_and_its_subprocesses_and_keeps_the_names() {
    let text = "# %%\nx = 1\n# %%\nimport subprocess, time\nchild = subprocess.Popen(['sleep', '60'])\nprint(child.pid)\ntime.sleep(100)\n# %%\nprint(x)\n";
    let root = folder("notebook-stop", &[("n.py", text)]);
    // A grace that load cannot reach keeps the kernel alive while a slow Python handles the interrupt.
    let limits = work::Limits { stop_grace: Duration::from_secs(60), ..Default::default() };
    work::set_limits(&context(), limits);
    let (mut notebook, doc) = (NotebookSessions::default(), doc(text));
    started(&mut notebook, &root, &doc, (None, Mode::All));
    pumped(&mut notebook, &doc, |n, d| printed(n, d).len() == 1);
    let child: libc::pid_t = printed(&notebook, &doc)[0].1.parse().unwrap();
    notebook.stop(doc.id());
    finished(&mut notebook, &doc);
    assert_eq!(state(&notebook, &doc, 1), RunState::Stopped);
    let start = Instant::now();
    // SAFETY: `kill` with signal 0 only checks that the process exists.
    while unsafe { libc::kill(child, 0) } == 0
        && unsafe { libc::waitpid(child, std::ptr::null_mut(), libc::WNOHANG) } >= 0
    {
        assert!(start.elapsed() < Duration::from_secs(30), "the subprocess outlived the stop");
        std::thread::sleep(Duration::from_millis(5));
    }
    ran(&mut notebook, &root, &doc, (2, Mode::Only));
    assert_eq!(printed(&notebook, &doc).last().unwrap(), &(2, "1".to_string()));
}

#[test]
fn stop_interrupts_a_sleeping_cell_and_keeps_the_names() {
    let text =
        "# %%\nx = 1\n# %%\nimport time\nprint('started')\ntime.sleep(100)\n# %%\nprint(x)\n";
    let root = folder("notebook-stop-sleep", &[("n.py", text)]);

    // A grace that load cannot reach keeps the kernel alive while a slow Python handles the interrupt.
    let limits = work::Limits { stop_grace: Duration::from_secs(60), ..Default::default() };
    work::set_limits(&context(), limits);
    let (mut notebook, doc) = (NotebookSessions::default(), doc(text));
    started(&mut notebook, &root, &doc, (None, Mode::All));
    pumped(&mut notebook, &doc, |n, d| printed(n, d).iter().any(|(_, text)| text == "started"));
    notebook.stop(doc.id());
    finished(&mut notebook, &doc);
    assert_eq!(state(&notebook, &doc, 1), RunState::Stopped);
    ran(&mut notebook, &root, &doc, (2, Mode::Only));
    assert_eq!(printed(&notebook, &doc).last().unwrap(), &(2, "1".to_string()));
}

#[test]
fn a_cell_that_ignores_stop_is_killed_with_its_python_after_the_grace() {
    let text = "# %%\nimport signal, time\nsignal.signal(signal.SIGINT, signal.SIG_IGN)\nprint('started')\ntime.sleep(100)\n";
    let (root, mut notebook, doc) = fresh("notebook-kill", text);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    pumped(&mut notebook, &doc, |n, d| !printed(n, d).is_empty());
    notebook.stop(doc.id());
    finished(&mut notebook, &doc);
    assert_eq!(state(&notebook, &doc, 0), RunState::Stopped);
    assert!(notebook.python_status(&doc).is_none());
}

#[test]
fn clearing_a_notebook_cells_output_leaves_the_other_cells_output() {
    let text = "# %%\nprint('a')\n# %%\nprint('b')\n";
    let (_, mut notebook, doc) = ran_all("notebook-clear-cell", text);
    let shot = printed(&notebook, &doc);
    let a = shot.iter().find(|(_, out)| out == "a").expect("the first cell's output").0;
    notebook.clear_cell(doc.id(), doc.cells(), a);
    let rest: Vec<_> = printed(&notebook, &doc).into_iter().map(|(_, out)| out).collect();
    assert_eq!(rest, ["b"]);
}

#[test]
fn a_notebook_line_that_is_not_utf8_leaves_the_output_after_it() {
    let text = "# %%\nimport sys\nsys.stdout.buffer.write(b'\\xff\\n')\nprint('after')\n";
    let (_, notebook, doc) = ran_all("notebook-bytes", text);
    assert_eq!(printed(&notebook, &doc), [(0, "\u{fffd}\nafter".to_string())]);
}

#[test]
fn output_from_c_and_from_subprocesses_arrives_in_order_with_the_rest() {
    let text = "# %%\nimport os\nprint('one')\nos.system('echo two')\nprint('three')\n";
    let (_, notebook, doc) = ran_all("notebook-order", text);
    assert_eq!(printed(&notebook, &doc), [(0, "one\ntwo\nthree".to_string())]);
}

/// Opens a window on a fresh folder named `name` that has the notebook `text` at `n.py`.
fn opened_notebook(name: &str, text: &str) -> (Screen, crate::window::Root) {
    opened_in(name, &[("n.py", text)], "n.py")
}

/// Writes a Jupyter notebook of `cells` as text.
fn ipynb(cells: serde_json::Value) -> String {
    json!({"cells": cells, "metadata": {}, "nbformat": 4, "nbformat_minor": 5}).to_string()
}

#[test]
fn a_notebook_runs_ipythons_magics_and_shell_lines_and_names_a_magic_that_it_does_not_know() {
    let text =
        "# %%\n%time x = 2\n!echo shell {x}\n# %%\n%%writefile note.txt\nhello\n# %%\n%nonesuch\n";
    let (root, notebook, doc) = ran_all("notebook-magics", text);
    let printed = printed(&notebook, &doc);
    assert!(
        printed[0].1.contains("Wall time: ") && printed[0].1.ends_with("\nshell 2"),
        "{printed:?}"
    );
    assert_eq!(printed[1].1, "Writing note.txt");
    assert_eq!(std::fs::read_to_string(root.join("note.txt")).unwrap(), "hello\n");
    let overlay = notebook.overlay(&doc, doc.cells()).unwrap();
    let why = overlay.failures[2].as_ref().map(|(_, why)| why.as_str());
    assert_eq!(why, Some("UsageError: Line magic function `%nonesuch` not found."));
}

/// Returns what the run of `notebook` printed under the only cell of `doc`.
fn colored(notebook: &NotebookSessions, doc: &Doc) -> (String, Vec<(String, lex::Token)>) {
    let overlay = notebook.overlay(doc, doc.cells()).expect("a run");
    let output = overlay.printed.into_iter().flatten().next().expect("an output");
    let tokens = output.tokens.iter().map(|(r, t)| (output.text[r.clone()].to_string(), *t));
    (output.text.clone(), tokens.collect())
}

#[test]
fn a_notebook_cell_that_ends_in_an_expression_shows_its_value_as_jupyter_does() {
    let cases = [
        ("x = [1, 'a']\nx\n", "[1, 'a']"),
        ("'a'\n", "'a'"),
        ("print('a')\n", "a"),
        ("{'b': 1, 'a': 2}\n", "{'b': 1, 'a': 2}"),
        ("x = 3\nx;\n", ""),
        ("x = 3\nx;  # quiet\n", ""),
        ("None\n", ""),
        ("x = 3\n", ""),
        ("display(1, 'two')\n", "1\n'two'"),
        ("print('a', end='')\n2\n", "a\n2"),
    ];
    for (k, (code, output)) in cases.into_iter().enumerate() {
        let text = format!("# %%\n{code}");
        let (_, notebook, doc) = ran_all(&format!("notebook-result-{k}"), &text);
        let printed: Vec<_> = printed(&notebook, &doc).into_iter().map(|(_, out)| out).collect();
        let printed = printed.first().map_or("", String::as_str);
        assert_eq!(printed, output, "{code}");
    }
}

#[test]
fn ipythons_display_shows_a_value_as_the_runners_display_does() {
    let text = "# %%\nfrom IPython.display import display\nimport IPython\ndisplay('a')\nIPython.display.display(1)\n";
    let fake = "def display(*values):\n    print('plain', *values)\n";
    let files = [
        ("n.py", text),
        ("IPython/__init__.py", "from . import display\n"),
        ("IPython/display.py", fake),
    ];
    let root = folder("notebook-ipython", &files);
    let (notebook, doc) = run(&root, text);
    assert_eq!(printed(&notebook, &doc), [(0, "'a'\n1".to_string())]);
}

#[test]
fn a_notebook_cells_result_is_the_underscore_of_the_next_cell() {
    let text = "# %%\n4\n# %%\n_ + 1\n";
    let (_, notebook, doc) = ran_all("notebook-underscore", text);
    assert_eq!(printed(&notebook, &doc), [(0, "4".to_string()), (1, "5".to_string())]);
}

#[test]
fn a_notebook_result_is_colored_as_python_and_a_printed_line_only_by_its_literals() {
    use lex::Token::{Keyword, Number, String as Str};
    let text = "# %%\nprint(\"don't stop at 3, it's True\")\ndisplay([1, 'a', None], 'b')\n";
    let (_, notebook, doc) = ran_all("notebook-colored", text);
    let (printed, tokens) = colored(&notebook, &doc);
    assert_eq!(printed, "don't stop at 3, it's True\n[1, 'a', None]\n'b'");
    let tokens: Vec<_> = tokens.iter().map(|(span, token)| (span.as_str(), *token)).collect();
    assert_eq!(
        tokens,
        [
            ("3", Number),
            ("True", Keyword),
            ("1", Number),
            ("'a'", Str),
            ("None", Keyword),
            ("'b'", Str)
        ]
    );
}

#[test]
fn a_notebook_line_that_the_program_colored_keeps_its_own_colors_alone() {
    let text = "# %%\nprint('\\x1b[31m3 failed\\x1b[0m and 4 passed')\n";
    let (_, notebook, doc) = ran_all("notebook-ansi", text);
    let overlay = notebook.overlay(&doc, doc.cells()).expect("a run");
    let output = overlay.printed[0].as_ref().unwrap();
    assert_eq!(output.text, "3 failed and 4 passed");
    assert_eq!(output.runs.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), [(0, 8)]);
    assert_eq!(output.tokens, []);
}

#[test]
fn a_jupyter_notebook_opens_as_cells_and_saves_back_as_its_json() {
    let json = r#"{"cells": [{"cell_type": "code", "execution_count": 1, "id": "a", "metadata": {},
        "outputs": [{"name": "stdout", "output_type": "stream", "text": ["1\n"]}], "source": ["print(1)"]}],
        "metadata": {"kernelspec": {"name": "python3"}}, "nbformat": 4, "nbformat_minor": 5}"#;
    let (screen, mut app) = opened_in("ipynb", &[("a.ipynb", json)], "a.ipynb");
    let (ctx, file) = (screen.ctx.clone(), app.root().join("a.ipynb"));
    let mut doc = app.text("a.ipynb");
    assert_eq!((doc.text().to_string(), doc.cells().len()), ("# %%\nprint(1)\n".to_string(), 1));
    retype(&mut doc, "# %%\nprint(1)\n\n# %% [markdown]\n# Done\n");
    app.window.tabs.save(&ctx, &app.at("a.ipynb"));
    until(&screen, &mut app, |app| !app.tabs.doc(&app.at("a.ipynb")).unwrap().dirty());
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(saved["metadata"]["kernelspec"]["name"], "python3");
    assert_eq!(saved["cells"][0]["outputs"][0]["text"][0], "1\n");
    assert_eq!(saved["cells"][1]["cell_type"], "markdown");
    assert_eq!(saved["cells"][1]["source"][0], "Done");
}

/// Writes a code cell as a Jupyter notebook saves it after a first run that gave `outputs`.
fn saved_cell(source: &str, outputs: &[serde_json::Value]) -> serde_json::Value {
    json!({"cell_type": "code", "execution_count": 1, "metadata": {}, "source": [source], "outputs": outputs})
}

/// Writes the output that a Jupyter notebook saves for a cell that printed the lines `text`.
fn saved_lines(text: &[String]) -> serde_json::Value {
    json!({"output_type": "stream", "name": "stdout", "text": text})
}

/// Writes a Jupyter notebook of one code cell that printed `printed`.
fn printed_once(printed: &str) -> String {
    ipynb(json!([saved_cell("print(1)", &[saved_lines(&[printed.to_string()])])]))
}

#[test]
fn an_ipynb_whose_outputs_alone_change_on_disk_shows_the_new_outputs() {
    let files = [("a.ipynb", printed_once("first\n"))];
    let (screen, mut app) = opened_in("notebook-reread", &[(files[0].0, &files[0].1)], "a.ipynb");
    draw_until(&screen, &mut app, |shot| shot.has("first"));
    std::fs::write(app.root().join("a.ipynb"), printed_once("second\n")).unwrap();
    crate::testing::notice(&app, "a.ipynb");
    draw_until(&screen, &mut app, |shot| shot.has("second") && !shot.has("first"));
}

#[test]
fn an_ipynb_restored_from_its_backup_shows_the_outputs_of_its_file() {
    let root = folder("notebook-restored", &[("a.ipynb", &printed_once("kept\n"))]);
    let prefix = crate::system::storage::hash(root.as_os_str().as_encoded_bytes());
    let text = "# %%\nprint(1)\n# typed\n";
    let backup = json!({"folder": root, "path": root.join("a.ipynb"), "stamp": null, "text": text});
    let stash = crate::testing::stash(&root);
    std::fs::create_dir_all(&stash).unwrap();
    std::fs::write(stash.join(format!("{prefix:016x}-a.json")), backup.to_string()).unwrap();
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = crate::testing::app(&screen.ctx, root);
    draw_until(&screen, &mut app, |shot| shot.has("# typed") && shot.has("kept"));
}

#[test]
fn a_cells_title_hides_its_banners_and_is_set_as_large_as_a_markdown_h2() {
    let notebook = "# ====\n# %% Yield\n# ====\nx = 1\n\n# %% [markdown]\n# ## Rates\n";
    let (screen, mut app) = opened_notebook("titled", notebook);
    draw_until(&screen, &mut app, |shot| shot.has("Yield") && shot.has("Rates"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.starts("===="), "{shot:?}");
    let size = |text: &str| {
        let mut galleys = shot.shapes.iter().filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some(&shape.galley),
            _ => None,
        });
        galleys.next_back().map(|galley| galley.job.sections[0].format.font_id.size)
    };
    assert_eq!(size("Yield"), size("Rates"));
    assert!(size("Yield").is_some());
}

#[test]
fn a_long_notebook_draws_only_the_cells_in_view_once_opened() {
    let notebook: String = (0..300).map(|n| format!("# %% Cell {n}\nx = {n}\n")).collect();
    let (screen, mut app) = opened_notebook("long-notebook", &notebook);
    draw_until(&screen, &mut app, |shot| shot.has("Cell 0"));
    let cells = &app.tabs.doc(&app.at("n.py")).unwrap().cells();
    let drawn: Vec<bool> = cells.iter().map(crate::features::notebook::Cell::drawn).collect();
    assert!(drawn[1] && !drawn[299], "{drawn:?}");
    assert!(drawn.iter().filter(|&&d| d).count() < 30, "{drawn:?}");
}

#[test]
fn a_notebook_draws_a_saved_frame_as_a_table_and_saved_latex_as_typeset_math() {
    let frame = json!({"output_type": "execute_result", "execution_count": 1, "metadata": {},
    "data": {"text/plain": "   value\n0  1.5", "application/vnd.dataresource+json": {
        "schema": {"fields": [{"name": "index", "type": "integer"}, {"name": "value", "type": "number"}],
            "primaryKey": ["index"]},
        "data": [{"index": 0, "value": 1.5}, {"index": 1, "value": 2.25}],
    }}});
    let math = json!({"output_type": "display_data", "metadata": {},
        "data": {"text/plain": "<Math object>", "text/latex": "$\\displaystyle \\frac{1}{2}$"}});
    let notebook = ipynb(json!([saved_cell("frame", &[frame]), saved_cell("half", &[math])]));
    let (screen, mut app) = opened_in("rich", &[("rich.ipynb", &notebook)], "rich.ipynb");
    // Typeset math is drawn by egui's image, which paints a rectangle brushed with its texture.
    let typeset = |shot: &Screenshot| {
        let brushed = |clipped: &&egui::epaint::ClippedShape| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.brush.is_some());
        shot.shapes.iter().any(|clipped| brushed(&clipped))
    };
    draw_until(&screen, &mut app, |shot| shot.has("2.25") && typeset(shot));
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let texts = shot.texts();
    assert!(shot.has("VALUE") && shot.has("1.50") && !shot.has("<Math object>"), "{texts:?}");
}

#[test]
fn a_long_output_shows_its_last_lines_under_a_note_whose_link_opens_all_of_it_in_a_tab() {
    let lines = crate::views::output::SHOWN_LINES + 500;
    let printed: Vec<String> = (0..lines).map(|n| format!("line {n}\n")).collect();
    let notebook = ipynb(json!([saved_cell("loop()", &[saved_lines(&printed)])]));
    let (screen, mut app) = opened_in("long", &[("long.ipynb", &notebook)], "long.ipynb");
    let last = format!("line {}", lines - 1);
    draw_until(&screen, &mut app, |shot| shot.texts.iter().any(|p| p.text.ends_with(&last)));
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let output = shot.texts.iter().find(|p| p.text.ends_with(&last)).unwrap();
    assert!(output.text.starts_with("line 500\n"), "{:?}", &output.text[..20]);
    assert!(shot.has("Showing the last 10,000 lines"), "{shot:?}");
    frames(&screen, &mut app, ui::testing::click_frames(shot.at("Open Output")).to_vec());
    let doc = app.tabs.doc_mut(&crate::workspace::untitled_nth(1)).expect("a tab of the output");
    let text = String::from(doc.text());
    assert!(text.starts_with("line 0\nline 1\n") && text.ends_with(&last), "{}", &text[..20]);
    assert!(!doc.dirty(), "the whole output is not a change to save");
}

#[test]
fn a_first_marker_typed_in_code_shows_as_code_until_the_caret_leaves_its_line() {
    let (_screen, mut app) = opened_notebook("held", "x = 1\n\n");
    let mut doc = app.text("n.py");
    for (at, typed) in "# %% A".char_indices() {
        doc.splice(6 + at..6 + at, &typed.to_string());
        doc.set_selection((7 + at, 7 + at));
        doc.release();
        assert!(doc.shows(Some(&CELLS)).is_none(), "after {:?}", doc.text().to_string());
    }
    assert!(!doc.cells().is_empty());
    doc.set_selection((0, 0));
    doc.release();
    doc.set_selection((8, 8));
    assert!(
        doc.shows(Some(&CELLS)).is_some(),
        "the cells show once the caret leaves and comes back"
    );
    doc.splice(0..doc.text().len_bytes(), "x = 1\n");
    doc.splice(6..6, "# %%\ny = 2\n");
    doc.set_selection((6, 6));
    assert!(doc.shows(Some(&CELLS)).is_some(), "a pasted notebook shows its cells at once");
}

#[test]
fn find_in_a_notebook_counts_and_steps_through_the_matches_of_every_cell() {
    let (screen, mut app) =
        window("notebook-find", &[("n.py", "# %% One\nab = 1\n\n# %% Two\nab = 2\n")]);
    opened(&screen, &mut app, "n.py");
    click_on(&screen, &mut app, "ab = 1");
    screen.draw(vec![ui::testing::key(egui::Key::F, Modifiers::COMMAND)], |ui| app.draw(ui));
    screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(vec![egui::Event::Text("ab".into())], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("1 of 2"));
    screen.draw(vec![press(egui::Key::Enter)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("2 of 2"));
}

/// Whether the widget under `label` in `shot` takes a click.
fn enabled(screen: &Screen, shot: &Screenshot, label: &str) -> bool {
    let at = shot.at(label);
    let under = |w: &egui::WidgetRect| w.rect.contains(at) && w.sense.senses_click();
    let widgets: Vec<_> = screen.widgets().into_iter().filter(under).collect();
    assert!(!widgets.is_empty(), "no widget is under {label:?}");
    widgets.iter().all(|w| w.enabled)
}

#[test]
fn a_stub_with_cell_markers_opens_as_code() {
    let (_screen, app) = opened_in("stub", &[("a.pyi", "# %% One\nx: int\n")], "a.pyi");
    assert!(app.tabs.tab(&app.at("a.pyi")).unwrap().preview.is_none());
}

#[test]
fn a_cell_of_a_notebook_viewed_as_code_runs_and_shows_its_output_under_it() {
    let text = "# %% Greet\nprint('hello')\n\n# %% Last\nx = 1\n";
    let (screen, mut app) = opened_notebook("notebook-code", text);
    app.window.tabs.tab_mut(app.view("n.py")).unwrap().preview = None;
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    // The keys in the gutter are those below the tab band, where Run Cell has a key of the same glyph.
    let band = shot.at("Run Cell").y;
    let gutter = |p: &&ui::testing::Text| p.text == ui::icon::PLAY && p.rect.top() > band + 10.0;
    let keys = shot.texts.iter().filter(gutter).count();
    assert_eq!(keys, 2, "a key at each code cell's marker");
    let first = shot.texts.iter().find(gutter).unwrap();
    screen.draw(ui::testing::click(first.rect.center()), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("hello"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (hello, last) = (shot.find("hello").pos.y, shot.find("# %% Last").pos.y);
    let printed = shot.find("print('hello')").pos.y;
    assert!(
        printed < hello && hello < last,
        "the output is under its cell: {printed} {hello} {last}"
    );
}

#[test]
fn a_notebook_viewed_as_code_keeps_its_keys_and_runs_the_cell_that_has_the_caret() {
    let text = "# %%\nprint('one')\n# %%\nprint('two')\n# %% [markdown]\n# Notes\n";
    let (screen, mut app) = opened_notebook("notebook-code-keys", text);
    app.window.tabs.tab_mut(app.view("n.py")).unwrap().preview = None;
    let at = text.find("# Notes").unwrap();
    app.text("n.py").set_selection((at, at));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let keys = ["Run All", "Run Cell", "Clear"];

    assert!(keys.iter().all(|key| shot.has(key)), "{shot:?}");
    let shot = frames(&screen, &mut app, vec![shot.click("Run Cell")]);
    assert!(!enabled(&screen, &shot, "Clear"), "a markdown cell has nothing to run");
    let at = text.find("print('one')").unwrap();
    app.text("n.py").set_selection((at, at));
    click_on(&screen, &mut app, "Run Cell");
    draw_until(&screen, &mut app, |shot| shot.has("one") && !shot.has("Stop"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("two"), "{shot:?}");
}

#[test]
fn a_right_click_on_a_cells_output_opens_its_menu_whose_clear_cell_clears_it() {
    let text = "# %% Greet\nprint('hello')\n\n# %% Last\nprint('bye')\n";
    let (screen, mut app) = opened_notebook("notebook-cell-menu", text);
    for view in [Some(&CELLS), None] {
        app.window.tabs.tab_mut(app.view("n.py")).unwrap().preview = view;
        // Each view starts over, and its Run All runs both cells.
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let shot = frames(&screen, &mut app, vec![shot.click("Clear")]);
        screen.draw(shot.click("Run All"), |ui| app.draw(ui));
        draw_until(&screen, &mut app, |shot| {
            shot.has("hello") && shot.has("bye") && !shot.has("Stop")
        });
        let hello = screen.draw(Vec::new(), |ui| app.draw(ui)).find("hello").rect.center();
        screen.draw(ui::testing::right_click(hello), |ui| app.draw(ui));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let runs = ["Run", "Run only this cell", "Run Above", "Run Below", "Copy"];
        assert!(
            runs.iter().all(|r| shot.has(r)),
            "{:?}: {:?}",
            view.map(|v| v.command),
            shot.texts()
        );
        screen.draw(shot.click("Clear Cell"), |ui| app.draw(ui));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(
            !shot.has("hello") && shot.has("bye"),
            "{:?}: {:?}",
            view.map(|v| v.command),
            shot.texts()
        );
    }
}

#[test]
fn a_markdown_cell_clicked_from_the_cell_below_stays_selected() {
    let text = "# %%\nx = 1\n\n# %% [markdown]\n# Some *notes*\n\n# %%\nfor y in range(3):\n    print(y)\n";
    let (screen, mut app) = opened_notebook("notebook-markdown-from-below", text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (notes, below) =
        (shot.find("Some notes").rect.center(), shot.find("for y in range(3):").rect.center());
    // A press and its release a frame apart, as a hand makes them.
    let click = |at: egui::Pos2| {
        [true, false].map(|down| vec![egui::Event::PointerMoved(at), ui::testing::button(at, down)])
    };
    click(below).into_iter().for_each(|events| _ = screen.draw(events, |ui| app.draw(ui)));
    click(notes).into_iter().for_each(|events| _ = screen.draw(events, |ui| app.draw(ui)));
    for _ in 0..4 {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("Some *notes*"), "{shot:?}");
    }
    let at = text.find("# Some").unwrap();
    assert_eq!(selection(&app, &app.at("n.py")), (at, at));
}

#[test]
fn a_link_in_a_markdown_cell_opens_with_cmd_in_the_cell_and_in_the_notebooks_code() {
    let cell = "# See [b](b.md) or https://example.com/ now";
    let text = format!("# %%\nx = 1\n\n# %% [markdown]\n# é\n{cell}\n\n# %%\ny = 1\n");
    let web = egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://example.com/"));
    for as_code in [false, true] {
        let files = [("n.py", text.as_str()), ("b.md", "b\n")];
        let name = if as_code { "notebook-link-code" } else { "notebook-link-cell" };
        let (screen, mut app) = opened_in(name, &files, "n.py");
        if as_code {
            app.run_command(
                &screen.ctx,
                crate::window::Command::ShowCode,
                crate::window::On::Shown,
            );
        }
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let start = if as_code {
            cell
        } else {
            let see = shot.texts.iter().find(|text| text.text.contains("See b"));
            let see = see.unwrap().rect.left_center() + egui::vec2(4.0, 0.0);
            for events in ui::testing::click_frames(see) {
                screen.draw(events, |ui| app.draw(ui));
            }
            &cell[2..]
        };
        let events = || vec![egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)];
        let shot = screen.draw(events(), |ui| app.draw(ui));
        let line = shot.texts.iter().find(|text| text.text.contains(start));
        let line = line.unwrap_or_else(|| panic!("as code: {as_code}: {shot:?}"));
        let shape = shot.text_shape(&line.text);
        let at = |word: &str| {
            let byte = line.text.find(word).unwrap();
            let char = egui::text::CCursor::new(line.text[..byte].chars().count());
            shape.pos + shape.galley.pos_from_cursor(char).center().to_vec2() + egui::vec2(2.0, 0.0)
        };
        let mut click = |word: &str| {
            let mut output = Vec::new();
            for click in ui::testing::click_frames(at(word)) {
                let events = events().into_iter().chain(click).collect();
                output.push(screen.output(events, |ui| app.draw(ui)));
            }
            output
        };
        let output = click("example");
        assert!(output.iter().any(|o| o.commands.contains(&web)), "as code: {as_code}");
        assert_eq!(output[2].cursor_icon, egui::CursorIcon::PointingHand);
        click("b.md");
        assert!(app.tabs.contains(&app.at("b.md")), "as code: {as_code}");
    }
}

#[test]
fn a_link_to_a_heading_in_another_cell_scrolls_to_it_without_typing_in_it() {
    let cells = "# %%\nx = 1\n\n".repeat(40);
    let text = format!(
        "# %% [markdown]\n# [down](#far-below)\n\n{cells}# %% [markdown]\n# words\n#\n# ## Far below\n\n{cells}"
    );
    let (screen, mut app) = opened_notebook("notebook-heading", &text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    for events in
        ui::testing::click_frames(shot.find("down").rect.left_center() + egui::vec2(4.0, 0.0))
    {
        screen.draw(events, |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| {
        shot.has("Far below") && shot.find("Far below").rect.top() < 200.0
    });
}

#[test]
fn a_cell_typed_into_code_that_does_not_parse_still_supplies_the_names_that_it_bound() {
    let text = "# %%\nx = 1\n# %%\nprint(x)\n";
    let (_, mut notebook, mut doc) = ran_all("notebook-unparsed", text);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let at = text.find("x = 1").unwrap() + "x = 1".len();
    doc.splice(at..at, " if");
    pumped(&mut notebook, &doc, |n, d| statuses(n, d)[1] == "[2] stale");
    assert_eq!(statuses(&notebook, &doc), ["[1] edited", "[2] stale"]);
}

#[test]
fn hovering_stale_dots_the_names_that_changed_and_outlines_the_cell_that_changed_them() {
    let text = "# %%\ntotal = 1\n# %%\nprint(total)\n";
    let (screen, mut app) = opened_notebook("notebook-stale-hover", text);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.has("1") && shot.has("Run All"));
    let path = app.at("n.py");
    let at = text.find("1").unwrap();
    app.text(&path).splice(at..at + 1, "2");
    app.window.tabs.typed(app.view(&path));
    draw_until(&screen, &mut app, |shot| shot.has("[2]") && shot.has(" stale"));
    let dots = |shot: &Screenshot| {
        let warn = |shape: &egui::Shape| match shape {
            egui::Shape::Circle(circle) => ui::testing::is_warn(circle.fill),
            _ => false,
        };
        shot.shapes.iter().filter(|clipped| warn(&clipped.shape)).count()
    };
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(dots(&shot), 0);
    let hover = vec![egui::Event::PointerMoved(shot.at(" stale"))];
    screen.draw(hover.clone(), |ui| app.draw(ui));
    let shot = screen.draw(hover, |ui| app.draw(ui));
    assert!(dots(&shot) >= 4, "{} dots", dots(&shot));
}

/// Opens the file `path` of `root` as a doc with the outputs that it saved.
fn reopened(
    notebook: &mut NotebookSessions,
    root: &Path,
    path: &str,
    outputs: Option<&Path>,
) -> Doc {
    use crate::features::notebook::saved;
    let doc = Doc::read(root, path).unwrap();
    let every_cell = crate::filetype::Kind::codec(path).is_some();
    let file = match outputs {
        Some(outputs) => saved::file(outputs, &root.join(path)),
        None => root.join(path),
    };
    notebook.restore(&Limits::default(), root, &doc, saved::read_file(&file, every_cell));
    doc
}

#[test]
fn running_an_ipynb_makes_it_dirty_and_its_save_keeps_the_outputs_that_a_reopen_shows() {
    let json =
        (Kind::codec("n.ipynb").unwrap().encode)("# %%\nx = 6 * 7\nprint(x)\n# %%\nx\n", "", None);
    let root = folder("notebook-ipynb-outputs", &[("n.ipynb", &json)]);
    let (mut notebook, mut doc) =
        (NotebookSessions::default(), Doc::read(&root, "n.ipynb").unwrap());
    started(&mut notebook, &root, &doc, (None, Mode::All));
    synced(&mut notebook, &root, &mut doc, |n, d| !n.running(d.id()) && d.extra_changed);
    assert!(doc.dirty());
    let saved = notebook.encoder(&root, &doc).unwrap()(&String::from(doc.text()), &json);
    let value: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(value["cells"][0]["execution_count"], 1);
    assert_eq!(value["cells"][0]["outputs"][0]["text"], serde_json::json!(["42\n"]));
    assert_eq!(value["cells"][1]["outputs"][0]["data"]["text/plain"], serde_json::json!(["42"]));
    assert!(value["cells"][1]["metadata"]["ded"]["ran"].is_string());
    std::fs::write(root.join("n.ipynb"), &saved).unwrap();
    let mut notebook = NotebookSessions::default();
    let doc = reopened(&mut notebook, &root, "n.ipynb", None);
    assert_eq!(statuses(&notebook, &doc), ["[1]", "[2]"]);
    let overlay = notebook.overlay(&doc, doc.cells()).unwrap();
    assert_eq!(overlay.printed[1].as_ref().unwrap().text, "42");
    assert!(notebook.python_status(&doc).unwrap().words.0.starts_with("Last run today "));
    ran(&mut notebook, &root, &doc, (1, Mode::Needed));
    assert_eq!(statuses(&notebook, &doc), ["[3]", "[4]"]);
}

#[test]
fn a_py_notebooks_outputs_are_kept_in_the_outputs_folder_and_matched_by_their_code() {
    let text = "# %%\nprint('one')\n# %%\nprint('two')\n";
    let root = folder("notebook-py-outputs", &[("n.py", text)]);
    let outputs = folder("notebook-py-outputs-folder", &[]);
    let (mut notebook, mut doc) = (NotebookSessions::default(), doc(text));
    notebook.outputs = Some(outputs.clone());
    started(&mut notebook, &root, &doc, (None, Mode::All));
    let file = saved::file(&outputs, &root.join("n.py"));
    synced(&mut notebook, &root, &mut doc, |n, d| !n.running(d.id()) && file.exists());
    std::fs::write(
        root.join("n.py"),
        "# %%\nprint('zero')\n# %%\nprint('one')\n# %%\nprint('two')\n",
    )
    .unwrap();
    let mut notebook = NotebookSessions::default();
    let doc = reopened(&mut notebook, &root, "n.py", Some(&outputs));
    assert_eq!(printed(&notebook, &doc), [(1, "one".to_string()), (2, "two".to_string())]);
    assert_eq!(statuses(&notebook, &doc), ["-", "[1]", "[2]"]);
}

#[test]
fn a_notebook_renamed_in_the_tree_keeps_its_saved_outputs() {
    let (screen, mut app) = window("notebook-renamed-outputs", &[("n.py", "# %%\nx = 1\n")]);
    let outputs = folder("notebook-renamed-outputs-folder", &[]);
    app.extensions.notebook.outputs = Some(outputs.clone());
    let (old, new) = (app.at("n.py"), app.at("m.py"));
    let file = saved::file(&outputs, Path::new(old.as_str()));
    std::fs::write(&file, "{}").unwrap();
    crate::testing::rename(&old, &new);
    app.renamed(&screen.ctx, &old, &new);
    let moved = saved::file(&outputs, Path::new(new.as_str()));
    draw_until(&screen, &mut app, |_| moved.exists());
    assert!(!file.exists());
}

#[test]
fn a_reopened_reader_is_stale_only_once_its_supplier_is_edited_or_runs_again() {
    let json = (Kind::codec("n.ipynb").unwrap().encode)("# %%\nx = 1\n# %%\nprint(x)\n", "", None);
    let root = folder("notebook-reopened-stale", &[("n.ipynb", &json)]);
    let (mut notebook, mut doc) =
        (NotebookSessions::default(), Doc::read(&root, "n.ipynb").unwrap());
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    synced(&mut notebook, &root, &mut doc, |n, d| !n.running(d.id()) && d.extra_changed);
    let saved = notebook.encoder(&root, &doc).unwrap()(&String::from(doc.text()), &json);
    std::fs::write(root.join("n.ipynb"), saved).unwrap();
    let mut notebook = NotebookSessions::default();
    let mut doc = reopened(&mut notebook, &root, "n.ipynb", None);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    pumped(&mut notebook, &doc, |n, d| statuses(n, d) == ["[1]", "[2]"]);
    let at = String::from(doc.text()).find('1').unwrap();
    doc.splice(at..at + 1, "5");
    pumped(&mut notebook, &doc, |n, d| statuses(n, d) == ["[1] edited", "[2] stale"]);
}

#[test]
fn the_time_of_the_last_run_is_said_by_its_day_within_a_week_and_else_its_date() {
    let now = std::time::SystemTime::now();
    let ago = |days: u64| now - Duration::from_secs(days * 86_400);
    assert!(saved::when(now, now).starts_with("today "));
    let weekdays = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let two = saved::when(ago(2), now);
    assert!(weekdays.iter().any(|day| two.starts_with(day)), "{two}");
    let old = saved::when(ago(400), now);
    assert!(old.split(' ').next_back().unwrap().parse::<u32>().unwrap() > 2000, "{old}");
}

#[test]
fn a_deleted_cell_whose_names_python_holds_leaves_its_readers_stale_until_forgotten() {
    let text = "# %%\nx = 1\n# %%\nprint(x)\n";
    let (root, mut notebook, mut doc) = ran_all("notebook-ghost", text);
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let first = doc.cells()[1].id;
    doc.splice(0..text.find("# %%\nprint").unwrap(), "");
    let present = doc.cells().iter().map(|c| c.id).collect();
    let ghosts = notebook.sessions[&doc.id()].ghosts(&present);
    assert_eq!(ghosts.len(), 1);
    assert_eq!(
        (ghosts[0].names.clone(), ghosts[0].code.as_str()),
        (vec!["x".to_string()], "x = 1\n")
    );
    pumped(&mut notebook, &doc, |n, d| statuses(n, d) == ["[2] stale"]);
    assert_eq!(doc.cells()[0].id, first);
    let ghost = ghosts[0].id;
    notebook.sessions.get_mut(&doc.id()).unwrap().forget(ghost);
    assert!(notebook.sessions[&doc.id()].ghosts(&present).is_empty());
    ran(&mut notebook, &root, &doc, (0, Mode::Only));
    assert_eq!(state(&notebook, &doc, 0), RunState::Failed);
}

#[test]
fn a_cell_run_again_leaves_no_line_and_python_lists_the_names_that_it_holds() {
    let text = "# %%\nx = 1\n# %%\nprint(x)\n";
    let (root, mut notebook, doc) = ran_all("notebook-no-ghost", text);
    ran(&mut notebook, &root, &doc, (0, Mode::Only));
    let present = doc.cells().iter().map(|c| c.id).collect();
    assert!(notebook.sessions[&doc.id()].ghosts(&present).is_empty());
    pumped(&mut notebook, &doc, |n, d| n.sessions[&d.id()].variables.iter().any(|v| v.name == "x"));
    let x = notebook.sessions[&doc.id()].variables.iter().find(|v| v.name == "x").unwrap();
    assert_eq!((x.kind.as_str(), x.value.as_str()), ("int", "1"));
}

#[test]
fn restoring_a_deleted_cell_puts_its_code_back_and_its_readers_are_current_again() {
    let text = "# %%\nx = 1\n\n# %%\nprint(x)\n";
    let (screen, mut app) = opened_notebook("notebook-restore", text);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| {
        shot.has("[2] ") || shot.texts().iter().any(|w| w.starts_with("[2]"))
    });
    draw_until(&screen, &mut app, |shot| shot.has("Run All"));
    let path = app.at("n.py");
    let end = text.find("# %%\nprint").unwrap();
    app.text(&path).splice(0..end, "");
    app.window.tabs.typed(app.view(&path));
    draw_until(&screen, &mut app, |shot| shot.has("Deleted cell · x"));
    click_on(&screen, &mut app, "Restore");
    draw_until(&screen, &mut app, |shot| !shot.has("Deleted cell · x"));
    assert!(doc_text(&app, "n.py").starts_with("# %%\nx = 1\n"));
    draw_until(&screen, &mut app, |shot| !shot.texts().iter().any(|w| w.ends_with("stale")));
}

/// Writes `text` to `file` with a time of change a second later than it had.
fn saved_later(file: &Path, text: &str) {
    let before = std::fs::metadata(file).and_then(|m| m.modified()).unwrap();
    std::fs::write(file, text).unwrap();
    let after = std::fs::File::options().write(true).open(file).unwrap();
    after.set_modified(before + Duration::from_secs(1)).unwrap();
}

/// Saves `text` to `file` by [`saved_later`], and tells `notebook` of the change as the workspace's watcher does.
fn touched(notebook: &NotebookSessions, file: &Path, text: &str) {
    saved_later(file, text);
    let folder = FilePath::from(file.parent().unwrap());
    work::lock(&notebook.touched).insert(folder.to_string());
}

#[test]
fn a_file_that_a_cell_read_changing_makes_it_and_its_readers_stale() {
    let text = "# %%\nrows = open('data.csv').read().split()\n# %%\nprint(len(rows))\n";
    let root = folder("notebook-files", &[("n.py", text), ("data.csv", "a\nb\n")]);
    let (mut notebook, doc) = run(&root, text);
    assert_eq!(printed(&notebook, &doc), [(1, "2".to_string())]);
    touched(&notebook, &root.join("data.csv"), "a\nb\nc\n");
    pumped(&mut notebook, &doc, |n, d| statuses(n, d) == ["[1] stale", "[2] stale"]);
    let overlay = notebook.overlay(&doc, doc.cells()).unwrap();
    assert_eq!(overlay.marks[0].as_ref().unwrap().files, [FilePath::from(&*root.join("data.csv"))]);
    ran(&mut notebook, &root, &doc, (1, Mode::Needed));
    assert_eq!(printed(&notebook, &doc), [(1, "3".to_string())]);
    assert_eq!(statuses(&notebook, &doc), ["[3]", "[4]"]);
}

#[test]
fn a_notebook_whose_cells_read_files_does_not_ask_to_repaint_while_idle() {
    let text = "# %%\nrows = open('data.csv').read().split()\n";
    let root = folder("notebook-idle-files", &[("n.py", text), ("data.csv", "a\nb\n")]);
    let (mut notebook, doc) = run(&root, text);
    let data = FilePath::from(&*root.join("data.csv"));
    let read = |n: &NotebookSessions| n.sessions.values().any(|s| s.folders().any(|f| f == data));
    assert!(read(&notebook));
    assert!(work::lock(&notebook.watched).contains(&*FilePath::from(&*root)));
    assert_idle(&mut notebook, &doc);
}

#[test]
fn a_window_with_a_notebook_whose_cells_read_files_stays_idle_after_its_run() {
    let text = "# %%\nrows = open('data.csv').read().split()\n# %%\nprint('rows', len(rows))\n";
    let files = [("n.py", text), ("data.csv", "a\nb\n")];
    let (screen, mut app) = crate::testing::window("rest-notebook", &files);
    // A real server may answer late and wake the window, and this one answers only `initialize`.
    let silent = ["python3", "-c", crate::testing::FAKE, "/dev/null", "plain"];
    crate::testing::serve(&screen, &mut app, Kind::Python, &silent);
    opened(&screen, &mut app, "n.py");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Run All"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("rows 2") && shot.has("Run All"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn an_edited_module_of_the_workspace_is_imported_again_without_a_restart() {
    let text = "# %%\nimport helper\n# %%\nprint(helper.value())\n";
    let module = "def value():\n    return 1\n";
    let root = folder("notebook-module", &[("n.py", text), ("helper.py", module)]);
    let (mut notebook, doc) = run(&root, text);
    assert_eq!(printed(&notebook, &doc), [(1, "1".to_string())]);
    touched(&notebook, &root.join("helper.py"), "def value():\n    return 2\n");
    pumped(&mut notebook, &doc, |n, d| statuses(n, d) == ["[1] stale", "[2] stale"]);
    ran(&mut notebook, &root, &doc, (1, Mode::Needed));
    assert_eq!(printed(&notebook, &doc), [(1, "2".to_string())]);
}

/// Runs a notebook of `text` in `root` whose results are cached in `results` after any time.
fn caching(root: &Path, text: &str, results: &Path) -> (NotebookSessions, Doc) {
    let (mut notebook, doc) = (NotebookSessions::default(), doc(text));
    notebook.results = Some(results.to_path_buf());
    let mut session = Session::new(root.to_path_buf(), root.join("n.py"), &Limits::default());
    session.cache_after = Duration::ZERO;
    notebook.sessions.insert(doc.id(), session);
    started(&mut notebook, root, &doc, (None, Mode::All));
    finished(&mut notebook, &doc);
    (notebook, doc)
}

#[test]
fn a_slow_cell_that_only_assigns_is_loaded_from_the_cache_when_python_lacks_its_names() {
    let text = "# %%\nimport os\nstamp = os.urandom(8).hex()\n# %%\nprint(stamp)\n";
    let root = folder("notebook-cache", &[("n.py", text)]);
    let results = folder("notebook-cache-results", &[]);
    let (mut notebook, doc) = caching(&root, text, &results);
    let first = printed(&notebook, &doc)[0].1.clone();
    let start = Instant::now();
    while std::fs::read_dir(&results).unwrap().count() == 0 {
        assert!(start.elapsed() < Duration::from_secs(60), "nothing was cached");
        std::thread::sleep(Duration::from_millis(5));
    }
    notebook.clear(doc.id());
    ran(&mut notebook, &root, &doc, (1, Mode::Needed));
    assert_eq!(statuses(&notebook, &doc), ["[1] cached", "[2]"]);
    assert_eq!(printed(&notebook, &doc), [(1, first.clone())]);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    finished(&mut notebook, &doc);
    assert_ne!(printed(&notebook, &doc), [(1, first)]);
    assert_eq!(statuses(&notebook, &doc), ["[3]", "[4]"]);
}

#[test]
fn a_cell_that_writes_a_file_or_changes_a_name_is_never_cached() {
    let text = "# %%\nopen('out.txt', 'w').write('x')\nx = 1\n# %%\nitems = []\nitems.append(1)\n";
    let root = folder("notebook-uncached", &[("n.py", text)]);
    let results = folder("notebook-uncached-results", &[]);
    caching(&root, text, &results);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(std::fs::read_dir(&results).unwrap().count(), 0);
}

/// Writes a notebook of many quick cells and then a slow last cell.
fn long_notebook() -> String {
    let mut text: String = (0..40).map(|k| format!("# %%\nx{k} = {k}\n\n")).collect();
    text.push_str("# %% Slow\nimport time\ntime.sleep(3)\nprint('end')\n");
    text
}

/// Whether `text` is drawn inside the cells' pane of `screen`, and not cut off past its edges.
fn in_view(shot: &Screenshot, text: &str) -> bool {
    shot.texts.iter().any(|p| p.text == text && p.rect.top() >= 36.0 && p.rect.bottom() <= 814.0)
}

/// Folds the section that the title `title` of the notebook in `app` heads.
fn fold(screen: &Screen, app: &mut crate::window::Root, title: &str, count: &str) {
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let over = shot.find(title).rect.center();
    screen.draw(vec![egui::Event::PointerMoved(over)], |ui| app.draw(ui));
    click_on(screen, app, count);
}

#[test]
fn a_titles_toggle_folds_its_section_to_the_title_and_the_count_of_its_cells() {
    let text = "# %% Setup\nx = 1\n\n# %%\ny = 2\n\n# %% Next\nz = 3\n";
    let (screen, mut app) = opened_notebook("notebook-fold", text);
    draw_until(&screen, &mut app, |shot| in_view(shot, "y = 2"));
    fold(&screen, &mut app, "Setup", "2 cells");
    let shot = screen.draw(vec![egui::Event::PointerGone], |ui| app.draw(ui));
    assert!(!in_view(&shot, "x = 1") && !in_view(&shot, "y = 2"), "{shot:?}");
    assert!(in_view(&shot, "z = 3") && shot.has("2 cells"), "{shot:?}");
    screen.draw(shot.click("2 cells"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| in_view(shot, "y = 2"));
}

#[test]
fn option_command_brackets_fold_and_unfold_the_section_of_the_cell_typed_in() {
    let text = "# %% Setup\nx = 1\n\n# %%\ny = 2\n\n# %% Next\nz = 3\n";
    let (screen, mut app) = opened_notebook("notebook-fold-keys", text);
    click_on(&screen, &mut app, "y = 2");
    let both = Modifiers::ALT | Modifiers::COMMAND;
    keyed(&screen, &mut app, &[egui::Key::OpenBracket], both);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!in_view(&shot, "y = 2") && shot.has("2 cells"), "{shot:?}");
    keyed(&screen, &mut app, &[egui::Key::CloseBracket], both);
    draw_until(&screen, &mut app, |shot| in_view(shot, "y = 2"));
}

#[test]
fn option_arrows_move_a_cell_past_a_folded_section_whole_and_it_stays_folded() {
    let text = "# %% A\nx = 1\n\n# %% B\ny = 2\n\n# %%\nz = 3\n\n# %% C\nw = 4\n";
    let (screen, mut app) = opened_notebook("notebook-fold-move", text);
    fold(&screen, &mut app, "B", "2 cells");
    let shot = screen.draw(vec![egui::Event::PointerGone], |ui| app.draw(ui));
    screen.draw(shot.click("x = 1"), |ui| app.draw(ui));
    keyed(&screen, &mut app, &[egui::Key::ArrowDown], Modifiers::ALT);
    let moved = "# %% B\ny = 2\n\n# %%\nz = 3\n\n# %% A\nx = 1\n\n# %% C\nw = 4\n";
    assert_eq!(doc_text(&app, "n.py"), moved);
    keyed(&screen, &mut app, &[egui::Key::ArrowUp], Modifiers::ALT);
    assert_eq!(doc_text(&app, "n.py"), text);
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::PointerGone]]);
    assert!(!in_view(&shot, "y = 2") && shot.has("2 cells"), "{shot:?}");
}

#[test]
fn a_folded_markdown_heading_moved_from_its_menu_takes_its_section_and_stays_folded() {
    let text = "# %% [markdown]\n# ## B\n\n# %%\ny = 2\n\n# %% [markdown]\n# ## C\n";
    let (screen, mut app) = opened_notebook("notebook-fold-heading", text);
    fold(&screen, &mut app, "B", "1 cell");
    picked(&screen, &mut app, "B", "Move Cell Down");
    let moved = "# %% [markdown]\n# ## C\n# %% [markdown]\n# ## B\n\n# %%\ny = 2\n\n";
    assert_eq!(doc_text(&app, "n.py"), moved);
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::PointerGone], Vec::new()]);
    assert!(!in_view(&shot, "y = 2") && shot.has("1 cell"), "{shot:?}");
}

#[test]
fn a_failure_in_a_folded_section_unfolds_it() {
    let text = "# %% Setup\nx = 1\n\n# %%\nraise ValueError('boom')\n";
    let (screen, mut app) = opened_notebook("notebook-fold-failed", text);
    fold(&screen, &mut app, "Setup", "2 cells");
    let shot = screen.draw(vec![egui::Event::PointerGone], |ui| app.draw(ui));
    assert!(!in_view(&shot, "raise ValueError('boom')"), "{shot:?}");
    screen.draw(shot.click("Run All"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.starts("ValueError: boom"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(in_view(&shot, "raise ValueError('boom')"), "{shot:?}");
}

#[test]
fn run_all_follows_the_running_cell_until_the_reader_scrolls() {
    let text = long_notebook();
    let (screen, mut app) = opened_notebook("notebook-follow", &text);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!in_view(&shot, "time.sleep(3)"));
    screen.draw(shot.click("Run All"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| in_view(shot, "time.sleep(3)"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let over = egui::pos2(250.0, shot.at("time.sleep(3)").y);
    screen.draw(vec![egui::Event::PointerMoved(over), wheel(100_000.0)], |ui| app.draw(ui));
    // The run goes on out of view once the reader has scrolled, and the status line still names its cell.
    draw_until(&screen, &mut app, |shot| shot.starts("Running Slow"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!in_view(&shot, "time.sleep(3)"), "{shot:?}");
    let name = shot.texts.iter().find(|p| p.text.starts_with("Running Slow")).unwrap();
    screen.draw(ui::testing::click(name.rect.center()), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| in_view(shot, "time.sleep(3)"));
    draw_until(&screen, &mut app, |shot| in_view(shot, "end"));
}

#[test]
fn run_cell_brings_its_cell_into_view_where_it_is_off_screen() {
    let text = long_notebook();
    let (screen, mut app) = opened_notebook("notebook-bring", &text);
    let path = app.at("n.py");
    let at = text.find("print('end')").unwrap();
    app.text(&path).set_selection((at, at));
    click_on(&screen, &mut app, "Run Cell");
    draw_until(&screen, &mut app, |shot| in_view(shot, "time.sleep(3)"));
    draw_until(&screen, &mut app, |shot| in_view(shot, "end") && shot.has("Run All"));
}

#[test]
fn the_spine_is_in_the_accent_only_into_the_cell_running() {
    let text = "# %%\nx = 1\n# %%\ny = 2\n# %%\nimport time\ntime.sleep(1)\n";
    let (root, mut notebook, doc) = fresh("notebook-spine-running", text);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    let stretches = |n: &NotebookSessions| {
        n.overlay(&doc, doc.cells()).map(|o| o.stretches).unwrap_or_default()
    };
    pumped(&mut notebook, &doc, |n, _| stretches(n).last() == Some(&ui::code::Spine::Running));
    use ui::code::Spine::{Passed, Rest, Running};
    assert_eq!(stretches(&notebook), [Rest, Passed, Running]);
    finished(&mut notebook, &doc);
    assert_eq!(stretches(&notebook), [Rest, Passed, Passed]);
}

#[test]
fn a_right_click_on_a_cells_key_offers_its_runs_in_either_view() {
    let text = "# %% One\nprint('one')\n\n# %% Two\nprint('two')\n";
    let (screen, mut app) = opened_notebook("notebook-key-menu", text);
    for view in [Some(&CELLS), None] {
        app.window.tabs.tab_mut(app.view("n.py")).unwrap().preview = view;
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let shot = frames(&screen, &mut app, vec![shot.click("Clear")]);
        let last = shot.texts.iter().rfind(|p| p.text == ui::icon::PLAY).unwrap().rect.center();
        screen.draw(ui::testing::right_click(last), |ui| app.draw(ui));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let runs = ["Run", "Run only this cell", "Run Above", "Run Below", "Clear Cell", "⇧⏎"];
        assert!(
            runs.iter().all(|r| shot.has(r)),
            "{:?}: {:?}",
            view.map(|v| v.command),
            shot.texts()
        );
        screen.draw(shot.click("Run Above"), |ui| app.draw(ui));
        draw_until(&screen, &mut app, |shot| shot.has("one") && !shot.has("Stop"));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(!shot.has("two"), "{:?}: {:?}", view.map(|v| v.command), shot.texts());
    }
}

#[test]
fn a_notebook_cell_completes_by_the_files_server_and_its_import_goes_in_the_first_cell() {
    let (screen, mut app, log) =
        completing("n.py", "# %% One\nimport numpy as np\n\n# %% Two\nnp\n");
    let code = cell_text(&app, &app.at("n.py"), 1);
    let text = dot_and_pick(&screen, &mut app, &log, "n.py", code);
    assert_eq!(text, "import math\n# %% One\nimport numpy as np\n\n# %% Two\nnp.sort\n");
}

#[test]
fn a_jupyter_notebook_is_served_as_its_python_text_without_its_magics_and_completes_in_a_cell() {
    let cell = |source: &str| json!({"cell_type": "code", "metadata": {}, "outputs": [], "execution_count": null, "source": source});
    let notebook = ipynb(json!([cell("%matplotlib inline\nimport numpy as np"), cell("np")]));
    let (screen, mut app, log) = completing("n.ipynb", &notebook);
    let opened = &logged(&log, "textDocument/didOpen")[0]["params"]["textDocument"];
    let python = doc_text(&app, "n.ipynb");
    assert!(opened["uri"].as_str().unwrap().ends_with("/n.ipynb.py"), "{opened}");
    assert_eq!(
        opened["text"].as_str().unwrap(),
        (Kind::codec("n.ipynb").unwrap().server_text)(&python)
    );
    assert!(!opened["text"].as_str().unwrap().contains("%matplotlib"));
    let code = cell_text(&app, &app.at("n.ipynb"), 1);
    let text = dot_and_pick(&screen, &mut app, &log, "n.ipynb", code);
    assert_eq!(text, format!("import math\n{}", python.replacen("\nnp\n", "\nnp.sort\n", 1)));
    let changed = sent(&screen, &mut app, &log, "textDocument/didChange", 1);
    let whole = &changed["params"]["contentChanges"][0];
    assert!(
        whole.get("range").is_none() && !whole["text"].as_str().unwrap().contains("%matplotlib"),
        "{whole}"
    );
}

#[test]
fn cells_keep_their_ids_through_typing_above_them_undo_and_a_reload_of_the_same_text() {
    let text = "# %% A\nx = 1\n# %% B\ny = 2\n";
    let root = folder("notebook-ids", &[("n.py", text)]);
    let mut doc = Doc::read(&root, "n.py").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let ids = |doc: &Text| -> Vec<_> {
        doc.cells().iter().filter(|c| !c.head.is_empty()).map(|c| c.id).collect()
    };
    let before = ids(&doc);
    assert_eq!(before.len(), 2);
    for key in "import os\n".chars().rev() {
        doc.splice(0..0, &key.to_string());
    }
    assert_eq!(ids(&doc), before, "after typing");
    for _ in 0..10 {
        doc.undo(false);
    }
    assert_eq!(doc.text().to_string(), text);
    assert_eq!(ids(&doc), before, "after undo");
    doc.reload(text.to_string());
    assert_eq!(ids(&doc), before, "after a reload");
}

#[test]
fn a_renamed_notebook_keeps_its_session_and_folds_until_it_closes() {
    let text = "# %% Setup\nx = 1\n\n# %%\ny = 2\n\n# %% Next\nz = 3\n";
    let (screen, mut app) = opened_in("nb-rename", &[("a.py", text)], "a.py");
    fold(&screen, &mut app, "Setup", "2 cells");
    let (old, new) = (app.at("a.py"), app.at("b.py"));
    let (id, _) = with_session(&mut app, &old);
    crate::testing::rename(&old, &new);
    app.renamed(&screen.ctx, &old, &new);
    let shot = frames(&screen, &mut app, vec![vec![egui::Event::PointerGone]]);
    assert!(!in_view(&shot, "y = 2") && shot.has("2 cells"), "{shot:?}");
    assert!(app.extensions.notebook.sessions.contains_key(&id));
    app.window.close_tab(app.view(&new));
    frames(&screen, &mut app, vec![Vec::new()]);
    assert!(
        app.extensions.notebook.sessions.is_empty() && app.extensions.notebook.folded.is_empty()
    );
}

/// Starts a notebook session for the document of `path`, and returns the document's id and version.
fn with_session(app: &mut crate::window::Root, path: &str) -> (crate::document::DocId, i32) {
    let doc = app.tabs.doc(path).unwrap();
    let (id, version, root) = (doc.id(), doc.version(), app.root().to_path_buf());
    let session = Session::new(root, Path::new(path).to_path_buf(), &app.shared.limits);
    app.extensions.notebook.sessions.insert(id, session);
    (id, version)
}

#[test]
fn a_reload_from_disk_keeps_the_document_its_session_and_its_place_in_its_server() {
    let (screen, mut app, log) = crate::testing::served("x = 1\n", "listen", "{}");
    let path = app.at("a.py");
    let (id, version) = with_session(&mut app, &path);
    saved_later(Path::new(&path), "x = 2\n");
    crate::testing::notice(&app, "a.py");
    crate::testing::until(&screen, &mut app, |app| {
        app.tabs.doc(&path).unwrap().text() == "x = 2\n"
    });
    let changed = crate::testing::sent(&screen, &mut app, &log, "textDocument/didChange", 1);
    let doc = app.tabs.doc(&path).unwrap();
    assert_eq!(
        (doc.id(), changed["params"]["textDocument"]["version"].as_i64()),
        (id, Some(i64::from(doc.version())))
    );
    assert!(doc.version() > version && app.extensions.notebook.sessions.contains_key(&id));
    assert!(crate::testing::logged(&log, "textDocument/didClose").is_empty());
    assert_eq!(crate::testing::logged(&log, "textDocument/didOpen").len(), 1);
}

#[test]
fn a_change_of_kind_keeps_the_document_its_session_and_its_versions() {
    let (screen, mut app, log) = crate::testing::served("x = 1\n", "listen", "{}");
    let path = app.at("a.py");
    let (id, version) = with_session(&mut app, &path);
    app.tabs.doc_mut(&path).unwrap().choose(None);
    crate::testing::sent(&screen, &mut app, &log, "textDocument/didClose", 1);
    let doc = app.tabs.doc(&path).unwrap();
    assert_eq!((doc.id(), doc.version()), (id, version));
    assert!(app.extensions.notebook.sessions.contains_key(&id));
}

#[test]
fn a_save_as_keeps_the_document_and_its_session_and_opens_it_at_its_version() {
    let (screen, mut app, log) = crate::testing::served("x = 1\n", "listen", "{}");
    crate::testing::untitled(&screen, &mut app, "y = 2\n");
    let untitled = app.tabs.active_path().unwrap().to_string();
    let (id, version) = with_session(&mut app, &untitled);
    let path = app.at("b.py");
    std::fs::write(&path, "").unwrap();
    let view = app.tabs.active_tab().unwrap().id();
    app.files().1.save_as(view, &path);
    let opened = crate::testing::sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    assert!(opened["params"]["textDocument"]["uri"].as_str().unwrap().ends_with("/b.py"));
    assert_eq!(opened["params"]["textDocument"]["version"].as_i64(), Some(i64::from(version)));
    assert_eq!(app.tabs.doc(&path).unwrap().id(), id);
    assert!(app.extensions.notebook.sessions.contains_key(&id));
}

/// Clicks the cell of `code` of a notebook of `text` in each view and does `act`, and types `z` once it shows `until`.
///
/// It gives the text before the `z` and the cell that the `z` went in.
fn act_in_either_view(
    name: &str,
    text: &str,
    (code, until): (&str, &str),
    act: impl Fn(&Screen, &mut crate::window::Root),
) -> Vec<(String, Option<usize>)> {
    let mut seen = Vec::new();
    for (k, view) in [Some(&CELLS), None].into_iter().enumerate() {
        let (screen, mut app) = opened_notebook(&format!("{name}-{k}"), text);
        let path = app.at("n.py");
        app.window.tabs.tab_mut(app.view("n.py")).unwrap().preview = view;
        click_on(&screen, &mut app, code);
        act(&screen, &mut app);
        draw_until(&screen, &mut app, |shot| shot.has(until) && !shot.has("Stop"));
        frames(&screen, &mut app, vec![Vec::new(); 3]);
        let after = doc_text(&app, "n.py");
        frames(&screen, &mut app, vec![vec![egui::Event::Text("z".into())], Vec::new()]);
        let doc = app.tabs.doc(&path).unwrap();
        let typed = doc.text().to_string().find('z').map(|at| doc.text().byte_to_char(at));
        let cell = typed.and_then(|at| crate::features::notebook::containing(doc.cells(), at));
        seen.push((after, cell));
    }
    seen
}

/// Presses `key` in the cell of `code` of a notebook of `text` in each view, through [`act_in_either_view`].
fn run_key_in_either_view(
    name: &str,
    text: &str,
    code: (&str, &str),
    key: egui::Event,
) -> Vec<(String, Option<usize>)> {
    act_in_either_view(name, text, code, |screen, app| {
        screen.draw(vec![key.clone()], |ui| app.draw(ui));
    })
}

#[test]
fn command_return_in_a_cell_runs_it_and_leaves_the_caret_in_it_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n\n# %%\ny = 2\n";
    let key = ui::testing::key(egui::Key::Enter, Modifiers::COMMAND);
    for seen in
        run_key_in_either_view("notebook-command-return", text, ("print('two')", "two"), key)
    {
        assert_eq!(seen, (text.to_string(), Some(1)));
    }
}

#[test]
fn option_return_in_a_cell_runs_it_and_adds_a_cell_under_it_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n\n# %%\ny = 2\n";
    let added = "# %%\nx = 'one'\n\n# %%\nprint('two')\n\n# %%\n\n# %%\ny = 2\n";
    let key = ui::testing::key(egui::Key::Enter, Modifiers::ALT);
    for seen in run_key_in_either_view("notebook-option-return", text, ("print('two')", "two"), key)
    {
        assert_eq!(seen, (added.to_string(), Some(2)));
    }
}

#[test]
fn shift_return_in_a_cell_runs_it_and_moves_to_the_next_even_where_it_fails_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\nraise ValueError\n\n# %%\ny = 2\n";
    let key = ui::testing::key(egui::Key::Enter, Modifiers::SHIFT);
    for seen in
        run_key_in_either_view("notebook-shift-return", text, ("print('two')", "ValueError"), key)
    {
        assert_eq!(seen, (text.to_string(), Some(2)));
    }
}

#[test]
fn a_click_at_the_start_of_a_cell_puts_the_tabs_caret_there() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n";
    let (screen, mut app) = opened_notebook("notebook-click-caret", text);
    let path = app.at("n.py");
    click_on(&screen, &mut app, "print('two')");
    frames(&screen, &mut app, vec![Vec::new()]);
    let at = text.find("print").unwrap();
    assert_eq!(selection(&app, &path), (at, at));
}

#[test]
fn run_cell_moves_to_the_next_cell_as_shift_return_does_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n\n# %%\ny = 2\n";
    let run =
        |screen: &Screen, app: &mut crate::window::Root| _ = click_on(screen, app, "Run Cell");
    for seen in act_in_either_view("notebook-run-cell", text, ("print('two')", "two"), run) {
        assert_eq!(seen, (text.to_string(), Some(2)));
    }
}

#[test]
fn run_cell_in_the_last_cell_runs_it_and_adds_a_cell_after_it_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n";
    let run =
        |screen: &Screen, app: &mut crate::window::Root| _ = click_on(screen, app, "Run Cell");
    for (after, caret) in
        act_in_either_view("notebook-run-cell-last", text, ("print('two')", "two"), run)
    {
        assert_eq!(after, format!("{text}\n# %%\n\n"));
        assert_eq!(caret, Some(2));
    }
}

#[test]
fn run_cell_selects_the_next_cell_and_clear_keeps_the_selection() {
    let text = "# %%\nprint('one')\n\n# %% [markdown]\n# Some *notes*\n";
    let (screen, mut app) = opened_notebook("notebook-run-advances", text);
    let at = text.find("print").unwrap();
    app.text("n.py").set_selection((at, at));
    click_on(&screen, &mut app, "Run Cell");
    draw_until(&screen, &mut app, |shot| shot.has("one") && shot.has("Some *notes*"));
    click_on(&screen, &mut app, "Clear");
    draw_until(&screen, &mut app, |shot| !shot.has("one"));
    assert!(screen.draw(Vec::new(), |ui| app.draw(ui)).has("Some *notes*"));
}

/// Clicks the run key of the cell whose line shows `line`.
fn click_key(line: &str) -> impl Fn(&Screen, &mut crate::window::Root) + '_ {
    move |screen, app| {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let y = shot.at(line).y;
        let off = |p: &&ui::testing::Text| (p.rect.center().y - y).abs();
        let keys = shot.texts.iter().filter(|p| p.text == ui::icon::PLAY);
        let key = keys.min_by(|a, b| off(a).total_cmp(&off(b))).unwrap();
        screen.draw(ui::testing::click(key.rect.center()), |ui| app.draw(ui));
    }
}

#[test]
fn a_click_on_a_cells_key_runs_it_and_leaves_the_caret_in_it_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n\n# %%\ny = 2\n";
    let click = click_key("print('two')");
    for seen in act_in_either_view("notebook-key-click", text, ("print('two')", "two"), click) {
        assert_eq!(seen, (text.to_string(), Some(1)));
    }
}

#[test]
fn a_click_on_the_key_of_another_cell_runs_it_and_puts_the_caret_in_it_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n\n# %%\nprint('three')\n";
    let click = click_key("print('three')");
    for seen in act_in_either_view("notebook-other-key", text, ("print('two')", "three"), click) {
        assert_eq!(seen, (text.to_string(), Some(2)));
    }
}

#[test]
fn shift_return_in_the_last_cell_runs_it_and_adds_a_cell_after_it_in_either_view() {
    let text = "# %%\nx = 'one'\n\n# %%\nprint('two')\n";
    let key = ui::testing::key(egui::Key::Enter, Modifiers::SHIFT);
    for (after, caret) in
        run_key_in_either_view("notebook-shift-last", text, ("print('two')", "two"), key)
    {
        assert_eq!(after, format!("{text}\n# %%\n\n"));
        assert_eq!(caret, Some(2));
    }
}

#[test]
fn a_notebooks_actions_stand_in_a_row_that_shows_its_path_once_however_wide_the_window() {
    let (wide, mut app) = opened_notebook("notebook-row", "# %%\nprint('hi')\n");
    let band = ui::Theme::dark().page_header();
    let top = |shot: &ui::testing::Screenshot, text: &str| {
        shot.texts.iter().find(|p| p.text.contains(text)).map(|p| p.rect.center().y)
    };
    let paths = |shot: &ui::testing::Screenshot| {
        shot.texts.iter().filter(|p| p.text.ends_with(" / n.py")).count()
    };
    let shot = wide.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.at("Run All").y > band && shot.at("Clear").y > band, "{shot:?}");
    assert!(shot.has("Notebook") && shot.at("Code").y < band, "the toggle keeps its names");
    assert_eq!(paths(&shot), 1, "the row shows the path in place of the page");
    let (path, cell) = (top(&shot, " / n.py"), top(&shot, "print"));
    assert!(cell.is_some(), "{shot:?}");
    let narrow = ui::testing::Screen::new(egui::vec2(560.0, 600.0));
    let shot = narrow.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.at("Run All").y > band, "{shot:?}");
    assert_eq!(paths(&shot), 1);
    assert_eq!((top(&shot, " / n.py"), top(&shot, "print")), (path, cell), "nothing moves");
}

#[test]
fn a_notebook_runs_the_python_of_its_context() {
    let root = folder("notebook-context", &[("venv-ml/pyvenv.cfg", "version = 3.10.14\n")]);
    let env = root.join("venv-ml");
    let bin = env.join(crate::drivers::python::env::BIN);
    let program = bin.join(format!("{}{EXE_SUFFIX}", crate::system::PYTHON));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(&program, "").unwrap();
    let python = kernel::Python::new(Some(Kind::Python), (&root, Some(&env)));
    assert_eq!(python.program, crate::workspace::paths::native(&program));
    assert!(python.env.contains(&("VIRTUAL_ENV".into(), crate::workspace::paths::native(&env))));
}
