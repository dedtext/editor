//! The cells view of a notebook.
//!
//! The view draws each cell as a block of its file, typed in as the editor types it, with the last output of the cell
//! from the notebook's session. Adding, moving or deleting a cell is one edit of the text.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use super::marker::retitled;
use egui::{Key, KeyboardShortcut, Modifiers, Response, Ui, UiBuilder};
use lex::notebook::CellKind;
use ropey::Rope;
use ui::RunState;
use ui::code::{Band, CodeEditor, Edits, LineKey, Spine};
use ui::menu::{Action, MenuItem, item_actions};

use super::session::{self, Activity, CellId};
use super::{
    Cell, KEY_PICKS, Mark, Mode, NotebookSessions, RunKey, bytes, cell_magic, chars, containing,
    editable, magic, run_key, run_shortcut, sections,
};
use crate::document::Text;
use crate::document::doc::{line, start};
use crate::filetype::{FENCES, Kind, Leads};
use crate::focus::PendingFocus;
use crate::focus::ViewId;
use crate::system::clipboard::{Content, OUTPUT};
use crate::views::{Preview, PreviewCtx, RunOutputAction};
use crate::window::{Command, Effect};

/// The cells view that a Python file with cells opens in.
pub(crate) static PREVIEW: Preview = Preview {
    command: Command::ShowNotebook,
    glyph: ui::icon::NOTEBOOK,
    name: "Notebook",
    offers: |doc| !doc.cells().is_empty(),
    opens: |path| !path.ends_with(".pyi"),
    build: None,
};

/// The state that the cells view of a notebook draws with.
pub(crate) struct CellsCtx<'a> {
    pub(crate) text: PreviewCtx<'a>,
    pub(crate) sessions: &'a mut NotebookSessions,
    /// The state of this view of the cells.
    pub(crate) cells_view: &'a mut CellsView,
    /// The view that takes keyboard focus once it is drawn.
    pub(crate) focus: &'a mut PendingFocus,
    /// How the editor shows the text.
    pub(crate) editor: CodeEditor,
    /// The chars that the view selects and whose cell takes the focus.
    pub(crate) reveal: Option<Range<usize>>,
    /// The path of the text from the workspace folder.
    pub(crate) heading: String,
    /// Whether the row under the tab band shows the heading.
    pub(crate) heading_in_row: bool,
    /// Whether the next file opened replaces the tab.
    pub(crate) transient: &'a mut bool,
}

/// The state of one view of a notebook's cells.
#[derive(Default)]
pub(crate) struct CellsView {
    /// Whether the docstring of the leading lines is shown as its text to type in.
    editing_doc: bool,
    /// The selected cell and the text of a markdown cell.
    ///
    /// The cell typed in is always the selected one. The selection moves only to another cell, never to none.
    active: Option<usize>,
    /// The cell whose block takes the focus once the edit that adds or moves it lands.
    focus: Option<usize>,
    /// The untitled cell whose title is shown to type in.
    titling: Option<usize>,
    /// The cell whose block scrolls to the caret in the next frame, without taking the focus.
    revealing: Option<usize>,
    /// The char whose cell scrolls into view in the next frame, without being typed in.
    pub(crate) seeking: Option<usize>,
    /// The width of an active cell's keys as last drawn.
    keys_width: f32,
    /// The cell whose `stale` was under the pointer in the last frame.
    pointing: Option<CellId>,
    /// The deleted cells whose line shows the code that ran.
    open_ghosts: std::collections::HashSet<CellId>,
    /// The chars of the file of the word under the pointer in a code cell.
    pub(crate) hovered_word: Option<Range<usize>>,
}

/// A request of a frame of the cells to the text.
enum Change {
    /// The splices typed in a block and the selection.
    Typed(Edits, (usize, usize)),
    /// An undo, or a redo where true.
    Undo(bool),
    Title(usize, String),
    /// The title of an untitled cell shown to type in.
    Titling(usize),
    /// A cell of the kind added before the cell, or at the end past the last.
    Add(usize, CellKind),
    /// The cell that moves past its neighbor.
    Move(usize, bool),
    /// The cell joined to the end of the one above it.
    Merge(usize),
    /// The cell turned into one of the kind.
    Kind(usize, CellKind, Option<&'static str>),
    Delete(usize),
    /// A deleted cell's marker line and code put back as a cell before the cell, or at the end past the last.
    Restore(usize, String, String),
}

/// Identifies the block of cell `k` of the notebook view `view`.
pub(crate) fn cell_id(view: ViewId, k: usize) -> egui::Id {
    egui::Id::unique(("cell", view, k))
}

/// Draws the notebook of `ctx` as its cells.
pub(crate) fn show(ui: &mut Ui, ctx: CellsCtx) -> Vec<Effect> {
    // The cells take no keys that the tree hands over.
    ctx.focus.forget();
    let CellsCtx {
        text: PreviewCtx { path, doc, views, shared, folder, context, .. },
        sessions: nb,
        cells_view,
        editor,
        ..
    } = ctx;
    let (view, transient, doc_id) = (views.text.id, ctx.transient, doc.id());
    // The images of the notebook's outputs and of its Markdown cells.
    let images = shared.images.untrusted(&mut views.images, path, shared.limits);
    let text_view = &mut views.text;
    let heading = ctx.heading.replace('/', " / ");
    let prior = text_view.selection;
    let (rope, all_cells) = (doc.text().clone(), doc.cells().to_vec());
    let text = &rope;
    let mut effects = Vec::new();
    // The images of Markdown cells and those of outputs are asked for apart, and neither asks while the other draws.
    let cache = std::cell::RefCell::new(images);
    let mut image = |ctx: &egui::Context, request: ui::code::Request<'_>| {
        crate::views::document::answer(&mut cache.borrow_mut(), ctx, request)
    };
    let mut global = prior;
    // The target of a link that a click in a Markdown cell opens, rather than the cell.
    let mut clicked_link = None;
    // Opened at a line, the caret is there and its cell has the focus. A click drops a focus given on its frame, so
    // the cell asks again on the next.
    let mut refocus = None;
    if let Some(range) = ctx.reveal {
        global = (range.start, range.end);
        cells_view.focus = containing(&all_cells, range.start);
        refocus = cells_view.focus.filter(|_| ui.input(|i| i.pointer.any_click()));
    }
    let ids: Vec<_> = (0..all_cells.len()).map(|k| cell_id(view, k)).collect();
    let focused = ids.iter().position(|id| ui.memory(|m| m.has_focus(id.with("code"))));
    let line = |at: usize| line(&rope, at);
    // A head on the caret's line under the focused block is shown as its text.
    let start = start(&rope, line(global.1));
    let head = |k: &usize| all_cells.get(*k).is_some_and(|cell| cell.head.contains(&start));
    let (merged, mut cells) = (focused.map(|k| k + 1).filter(head), Cow::Borrowed(&all_cells[..]));
    if let Some(k) = merged {
        let cells = cells.to_mut();
        cells[k - 1].body.end = cells.remove(k).body.end;
    }
    let cells = &*cells;
    let report = nb.overlay(doc, cells);
    // A run goes to where a cell failed once the run ends.
    let session = nb.sessions.get_mut(&doc_id).filter(|s| !s.busy());
    let jump = session.and_then(|s| s.jump.take());
    let failed_at = |id: CellId| {
        let k = cells.iter().position(|c| c.id == id)?;
        let line = report.as_ref()?.failures[k].clone()?.0?;
        let indent = text.get_line(line)?.chars().take_while(|c| *c != '\n' && c.is_whitespace());
        Some(crate::document::doc::start(text, line) + indent.count())
    };
    let target = jump.and_then(failed_at);
    // A run that the reader watches keeps its running cell in view, and a cell run by itself comes into view.
    let session = nb.sessions.get(&doc_id);
    let following = session.is_some_and(|s| s.following && s.watching);
    let sought = cells_view.seeking.take().and_then(|at| containing(cells, at));
    let scroll_to = sought.map(|k| cells[k].id).or(session.and_then(|s| s.scroll_to));
    let mut scrolled = false;
    let mut visible = false;
    // The lines of the cells drawn, which the language server gives hints for.
    let mut seen: Option<Range<usize>> = None;
    let editor = &editor;
    let lines = rope.len_lines();
    // One find over the whole text, with its bar over the pane, each block shading its share of the matches.
    let typed = focused.or(containing(cells, global.1)).map_or(egui::Id::NULL, |k| ids[k]);
    let bar = [egui::Id::unique(("find", view)), typed.with("code")];
    let results = views.find.poll();
    let finding = ui::code::find(ui, bar, text, &mut global, ui.max_rect(), false, &results);
    views.find.run(ui.ctx(), finding.requests);
    let ui::code::Finding {
        matches: found, current, reveal, edits: replaced, replaced: whole, ..
    } = finding;
    let revealed = reveal.and_then(|at| containing(cells, at)).or(cells_view.revealing.take());
    let (mut focus, editing_doc, titling) = (
        std::mem::replace(&mut cells_view.focus, refocus),
        cells_view.editing_doc,
        cells_view.titling,
    );
    let mark = |k: usize| report.as_ref().and_then(|r| r.marks.get(k)?.as_ref());
    let shows_output = |k: usize| {
        report.as_ref().is_some_and(|r| r.printed[k].is_some() || r.failures[k].is_some())
    };
    cells_view.active =
        focus.or(focused).or(cells_view.active).map(|k| k.min(cells.len().saturating_sub(1)));
    let active = cells_view.active;
    let (mut change, caret, mut drawn) = (None, containing(cells, global.1), Vec::new());
    // A block left by Enter or an arrow from a marker typed in it gives the focus to the cell that the marker starts.
    let started = caret.filter(|&c| c > 0 && focused == Some(c - 1));
    focus = focus.or(started.filter(|&c| line(global.1) == line(cells[c].body.start)));
    let pressed = |modifiers: Modifiers, key: Key| {
        ui.input_mut(|i| ui::shortcut::consume(i, &KeyboardShortcut::new(modifiers, key)))
    };
    if let Some(k) = focused {
        let (up, down) =
            (pressed(Modifiers::ALT, Key::ArrowUp), pressed(Modifiers::ALT, Key::ArrowDown));
        if up || down {
            change = Some(Change::Move(k, down));
        }
    }
    // A heading folds the cells of its section. Whatever comes to a hidden cell unfolds the headings over it: the focus,
    // a find's match, a failure that a run goes to, and a cell run by itself. A run that only passes through a folded
    // section shows on its heading instead.
    let levels: Vec<Option<u8>> = cells.iter().map(|cell| sections::level(text, cell)).collect();
    let section_ends = sections::ends(&levels);
    let mut folded = nb.folded.remove(&doc_id).unwrap_or_default();
    if let Some((_, starts)) = nb.refold.take_if(|(moved, _)| *moved == doc_id) {
        let heading =
            |at: &usize| cells.iter().find(|c| !c.head.is_empty() && c.marker.start == *at);
        folded.extend(starts.iter().filter_map(heading).map(|c| c.id));
    }
    let arrivals = [
        focus,
        revealed,
        current.and(caret),
        target.and_then(|at| containing(cells, at)),
        scroll_to.and_then(|id| cells.iter().position(|c| c.id == id)),
    ];
    for k in arrivals.into_iter().flatten() {
        for h in sections::hiding(&section_ends, |h| folded.contains(&cells[h].id), k) {
            folded.remove(&cells[h].id);
        }
    }
    // In a cell typed in, ⌥⌘[ folds its section and ⌥⌘] unfolds it, and with ⇧ they fold or unfold every section. The
    // keys act on the selected cell too while nothing has the focus, as once its section folded over it.
    let unfocused = ui.memory(|m| m.focused().is_none());
    if let Some(k) = focused.or(active.filter(|_| unfocused)) {
        let one = Modifiers::ALT | Modifiers::COMMAND;
        match () {
            _ if pressed(one | Modifiers::SHIFT, Key::OpenBracket) => {
                folded.extend(sections::foldable(cells, &section_ends).map(|h| cells[h].id));
            }
            _ if pressed(one | Modifiers::SHIFT, Key::CloseBracket) => folded.clear(),
            _ if pressed(one, Key::OpenBracket) => {
                folded.extend(sections::owner(&section_ends, k).map(|h| cells[h].id));
            }
            _ if pressed(one, Key::CloseBracket) => {
                sections::owner(&section_ends, k).inspect(|&h| _ = folded.remove(&cells[h].id));
            }
            _ => {}
        }
    }
    let covered = sections::covers(&section_ends, |h| folded.contains(&cells[h].id));
    // Whether cell `k` is a heading whose section is folded.
    let folds = |k: usize| folded.contains(&cells[k].id) && section_ends[k].is_some();
    // A folded section moves as one cell does, and a cell moved past it passes the whole of it.
    let unit_ends: Vec<usize> =
        (0..cells.len()).map(|k| section_ends[k].filter(|_| folds(k)).unwrap_or(k + 1)).collect();
    // A run going in a hidden cell is followed to the heading that stands for it.
    let running_at = report.as_ref().and_then(|r| match r.activity {
        Activity::Running(id, _) => cells.iter().position(|c| c.id == id),
        _ => None,
    });
    let standing = running_at.map(|r| covered[r].unwrap_or(r));
    let (mut run, mut go_to, mut open, mut edited) = (None, None, None, editing_doc);
    cells_view.hovered_word = None;
    // What a cell's list of completions asked, chose and picked this frame, by chars of the file.
    let (mut cause, mut completing, mut completed) = (None, None, None);
    // The cause of the `stale` under the pointer: the names in its cell and in each cell that changed them, which is
    // outlined too.
    let (mut pointing, mut outlined) = (vec![Vec::new(); cells.len()], Vec::new());
    // A deleted cell whose names the kernel still holds leaves a line before the cell that now starts where it was.
    let present: std::collections::HashSet<CellId> = cells.iter().map(|c| c.id).collect();
    let ghosts = nb.sessions.get(&doc_id).map(|s| s.ghosts(&present)).unwrap_or_default();
    let ghosts: Vec<(usize, session::Ghost)> =
        ghosts.into_iter().map(|g| (ghost_place(text, cells, g.line), g)).collect();
    let mut targeted_ghosts = Vec::new();
    let stale = cells_view.pointing.take().and_then(|id| cells.iter().position(|c| c.id == id));
    let caused = |m: &&Mark| !m.cause.is_empty() || !m.files.is_empty();
    if let Some((k, mark)) = stale.and_then(|k| Some((k, mark(k).filter(caused)?))) {
        for file in &mark.files {
            pointing[k].extend(file_mentions(text, &cells[k], file));
        }
        for (name, supplier) in &mark.cause {
            pointing[k].extend(occurrences(text, &cells[k], name));
            let binding =
                ghosts.iter().filter(|(_, g)| supplier.is_none() && g.names.contains(name));
            targeted_ghosts.extend(binding.map(|(_, g)| g.id));
            if let Some(s) = supplier.and_then(|id| cells.iter().position(|c| c.id == id)) {
                pointing[s].extend(occurrences(text, &cells[s], name));
                outlined.push(s);
            }
        }
    }
    // In a code cell, each key runs it after the cells that it needs. ⇧⏎ then selects the next cell at once, and ⌥⏎
    // and ⇧⏎ on the last cell add a cell to go to.
    if let Some(k) = focused.filter(|&k| cells.get(k).is_some_and(|c| c.kind == CellKind::Code))
        && let Some(key) = ui.input_mut(run_shortcut)
    {
        run = Some((Some(k), Mode::Needed));
        change = key.added(k, cells.len()).map(|at| Change::Add(at, CellKind::Code)).or(change);
        if let Some((next, at)) = neighbor(text, cells, k, true).filter(|_| key == RunKey::Next) {
            (cells_view.focus, cells_view.revealing, global) = (Some(next), Some(next), (at, at));
        }
    }
    // The cell and the action picked from the menu of its output or its key.
    let (mut cell_menu, mut copied) = (None, None);
    // The heading and what its toggle, its key or its menu asked of its section.
    let mut picked: Option<(usize, SectionPick)> = None;
    // What the heading `k` shows of its section, and its key, which runs the section where it holds code.
    let section_summary = |k: usize, fold: bool| {
        let code = sections::code_cells(cells, &section_ends, k);
        let marks: Vec<Option<&Mark>> = code.iter().map(|&j| mark(j)).collect();
        let (state, faded, status) = sections::status(&marks);
        let summary = ui::code::Summary {
            status: status.filter(|_| fold),
            cells: (!code.is_empty()).then_some(code.len()),
            folded: fold,
            faded,
        };
        let key = (!code.is_empty()).then(|| LineKey {
            state: if fold { state } else { RunState::Ready },
            faded: fold && faded,
            ..LineKey::new(0, "Run Section")
        });
        (summary, key)
    };
    let running = nb.running(doc_id);
    let t = ui::theme(ui);
    let gutter = ui::code::gutter(
        ui,
        &CodeEditor { within: Some((0, lines)), ..CodeEditor::default() },
        lines,
    );
    let (rail, inset) = (ui::code::rail(ui), ui::code::inset(ui));
    let pane = ui::scrolled(ui).id_salt(("notebook", view)).auto_shrink(false).show(ui, |ui| {
        // The cell at the view's top edge, by the hash of its lines and its top in the page, keeps its place on screen as
        // what is above it changes height, unless a cell is revealed or one above it is typed in.
        let (anchor_id, origin) = (ui.scope_id().with("anchor"), ui.max_rect().top());
        let anchor: Option<(u64, f32)> = ui.data(|d| d.get_temp(anchor_id)).flatten();
        let (mut next, mut moved) = (None, None::<(usize, f32)>);
        // Every part of a cell starts at its block's edge past the rail, whose keys sit where a file's keys do, and ends
        // a gap from the pane's edge. The path stands where the row under the tab band shows the path. While the row
        // shows the path, the page starts a row higher under the row and hides its own path, so nothing below moves.
        let (left, ends) = ((rail + inset.x) as i8, (t.gap * 2.0) as i8);
        let under_row = if ctx.heading_in_row { t.page_header() } else { 0.0 };
        let top = (t.gap * 1.5 - under_row) as i8;
        let railed = egui::Margin { left, top, right: t.gap as i8, bottom: ends };
        egui::Frame::NONE.inner_margin(railed).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // The notebook is headed by its path, then by the docstring of its leading lines, which a click types in alone.
            let leading = cells.first().filter(|c| c.kind == CellKind::Code);
            let doc = leading.and_then(|cell| docstring(text, cell));
            // The spine runs through every key, and shows the path of the latest run.
            let mut spine = Vec::new();
            // An open heading's key shows over the spine under the pointer, which is cut around it.
            let mut holes = Vec::new();
            let stretch = |k: usize| report.as_ref().map_or(Spine::Rest, |r| r.stretches[k]);
            // The stretch into a folded heading's key is the one that tells most of the cells under it.
            let section_stretch = |k: usize| {
                sections::spine(
                    sections::code_cells(cells, &section_ends, k).into_iter().map(stretch),
                )
            };
            // The path from its folder of the workspace is set in as the docstring's text is.
            ui.scope(|ui| {
                if ctx.heading_in_row {
                    ui.set_invisible();
                }
                let indented = egui::Frame::NONE.inner_margin(ui::inset(ui));
                indented.show(ui, |ui| ui::hint(ui, &heading));
            });
            if let Some((range, title, lede)) = &doc {
                let doc_id = ids[0].with("doc");
                ui.add_space(t.row);
                if editing_doc {
                    let takes_focus = focus.take_if(|k| *k == 0).is_some();
                    if takes_focus {
                        ui.memory_mut(|m| m.request_focus(doc_id.with("code")));
                    }
                    let within = Some((line(range.start), lines));
                    let part = Kind::Python
                        .over(CodeEditor { within, ..narrowed(editor, &found, range).0 });
                    let (_, _, now, typed, _) =
                        block(ui, doc_id, (text, &cells[0], range, global), part, false);
                    (change, edited) = (typed.or(change.take()), edited && (now || takes_focus));
                } else {
                    // Its summary is a line from the rest, as a paragraph is in PEP 257.
                    let inner = ui::rendered(ui, |ui| {
                        ui::code::docstring(ui, title, &Kind::Python.docs(lede));
                    });
                    if opened(&inner) {
                        (edited, cells_view.focus) = (true, Some(0));
                    }
                }
            }
            // A docstring makes the heading a section of its own, a row further from the first cell than one cell is from the next.
            ui.add_space(if doc.is_some() { t.row } else { 0.0 });
            let revealed = focus.or(revealed);
            // A cell that has not been drawn is its lines of code in its block, then the row of its keys.
            let row = ui.text_style_height(&egui::TextStyle::Monospace);
            let estimate = |cell: &Cell| {
                let lines = line(cell.body.end.max(cell.head.start)) - line(cell.head.start);
                lines.max(1) as f32 * row + t.gap * 2.0
            };
            let mut rendered = std::collections::HashSet::new();
            let mut ghosted = |ui: &mut Ui, k: usize, change: &mut Option<Change>| {
                for (_, ghost) in ghosts.iter().filter(|(at, _)| *at == k) {
                    ui.add_space(t.gap * 2.0);
                    let label = format!("Deleted cell · {}", ghost.names.join(", "));
                    let open = cells_view.open_ghosts.contains(&ghost.id);
                    let code = open.then_some(ghost.code.as_str());
                    let id = egui::Id::unique(("deleted", view, ghost.id));
                    let targeted = targeted_ghosts.contains(&ghost.id);
                    match ui::code::deleted(ui, id, (&label, code), targeted) {
                        Some(ui::code::Deleted::Toggle) if open => {
                            _ = cells_view.open_ghosts.remove(&ghost.id)
                        }
                        Some(ui::code::Deleted::Toggle) => {
                            _ = cells_view.open_ghosts.insert(ghost.id)
                        }
                        Some(ui::code::Deleted::Restore) => {
                            *change =
                                Some(Change::Restore(k, ghost.marker.clone(), ghost.code.clone()));
                            if let Some(session) = nb.sessions.get_mut(&doc_id) {
                                session.restoring(ghost.id);
                            }
                        }
                        Some(ui::code::Deleted::Forget) => {
                            if let Some(session) = nb.sessions.get_mut(&doc_id) {
                                session.forget(ghost.id);
                            }
                        }
                        None => {}
                    }
                }
            };
            for (k, cell) in cells.iter().enumerate() {
                // A cell in a folded section is not drawn, and passes over the auto ids that its child and its advance
                // would take.
                if covered[k].is_some() {
                    ui.skip_ahead_auto_ids(2);
                    drawn.push(cell.drawn);
                    continue;
                }
                ghosted(ui, k, &mut change);
                let id = ids[k];
                let fold = folds(k);
                if focus == Some(k) {
                    ui.memory_mut(|m| m.request_focus(id.with("code")));
                }
                let state = mark(k);
                let running_here = standing == Some(k);
                // A cell is two gaps from the cell before. A markdown or titled cell under an output is a gap further.
                let opens = cell.kind == CellKind::Markdown
                    || cell.kind == CellKind::Code
                        && !cell.title.is_empty()
                        && !cell.head.is_empty();
                let above = k.checked_sub(1).filter(|&j| covered[j].is_none() && !folds(j));
                let under_output = above.is_some_and(shows_output);
                ui.add_space(t.gap * if opens && under_output { 3.0 } else { 2.0 });
                let top = ui.cursor().top();
                if top <= ui.clip_rect().top() {
                    next = Some((cell.hash, top - origin));
                }
                if let Some((_, was)) = anchor.filter(|&(hash, _)| hash == cell.hash) {
                    let nearest = moved.is_none_or(|(_, m)| (top - origin - was).abs() < m.abs());
                    moved = if nearest { Some((k, top - origin - was)) } else { moved };
                }
                // The find's current match shows its cell as typed in, a markdown cell as its text.
                let typing = [focus, focused, current.and(caret)].contains(&Some(k));
                // A cell out of sight takes the space that it was last drawn in, unless it has the focus, the caret or runs.
                // An output is told apart by its place in memory too.
                let printed = report.as_ref().map(|s| {
                    let output =
                        s.printed[k].as_ref().map(|o| (Arc::as_ptr(o) as usize, o.as_ref()));
                    (output, &s.failures[k])
                });
                let printed = (printed, state.map(|m| (m.status(), m.faded)));
                let scale = [ui.max_rect().width(), ui.ctx().pixels_per_point()].map(f32::to_bits);
                let fingerprint = egui::util::hash((scale, printed, fold));
                let selected = active == Some(k);
                // Only the selected cell is outlined, and only it shows its keys inside its block.
                let shows_keys = selected || typing || titling == Some(k);
                let pinned =
                    shows_keys || caret == Some(k) || running_here || scroll_to == Some(cell.id);
                // A cell out of sight is not drawn. It takes the height that it was last drawn in, at another width or
                // scale where it was not drawn at this one, or else a height estimated from its lines.
                let known = cell.drawn.filter(|&(f, ..)| f == fingerprint);
                let height = cell.drawn.map_or_else(|| estimate(cell), |(_, height, _)| height);
                let span = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=top + height);
                if !pinned && !ui.is_rect_visible(span) {
                    let key = known.and_then(|(.., key)| key);
                    let into = if fold { section_stretch(k) } else { stretch(k) };
                    spine.extend(key.map(|key| (key.translate(egui::vec2(0.0, top)), into)));
                    // The auto ids that a drawn cell's child and its advance take.
                    ui.add_space(height);
                    ui.skip_ahead_auto_ids(2);
                    drawn.push(cell.drawn);
                    continue;
                }
                let mut child = ui.new_child(UiBuilder::new().scope_id(id.with("cell")));
                let (parent, ui, key_at) = (&mut *ui, &mut child, spine.len());
                let offered = offers(cells, k);
                let labels = |group: &Vec<(Change, &str, bool)>| {
                    group.iter().map(|(_, label, muted)| MenuItem::new(*label, *muted)).collect()
                };
                let items: Vec<Vec<_>> = offered.iter().map(labels).collect();
                // An untitled cell has no title row until its title is asked for. The banners of a head are hidden.
                let headed = cell.kind == CellKind::Code && !cell.head.is_empty();
                let untitled = headed && cell.title.is_empty();
                let titled = headed && (!untitled || titling == Some(k));
                // A folded title shows alone, its block folded with the cells under it.
                let shut = titled && fold;
                if titled {
                    let focus = titling == Some(k);
                    // The title keeps the room of its toggle whether or not the toggle shows.
                    let head = section_summary(k, fold);
                    let reserve = ui::code::section_toggle_width(ui, &head.0) + t.gap;
                    let (typed, left, field) = header(ui, (cells, k), focus, reserve);
                    change = typed.or(change.take());
                    cells_view.titling = titling.filter(|_| !left);
                    // The toggle and the key sit on the title's first line, however many lines it wraps to.
                    let first = field.rect.top() + ui::input::name_row(ui);
                    let row = field.rect.with_max_x(ui.max_rect().right()).with_max_y(first);
                    let toggle = id.with("toggle");
                    let (pick, key) = section_head(ui, (row, toggle, rail), head, Some(&field));
                    picked = pick.map(|pick| (k, pick)).or(picked);
                    spine.extend(key.filter(|_| fold).map(|key| (key, section_stretch(k))));
                    holes.extend(key.filter(|_| !fold));
                    // A title is as far from its cell as one cell is from the next.
                    if !shut {
                        ui.add_space(t.gap * 2.0);
                    }
                }
                // The leading lines show what follows their docstring.
                let mut range = editable(text, cell, typing.then_some(global.0.max(global.1)));
                if let Some((doc, ..)) = doc.as_ref().filter(|_| k == 0) {
                    let after = chars(text, doc.end..range.end);
                    range.start = doc.end + after.chars().take_while(|c| c.is_whitespace()).count();
                }
                let blank = range.is_empty() && k == 0 && doc.is_some();
                let mut framed = None;
                if cell.kind == CellKind::Markdown && !selected && !typing {
                    // A folded heading shows only its first line, which is its heading.
                    let document_key =
                        if fold { egui::util::hash((cell.hash, "folded")) } else { cell.hash };
                    rendered.insert(document_key);
                    let document = nb.documents.entry(document_key).or_insert_with(|| {
                        let (text, docstring) = markdown(&chars(text, cell.body.clone()));
                        let heading = text.lines().find(|line| !line.trim().is_empty());
                        let text = if fold { heading.unwrap_or_default() } else { &text };
                        ui::code::Document::cell(&if docstring {
                            Kind::Python.docs(text)
                        } else {
                            text.to_string()
                        })
                    });
                    let mut target = None;
                    // A heading's first part keeps the room of its toggle, as a title does.
                    let head = levels[k].zip(section_ends[k]).map(|_| section_summary(k, fold));
                    let room = head.as_ref().map_or(0.0, |(summary, _)| {
                        ui::code::section_toggle_width(ui, summary) + t.gap
                    });
                    let response = ui::rendered(ui, |ui| match document.is_empty() {
                        true => _ = ui::hint(ui, "Empty markdown cell"),
                        false => target = document.show_with(ui, room, &mut image),
                    });
                    framed = Some(response.rect);
                    // A heading's toggle goes at the right of its first row, and its menu leads with its section's.
                    let mut headed = Vec::new();
                    if let (Some(level), Some(head)) = (levels[k], head) {
                        let code = head.1.is_some();
                        let top = response.rect.top() + f32::from(ui::inset(ui).left);
                        let row = egui::Rect::from_x_y_ranges(
                            response.rect.x_range(),
                            top..=top + ui::code::cell_heading_row(level),
                        );
                        let (pick, key) =
                            section_head(ui, (row, id.with("toggle"), rail), head, None);
                        picked = pick.map(|pick| (k, pick)).or(picked);
                        spine.extend(key.filter(|_| fold).map(|key| (key, section_stretch(k))));
                        holes.extend(key.filter(|_| !fold));
                        headed = section_actions(fold, code, Ok);
                    }
                    // The heading's actions lead, and each of the cell's actions is picked by its place among them.
                    let numbered = item_actions(&items, (0..).map(Err));
                    let actions: Vec<Vec<_>> = headed.into_iter().chain(numbered).collect();
                    match ui::menu::context(&response, &actions) {
                        Some(Ok(pick)) => picked = Some((k, pick)),
                        Some(Err(n)) => {
                            change = offered.into_iter().flatten().nth(n).map(|(change, ..)| change)
                        }
                        None => {}
                    }
                    if target.is_some() {
                        clicked_link = target;
                    } else if opened(&response) {
                        // The caret goes into the cell too.
                        (cells_view.focus, global) = (Some(k), (range.start, range.start));
                    }
                } else if !blank && !shut {
                    // A cell's menu runs only the cell.
                    let output = shows_output(k);
                    let key =
                        (cell.kind == CellKind::Code).then(|| run_key(state, 0, (running, output)));
                    let (mut part, name_indices) = narrowed(editor, &found, &range);
                    // A cell in another language is colored as that language, without the file's Python colors, and
                    // the language server has none of it to complete.
                    let foreign = cell_magic(text, cell).filter(magic::Magic::foreign);
                    if foreign.is_some() {
                        (part.regions, part.names, part.inlays) =
                            (Arc::default(), Arc::default(), Arc::default());
                    }
                    let status = state.map(|m| (m.shown_state(), m.status()));
                    let [first, last] = [range.start, range.end].map(line);
                    seen = Some(
                        seen.take()
                            .map_or(first..last + 1, |s| s.start.min(first)..s.end.max(last + 1)),
                    );
                    let kind = match &foreign {
                        Some(magic) => magic.kind(),
                        None => (cell.kind != CellKind::Raw).then_some(Kind::Python),
                    };
                    let part = CodeEditor {
                        lang: None,
                        rules: Default::default(),
                        styles: Default::default(),
                        completions: (cell.kind == CellKind::Code && foreign.is_none())
                            .then(|| within(editor.completions.as_ref()?, &range))
                            .flatten(),
                        keys: key.iter().cloned().collect(),
                        within: Some((first, lines)),
                        bands: vec![Band {
                            lines: 0..last + 1 - first,
                            current: false,
                            status,
                            faded: state.is_some_and(|m| m.faded),
                        }],
                        pointing: local(&pointing[k], &range),
                        first_room: if shows_keys { cells_view.keys_width + t.gap } else { 0.0 },
                        actions: items,
                        ..part
                    };
                    // A raw cell has no language, and a cell's own language replaces the file's.
                    let part = if let Some(kind) = kind { kind.over(part) } else { part };
                    // It is shown as it takes the focus, which a cell added or moved, or opened at a line, does.
                    let (coded, block, _, typed, leave) =
                        block(ui, id, (text, cell, &range, global), part, revealed == Some(k));
                    // The caret leaves the cell at its edge for the next cell up or down, at that cell's near end.
                    let next = leave.and_then(|down| neighbor(text, cells, k, down));
                    if let Some((next, at)) = next {
                        (cells_view.focus, change) =
                            (Some(next), Some(Change::Typed(Edits::new(), (at, at))));
                    }
                    framed = Some(block);
                    if coded.status == Some(0) && state.is_some_and(|m| caused(&m)) {
                        cells_view.pointing = Some(cell.id);
                        if stale != Some(k) {
                            ui.ctx().request_repaint();
                        }
                    }
                    if outlined.contains(&k) {
                        ui::code::pointed_ring(ui, block);
                    }
                    if let Some(at) = target.filter(|at| range.contains(at)) {
                        let h = (block.height() - t.gap * 2.0) / (last + 1 - first) as f32;
                        let y = block.top() + t.gap + h * (line(at) - first) as f32;
                        visible = [y, y + h].iter().all(|y| ui.clip_rect().y_range().contains(*y));
                    }
                    if let Some(key) = &key {
                        let rail = block.translate(egui::vec2(-rail, t.gap));
                        let builder = UiBuilder::new().max_rect(rail.with_max_x(block.left()));
                        let keys = &mut ui.new_child(builder);
                        keys.spacing_mut().item_spacing.y = 0.0;
                        let pressed = ui::code::line_key(keys, key);
                        // A right click on the key opens the menu of its cell's runs.
                        let menu = item_actions(&key.actions, KEY_PICKS);
                        if let Some(pick) = ui::menu::context(&pressed, &menu) {
                            cell_menu = Some((k, pick));
                        }
                        if pressed.clicked() {
                            let only = ui.input(|i| i.modifiers.alt);
                            run = Some((Some(k), if only { Mode::Only } else { Mode::Needed }));
                            // The cell takes the focus, with the caret at its start if it was elsewhere.
                            cells_view.focus = Some(k);
                            if containing(cells, global.1) != Some(k) {
                                let at = editable(text, cell, None).start;
                                global = (at, at);
                            }
                        }
                        spine.push((pressed.rect.union(keys.min_rect()), stretch(k)));
                    }
                    change = typed.or(change.take());
                    if let Some(n) = coded.picked_action {
                        change = offered.into_iter().flatten().nth(n).map(|(change, ..)| change);
                    }
                    let pick = coded.key_action.and_then(|(_, place)| KEY_PICKS.get(place));
                    cell_menu = pick.map(|&pick| (k, pick)).or(cell_menu);
                    if coded.keyed == Some(0) {
                        run = Some((Some(k), Mode::Needed));
                    } else if coded.alternate == Some(0) {
                        run = Some((None, Mode::All));
                    }
                    go_to = coded.go_to.map(|at| name_indices[at]).or(go_to);
                    if cell.kind == CellKind::Code {
                        let word = coded.hovered_word.clone();
                        let word = word.map(|w| range.start + w.start..range.start + w.end);
                        cells_view.hovered_word = word.or(cells_view.hovered_word.take());
                        cause = coded
                            .completion_cause
                            .map(|(at, cause)| (range.start + at, cause))
                            .or(cause);
                        completing = coded.completing.or(completing);
                        completed = coded.picked_completion.or(completed);
                    }
                    open = coded.open.or(open.take());
                }
                if let Some(report) = report.as_ref().filter(|_| !shut) {
                    let printed = super::printed(path, report, k, running);
                    let drawn = ui.scope(|ui| {
                        printed
                            .show(
                                ui,
                                gutter,
                                Some(&mut cache.borrow_mut()),
                                &mut crate::media::math::image,
                            )
                            .inner
                    });
                    let close = drawn.inner.close.then_some(RunOutputAction::Clear);
                    clicked_link = drawn.inner.clip.or(clicked_link.take());
                    let pick = printed.pick(ui, drawn.response.rect, ids[k].with("output menu"));
                    match close.or(pick) {
                        Some(RunOutputAction::Copy) => copied = Some(printed.copied(ui.ctx())),
                        Some(pick) => cell_menu = Some((k, pick)),
                        None => {}
                    }
                }
                if let Some(block) = framed.filter(|_| shows_keys) {
                    ui::code::focus_ring(ui, block);
                    let keys = (!blank, untitled && titling != Some(k));
                    let keyed =
                        |ui: &mut Ui| (toolbar(ui, (text, cells), k, keys), ui.min_rect().width());
                    let ((pressed, touched), width) = ui::code::block_corner(ui, block, keyed);
                    cells_view.keys_width = width;
                    // A click on a key gives the focus back to the cell.
                    if touched && pressed.as_ref().is_none_or(|c| matches!(c, Change::Kind(..))) {
                        cells_view.focus = Some(k);
                    }
                    change = pressed.or(change.take());
                }
                let key = spine.get(key_at).map(|(key, _)| key.translate(egui::vec2(0.0, -top)));
                drawn.push((!pinned).then(|| (fingerprint, ui.cursor().top() - top, key)));
                // The cell is scrolled into view with the end of its output, unless its output is longer than the view,
                // whose reader then reads it from its start.
                let whole = ui.min_rect();
                if following && running_here || scroll_to == Some(cell.id) {
                    let view = ui.clip_rect();
                    let scroll_target = whole
                        .with_max_y(whole.bottom().min(whole.top() + view.height() - t.gap * 2.0));
                    if !view.contains_rect(scroll_target) {
                        ui.scroll_to_rect(scroll_target, None);
                    }
                    scrolled |= scroll_to == Some(cell.id);
                }
                parent.advance_cursor_after_rect(whole);
            }
            ghosted(ui, cells.len(), &mut change);
            ui::code::spine(ui, &spine, &holes);
            nb.documents.retain(|hash, _| rendered.contains(hash));
            // The notebook ends in a key as wide as a cell and two gaps under the last, which adds a code cell at the end.
            ui.add_space(t.gap * 2.0);
            if ui::code::add_block(ui, "Add Cell").clicked() {
                change = Some(Change::Add(cells.len(), CellKind::Code));
            }
        });
        // A followed run moves the view itself, so the cell at its top is not held in place.
        let still = focus.or(revealed).is_none() && !following;
        if let Some((_, moved)) =
            moved.filter(|&(k, m)| m.abs() > 0.5 && still && focused.is_none_or(|f| f >= k))
        {
            ui.scroll_with_delta_animation(
                egui::vec2(0.0, -moved),
                egui::style::ScrollAnimation::none(),
            );
            ui.ctx().request_discard("a notebook's cells above the view changed height");
        }
        ui.data_mut(|d| d.insert_temp(anchor_id, next));
    });
    // The focus stays in a field typed in outside the cells, which the failure is shown to.
    if let Some(at) = target.filter(|_| !visible) {
        (global, cells_view.revealing) = ((at, at), containing(cells, at));
        let typing = focused.is_none() && ui.memory(|m| m.focused()).is_some();
        cells_view.focus = cells_view.revealing.filter(|_| !typing);
    }
    cells_view.editing_doc = edited;
    match picked {
        Some((k, SectionPick::Toggle)) if !folded.remove(&cells[k].id) => {
            _ = folded.insert(cells[k].id)
        }
        Some((_, SectionPick::FoldAll)) => {
            folded.extend(sections::foldable(cells, &section_ends).map(|h| cells[h].id))
        }
        Some((_, SectionPick::UnfoldAll)) => folded.clear(),
        Some((k, SectionPick::Run)) => {
            let code = sections::code_cells(cells, &section_ends, k);
            if let (Some(&first), Some(&last)) = (code.first(), code.last()) {
                run = Some((Some(first), Mode::Section(cells[last].id)));
            }
        }
        Some((k, SectionPick::Clear)) => {
            for j in sections::code_cells(cells, &section_ends, k) {
                nb.clear_cell(doc_id, cells, j);
            }
        }
        Some((_, SectionPick::Toggle)) | None => {}
    }
    let folded_now = folded.clone();
    nb.folded.insert(doc_id, folded);
    let go_to = go_to.and_then(|at: usize| editor.names.get(at)).map(|n| n.range.start);
    merged.inspect(|&m| drawn.insert(m, None));
    doc.cells_mut().iter_mut().zip(drawn).for_each(|(cell, drawn)| cell.drawn = drawn);
    // The caret of an edit that adds or joins cells, at the char where the body starts or the cells meet.
    let caret = |(edits, at): (Edits, usize)| Some((edits, (at, at)));
    let changed = match change {
        Some(Change::Undo(redo)) => {
            Text::new(doc, text_view).undo(redo);
            None
        }
        Some(Change::Typed(edits, at)) => Some((edits, at)),
        Some(Change::Title(k, title)) => Some(retitle(text, &cells[k], &title, global)),
        Some(Change::Titling(k)) => {
            cells_view.titling = Some(k);
            None
        }
        Some(Change::Add(k, kind)) => {
            cells_view.focus = Some(k);
            caret(added(text, cells, k, kind))
        }
        Some(Change::Move(k, down)) => {
            let unit = k..unit_ends[k];
            let to = match down {
                true => unit_ends.get(unit.end).copied(),
                false => k.checked_sub(1).map(|above| covered[above].unwrap_or(above)),
            };
            let moved = to.and_then(|to| relocated(text, cells, unit.clone(), to, global));
            if let (Some((_, _, starts)), Some(to)) = (&moved, to) {
                // The cell moved takes the focus, unless it is a folded heading, which the focus would unfold.
                let at = if down { to - unit.len() } else { to };
                let folds = unit.clone().filter(|&j| folded_now.contains(&cells[j].id));
                let starts: Vec<usize> = folds.map(|j| starts[j - unit.start]).collect();
                cells_view.focus = starts.is_empty().then_some(at);
                nb.refold = Some((doc_id, starts)).filter(|(_, s)| !s.is_empty());
            }
            moved.map(|(edits, at, _)| (edits, at))
        }
        Some(Change::Merge(k)) => {
            cells_view.focus = Some(k - 1);
            caret(joined(text, cells, k))
        }
        Some(Change::Kind(k, kind, language)) => Some(rekinded(text, &cells[k], kind, language)),
        Some(Change::Restore(k, marker, code)) => caret(restored(text, cells, k, (&marker, &code))),
        Some(Change::Delete(k)) => {
            let (start, end) = (cells[k].head.start, cells[k].body.end);
            Some((vec![(bytes(text, start..end), String::new())], (start, start)))
        }
        None => (!replaced.is_empty() || global != prior).then_some((replaced, global)),
    };
    // Only the cells' pane is the reader's to take back, so a press of a key in the tab band starts a run to follow.
    let inside =
        ui.input(|i| i.pointer.interact_pos()).is_some_and(|at| pane.inner_rect.contains(at));
    // The pane takes the delta of a wheel, so the wheel's own event says that the reader scrolled.
    let turned = |e: &egui::Event| matches!(e, egui::Event::MouseWheel { .. });
    let wheel = inside && ui.input(|i| i.raw.events.iter().any(turned));
    let pressed = inside && ui.input(|i| i.pointer.any_pressed());
    if let Some(session) = nb.sessions.get_mut(&doc_id) {
        if changed.is_some() || wheel || pressed {
            session.release();
        }
        if scrolled {
            session.scroll_to = None;
        }
    }
    if let Some(text) = copied {
        let put = shared.platform.clipboard.put(ui.ctx(), Content::Text(text));
        shared.toasts.push(crate::system::clipboard::copied(put.map(|()| OUTPUT.into())));
    }
    // The whole of a cell's output opens in a tab of its own, which the window draws a screen at a time.
    if let (Some((k, RunOutputAction::OpenAll)), Some(report)) = (cell_menu, &report)
        && let Some(output) = report.printed.get(k).and_then(Option::as_ref)
    {
        effects.push(Effect::NewUntitled(output.text.clone()));
    }
    if let Some((k, pick)) = cell_menu
        && let Some(mode) = nb.act((doc, cells), k, pick)
    {
        run = Some((Some(k), mode));
    }
    if let Some((cell, mode)) = run {
        let place = (folder.as_path(), context.as_deref());
        nb.run(&shared.limits, place, (doc.path(), doc, cells), (cell, mode));
    }
    effects.extend(open.map(|(path, at)| Effect::Reveal { path: path.into(), at }));
    effects.extend(go_to.map(Effect::Definition));
    effects.extend(clicked_link.map(Effect::OpenLink));
    if let Some(seen) = seen {
        text_view.lines_on_screen = seen;
    }
    let mut text = Text::new(doc, text_view);
    if let Some(whole) = whole {
        text.replace(whole);
        text.set_selection(global);
        *transient = false;
        return effects;
    }
    if let Some((edits, at)) = changed {
        edits.iter().for_each(|(range, inserted)| text.splice(range.clone(), inserted));
        text.set_selection(at);
        *transient &= edits.is_empty();
    }
    effects.push(Effect::Completions { chosen: completing, picked: completed });
    effects.extend(cause.map(|(at, cause)| Effect::Complete(at, cause)));
    effects
}

/// The cell next to cell `k` and the char where the caret enters.
///
/// The caret enters at the near end of what the cell's block shows.
pub(super) fn neighbor(
    text: &Rope,
    cells: &[Cell],
    k: usize,
    down: bool,
) -> Option<(usize, usize)> {
    let next = if down { k + 1 } else { k.checked_sub(1)? };
    let body = editable(text, cells.get(next)?, None);
    Some((next, if down { body.start } else { body.end }))
}

/// Picks the cell that a deleted cell's line goes before.
///
/// The line `ghost_line` counts from 0 in `text`. Where no code cell starts there or later, the place is past the last cell.
pub(super) fn ghost_place(text: &Rope, cells: &[Cell], ghost_line: usize) -> usize {
    let code_after = |c: &Cell| c.kind == CellKind::Code && line(text, c.body.start) >= ghost_line;
    cells.iter().position(code_after).unwrap_or(cells.len())
}

/// Moves the ranges of `ranges` inside the chars `range` to start there.
pub(super) fn local(ranges: &[Range<usize>], range: &Range<usize>) -> Vec<Range<usize>> {
    let inside = |r: &&Range<usize>| r.start >= range.start && r.end <= range.end;
    ranges.iter().filter(inside).map(|r| r.start - range.start..r.end - range.start).collect()
}

/// Moves the completions `completions` of the file to start in the cell of the chars `range`.
fn within(
    completions: &ui::code::Completions,
    range: &Range<usize>,
) -> Option<ui::code::Completions> {
    let start = completions.start;
    let inside = range.contains(&start) || start == range.end;
    inside.then(|| ui::code::Completions { start: start - range.start, ..completions.clone() })
}

/// Types in the chars `range` of `cell` as the block `id`.
///
/// Returns the editor's response, the block's rect and focus, the change typed, and the side where the caret left.
/// Up at the first char leaves as false, and down at the last char as true. Where `reveal`, the block is scrolled to
/// the caret. A markdown cell of comments is typed in as the markdown that [`MarkdownLines`] gives.
fn block(
    ui: &mut Ui,
    id: egui::Id,
    (text, cell, range, global): (&Rope, &Cell, &Range<usize>, (usize, usize)),
    part: CodeEditor,
    reveal: bool,
) -> (ui::code::CodeResponse, egui::Rect, bool, Option<Change>, Option<bool>) {
    let file = chars(text, range.clone());
    let commented = cell.kind == CellKind::Markdown && !markdown(&chars(text, cell.body.clone())).1;
    let mut lines = commented.then(|| MarkdownLines::new(&file));
    let local = lines.as_ref().map_or_else(|| Rope::from(file), |lines| lines.view.clone());
    let to_view =
        |lines: &Option<MarkdownLines>, at: usize| lines.as_ref().map_or(at, |l| l.to_view(at));
    let within = |at: usize| range.contains(&at) || at == range.end;
    let inside = within(global.0) && within(global.1);
    let mut selection = match inside {
        true => (global.0 - range.start, global.1 - range.start),
        false => (0, 0),
    };
    selection = (to_view(&lines, selection.0), to_view(&lines, selection.1));
    let before = selection;
    let part = CodeEditor { reveal: reveal.then_some(selection.1), ..part };
    // The regions are the Python server's, so the markdown keeps only the names and the matches.
    let part = match &lines {
        Some(_) => Kind::Markdown.over(CodeEditor {
            regions: Arc::default(),
            names: Arc::new(
                (part.names.iter())
                    .map(|n| ui::code::NameSpan {
                        range: to_view(&lines, n.range.start)..to_view(&lines, n.range.end),
                        ..n.clone()
                    })
                    .collect(),
            ),
            found: part.found.as_ref().map(|found| {
                found.iter().map(|r| to_view(&lines, r.start)..to_view(&lines, r.end)).collect()
            }),
            ..part
        }),
        None => part,
    };
    let inner = ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
        part.show(ui, &local, &mut selection, &ui::code::Lexing::new(part.lang, FENCES))
    });
    let (coded, now) = (inner.inner, ui.memory(|m| m.has_focus(id.with("code"))));
    // Read after the editor, so that an arrow that a list of completions took is not read again.
    let pressed = |key| ui.input(|i| i.modifiers.is_none() && i.key_pressed(key));
    let end = local.len_chars();
    let leave = match now && before.0 == before.1 {
        true if before.1 == 0 && pressed(Key::ArrowUp) => Some(false),
        true if before.1 == end && pressed(Key::ArrowDown) => Some(true),
        _ => None,
    };
    // A focused cell that the caret is outside of gives its own caret, even at its start, which `before` also is.
    let typed = !coded.edits.is_empty() || now && (selection != before || !inside);
    let edits = match lines.as_mut() {
        Some(lines) if typed => lines.edits(&coded.edits),
        _ => coded.edits.clone(),
    };
    let to_file = |at: usize| range.start + lines.as_ref().map_or(at, |l| l.to_file(at));
    let at = (to_file(selection.0), to_file(selection.1));
    let change = match coded.undo || coded.redo {
        true => Some(Change::Undo(coded.redo)),
        false => typed.then(|| Change::Typed(spliced(text, cell, range, &edits), at)),
    };
    (coded, inner.response.rect, now, change, leave)
}

/// The lines of a markdown cell in its block.
///
/// Typing in the view is typed in the file with the marks kept. A line that gains text gains a whole `# `, and so does
/// each line that a newline starts, so the cell's markdown stays comments.
pub(super) struct MarkdownLines {
    pub(super) view: Rope,
    pub(super) file: Rope,
    /// The count of chars that each line has in the file before its text in the view.
    marks: Vec<usize>,
}

impl MarkdownLines {
    pub(super) fn new(file: &str) -> MarkdownLines {
        let mark = |line: &str| match () {
            _ if line.starts_with("# ") => 2,
            _ if line.starts_with('#') => 1,
            _ => 0,
        };
        let marks: Vec<usize> = file.split('\n').map(mark).collect();
        let view: Vec<&str> = file.split('\n').zip(&marks).map(|(line, &n)| &line[n..]).collect();
        MarkdownLines { view: Rope::from(view.join("\n")), file: Rope::from(file), marks }
    }

    /// Maps the char `at` of the view to a char of the file.
    pub(super) fn to_file(&self, at: usize) -> usize {
        let line = self.view.char_to_line(at);
        self.file.line_to_char(line) + self.marks[line] + at - self.view.line_to_char(line)
    }

    /// Maps the char `at` of the file to a char of the view.
    ///
    /// A char `at` in the mark of its line gives the start of the text of that line.
    pub(super) fn to_view(&self, at: usize) -> usize {
        let line = self.file.char_to_line(at);
        let column = (at - self.file.line_to_char(line)).saturating_sub(self.marks[line]);
        self.view.line_to_char(line) + column
    }

    /// Translates `edits` into splices of the file's bytes.
    pub(super) fn edits(&mut self, edits: &Edits) -> Edits {
        let mut typed = Edits::new();
        for (bytes, put) in edits {
            let (start, end) =
                (self.view.byte_to_char(bytes.start), self.view.byte_to_char(bytes.end));
            let (first, last) = (self.view.char_to_line(start), self.view.char_to_line(end));
            let (from, to) = (self.to_file(start), self.to_file(end));
            let marked = put.replace('\n', "\n# ");
            typed.push((self.file.char_to_byte(from)..self.file.char_to_byte(to), marked.clone()));
            self.view.remove(start..end);
            self.view.insert(start, put);
            self.file.remove(from..to);
            self.file.insert(from, &marked);
            let breaks = put.matches('\n').count();
            let first_mark = self.marks[first];
            self.marks.splice(
                first..=last,
                std::iter::once(first_mark).chain(std::iter::repeat_n(2, breaks)),
            );
            // A line of text has the whole mark, so that it reads as a comment and its text as the view shows it.
            for line in first..=first + breaks {
                let mark = self.marks[line];
                if mark == 2 || self.view.line(line).chars().all(char::is_whitespace) {
                    continue;
                }
                let at = self.file.line_to_char(line) + mark;
                let missing = &"# "[mark..];
                let byte = self.file.char_to_byte(at);
                typed.push((byte..byte, missing.to_string()));
                self.file.insert(at, missing);
                self.marks[line] = 2;
            }
        }
        typed
    }
}

/// The regions, names, hints and matches of `editor` within `range`.
fn narrowed(
    editor: &CodeEditor,
    found: &[Range<usize>],
    range: &Range<usize>,
) -> (CodeEditor, Vec<usize>) {
    let inside = |r: &Range<usize>| r.start >= range.start && r.end <= range.end;
    let moved = |r: &Range<usize>| r.start - range.start..r.end - range.start;
    // The names and regions are sorted by start.
    let starts = |start: usize| start >= range.start && start < range.end;
    let first = editor.names.partition_point(|n| n.range.start < range.start);
    let name_indices: Vec<usize> = (first..editor.names.len())
        .take_while(|&n| starts(editor.names[n].range.start))
        .filter(|&n| inside(&editor.names[n].range))
        .collect();
    let names = name_indices.iter().map(|&n| &editor.names[n]);
    let first = editor.regions.partition_point(|(r, _)| r.start < range.start);
    let regions = editor.regions[first..].iter().take_while(|(r, _)| starts(r.start));
    let narrowed = CodeEditor {
        regions: Arc::new(
            regions
                .filter(|(r, _)| inside(r))
                .map(|(r, meaning)| (moved(r), meaning.clone()))
                .collect(),
        ),
        names: Arc::new(
            names.map(|n| ui::code::NameSpan { range: moved(&n.range), ..n.clone() }).collect(),
        ),
        found: Some(local(found, range)),
        hovering: editor.hovering.as_ref().filter(|r| inside(r)).map(moved),
        hovered: editor.hovered.as_ref().filter(|r| inside(r)).map(moved),
        described: editor.described.as_ref().filter(|r| inside(r)).map(moved),
        inlays: Arc::new(
            editor
                .inlays
                .iter()
                .filter(|i| range.contains(&i.at) || i.at == range.end)
                .map(|i| ui::code::Inlay { at: i.at - range.start, ..i.clone() })
                .collect(),
        ),
        whitespace: editor.whitespace,
        ..CodeEditor::default()
    };
    (narrowed, name_indices)
}

/// Draws the head of the code cell `k` of `cells`.
///
/// The title ends `reserve` short of the pane's edge, where a folded section shows its toggle.
///
/// If `focus` is true, the title takes the focus. It gives the change, whether the title lost the focus, and its field.
fn header(
    ui: &mut Ui,
    (cells, k): (&[Cell], usize),
    focus: bool,
    reserve: f32,
) -> (Option<Change>, bool, Response) {
    let cell_title = cells[k].title.clone();
    let mut typed = cell_title.clone();
    let width = (ui.available_width() - reserve).max(0.0);
    let title_at = UiBuilder::new().id_salt(("title", k));
    let field = ui.scope_builder(title_at, |ui| {
        ui.set_max_width(width);
        ui::input::name(ui, &mut typed, "Title")
    });
    let field = field.inner;
    if focus && !field.has_focus() && !field.lost_focus() {
        field.request_focus();
    }
    let lost = focus && field.lost_focus();
    ((typed != cell_title).then_some(Change::Title(k, typed)), lost, field)
}

/// A request of a heading's toggle, key or menu to the heading's section.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SectionPick {
    Run,
    Clear,
    /// Folding a shown section, or showing a folded one.
    Toggle,
    FoldAll,
    UnfoldAll,
}

/// Lists a heading's menu actions in groups.
fn section_actions<T>(
    folded: bool,
    code: bool,
    value: impl Fn(SectionPick) -> T,
) -> Vec<Vec<Action<'static, T>>> {
    let (toggle, keys) =
        if folded { ("Expand Section", "⌥⌘]") } else { ("Collapse Section", "⌥⌘[") };
    let action = |pick, label, shortcut| Action::new(value(pick), label).shortcut(shortcut);
    vec![
        vec![
            action(SectionPick::Run, "Run Section", None).muted(!code),
            action(SectionPick::Clear, "Clear Section", None).muted(!code),
        ],
        vec![
            action(SectionPick::Toggle, toggle, Some(keys)),
            action(SectionPick::FoldAll, "Collapse All Sections", Some("⇧⌥⌘[")),
            action(SectionPick::UnfoldAll, "Expand All Sections", Some("⇧⌥⌘]")),
        ],
    ]
}

/// The toggle and the key on either side of the heading `row`.
///
/// `heading` gives what the toggle shows and the key, none where the section has no code.
///
/// An expanded section shows them only while the pointer is on its row. The menu of the key, and of `menued` where it
/// is given, offers the section's actions. It returns the pick, and the key's rect where the key shows.
fn section_head(
    ui: &mut Ui,
    (row, id, rail): (egui::Rect, egui::Id, f32),
    (summary, key): (ui::code::Summary, Option<LineKey>),
    menued: Option<&Response>,
) -> (Option<SectionPick>, Option<egui::Rect>) {
    let t = ui::theme(ui);
    let groups = section_actions(summary.folded, key.is_some(), |pick| pick);
    let mut pick = menued.and_then(|menued| ui::menu::context(menued, &groups));
    if !summary.folded && !ui.rect_contains_pointer(row.with_min_x(row.left() - rail)) {
        return (pick, None);
    }
    let toggle = ui::code::section_toggle(ui, row, id, &summary);
    if toggle.clicked() {
        pick = Some(SectionPick::Toggle);
    }
    let Some(key) = key else { return (pick, None) };
    // The key sits on the middle of the heading's row, as a cell's sits on the middle of its first line.
    let size = (t.row * 0.8).round();
    let top = (row.center().y - size * 0.5).round();
    let rail_at = egui::Rect::from_min_max(
        egui::pos2(row.left() - rail, top),
        egui::pos2(row.left(), top + size),
    );
    let keys = &mut ui.new_child(UiBuilder::new().max_rect(rail_at));
    let pressed = ui::code::line_key(keys, &key);
    if pressed.clicked() {
        pick = Some(SectionPick::Run);
    }
    pick = ui::menu::context(&pressed, &groups).or(pick);
    (pick, Some(pressed.rect))
}

/// Lists in groups the menu actions for cell `k` of `cells`.
///
/// The lines before the first marker stay first, so they move nowhere and nothing merges into them from above.
/// The delete is a group of its own, apart from the actions that keep the cell's lines.
fn offers(cells: &[Cell], k: usize) -> Vec<Vec<(Change, &'static str, bool)>> {
    let (_, up, down) = moves(cells, k);
    vec![
        vec![
            (Change::Move(k, false), "Move Cell Up", !up),
            (Change::Move(k, true), "Move Cell Down", !down),
            (Change::Merge(k), "Merge Cell Above", k == 0),
            (Change::Merge(k + 1), "Merge Cell Below", k + 1 >= cells.len()),
        ],
        vec![(Change::Delete(k), "Delete Cell", false)],
    ]
}

/// Whether cell `k` of `cells` has a marker, and whether, having one, it may move up or down past a neighbor with one.
pub(super) fn moves(cells: &[Cell], k: usize) -> (bool, bool, bool) {
    let headed = !cells[k].head.is_empty();
    (headed, headed && k > 0 && !cells[k - 1].head.is_empty(), headed && k + 1 < cells.len())
}

/// Draws the keys of cell `k` of `cells` from the right.
///
/// From the right they delete the cell, add one under and over the cell, and move the cell where `movable`. Then they
/// ask for a title where `untitled`, and pick the kind where the cell has a marker.
fn toolbar(
    end: &mut Ui,
    (text, cells): (&Rope, &[Cell]),
    k: usize,
    (movable, untitled): (bool, bool),
) -> (Option<Change>, bool) {
    let (headed, up, down) = moves(cells, k);
    let keys = [
        (movable, ui::icon::TRASH, "Delete Cell", Change::Delete(k)),
        (true, ui::icon::ROWS_PLUS_BOTTOM, "Add Cell Below", Change::Add(k + 1, CellKind::Code)),
        (headed, ui::icon::ROWS_PLUS_TOP, "Add Cell Above", Change::Add(k, CellKind::Code)),
        (movable && down, ui::icon::ARROW_DOWN, "Move Cell Down", Change::Move(k, true)),
        (movable && up, ui::icon::ARROW_UP, "Move Cell Up", Change::Move(k, false)),
    ];
    let mut pressed = (keys.into_iter())
        .filter_map(|(on, glyph, note, change)| {
            let key = end.add_enabled_ui(on, |ui| ui::button::bare(ui, glyph, note)).inner;
            key.clicked().then_some(change)
        })
        .last();
    if untitled && ui::button::bare(end, ui::icon::TEXT_A_UNDERLINE, "Add Title").clicked() {
        pressed = Some(Change::Titling(k));
    }
    let mut touched = pressed.is_some();
    // A code cell is labeled by its language: Python, else one that a bare magic names. A magic with arguments, or of a
    // language that the picker does not offer, names itself.
    let labels: Vec<&str> = (std::iter::once("Python"))
        .chain(magic::LANGUAGES.iter().map(|(label, _)| *label))
        .chain(std::iter::once("Markdown"))
        .collect();
    let magic = cell_magic(text, &cells[k]).filter(magic::Magic::foreign);
    let magic_label = magic.as_ref().map(|magic| format!("%%{}", magic.name));
    let mut choice = match (cells[k].kind, &magic) {
        (CellKind::Markdown, _) => labels.len() - 1,
        (CellKind::Raw, _) => labels.len(),
        (CellKind::Code, None) => 0,
        (CellKind::Code, Some(magic)) => magic.picked().map_or(labels.len(), |n| n + 1),
    };
    let other = match cells[k].kind {
        CellKind::Raw => "Raw",
        _ => magic_label.as_deref().unwrap_or("Raw"),
    };
    let picker = |ui: &mut Ui| ui::button::choice(ui, "kind", (&labels, other), &mut choice);
    let picked = end.add_enabled_ui(headed, picker).inner;
    touched |= picked.clicked();
    if picked.changed() {
        let kind = if choice + 1 == labels.len() { CellKind::Markdown } else { CellKind::Code };
        let language =
            choice.checked_sub(1).and_then(|n| magic::LANGUAGES.get(n)).map(|(_, magic)| *magic);
        (pressed, touched) = (Some(Change::Kind(k, kind, language)), true);
    }
    (pressed, touched)
}

/// Translates the splices `edits` of the block `range` of `cell` into splices of `text`.
///
/// A block that ends where the next marker starts keeps a newline before it, so the marker still starts its line.
fn spliced(text: &Rope, cell: &Cell, range: &Range<usize>, edits: &Edits) -> Edits {
    let (from, mut local) =
        (bytes(text, range.clone()).start, Rope::from(chars(text, range.clone())));
    let mut moved = Edits::new();
    for (bytes, put) in edits {
        let at = local.byte_to_char(bytes.start);
        local.remove(at..local.byte_to_char(bytes.end));
        local.insert(at, put);
        moved.push((from + bytes.start..from + bytes.end, put.clone()));
    }
    let ends = range.end == cell.body.end && range.end < text.len_chars();
    let last = local.len_chars().checked_sub(1).map(|at| local.char(at));
    if ends && !edits.is_empty() && last.is_some_and(|last| last != '\n') {
        let end = from + local.len_bytes();
        moved.push((end..end, "\n".to_string()));
    }
    moved
}

/// Computes the splice that retitles `cell` of `text` as `title`.
fn retitle(
    text: &Rope,
    cell: &Cell,
    title: &str,
    global: (usize, usize),
) -> (Edits, (usize, usize)) {
    let line = chars(text, cell.marker.clone());
    let line = line.trim_end_matches(['\n', '\r']);
    let end = cell.marker.start + line.chars().count();
    let marker = match cell.marker.is_empty() {
        true => format!("{}\n", retitled("# %%", title)),
        false => retitled(line, title),
    };
    let grown = marker.chars().count() as isize - (end - cell.marker.start) as isize;
    let moved = |at: usize| if at >= end { at.saturating_add_signed(grown) } else { at };
    let splice = (bytes(text, cell.marker.start..end), marker);
    (vec![splice], (moved(global.0), moved(global.1)))
}

/// Computes the splice that adds a cell of `kind` before cell `k`.
pub(super) fn added(text: &Rope, cells: &[Cell], k: usize, kind: CellKind) -> (Edits, usize) {
    let marker = match kind {
        CellKind::Markdown => "# %% [markdown]\n# ",
        _ => "# %%\n",
    };
    let (at, before) = match cells.get(k) {
        Some(cell) => (cell.head.start, ""),
        None => {
            let ended = text.chars_at(text.len_chars()).prev() == Some('\n');
            (text.len_chars(), if ended { "\n" } else { "\n\n" })
        }
    };
    let splice = (bytes(text, at..at), [before, marker, "\n"].concat());
    (vec![splice], at + before.len() + marker.chars().count())
}

/// Computes the splice that restores a deleted cell before cell `k`.
pub(super) fn restored(
    text: &Rope,
    cells: &[Cell],
    k: usize,
    ghost: (&str, &str),
) -> (Edits, usize) {
    let (marker, code) = ghost;
    let marker = if marker.is_empty() { "# %%" } else { marker };
    let (mut edits, at) = added(text, cells, k, CellKind::Code);
    if let Some((_, inserted)) = edits.first_mut() {
        *inserted = inserted.replacen("# %%\n\n", &format!("{marker}\n{}\n", code.trim_end()), 1);
        if k < cells.len() {
            inserted.push('\n');
        }
    }
    (edits, at + marker.chars().count() - "# %%".len())
}

/// Computes the splices that move the cells `from` before cell `to`.
///
/// It also gives the selection `global` after them, and where the marker line of each moved cell starts. The moved
/// cells are cut and put back, so the cells that they pass keep their marker lines and their ids. The lines before the
/// first marker stay first, since a move above them is refused.
pub(super) fn relocated(
    text: &Rope,
    cells: &[Cell],
    from: Range<usize>,
    to: usize,
    global: (usize, usize),
) -> Option<(Edits, (usize, usize), Vec<usize>)> {
    let (first, last) = (cells.get(from.start)?, cells.get(from.end.checked_sub(1)?)?);
    let lands = cells
        .get(to)
        .map_or(Some(text.len_chars()), |c| (!c.head.is_empty()).then_some(c.head.start));
    let at = lands.filter(|_| !first.head.is_empty() && !from.contains(&to) && to != from.end)?;
    let (start, end) = (first.head.start, last.body.end.min(text.len_chars()));
    let mut block = chars(text, start..end);
    if !block.ends_with('\n') {
        block.push('\n');
    }
    // The text past the end of a file without a line end at its end gains one, so the moved marker starts its line.
    let lead = if at == text.len_chars()
        && !text.chars_at(at).reversed().next().is_none_or(|c| c == '\n')
    {
        "\n"
    } else {
        ""
    };
    let put = format!("{lead}{block}");
    let (cut, length) = (end - start, put.chars().count());
    let cut_splice = (bytes(text, start..end), String::new());
    let put_splice = (bytes(text, at..at), put);
    // The later splice goes first, so that the earlier one's bytes still name the same text.
    let (edits, landed) = match at > start {
        true => (vec![put_splice, cut_splice], at - cut + lead.len()),
        false => (vec![cut_splice, put_splice], at + lead.len()),
    };
    let moved = |c: usize| match c {
        _ if (start..end).contains(&c) => landed + (c - start),
        _ if at > start && (end..at).contains(&c) => c - cut,
        _ if at <= start && (at..start).contains(&c) => c + length,
        _ if c >= end.max(at) => c + length - cut,
        _ => c,
    };
    let starts = cells[from].iter().map(|cell| landed + (cell.marker.start - start)).collect();
    Some((edits, (moved(global.0), moved(global.1)), starts))
}

/// Computes the splice that joins cell `k` onto the cell above.
///
/// The blank lines at the end of the cell above go, and so do the head of cell `k` and the blank lines after it.
pub(super) fn joined(text: &Rope, cells: &[Cell], k: usize) -> (Edits, usize) {
    let (above, cell) = (&cells[k - 1], &cells[k]);
    let blank = |at: usize| text.char(at).is_whitespace();
    // The cell above keeps the line end after its last char that is not blank.
    let mut start = above.body.end.min(text.len_chars());
    while start > above.body.start && blank(start - 1) {
        start -= 1;
    }
    if start > above.body.start && start < cell.head.start {
        start = text.line_to_char(text.char_to_line(start) + 1);
    }
    let start = start.min(cell.head.start);
    let body = chars(text, cell.body.clone());
    let lines = body.split_inclusive('\n').take_while(|line| line.trim().is_empty());
    let end = cell.body.start + lines.map(|line| line.chars().count()).sum::<usize>();
    // A cell with nothing but blank lines leaves the line end that the next marker starts after.
    let end = if end >= cell.body.end { cell.body.end } else { end };
    (vec![(bytes(text, start..end), String::new())], start)
}

/// Computes the splices that turn `cell` into a cell of `kind`.
///
/// A code cell's lines are commented as it turns into another kind. Another kind's lines are uncommented as it turns
/// into code, unless the cell is one triple-quoted string. Only the lines from the first to the last that is not
/// blank change, so that the blank lines that part it from the next cell stay.
///
/// The magic of a cell in another language is taken out. A code cell in the `language` of a magic, such as `latex`,
/// starts with that magic, and the caret goes past it.
pub(super) fn rekinded(
    text: &Rope,
    cell: &Cell,
    kind: CellKind,
    language: Option<&str>,
) -> (Edits, (usize, usize)) {
    let line = chars(text, cell.marker.clone());
    let line = line.trim_end_matches(['\n', '\r']);
    let end = cell.marker.start + line.chars().count();
    let marker = super::marker::rekinded(line, kind);
    let original = chars(text, cell.body.clone());
    // The magic of another language is taken out, and the one named goes where the cell's first line starts.
    let mut body = original.clone();
    if let Some(magic) = cell_magic(text, cell).filter(magic::Magic::foreign) {
        let at = |n: usize| lex::lines::byte_at(&body, n);
        let (start, end) = (at(magic.line.start), at(magic.line.end + 1));
        body.replace_range(start..end, "");
    }
    let magic_line = language.filter(|_| kind == CellKind::Code).map(|name| format!("%%{name}\n"));
    if let Some(line) = &magic_line {
        let first = match body.split_inclusive('\n').next() {
            Some(blank) if blank.trim().is_empty() && body.len() > blank.len() => blank.len(),
            _ => 0,
        };
        body.insert_str(first, line);
    }
    let quoted = markdown(&body).1;
    let comment = cell.kind == CellKind::Code && kind != CellKind::Code;
    let uncomment = cell.kind != CellKind::Code && kind == CellKind::Code && !quoted;
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let filled = |line: &&str| !line.trim().is_empty();
    let (first, last) = match (lines.iter().position(filled), lines.iter().rposition(filled)) {
        (Some(first), Some(last)) => (first, last),
        _ => (lines.len(), 0),
    };
    let turned = lines.iter().enumerate().map(|(n, &line)| match n >= first && n <= last {
        true if comment && line.trim().is_empty() => format!("#{}", &line[line.trim_end().len()..]),
        true if comment => format!("# {line}"),
        true if uncomment => {
            line.strip_prefix("# ").or(line.strip_prefix('#')).unwrap_or(line).to_string()
        }
        _ => line.to_string(),
    });
    let turned: String = turned.collect();
    let mut edits = Edits::new();
    if turned != original {
        edits.push((bytes(text, cell.body.clone()), turned.clone()));
    }
    edits.push((bytes(text, cell.marker.start..end), marker.clone()));
    // The caret starts the body, or the line after the magic that the picker now shows.
    let start = cell.body.start + marker.chars().count() - (end - cell.marker.start);
    let past = magic_line
        .and_then(|line| turned.find(&line).map(|at| turned[..at + line.len()].chars().count()));
    let at = start + past.unwrap_or(0);
    (edits, (at, at))
}

/// Finds each use of `name` in the body of `cell` of `text`.
fn occurrences(text: &Rope, cell: &Cell, name: &str) -> Vec<Range<usize>> {
    let body = chars(text, cell.body.clone());
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.');
    let chars: Vec<char> = body.chars().collect();
    let length = name.chars().count();
    let mut found = Vec::new();
    for (at, _) in body.match_indices(name) {
        let at = body[..at].chars().count();
        let before = at.checked_sub(1).map(|b| chars[b]);
        let after = chars.get(at + length).copied().filter(|&c| c != '.');
        if !word(before) && !word(after) {
            found.push(cell.body.start + at..cell.body.start + at + length);
        }
    }
    found
}

/// The chars where the body of `cell` of `text` names the file at `path`.
fn file_mentions(text: &Rope, cell: &Cell, path: &str) -> Vec<Range<usize>> {
    let path = std::path::Path::new(path);
    let mut found = Vec::new();
    if let Some(name) = path.file_name().map(|n| n.to_string_lossy()) {
        let body = chars(text, cell.body.clone());
        let at = |byte: usize| cell.body.start + body[..byte].chars().count();
        let spans = body.match_indices(name.as_ref()).map(|(b, _)| at(b)..at(b + name.len()));
        found.extend(spans);
    }
    let module = path.extension().is_some_and(|e| e == "py").then(|| path.file_stem()).flatten();
    if let Some(module) = module.map(|m| m.to_string_lossy()) {
        found.extend(occurrences(text, cell, &module));
    }
    found
}

/// The text that a markdown cell renders.
///
/// It also says whether the cell was such a string, which is a docstring and may be written in reStructuredText.
fn markdown(body: &str) -> (String, bool) {
    let trimmed = body.trim();
    for quote in ["\"\"\"", "'''"] {
        if let Some(inner) = trimmed.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return (inner.trim_matches('\n').to_string(), true);
        }
    }
    let line = |l: &str| l.strip_prefix("# ").or(l.strip_prefix('#')).unwrap_or(l).to_string();
    (trimmed.lines().map(line).collect::<Vec<_>>().join("\n"), false)
}

/// Lists the Markdown cells of the notebook `text` with the char that each starts at.
fn markdown_cells(text: &Rope) -> Vec<(usize, MarkdownLines)> {
    let cells = super::cells(text).into_iter().filter(|cell| cell.kind == CellKind::Markdown);
    cells.map(|c| (c.body.start, MarkdownLines::new(&chars(text, c.body)))).collect()
}

/// Finds where the Markdown cells of a notebook link.
pub(crate) fn links(lines: &[&str], _: &Path, _: &str) -> Vec<(Range<usize>, Leads)> {
    let cell_links = |(start, cell): (usize, MarkdownLines)| {
        let links = ui::code::links(&String::from(&cell.view)).into_iter();
        links.map(move |(at, target)| {
            let chars = start + cell.to_file(at.start)..start + cell.to_file(at.end);
            (chars, Leads::Link(target))
        })
    };
    markdown_cells(&Rope::from(lines.join("\n"))).into_iter().flat_map(cell_links).collect()
}

/// Lists the headings of a notebook's Markdown cells by the names that links give them.
pub(crate) fn headings(text: &str) -> Vec<(String, usize)> {
    let text = Rope::from(text);
    let cell_headings = |(start, cell): (usize, MarkdownLines)| {
        let first = text.char_to_line(start);
        let headings = ui::code::headings(&String::from(&cell.view)).into_iter();
        headings.map(move |(name, line)| (name, first + line))
    };
    markdown_cells(&text).into_iter().flat_map(cell_headings).collect()
}

/// Splits off the docstring that the leading lines `cell` start with, into its chars, its first line, and the rest.
fn docstring(text: &Rope, cell: &Cell) -> Option<(Range<usize>, String, String)> {
    let body = chars(text, cell.body.clone());
    let start = body.chars().take_while(|c| c.is_whitespace()).count();
    let rest: String = body.chars().skip(start).collect();
    let quote =
        ["\"\"\"", "'''"].into_iter().find(|q| rest.starts_with(q) && cell.head.is_empty())?;
    let inner = rest[3..].split_once(quote)?.0;
    let end = start + 6 + inner.chars().count();
    let (title, lede) = inner.trim().split_once('\n').unwrap_or((inner.trim(), ""));
    let range = cell.body.start + start..cell.body.start + end;
    Some((range, title.trim().to_string(), lede.trim().to_string()))
}

/// Whether `response`, a rendered text, was clicked or had Enter pressed while it had the focus.
fn opened(response: &Response) -> bool {
    response.clicked() || response.has_focus() && response.ctx.input(|i| i.key_pressed(Key::Enter))
}
