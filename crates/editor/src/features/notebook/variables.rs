//! The names in a notebook's kernel, in a Variables tab and in the card of a name.
//!
//! The Variables view lists each name as a tree whose rows open to their members. A table's row opens to its first
//! rows in a band across the view, under which a link opens the whole table in a tab. A Variables tab follows the
//! notebook that the other pane shows, as a Preview tab follows its text.
//!
//! The kernel lists the first level of members with the names, and a deeper member once its row opens.
//!
//! The card of a name in a notebook adds the kernel's value of the name:
//!
//! - a table's or a collection's size follows the head, and its first rows or members replace the documentation,
//!   which is the same for every value of its type;
//! - a number's or a string's value follows the head, and a module's version;
//! - a function's or a class's card stays as the server gives it.
//!
//! What a cell bound fades as the cell's output does once the cell may no longer match its code.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use egui::Ui;
use lex::notebook::CellKind;
use ui::code::HoverDoc;
use ui::icon;

use super::NotebookSessions;
use super::kernel::Variable;
use super::session::Session;
use crate::document::{Doc, DocId};
use crate::views::Preview;
use crate::window::Command;

/// The Variables view of a notebook.
pub(crate) static PREVIEW: Preview = Preview {
    command: Command::ShowVariables,
    glyph: icon::BRACKETS_CURLY,
    name: "Variables",
    offers: |doc| !doc.cells().is_empty(),
    opens: |_| false,
    build: None,
};

/// Whether `preview` is the Variables view.
pub(crate) fn is(preview: Option<&Preview>) -> bool {
    preview.is_some_and(|preview| std::ptr::eq(preview, &PREVIEW))
}

/// The types whose value follows the head of a card.
const SCALARS: &[&str] =
    &["int", "float", "complex", "bool", "str", "bytes", "NoneType", "Decimal"];

/// The kinds whose card stays as the server gives it.
const CALLABLES: &[&str] =
    &["function", "builtin_function_or_method", "method", "type", "partial", "ABCMeta"];

/// The state of the Variables view of each notebook.
#[derive(Default)]
pub(crate) struct VariablesView {
    /// The names from the first level down to each open row.
    opened: HashMap<DocId, HashSet<Vec<String>>>,
    /// The last card of [`NotebookSessions::valued`] with its inputs.
    valued: std::cell::RefCell<Option<(Valued, Arc<HoverDoc>)>>,
}

/// The inputs of a card with a kernel's value.
#[derive(PartialEq)]
struct Valued {
    doc: DocId,
    version: i32,
    range: Range<usize>,
    /// The address of the server's card, or 0 where no server documents the name.
    server: usize,
    revision: crate::system::Revision,
}

/// Picks the glyph of the kind of `variable`.
fn glyph(variable: &Variable) -> &'static str {
    match variable.kind.as_str() {
        // A list of plain values is a table of one column, which still reads as a list.
        _ if variable.sample.as_ref().is_some_and(|s| s.items) => icon::BRACKETS_SQUARE,
        _ if variable.sample.is_some() => icon::TABLE,
        "int" | "float" | "complex" | "bool" | "Decimal" | "Fraction" => icon::HASH,
        // The scalars of numpy, such as `float64`, `uint8` and `bool_`.
        kind if ["float", "int", "uint", "complex", "bool_"]
            .iter()
            .any(|p| kind.starts_with(p)) =>
        {
            icon::HASH
        }
        "str" | "bytes" | "bytearray" => icon::TEXT_AA,
        "list" | "tuple" | "set" | "frozenset" | "range" | "deque" => icon::BRACKETS_SQUARE,
        "dict" | "OrderedDict" | "defaultdict" | "Counter" => icon::BRACKETS_CURLY,
        "module" => icon::CUBE,
        kind if CALLABLES.contains(&kind) => icon::FUNCTION,
        _ => icon::DOT_OUTLINE,
    }
}

/// Joins the lines of the value of `variable` into one.
fn one_line(variable: &Variable) -> String {
    variable.value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The most members that a card shows.
const ROWS: usize = 5;

/// Lays out the members of `variable` as the rows of a table that name them in the gutter.
///
/// A variable without members has none.
fn members(variable: &Variable) -> Option<ui::table::Sample> {
    let rows =
        variable.children.iter().map(|c| (c.name.clone(), vec![c.kind.clone(), one_line(c)]));
    let rows: Vec<_> = rows.take(ROWS).collect();
    let total = variable.children.len() + variable.more;
    let columns = vec!["Type".to_string(), "Value".to_string()];
    (!rows.is_empty()).then_some(ui::table::Sample {
        columns,
        rows,
        total,
        constants: crate::filetype::Kind::Python.constants(),
        ..Default::default()
    })
}

impl NotebookSessions {
    /// Lists the names of the kernel of `doc` that the cells bound in code that has changed since they ran.
    ///
    /// Every name is faded where no kernel runs, as its value is that of a saved session.
    fn faded(&self, doc: &Doc) -> HashSet<String> {
        let Some(session) = self.sessions.get(&doc.id()) else { return HashSet::new() };
        let names = session.variables.iter().map(|v| v.name.clone());
        if !session.live() {
            return names.collect();
        }
        let code = doc.cells().iter().filter(|cell| cell.kind == CellKind::Code);
        let keys: Vec<_> = code.map(|cell| (cell.id, self.ran(doc.text(), cell))).collect();
        let (marks, _) = session.marks(&keys);
        let current: HashSet<_> = (keys.iter().zip(marks))
            .filter(|(_, mark)| mark.as_ref().is_some_and(|mark| !mark.faded))
            .map(|((id, _), _)| *id)
            .collect();
        let binder = |name: &String| session.binder(name);
        names.filter(|name| binder(name).is_some_and(|id| !current.contains(&id))).collect()
    }

    /// Draws the Variables view of `doc`, and returns the name of the table whose link was clicked.
    ///
    /// A member that the kernel has yet to send shows a ring once the member has waited for `delay`.
    pub(crate) fn variables(&mut self, ui: &mut Ui, doc: &Doc, delay: Duration) -> Option<String> {
        let faded = self.faded(doc);
        let Some(session) = self.sessions.get(&doc.id()) else { return empty(ui) };
        let shown: Vec<&Variable> = session
            .variables
            .iter()
            .filter(|variable| !variable.definition && !variable.name.starts_with('_'))
            .collect();
        if shown.is_empty() {
            return empty(ui);
        }
        let opened = self.variables_view.opened.entry(doc.id()).or_default();
        let mut tree = Tree { opened, session, wanted: Vec::new(), table: None, delay, drawn: 0 };
        ui.spacing_mut().item_spacing.y = 0.0;
        ui::tree::branch_heads(ui, ["Name", "Type", "Value"]);
        let id = ui.scope_id().with(("variables", doc.id()));
        ui::scrolled(ui).id_salt(id).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for variable in shown {
                let fades = faded.contains(&variable.name);
                let mut path = Path::default();
                tree.row(ui, &mut path, variable, fades);
            }
        });
        let Tree { wanted, table, .. } = tree;
        if let Some(session) = self.sessions.get_mut(&doc.id()) {
            wanted.iter().for_each(|(name, places)| session.ask_member(name, places));
        }
        table
    }

    /// Adds the kernel's value of the name at `range` of `doc` to the server's card `documented`.
    ///
    /// Without `documented`, the card names the name and the type of its value.
    ///
    /// A name that the kernel lacks, a function, a class and an attribute after a dot add nothing.
    pub(crate) fn valued(
        &self,
        doc: &Doc,
        range: &Range<usize>,
        documented: Option<&Arc<HoverDoc>>,
    ) -> Option<Arc<HoverDoc>> {
        let session = self.sessions.get(&doc.id())?;
        let text = doc.text();
        let end = range.end.min(text.len_chars());
        if range.start >= end || range.start > 0 && text.char(range.start - 1) == '.' {
            return None;
        }
        let name = text.slice(range.start..end).to_string();
        let variable = session.variables.iter().find(|v| v.name == name)?;
        if CALLABLES.contains(&variable.kind.as_str()) {
            return None;
        }
        let inputs = Valued {
            doc: doc.id(),
            version: doc.version(),
            range: range.clone(),
            server: documented.map_or(0, |documented| Arc::as_ptr(documented) as usize),
            revision: session.revision,
        };
        let mut cache = self.variables_view.valued.borrow_mut();
        if let Some((_, card)) = cache.as_ref().filter(|(was, _)| *was == inputs) {
            return Some(Arc::clone(card));
        }
        let mut card = match documented {
            Some(documented) => HoverDoc::clone(documented),
            None => HoverDoc {
                header: format!("{name}: {}", variable.annotation()),
                lang: doc.kind().and_then(crate::filetype::Kind::lang),
                ..HoverDoc::default()
            },
        };
        card.faded = self.faded(doc).contains(&name);
        if SCALARS.contains(&variable.kind.as_str()) {
            card.note = format!("= {}", one_line(variable));
        } else if variable.kind == "module" {
            card.note.clone_from(&variable.size);
        } else {
            card.note.clone_from(&variable.size);
            let sample = variable.sample.clone().or_else(|| members(variable).map(Arc::new));
            if sample.is_some() {
                card.doc.clear();
            }
            card.sample = sample;
        }
        let card = Arc::new(card);
        *cache = Some((inputs, Arc::clone(&card)));
        Some(card)
    }
}

/// Draws the hint of a notebook before its kernel lists a name.
fn empty(ui: &mut Ui) -> Option<String> {
    ui.centered_and_justified(|ui| ui::hint(ui, "No variables"));
    None
}

/// The way from a name of the first level down to a row.
#[derive(Default)]
struct Path {
    /// The name of each row. The names key whether the row is open.
    names: Vec<String>,
    /// The place of each member below the first level among the members of the row above it.
    places: Vec<usize>,
}

/// The tree of a notebook's names as it is drawn.
struct Tree<'a> {
    opened: &'a mut HashSet<Vec<String>>,
    session: &'a Session,
    /// The name of the first level and the places of each member to request from the kernel.
    wanted: Vec<(String, Vec<usize>)>,
    /// The name of the table whose link was clicked.
    table: Option<String>,
    /// The time that a member waits for the kernel before the member shows a ring.
    delay: Duration,
    /// The count of rows drawn so far.
    drawn: usize,
}

impl Tree<'_> {
    /// Draws the row of `variable` at the end of `path`, and the members under the row once the row is open.
    fn row(&mut self, ui: &mut Ui, path: &mut Path, variable: &Variable, faded: bool) {
        let depth = path.names.len();
        path.names.push(variable.name.clone());
        let opens = variable.sample.is_some() || variable.opens || !variable.children.is_empty();
        let open = opens.then(|| self.opened.contains(&path.names));
        // A size, such as a table's shape or a list's count, says more than the text of a value that the row opens to.
        let (value, tokens) = match variable.size.is_empty() {
            true => {
                let value = one_line(variable);
                let tokens = lex::literals(crate::filetype::Kind::Python.constants(), &value);
                (value, tokens)
            }
            false => (variable.size.clone(), Vec::new()),
        };
        let kind = variable.annotation();
        let row = ui::tree::Branch {
            depth,
            open,
            glyph: glyph(variable),
            name: &variable.name,
            kind: &kind,
            value: &value,
            tokens: &tokens,
            faded,
            striped: self.drawn % 2 == 1,
        };
        self.drawn += 1;
        if ui::tree::branch(ui, row).clicked() && opens && !self.opened.remove(&path.names) {
            self.opened.insert(path.names.clone());
        }
        if open == Some(true) {
            self.members(ui, path, variable, faded);
        }
        path.names.pop();
    }

    /// Draws what the open row of `variable` at the end of `path` opens to.
    ///
    /// A name of the first level comes with its members, and a member below it waits on the kernel's answer.
    fn members(&mut self, ui: &mut Ui, path: &mut Path, variable: &Variable, faded: bool) {
        let depth = path.names.len() - 1;
        let session = self.session;
        let found = match depth {
            0 => Some(variable),
            _ => session.member(&path.names[0], &path.places),
        };
        let Some(found) = found else {
            self.wanted.push((path.names[0].clone(), path.places.clone()));
            return ui::tree::branch_loading(ui, depth + 1, "Loading…", self.delay);
        };
        if let Some(sample) = &found.sample {
            let id = ui.scope_id().with(("sample", &path.names));
            // Only a name of the first level opens in a tab, because the tab reads the rows by the name.
            // A list that shows every item has no more to open.
            let opens = depth == 0 && !(sample.items && sample.more().is_none());
            let action = opens.then_some("Open as Tab");
            if ui::table::sample(ui, id, sample, faded, action) {
                self.table = Some(variable.name.clone());
            }
        }
        for (at, child) in found.children.iter().enumerate() {
            path.places.push(at);
            self.row(ui, path, child, faded);
            path.places.pop();
        }
        if found.more > 0 {
            ui::tree::branch_more(
                ui,
                depth + 1,
                &format!("{} more", ui::table::grouped(found.more)),
            );
        }
    }
}
