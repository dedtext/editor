use std::sync::Arc;

use ui::code::HoverDoc;

use super::*;
use crate::features::notebook::kernel::Variable;
use crate::features::notebook::variables;

/// A notebook whose cells bind a table that answers as a data frame does, a list, a number and a function.
const NAMES: &str = "\
# %%
import json


class Frame:
    def __init__(self, rows, columns):
        self.data, self.columns, self.shape = rows, columns, (1204, len(columns))

    def head(self, n):
        return Frame(self.data[:n], self.columns)

    def itertuples(self, index=True, name=None):
        return ((k, *row) for k, row in enumerate(self.data))


df = Frame([(\"tiny\", 0.41), (\"base\", 0.58)], [\"model\", \"score\"])
paths = [\"a.json\", \"b.json\"]
threshold = 0.35


def double(x):
    return x * 2


dumped = json.dumps
";

/// Runs [`NAMES`] in a folder inspected `name` until the kernel has listed its names.
fn inspected(name: &str) -> (NotebookSessions, Doc) {
    let (_, mut notebook, doc) = ran_all(name, NAMES);
    let has_threshold = |n: &NotebookSessions, d: &Doc| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "threshold")
    };
    pumped(&mut notebook, &doc, has_threshold);
    (notebook, doc)
}

/// Finds the variable `name` that the kernel of `doc` listed.
fn variable<'a>(notebook: &'a NotebookSessions, doc: &Doc, name: &str) -> &'a kernel::Variable {
    let variables = &notebook.sessions[&doc.id()].variables;
    variables.iter().find(|v| v.name == name).unwrap_or_else(|| panic!("{name} in {variables:?}"))
}

/// Locates `word` in `doc` by chars past `n` earlier copies.
fn word(doc: &Doc, word: &str, n: usize) -> std::ops::Range<usize> {
    let text = doc.text().to_string();
    let at = text.match_indices(word).nth(n).expect("the word").0;
    let start = text[..at].chars().count();
    start..start + word.chars().count()
}

#[test]
fn python_lists_the_first_rows_of_a_table_and_of_a_list_with_their_sizes() {
    let (notebook, doc) = inspected("notebook-variables");
    let df = variable(&notebook, &doc, "df");
    let sample = df.sample.as_deref().expect("the rows of df");
    assert_eq!((df.kind.as_str(), df.size.as_str()), ("Frame", "1,204 × 2"));
    assert_eq!(sample.columns, ["model", "score"]);
    assert_eq!(sample.rows[0], ("0".to_string(), vec!["tiny".to_string(), "0.41".to_string()]));
    assert_eq!((sample.rows.len(), sample.total), (2, 1204));
    let paths = variable(&notebook, &doc, "paths");
    let items = paths.sample.as_deref().expect("the items of paths");
    assert_eq!(items.columns, ["str"]);
    assert_eq!(items.rows[1], ("1".to_string(), vec!["'b.json'".to_string()]));
    assert_eq!((paths.size.as_str(), items.items), ("2 items", true));
    assert!(variable(&notebook, &doc, "threshold").children.is_empty());
}

#[test]
fn a_card_adds_the_kernels_value_but_not_to_a_function_or_an_attribute() {
    let (notebook, doc) = inspected("notebook-valued");
    let server =
        Arc::new(HoverDoc { header: "x".into(), doc: "Docs.".into(), ..HoverDoc::default() });
    let valued = |range| notebook.valued(&doc, &range, Some(&server));
    let threshold = valued(word(&doc, "threshold", 0)).expect("the card of threshold");
    assert_eq!((threshold.note.as_str(), threshold.doc.as_str()), ("= 0.35", "Docs."));
    let df = valued(word(&doc, "df", 0)).expect("the card of df");
    assert_eq!((df.note.as_str(), df.doc.as_str()), ("1,204 × 2", ""));
    assert_eq!(df.sample.as_ref().map(|s| s.rows.len()), Some(2));
    let paths = valued(word(&doc, "paths", 0)).expect("the card of paths");
    let rows = paths.sample.as_ref().map(|s| s.rows.clone()).unwrap_or_default();
    assert_eq!(rows[1], ("1".to_string(), vec!["'b.json'".to_string()]));
    assert!(valued(word(&doc, "double", 0)).is_none(), "a function's card has a value");
    assert!(valued(word(&doc, "dumps", 0)).is_none(), "an attribute's card has a value");
    let again = valued(word(&doc, "df", 0)).expect("the card of df");
    assert!(Arc::ptr_eq(&again, &valued(word(&doc, "df", 0)).unwrap()), "the card is made again");
}

#[test]
fn the_variables_key_opens_a_tab_beside_the_notebook_that_lists_the_kernels_names() {
    let text = "# %%\ncount = 41\n\n# %%\nwords = ['a', 'b']\n";
    let (screen, mut app) = opened_notebook("notebook-variables-tab", text);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| {
        shot.has("[2] ") || shot.texts().iter().any(|w| w.starts_with("[2]"))
    });
    click_on(&screen, &mut app, "Variables");
    draw_until(&screen, &mut app, |shot| {
        let sized = shot.has("2 items");
        shot.has("Variables: n.py") && shot.has("count") && shot.has("41") && sized
    });
    let panes = app.window.tabs.panes();
    assert_eq!(panes.len(), 2);
    let names = |tab: &crate::window::Tab| tab.preview_tab && variables::is(tab.preview);
    assert!(panes[1].tabs.iter().any(names), "the pane at the right has no Variables tab");
}

#[test]
fn hovering_a_name_in_a_notebooks_cells_shows_the_servers_card() {
    let (screen, mut app, _) =
        crate::testing::served("# %%\ndef double(x):\n    return x * 2\n", "listen", "{}");
    draw_until(&screen, &mut app, |shot| shot.has("def double(x):"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.texts().iter().any(|text| text.contains("# %%")), "the notebook shows its code");
    let pos = crate::testing::char_pos(&shot, "def double(x):", 6);
    screen.draw(vec![egui::Event::PointerMoved(pos)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Doubles its argument."));
}

/// A notebook whose cells bind a table of many rows and a dict of a dict and the table.
///
/// The table answers as a data frame does.
const NESTED: &str = "\
# %%
class Frame:
    def __init__(self, data, columns, start=0):
        self.data, self.columns, self.start = data, columns, start
        self.shape = (len(data), len(columns))

    def head(self, n):
        return Frame(self.data[:n], self.columns)

    def __getitem__(self, part):
        return Frame(self.data[part], self.columns, self.start + part.start)

    def itertuples(self, index=True, name=None):
        return ((k, *row) for k, row in enumerate(self.data, self.start))


runs = Frame([(f\"m{k}\", k) for k in range(1000)], [\"model\", \"step\"])
config = {\"paths\": {\"train\": \"a.csv\", \"test\": \"b.csv\"}, \"runs\": runs}
";

#[test]
fn a_member_below_the_first_level_and_a_tables_later_rows_are_read_once_asked_for() {
    let (_, mut notebook, doc) = ran_all("notebook-members", NESTED);
    let has_config = |n: &NotebookSessions, d: &Doc| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "config")
    };
    pumped(&mut notebook, &doc, has_config);
    let config = variable(&notebook, &doc, "config");
    let opens: Vec<_> = config.children.iter().map(|c| (c.name.as_str(), c.opens)).collect();
    assert_eq!(opens, [("'paths'", true), ("'runs'", true)]);
    assert!(config.children[0].children.is_empty(), "the second level came with the first");
    let session = notebook.sessions.get_mut(&doc.id()).unwrap();
    session.ask_member("config", &[0]);
    session.ask_member("config", &[1]);
    let replied = |n: &NotebookSessions, d: &Doc| {
        let session = &n.sessions[&d.id()];
        session.member("config", &[0]).is_some() && session.member("config", &[1]).is_some()
    };
    pumped(&mut notebook, &doc, replied);
    let session = &notebook.sessions[&doc.id()];
    let paths = session.member("config", &[0]).unwrap();
    let names: Vec<_> =
        paths.children.iter().map(|c| (c.name.as_str(), c.value.as_str())).collect();
    assert_eq!(names, [("'train'", "'a.csv'"), ("'test'", "'b.csv'")]);
    let table = session.member("config", &[1]).unwrap().sample.clone().expect("the rows of runs");
    assert_eq!(table.total, 1000);
    let reply = session.fetcher().expect("a kernel").rows("runs", 600..603);
    let start = std::time::Instant::now();
    let rows = loop {
        notebook.pump(&context(), |id| (id == doc.id()).then_some(&doc));
        if let Ok(found) = reply.try_recv() {
            break found.expect("the rows of runs");
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the rows did not arrive in time");
        std::thread::sleep(Duration::from_millis(5));
    };
    let firsts: Vec<_> =
        rows.rows.iter().map(|(label, cells)| (label.as_str(), cells[0].as_str())).collect();
    assert_eq!(firsts, [("600", "m600"), ("601", "m601"), ("602", "m602")]);
}

#[test]
fn open_as_tab_shows_a_tables_rows_past_its_first_in_a_tab_that_pops_out() {
    let (screen, mut app) = opened_notebook("notebook-table-tab", NESTED);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.starts_with("[1]")));
    click_on(&screen, &mut app, "Variables");
    draw_until(&screen, &mut app, |shot| shot.has("runs"));
    click_on(&screen, &mut app, "runs");
    draw_until(&screen, &mut app, |shot| shot.has("Open as Tab"));
    click_on(&screen, &mut app, "Open as Tab");
    draw_until(&screen, &mut app, |shot| shot.has("m12"));
    let path = app.window.tabs.active_path().cloned().unwrap_or_default();
    assert_eq!(app.extensions.notebook.table_title(&path), "runs");
    use crate::window::{Command, On};
    let view = app.window.tabs.active().unwrap();
    app.run_command(&screen.ctx, Command::PopOutTab, On::View(view));
    assert!(app.window.tabs.popout_of(view).is_some());
    draw_until(&screen, &mut app, |shot| shot.has("m12"));
}

#[test]
fn a_tables_rows_and_a_names_members_are_read_while_a_cell_runs() {
    let text = format!(
        "{NESTED}# %%\nimport os, time\nwhile not os.path.exists('go'):\n    time.sleep(0.01)\n"
    );
    let (root, mut notebook, doc) = fresh("notebook-table-busy", &text);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    pumped(&mut notebook, &doc, |n, d| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "config")
    });
    notebook.sessions.get_mut(&doc.id()).unwrap().ask_member("config", &[0]);
    let reply = notebook.sessions[&doc.id()].fetcher().expect("a kernel").rows("runs", 600..601);
    let mut rows = None;
    let start = std::time::Instant::now();
    while rows.is_none() || notebook.sessions[&doc.id()].member("config", &[0]).is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "no reply while the cell ran");
        notebook.pump(&context(), |id| (id == doc.id()).then_some(&doc));
        rows = rows.or_else(|| reply.try_recv().ok());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(notebook.running(doc.id()), "the run ended before the replies");
    assert_eq!(rows.flatten().expect("the rows of runs").rows[0].1[0], "m600");
    std::fs::write(root.join("go"), "").unwrap();
    finished(&mut notebook, &doc);
}

#[test]
fn a_list_of_mixed_types_opens_to_its_items_and_a_long_list_is_a_table() {
    let text = "# %%\nmixed = [1, 'a']\nsteps = list(range(300))\nlast = 1\n";
    let (_, mut notebook, doc) = ran_all("notebook-plain-lists", text);
    pumped(&mut notebook, &doc, |n, d| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "last")
    });
    let mixed = variable(&notebook, &doc, "mixed");
    assert!(mixed.sample.is_none() && mixed.children.len() == 2, "{mixed:?}");
    let steps = variable(&notebook, &doc, "steps");
    let sample = steps.sample.as_deref().expect("the items of steps");
    assert_eq!((sample.rows.len(), sample.total, steps.size.as_str()), (20, 300, "300 items"));
}

#[test]
fn a_list_of_one_short_type_of_item_names_it_in_its_type() {
    let text = "# %%\nclass Point:\n    pass\n\n\nclass AMuchLongerNameOfAPoint:\n    pass\n\n\n\
                ints = [1, 2]\npoints = {Point(), Point()}\nrecords = [{'a': 1}, {'b': [2]}]\n\
                mixed = [1, 'a']\nlong = [AMuchLongerNameOfAPoint()]\nempty = []\npair = (1, 2)\nlast = 1\n";
    let (_, mut notebook, doc) = ran_all("notebook-item-types", text);
    pumped(&mut notebook, &doc, |n, d| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "last")
    });
    let annotations = ["ints", "points", "records", "mixed", "long", "empty", "pair"]
        .map(|name| variable(&notebook, &doc, name).annotation().into_owned());
    let expected = ["list[int]", "set[Point]", "list[dict]", "list", "list", "list", "tuple"];
    assert_eq!(annotations, expected);
}

#[test]
fn open_as_tab_in_popped_out_variables_opens_the_table_beside_the_notebook() {
    use crate::window::{Command, On};
    let (screen, mut app) = opened_notebook("notebook-table-popout", NESTED);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.starts_with("[1]")));
    click_on(&screen, &mut app, "Variables");
    draw_until(&screen, &mut app, |shot| shot.has("runs"));
    let variables = app.tabs.panes()[1].active_tab().unwrap().id();
    app.run_command(&screen.ctx, Command::PopOutTab, On::View(variables));
    draw_until(&screen, &mut app, |shot| shot.has("runs"));
    click_on(&screen, &mut app, "runs");
    draw_until(&screen, &mut app, |shot| shot.has("Open as Tab"));
    click_on(&screen, &mut app, "Open as Tab");
    draw_until(&screen, &mut app, |shot| shot.has("m12"));
    let path = app.tabs.active_path().cloned().unwrap_or_default();
    assert_eq!(app.extensions.notebook.table_title(&path), "runs");
    assert_eq!((app.tabs.panes().len(), app.tabs.panes()[0].tabs.len()), (1, 2));
    assert!(app.tabs.popout_of(variables).is_some() && !app.tabs.stale(variables));
}

#[test]
fn a_name_that_no_server_documents_has_a_card_of_the_kernels_type_and_value() {
    let (screen, mut app) = opened_notebook("notebook-unserved-card", "# %%\ncount = 41\n");
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.starts_with("[1]")));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let pos = crate::testing::char_pos(&shot, "count = 41", 2);
    screen.draw(vec![egui::Event::PointerMoved(pos)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("count: int") && shot.has("= 41"));
}

#[test]
fn describe_symbol_shows_the_kernels_card_of_the_name_at_the_caret_where_no_server_runs() {
    let (screen, mut app) = opened_notebook("notebook-describe", "# %%\ncount = 41\n");
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.starts_with("[1]")));
    let view = app.tabs.active().unwrap();
    app.tabs.tab_mut(view).unwrap().views.text.selection = (7, 7);
    let describe = crate::window::Command::DescribeSymbol;
    crate::testing::until(&screen, &mut app, |app| app.runs(describe, crate::window::On::Shown));
    app.run_command(&screen.ctx, describe, crate::window::On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("count: int") && shot.has("= 41"));
}

#[test]
fn opening_a_member_in_the_variables_tab_lists_its_own_members() {
    let (screen, mut app) = opened_notebook("notebook-members-tab", NESTED);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.starts_with("[1]")));
    click_on(&screen, &mut app, "Variables");
    draw_until(&screen, &mut app, |shot| shot.has("config"));
    click_on(&screen, &mut app, "config");
    draw_until(&screen, &mut app, |shot| shot.has("'paths'"));
    click_on(&screen, &mut app, "'paths'");
    draw_until(&screen, &mut app, |shot| shot.has("'train'") && shot.has("'a.csv'"));
}

#[test]
fn the_variables_tab_leaves_out_imports_functions_and_classes() {
    let text = "# %%\nimport json\nfrom typing import Literal, Optional\n\nMode = list[Literal['a']]\n\n\nclass Point:\n    pass\n\n\ndef double(x):\n    return x * 2\n\n\ncount = 41\n";
    let (screen, mut app) = opened_notebook("notebook-variables-definitions", text);
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| {
        shot.has("[1] ") || shot.texts().iter().any(|w| w.starts_with("[1]"))
    });
    click_on(&screen, &mut app, "Variables");
    draw_until(&screen, &mut app, |shot| {
        let hidden = ["json", "Point", "double", "Literal", "Optional", "Mode"]
            .iter()
            .all(|name| !shot.texts().contains(name));
        shot.has("Variables: n.py") && shot.has("count") && hidden
    });
}

#[test]
fn run_all_lists_the_names_of_each_cell_before_the_run_ends() {
    let text = "# %%\nfirst = 1\n# %%\nimport os, time\nwhile not os.path.exists('go'):\n    time.sleep(0.01)\n";
    let (root, mut notebook, doc) = fresh("notebook-variables-each-cell", text);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    pumped(&mut notebook, &doc, |n, d| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "first")
    });
    assert!(notebook.running(doc.id()), "the run ended before its names were listed");
    std::fs::write(root.join("go"), "").unwrap();
    finished(&mut notebook, &doc);
}

#[test]
fn a_list_of_records_that_share_their_fields_is_a_table_of_its_fields() {
    let text = "\
# %%
from collections import namedtuple

Point = namedtuple(\"Point\", \"x y\")
runs = [{\"model\": \"tiny\", \"step\": k} for k in range(7)] + [{\"model\": \"base\", \"step\": 7, \"loss\": 0.2}]
points = [Point(1, 2), Point(3, 4)]
mixed = [{\"a\": 1}, {\"b\": 2}, {\"c\": 3}]
";
    let (_, mut notebook, doc) = ran_all("notebook-records", text);
    let has_mixed = |n: &NotebookSessions, d: &Doc| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "mixed")
    };
    pumped(&mut notebook, &doc, has_mixed);
    let runs = variable(&notebook, &doc, "runs");
    let sample = runs.sample.as_deref().expect("the rows of runs");
    assert_eq!(sample.columns, ["model", "step", "loss"]);
    assert_eq!(sample.rows[1], ("1".to_string(), vec!["tiny".into(), "1".into(), String::new()]));
    assert_eq!((sample.rows.len(), sample.total, runs.size.as_str()), (5, 8, "8 items"));
    let reply = notebook.sessions[&doc.id()].fetcher().expect("a kernel").rows("runs", 7..8);
    let start = std::time::Instant::now();
    let rows = loop {
        notebook.pump(&context(), |id| (id == doc.id()).then_some(&doc));
        if let Ok(found) = reply.try_recv() {
            break found.expect("the rows of runs");
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the rows did not arrive in time");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(rows.rows[0].1, ["base", "7", "0.2"]);
    let points = variable(&notebook, &doc, "points").sample.as_deref().expect("the rows of points");
    assert_eq!(points.columns, ["x", "y"]);
    let mixed = variable(&notebook, &doc, "mixed");
    assert!(mixed.sample.is_none() && mixed.children.len() == 3, "{mixed:?}");
}

#[test]
fn a_vector_is_a_table_of_one_column_and_a_cube_is_a_table_of_its_last_axis() {
    let text = "\
# %%
class Array:
    def __init__(self, items):
        self.items = items
        self.shape = (len(items),) + (Array(items[0]).shape if isinstance(items[0], list) else ())

    def __getitem__(self, at):
        found = self.items
        for k in at if isinstance(at, tuple) else (at,):
            found = found[k]
        return Array(found) if isinstance(found, list) else found

    def tolist(self):
        return self.items


class Curve:
    pass


vector = Array([0.5, 1.5, 2.5])
cube = Array([[[0, 1], [2, 3]], [[4, 5], [6, 7]]])
curve = Curve()
";
    let (_, mut notebook, doc) = ran_all("notebook-arrays", text);
    let has_curve = |n: &NotebookSessions, d: &Doc| {
        n.sessions[&d.id()].variables.iter().any(|v| v.name == "curve")
    };
    pumped(&mut notebook, &doc, has_curve);
    let vector = variable(&notebook, &doc, "vector").sample.as_deref().expect("the rows of vector");
    assert_eq!(vector.columns, ["0"]);
    assert_eq!(vector.rows[2], ("2".to_string(), vec!["2.5".to_string()]));
    let cube = variable(&notebook, &doc, "cube");
    let rows = cube.sample.as_deref().expect("the rows of cube");
    assert_eq!((cube.size.as_str(), rows.total, rows.columns.len()), ("2 × 2 × 2", 4, 2));
    assert_eq!(rows.rows[2], ("1, 0".to_string(), vec!["4".to_string(), "5".to_string()]));
    assert_eq!(variable(&notebook, &doc, "curve").value, "<Curve>");
}

/// The part of `numpy` that the kernel measures the slices of an array with, over nested lists.
const NUMPY: &str = "\
import contextlib, math, types

inf, nan = math.inf, math.nan


def flat(items):
    return [n for item in items for n in flat(item)] if isinstance(items, list) else [items]


def pick(items, at):
    if not at:
        return items
    first, *rest = at
    return [pick(item, rest) for item in items[first]] if isinstance(first, slice) else pick(items[first], rest)


def each(f, *items):
    return [each(f, *item) for item in zip(*items)] if isinstance(items[0], list) else f(*items)


class ndarray:
    dtype = types.SimpleNamespace(kind='f')

    def __init__(self, items):
        self.items, self.shape = items, ()
        while isinstance(items, list):
            self.shape += (len(items),)
            items = items[0] if items else None
        self.size = math.prod(self.shape)

    def __getitem__(self, at):
        if isinstance(at, ndarray):
            return ndarray([n for n, kept in zip(flat(self.items), flat(at.items)) if kept])
        found = pick(self.items, at if isinstance(at, tuple) else (at,))
        return ndarray(found) if isinstance(found, list) else found

    def astype(self, _):
        return self

    def tolist(self):
        return self.items

    min = lambda self: min(flat(self.items))
    max = lambda self: max(flat(self.items))
    sum = lambda self: sum(flat(self.items))
    mean = lambda self: self.sum() / self.size
    std = lambda self: math.sqrt(sum((n - self.mean()) ** 2 for n in flat(self.items)) / self.size)
    argmin = lambda self: flat(self.items).index(self.min())
    argmax = lambda self: flat(self.items).index(self.max())


asarray = lambda value: value
isfinite = lambda a: ndarray(each(math.isfinite, a.items))
isnan = lambda a: ndarray(each(math.isnan, a.items))
isinf = lambda a: ndarray(each(math.isinf, a.items))
where = lambda mask, a, other: ndarray(each(lambda m, n: n if m else other, mask.items, a.items))
errstate = lambda **_: contextlib.nullcontext()


def unravel_index(at, shape):
    place = []
    for n in reversed(shape):
        at, k = divmod(at, n)
        place.insert(0, k)
    return tuple(place)
";

#[test]
fn an_array_of_slices_has_a_codemap_whose_marks_are_counted_and_stepped_through() {
    let text = "\
# %%
import numpy as np
cube = [[[(s + r + c) % 7 / 7 for c in range(2)] for r in range(40)] for s in range(12)]
cube = [[[n * (1 + s / 50) for n in row] for row in rows] for s, rows in enumerate(cube)]
cube[4][30][0], cube[9][5][1], cube[9][6][0] = 91.5, np.nan, -np.inf
cube = np.ndarray(cube)
";
    let (screen, mut app) =
        opened_in("notebook-codemap", &[("n.py", text), ("numpy.py", NUMPY)], "n.py");
    click_on(&screen, &mut app, "Run All");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.starts_with("[1]")));
    click_on(&screen, &mut app, "Variables");
    draw_until(&screen, &mut app, |shot| shot.has("cube"));
    click_on(&screen, &mut app, "cube");
    draw_until(&screen, &mut app, |shot| shot.has("Open as Tab"));
    click_on(&screen, &mut app, "Open as Tab");
    draw_until(&screen, &mut app, |shot| shot.has("Codemap: Mean") && shot.has("cube[0]"));
    use crate::window::{Command, On};
    let path = app.window.tabs.active_path().cloned().unwrap_or_default();
    assert!(app.extensions.notebook.marks_table(&path) && app.has_problems());
    app.run_command(&screen.ctx, Command::NextProblem, On::Shown);
    draw_until(&screen, &mut app, |shot| {
        shot.has("4, 30") && shot.texts().iter().any(|w| w.starts_with("91.5"))
    });
    app.run_command(&screen.ctx, Command::NextProblem, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("9, 5") && shot.has("nan") && shot.has("-inf"));
    click_on(&screen, &mut app, "Codemap: Mean");
    draw_until(&screen, &mut app, |shot| shot.has("Codemap: Min"));
}

#[test]
fn a_saved_definition_stays_hidden_from_the_variables_view_once_restored() {
    let module = Variable {
        name: "np".into(),
        kind: "module".into(),
        definition: true,
        ..Variable::default()
    };
    let count = Variable {
        name: "count".into(),
        kind: "int".into(),
        value: "3".into(),
        ..Variable::default()
    };
    let notebook = json!({"cells": [], "metadata": {"ded": saved::metadata(None, &[module.clone(), count.clone()])}});
    let restored = saved::read_notebook(&notebook.to_string()).variables;
    assert_eq!(restored, [module, count]);
}
