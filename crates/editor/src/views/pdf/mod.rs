//! A PDF file shown whole in its tab.
//!
//! The page is a small viewer of the editor's own over pdf.js on every platform. WebKitGTK on Linux draws no PDF.
//! The viewers that WebKit and WebView2 draw have controls of their own, which the tab band cannot drive.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Ui, pos2};
use ui::sketch::Mark;

use crate::document::doc::{Stamp, stamp};
use crate::system::work::Work;
use crate::views::file::{EditState, dot, downcast};
use crate::views::image::file::{MARKUP_STYLE, POINTER_TOOLS, ZOOMS, zoom};
use crate::views::image::{Markup, Zoom};
use crate::views::web::{Page, Site, address, asset_url, encode_query};
use crate::views::{FileCtx, FileView, Opener, View};
use crate::window::{Command, Effect, OpenCtx, Shared, primary};

pub(crate) static OPENER: Opener = Opener { open, verb: "open" };

/// The largest zoom.
const MAX_ZOOM: f32 = 4.0;

/// Opens a view of the PDF at `file` without reading the file.
fn open(file: &Path, ctx: &OpenCtx) -> crate::views::file::FileOpen {
    let metadata = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("it is not a file".into());
    }
    let start = format!("{}?file={}", asset_url("viewer.html"), encode_query(&address(file)));
    // The viewer zooms its pages sharp at each scale, so a pinch goes to the viewer and not to the magnification.
    let site = Site::new(ctx.ctx, start, file.to_path_buf(), ASSETS).zooming_itself();
    let path = file.to_path_buf();
    let reading = Work::start(ctx.ctx, None, move |job| {
        let read = std::fs::read(&path).map_err(|why| why.to_string());
        job.send(read.and_then(|bytes| crate::media::pdf::Pdf::read(&bytes).map(|_| ())));
        Ok(())
    });
    let mut pdf = Pdf::new(Page::new(site), file.to_path_buf(), Writes::Reading(reading));
    pdf.apply();
    Ok(Box::new(pdf))
}

/// The quarter turns clockwise of the pages that were turned.
///
/// A page's turn adds to the turn that the file gives the page.
type Turns = BTreeMap<u32, u8>;

/// The changes that the file does not have yet.
///
/// A save writes them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Changes {
    turns: Turns,
    /// The marks by the index of their page, oldest first.
    ///
    /// Each mark is in the default user space of the page.
    marks: Vec<(u32, Mark)>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.turns.is_empty() && self.marks.is_empty()
    }

    /// Removes the changes that a save wrote to the file.
    fn past(&mut self, written: &Changes) {
        self.turns = past(&self.turns, &written.turns);
        self.marks.retain(|mark| !written.marks.contains(mark));
    }
}

/// A state of the view's ability to write its changes to the file.
enum Writes {
    Reading(Work<Result<(), String>>),
    Yes,
    No(String),
}

/// A PDF file's page.
struct Pdf {
    page: Page,
    zoom: Zoom,
    /// The changes that the file does not have yet.
    ///
    /// A save writes them where the file is writable.
    changes: Changes,
    /// The changes before each step of undo, oldest first, and those that a redo makes again.
    undo: Vec<Changes>,
    redo: Vec<Changes>,
    file: PathBuf,
    writes: Writes,
    /// The save being written and the changes that it writes.
    saving: Option<(Work<Result<Stamp, String>>, Changes)>,
    markup: Markup,
    /// The index of the page that the sketch's marks are on.
    sketched: Option<u32>,
    /// The look of a selected mark in the window's theme.
    look: Option<ui::sketch::SelectionLook>,
    /// The script that the viewer ran last.
    applied: String,
}

/// A press, a drag or a click of the viewer while marks are drawn.
#[derive(Debug, serde::Deserialize)]
struct Pointer {
    kind: PointerKind,
    /// The index of the page that the press was on.
    page: u32,
    /// The point in the page's default user space.
    x: f32,
    y: f32,
    /// The points of the screen to a point of the page.
    scale: f32,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    alt: bool,
    /// Whether ⌘ is down, or Ctrl off macOS.
    #[serde(default)]
    command: bool,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum PointerKind {
    Click,
    Press,
    Drag,
    Release,
}

impl Pdf {
    fn new(page: Page, file: PathBuf, writes: Writes) -> Pdf {
        Pdf {
            page,
            zoom: Zoom::default(),
            changes: Changes::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            file,
            writes,
            saving: None,
            markup: Markup::default(),
            sketched: None,
            look: None,
            applied: String::new(),
        }
    }

    fn writable(&self) -> bool {
        matches!(self.writes, Writes::Yes)
    }

    /// Records `changes` as a step of undo.
    fn record(&mut self, changes: Changes) {
        if changes != self.changes {
            self.undo.push(std::mem::replace(&mut self.changes, changes));
            self.redo.clear();
        }
        self.sketch_page();
        self.apply();
    }

    /// Records `turns` that the viewer reports as a step of undo.
    fn turn(&mut self, turns: Turns) {
        self.record(Changes { turns, ..self.changes.clone() });
    }

    /// Undoes or redoes the newest change on ⌘Z or ⇧⌘Z.
    fn undo_keys(&mut self, ui: &Ui) {
        let pressed =
            |modifiers| ui.input_mut(|i| ui::shortcut::consume(i, &primary(modifiers, Key::Z)));
        match (pressed(Modifiers::SHIFT), pressed(Modifiers::NONE)) {
            (true, _) => self.step(true),
            (false, true) => self.step(false),
            (false, false) => {}
        }
    }

    /// Undoes the newest change, or redoes the newest undone change where `redo`.
    fn step(&mut self, redo: bool) {
        let (from, to) = match redo {
            true => (&mut self.redo, &mut self.undo),
            false => (&mut self.undo, &mut self.redo),
        };
        if let Some(changes) = from.pop() {
            to.push(std::mem::replace(&mut self.changes, changes));
            self.markup.sketch.selected = None;
            self.sketch_page();
            self.apply();
        }
    }

    /// Writes the changes to the file off the frame as an update after its bytes.
    fn save(&mut self, ctx: &egui::Context) {
        if self.saving.is_some() || self.changes.is_empty() || !self.writable() {
            return;
        }
        let (path, changes) = (self.file.clone(), self.changes.clone());
        let written = changes.clone();
        let work = Work::start(ctx, None, move |job| {
            job.send(write(&path, &written).map(|()| stamp(&path)));
            Ok(())
        });
        self.saving = Some((work, changes));
    }

    /// Collects what a finished save ended with.
    ///
    /// After a save the file has the written changes, and the viewer reads the file again.
    fn saved(&mut self) -> Option<Result<Stamp, String>> {
        let (work, _) = self.saving.as_mut()?;
        let ended = work.result("the save ended without writing the file")?;
        let (_, written) = self.saving.take()?;
        if ended.is_ok() {
            self.changes.past(&written);
            for changes in self.undo.iter_mut().chain(&mut self.redo) {
                changes.past(&written);
            }
            self.markup.sketch.selected = None;
            self.sketch_page();
            self.apply();
            self.page.reload();
        }
        Some(ended)
    }

    /// Zooms by the factor `by` of a pinch that the viewer reports, up to the largest zoom.
    fn pinch(&mut self, by: f32) {
        self.zoom.pinch(by);
        if let ui::Scale::Factor(factor) = self.zoom.scale {
            self.zoom.scale = ui::Scale::Factor(factor.min(MAX_ZOOM));
        }
        self.apply();
    }

    /// Hands the sketch the marks of the page at `page`, and lets go of a mark of another page.
    fn sketch_page_at(&mut self, page: u32) {
        if self.sketched != Some(page) {
            self.markup.sketch.selected = None;
            self.sketched = Some(page);
        }
        self.sketch_page();
    }

    /// Hands the sketch the marks of its page again.
    fn sketch_page(&mut self) {
        let page = self.sketched;
        let marks = self.changes.marks.iter().filter(|(on, _)| Some(*on) == page);
        self.markup.sketch.marks = marks.map(|(_, mark)| mark.clone()).collect();
    }

    /// Applies a press, a drag or a click of the viewer to the sketch.
    fn pointer(&mut self, pointer: Pointer) {
        let (p, scale) = (pos2(pointer.x, pointer.y), pointer.scale.max(f32::MIN_POSITIVE));
        if matches!(pointer.kind, PointerKind::Click | PointerKind::Press) {
            self.sketch_page_at(pointer.page);
        }
        let sketch = &mut self.markup.sketch;
        let (shift, alt, command) = (pointer.shift, pointer.alt, pointer.command);
        sketch.modifiers = Modifiers { shift, alt, command, ..Modifiers::NONE };
        match pointer.kind {
            PointerKind::Click => sketch.click(p, scale),
            PointerKind::Press => sketch.press(p, scale),
            PointerKind::Drag => sketch.drag(p, scale),
            PointerKind::Release => sketch.release(),
        }
        self.marked();
    }

    /// Records the mark that the sketch finished or changed, and hands the viewer the marks.
    fn marked(&mut self) {
        let page = self.sketched.unwrap_or(0);
        let mut changes = self.changes.clone();
        if let Some((k, mark)) = self.markup.edited() {
            let on_page = changes.marks.iter().enumerate().filter(|(_, (on, _))| *on == page);
            if let Some(at) = on_page.map(|(at, _)| at).nth(k) {
                match mark {
                    Some(mark) => changes.marks[at].1 = mark,
                    None => _ = changes.marks.remove(at),
                }
            }
        }
        if let Some(mark) = self.markup.finished() {
            changes.marks.push((page, mark));
        }
        self.record(changes);
    }

    /// Has the viewer lay the pages out at the zoom and the turns and show the marks, now and after every load.
    ///
    /// The viewer runs only a script that differs from the last.
    fn apply(&mut self) {
        let script = format!(
            "{}window.dedMarks = {};",
            view_script(self.zoom.scale, &self.changes.turns),
            marks_json(&self.changes.marks, &self.markup, self.sketched, self.look)
        );
        let script = format!("{script} window.dedPaintMarks?.();");
        if script != self.applied {
            self.page.set_script(script.clone());
            self.applied = script;
        }
    }
}

/// The script that hands the viewer `scale` and `turns`.
fn view_script(scale: ui::Scale, turns: &Turns) -> String {
    let scale = match scale {
        ui::Scale::Auto => "\"auto\"".to_string(),
        ui::Scale::Fit => "\"fit\"".to_string(),
        ui::Scale::Factor(factor) => format!("{factor}"),
    };
    let turns = serde_json::to_string(turns).unwrap_or_else(|_| "{}".into());
    format!("window.dedView = {{ scale: {scale}, turns: {turns} }}; window.dedApply?.();")
}

/// Writes the marks that the viewer draws over the pages as JSON.
///
/// The selected mark has dots, or an outline where the mark has no dots. A drag draws the mark at the pointer.
fn marks_json(
    marks: &[(u32, Mark)],
    markup: &Markup,
    page: Option<u32>,
    look: Option<ui::sketch::SelectionLook>,
) -> String {
    let sketch = &markup.sketch;
    let grabbed = sketch.grabbed();
    let mut pages: BTreeMap<u32, Vec<serde_json::Value>> = BTreeMap::new();
    let mut on_page = 0;
    for (on, mark) in marks {
        let index = if Some(*on) == page {
            on_page += 1;
            Some(on_page - 1)
        } else {
            None
        };
        if index.is_none() || index != grabbed {
            pages.entry(*on).or_default().push(mark_json(mark));
        }
    }
    let selection = match (page, sketch.selected_mark()) {
        (Some(page), Some(mark)) => {
            let dots: Vec<f32> = mark.shape.handles().iter().flat_map(|p| [p.x, p.y]).collect();
            let bounds = mark.bounds();
            let outline =
                dots.is_empty().then_some([bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y]);
            let dragged = sketch.dragging().then(|| mark_json(mark));
            let reach = [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y];
            serde_json::json!({
                "page": page, "dots": dots, "outline": outline, "mark": dragged, "bounds": reach,
            })
        }
        _ => serde_json::Value::Null,
    };
    let look = look.map(|look| {
        serde_json::json!({
            "dot": css(look.dot), "ring": css(look.ring), "outline": css(look.outline), "radius": look.radius,
        })
    });
    let stroke = sketch.pending().map(|shape| {
        let mark = Mark { shape, style: sketch.style };
        serde_json::json!({ "page": page, "mark": mark_json(&mark) })
    });
    let tool = match sketch.tool {
        ui::sketch::Tool::Select => "select",
        ui::sketch::Tool::Sketch => "sketch",
        ui::sketch::Tool::Shape(_) => "shape",
    };
    serde_json::json!({
        "drawing": markup.draws(),
        "tool": tool,
        "style": { "width": sketch.style.width, "stroke": css(sketch.style.stroke) },
        "pages": pages,
        "selection": selection,
        "stroke": stroke,
        "look": look,
    })
    .to_string()
}

/// Writes `mark` as the lines that the viewer draws.
fn mark_json(mark: &Mark) -> serde_json::Value {
    let paths: Vec<serde_json::Value> = (mark.paths().iter())
        .map(|path| {
            let points: Vec<f32> = path.points.iter().flat_map(|p| [p.x, p.y]).collect();
            serde_json::json!({ "points": points, "closed": path.closed, "filled": path.filled })
        })
        .collect();
    let (style, bounds) = (mark.style, mark.bounds());
    serde_json::json!({
        "paths": paths,
        "bounds": [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y],
        "width": style.width,
        "stroke": css(style.stroke),
        "fill": style.fill.map(css),
    })
}

/// Writes `color` as a CSS color.
fn css(color: egui::Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

impl FileView for Pdf {
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect> {
        self.page.show(ui, ctx.page_keys);
        let drawing = |pdf: &Pdf| {
            (pdf.markup.sketch.tool, pdf.markup.sketch.style, pdf.markup.sketch.selected, pdf.look)
        };
        let before = drawing(self);
        self.look = Some(ui::sketch::selection_look(ui));
        // The viewer says the scale that it drew at, which a step of zoom starts from, the turns of its pages and the
        // pointer and keys of a drawing.
        for message in self.page.take_messages() {
            if let Some(scale) = message.strip_prefix("scale ").and_then(|s| s.parse().ok()) {
                self.zoom.shown_scale = scale;
            } else if let Some(by) = message.strip_prefix("pinched ").and_then(read_pinch) {
                self.pinch(by);
            } else if let Some(turns) = message.strip_prefix("turns ").and_then(read_turns) {
                self.turn(turns);
            } else if let Some(pointer) = message.strip_prefix("pointer ") {
                if let Ok(pointer) = serde_json::from_str(pointer) {
                    self.pointer(pointer);
                }
            } else if message == "markup delete" && self.markup.sketch.delete() {
                self.marked();
            } else if let Some(by) = message.strip_prefix("markup nudge ").and_then(read_nudge) {
                if self.markup.sketch.nudge(by) {
                    self.marked();
                }
            } else if message == "markup escape" {
                _ = self.markup.escape();
            }
        }
        self.markup.ready(egui::Vec2::ZERO);
        self.markup.pickers(ui);
        if self.markup.sketch.edit.is_some() {
            self.marked();
        }
        if ctx.undo {
            self.undo_keys(ui);
        }
        if drawing(self) != before {
            self.apply();
        }
        Vec::new()
    }

    fn format(&self) -> Option<&str> {
        Some("PDF")
    }

    /// Returns none until the file is known to be writable.
    ///
    /// An encrypted or broken file is never writable.
    fn changes(&self) -> Option<EditState> {
        let saving = self.saving.is_some();
        self.writable().then(|| EditState { unsaved: !self.changes.is_empty(), saving })
    }

    /// Keeps the zoom, the changes and the drawing of the PDF before it was read again.
    ///
    /// The history of the changes carries over too.
    fn keep(&mut self, old: &dyn FileView) {
        if let Some(old) = downcast::<Pdf>(old) {
            (self.zoom, self.changes) = (old.zoom, old.changes.clone());
            (self.undo, self.redo) = (old.undo.clone(), old.redo.clone());
            (self.markup, self.sketched) = (old.markup.clone(), old.sketched);
            self.apply();
        }
    }

    /// Learns whether the file is writable, and takes the end of a save.
    fn settle(&mut self, _: &egui::Context, _: &mut Shared) -> Option<Result<Stamp, String>> {
        if let Writes::Reading(work) = &mut self.writes {
            let ended = work.take().pop().or_else(|| Some(Err(format!("{:?}", work.outcome()?))));
            match ended {
                Some(Ok(())) => self.writes = Writes::Yes,
                Some(Err(why)) => self.writes = Writes::No(why),
                None => {}
            }
        }
        self.saved()
    }
}

impl View for Pdf {
    /// Shows a readonly file as readonly.
    ///
    /// A hover on the hint explains why the file is readonly.
    fn status(&mut self, ui: &mut Ui) {
        if let Some(why) = self.page.failure() {
            dot(ui);
            ui::danger(ui, &format!("Could not show it: {why}"));
        }
        if let Writes::No(why) = &self.writes {
            dot(ui);
            ui::hint(ui, "Readonly")
                .on_hover_text(format!("Changes cannot be saved because {why}"));
        }
    }

    /// Lists the keys of zoom and Rotate Left, and the keys of drawing where the file is writable.
    fn band_actions(&self) -> &'static [&'static [(Command, &'static str)]] {
        match self.writable() {
            false => &[ZOOMS, &[(Command::RotateLeft, ui::icon::ARROW_ARC_LEFT)]],
            true => &[
                ZOOMS,
                &[(Command::RotateLeft, ui::icon::ARROW_ARC_LEFT)],
                MARKUP_STYLE,
                POINTER_TOOLS,
            ],
        }
    }

    fn key_state(&self, command: Command) -> ui::button::KeyState {
        self.markup.key_state(command)
    }

    fn runs(&self, command: Command) -> Option<bool> {
        Some(match command {
            Command::ZoomIn => self.zoom.steps(true) && self.zoom.shown_scale < MAX_ZOOM / 1.001,
            Command::ZoomOut => self.zoom.steps(false),
            Command::ActualSize | Command::ZoomToFit => true,
            Command::RotateLeft | Command::RotateRight => true,
            Command::Save => !self.changes.is_empty() && self.saving.is_none() && self.writable(),
            Command::Select | Command::Sketch | Command::Shape => self.writable(),
            Command::LineWidth | Command::LineColor | Command::FillColor => self.writable(),
            _ => return None,
        })
    }

    fn run(&mut self, ctx: &egui::Context, command: Command, _: &str, _: &Shared) {
        match command {
            Command::Save => return self.save(ctx),
            Command::ActualSize | Command::ZoomToFit | Command::ZoomIn | Command::ZoomOut => {
                zoom(&mut self.zoom, command);
                if let ui::Scale::Factor(factor) = self.zoom.scale {
                    self.zoom.scale = ui::Scale::Factor(factor.min(MAX_ZOOM));
                }
            }
            // The viewer turns the page at the middle of the window, which only the viewer knows, and reports the turns.
            Command::RotateLeft => return self.page.run_once("window.dedRotate?.(-1);".into()),
            Command::RotateRight => return self.page.run_once("window.dedRotate?.(1);".into()),
            _ if self.writable() && self.markup.run(ctx, command) => {}
            _ => return,
        }
        self.apply();
    }
}

/// Reads the factor of a pinch that the viewer reports.
fn read_pinch(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().filter(|by| by.is_finite() && *by > 0.0)
}

/// Reads the distance in the page's points that the viewer reports for an arrow key, such as `0 -10`.
fn read_nudge(text: &str) -> Option<egui::Vec2> {
    let (x, y) = text.split_once(' ')?;
    let by = egui::vec2(x.parse().ok()?, y.parse().ok()?);
    (by.is_finite() && by.length() <= 100.0).then_some(by)
}

/// Reads the turns that the viewer reports as JSON, such as `{"3":1}`.
fn read_turns(json: &str) -> Option<Turns> {
    let turns: BTreeMap<u32, u8> = serde_json::from_str(json).ok()?;
    Some(
        turns
            .into_iter()
            .map(|(page, turn)| (page, turn % 4))
            .filter(|(_, turn)| *turn != 0)
            .collect(),
    )
}

/// Subtracts `written` from `turns`. The file has the `written` turns after a save.
fn past(turns: &Turns, written: &Turns) -> Turns {
    let pages = turns.keys().chain(written.keys());
    let quarter = |page: &u32| {
        let left =
            turns.get(page).copied().unwrap_or(0) + 4 - written.get(page).copied().unwrap_or(0);
        (*page, left % 4)
    };
    pages.map(quarter).filter(|(_, turn)| *turn != 0).collect()
}

/// Appends `changes` to the PDF at `path` as an update.
///
/// The update goes to a file next to `path` that then replaces `path`.
fn write(path: &Path, changes: &Changes) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|why| why.to_string())?;
    let updated = crate::media::pdf::Pdf::read(&bytes)?.updated(&changes.turns, &changes.marks)?;
    crate::media::replace(path, &updated)
}

/// The files of the viewer.
const ASSETS: &[(&str, &[u8])] = &[
    ("viewer.html", include_bytes!("viewer.html")),
    ("pdf.min.mjs.br", include_bytes!("pdfjs/pdf.min.mjs.br")),
    ("pdf.worker.min.mjs.br", include_bytes!("pdfjs/pdf.worker.min.mjs.br")),
    ("openjpeg.wasm.br", include_bytes!("pdfjs/wasm/openjpeg.wasm.br")),
    ("jbig2.wasm.br", include_bytes!("pdfjs/wasm/jbig2.wasm.br")),
    ("qcms_bg.wasm.br", include_bytes!("pdfjs/wasm/qcms_bg.wasm.br")),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::file;

    fn pdf(ctx: &egui::Context) -> Pdf {
        let site = Site::new(ctx, "start".into(), "/w/a.pdf".into(), ASSETS);
        Pdf::new(Page::new(site), "/w/a.pdf".into(), Writes::Yes)
    }

    #[test]
    fn pdf_js_and_its_decoders_are_served_by_their_own_names_and_unpack() {
        use crate::views::web::{asset, unbrotli};
        for name in ["pdf.min.mjs", "pdf.worker.min.mjs"] {
            let (bytes, compressed) = asset(ASSETS, name).unwrap();
            let script = String::from_utf8(unbrotli(bytes).unwrap()).unwrap();
            assert!(compressed && script.contains("pdfjs"), "{name}");
        }
        for name in ["openjpeg.wasm", "jbig2.wasm", "qcms_bg.wasm"] {
            let (bytes, compressed) = asset(ASSETS, name).unwrap();
            assert!(compressed && unbrotli(bytes).unwrap().starts_with(b"\0asm"), "{name}");
        }
        assert_eq!(
            asset(ASSETS, "viewer.html"),
            Some((include_bytes!("viewer.html").as_slice(), false))
        );
        assert_eq!(asset(ASSETS, "pdf.min.mjs.br"), None);
    }

    #[test]
    fn a_file_opens_and_a_folder_does_not() {
        let ctx = egui::Context::default();
        let file = file("a.pdf", b"%PDF-1.4\n");
        let open_ctx = OpenCtx { label: "a.pdf", max_side: 1024, ctx: &ctx };
        assert!(open(&file, &open_ctx).is_ok());
        assert!(open(file.parent().unwrap(), &open_ctx).is_err());
    }

    #[test]
    fn the_viewer_is_handed_the_zoom_and_the_turns_of_the_pages() {
        let turns = Turns::from([(2, 3)]);
        assert_eq!(
            view_script(ui::Scale::Factor(1.5), &turns),
            "window.dedView = { scale: 1.5, turns: {\"2\":3} }; window.dedApply?.();"
        );
        assert!(view_script(ui::Scale::Fit, &Turns::new()).contains("scale: \"fit\", turns: {}"));
    }

    #[test]
    fn the_turns_that_the_viewer_reports_are_kept_and_an_upright_page_is_dropped() {
        assert_eq!(read_turns(r#"{"0":4,"3":1,"5":7}"#), Some(Turns::from([(3, 1), (5, 3)])));
        assert_eq!(read_turns("{\"x\":1}"), None);
        assert_eq!(read_turns("alert(1)"), None);
    }

    fn settled(pdf: &mut Pdf, ctx: &egui::Context) -> Option<Result<Stamp, String>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut shared = Shared::default();
        loop {
            let ended = pdf.settle(ctx, &mut shared);
            let reading = matches!(pdf.writes, Writes::Reading(_));
            if ended.is_some() || (!reading && pdf.saving.is_none()) {
                return ended;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn opened(ctx: &egui::Context, file: &Path) -> Pdf {
        let open_ctx = OpenCtx { label: "a.pdf", max_side: 1024, ctx };
        let view = open(file, &open_ctx).unwrap();
        let view: Box<dyn std::any::Any> = view;
        let mut pdf = *view.downcast::<Pdf>().unwrap();
        settled(&mut pdf, ctx);
        pdf
    }

    #[test]
    fn a_turn_is_unsaved_until_a_save_writes_it_to_the_file_and_an_undo_after_turns_it_back() {
        use crate::media::pdf::tests::{PAGES, rotations, table_file};
        let (ctx, shared) = (egui::Context::default(), Shared::default());
        let path = file("a.pdf", &table_file(&PAGES, "/Root 1 0 R"));
        let mut pdf = opened(&ctx, &path);
        assert_eq!(pdf.changes().map(|c| c.unsaved), Some(false));
        pdf.turn(Turns::from([(0, 1)]));
        pdf.turn(Turns::from([(0, 1), (1, 2)]));
        pdf.step(false);
        assert_eq!(pdf.changes.turns, Turns::from([(0, 1)]));
        assert!(pdf.changes().unwrap().unsaved && pdf.runs(Command::Save) == Some(true));
        pdf.run(&ctx, Command::Save, "a.pdf", &shared);
        assert!(matches!(settled(&mut pdf, &ctx), Some(Ok(_))));
        assert_eq!(rotations(&std::fs::read(&path).unwrap()), [180, 270]);
        assert!(pdf.changes.is_empty() && !pdf.changes().unwrap().unsaved);
        pdf.step(false);
        assert_eq!(pdf.changes.turns, Turns::from([(0, 3)]));
        pdf.step(true);
        assert!(pdf.changes.is_empty());
    }

    fn at(kind: PointerKind, x: f32, y: f32) -> Pointer {
        Pointer { kind, page: 1, x, y, scale: 1.0, shift: false, alt: false, command: false }
    }

    /// Draws a straight stroke from `from` to `to` on the second page.
    fn stroke(pdf: &mut Pdf, from: (f32, f32), to: (f32, f32)) {
        pdf.pointer(at(PointerKind::Press, from.0, from.1));
        for k in 1..=20 {
            let t = k as f32 / 20.0;
            let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            pdf.pointer(at(PointerKind::Drag, x, y));
        }
        pdf.pointer(at(PointerKind::Release, to.0, to.1));
    }

    #[test]
    fn a_stroke_on_a_page_is_a_mark_that_can_be_selected_deleted_and_restored() {
        let ctx = egui::Context::default();
        let mut pdf = pdf(&ctx);
        stroke(&mut pdf, (10.0, 10.0), (200.0, 100.0));
        assert!(pdf.changes.is_empty());
        pdf.markup.sketch.tool = ui::sketch::Tool::Shape(ui::sketch::ShapeKind::Line);
        stroke(&mut pdf, (10.0, 10.0), (200.0, 100.0));
        let line = ui::sketch::Shape::Line(pos2(10.0, 10.0), pos2(200.0, 100.0));
        assert!(matches!(&pdf.changes.marks[..], [(1, mark)] if mark.shape == line));
        assert!(pdf.changes().unwrap().unsaved);
        pdf.pointer(at(PointerKind::Click, 105.0, 55.0));
        assert_eq!(pdf.markup.sketch.selected, Some(0));
        assert!(pdf.applied.contains("\"dots\":[10.0,10.0,200.0,100.0]"), "{}", pdf.applied);
        assert!(pdf.markup.sketch.delete());
        pdf.marked();
        assert!(pdf.changes.marks.is_empty());
        pdf.step(false);
        assert_eq!(pdf.changes.marks.len(), 1);
    }

    #[test]
    fn a_drag_of_the_selected_mark_moves_it_as_one_step_of_undo() {
        let ctx = egui::Context::default();
        let mut pdf = pdf(&ctx);
        pdf.markup.sketch.tool = ui::sketch::Tool::Shape(ui::sketch::ShapeKind::Line);
        stroke(&mut pdf, (10.0, 10.0), (200.0, 10.0));
        pdf.pointer(at(PointerKind::Click, 100.0, 10.0));
        stroke(&mut pdf, (100.0, 10.0), (100.0, 60.0));
        let moved = ui::sketch::Shape::Line(pos2(10.0, 60.0), pos2(200.0, 60.0));
        assert_eq!(pdf.changes.marks.len(), 1);
        assert_eq!(pdf.changes.marks[0].1.shape, moved);
        pdf.step(false);
        assert_eq!(
            pdf.changes.marks[0].1.shape,
            ui::sketch::Shape::Line(pos2(10.0, 10.0), pos2(200.0, 10.0))
        );
    }

    #[test]
    fn while_selecting_a_drag_draws_nothing_and_the_shape_tool_draws_its_shape() {
        let ctx = egui::Context::default();
        let mut pdf = pdf(&ctx);
        stroke(&mut pdf, (10.0, 10.0), (200.0, 100.0));
        assert!(pdf.changes.marks.is_empty());
        pdf.markup.sketch.tool = ui::sketch::Tool::Shape(ui::sketch::ShapeKind::Rect);
        stroke(&mut pdf, (10.0, 10.0), (200.0, 100.0));
        let rect = egui::Rect::from_min_max(pos2(10.0, 10.0), pos2(200.0, 100.0));
        assert!(
            matches!(&pdf.changes.marks[..], [(1, mark)] if mark.shape == ui::sketch::Shape::Rect(rect))
        );
        assert!(pdf.applied.contains("\"tool\":\"shape\""), "{}", pdf.applied);
    }

    #[test]
    fn a_save_writes_the_marks_as_annotations_and_the_tab_is_saved_after() {
        use crate::media::pdf::tests::{PAGES, annotations, table_file};
        let (ctx, shared) = (egui::Context::default(), Shared::default());
        let path = file("a.pdf", &table_file(&PAGES, "/Root 1 0 R"));
        let mut pdf = opened(&ctx, &path);
        pdf.markup.sketch.tool = ui::sketch::Tool::Shape(ui::sketch::ShapeKind::Line);
        stroke(&mut pdf, (10.0, 10.0), (200.0, 100.0));
        pdf.turn(Turns::from([(0, 1)]));
        pdf.run(&ctx, Command::Save, "a.pdf", &shared);
        assert!(matches!(settled(&mut pdf, &ctx), Some(Ok(_))));
        assert_eq!(annotations(&std::fs::read(&path).unwrap(), 1), ["Line"]);
        assert!(pdf.changes.is_empty() && pdf.undo.iter().all(|changes| changes.marks.is_empty()));
    }

    #[test]
    fn the_turns_of_an_encrypted_pdf_are_only_shown_and_never_saved() {
        use crate::media::pdf::tests::{PAGES, table_file};
        let ctx = egui::Context::default();
        let encrypted = table_file(&PAGES, "/Root 1 0 R /Encrypt << /Filter /Standard >>");
        let path = file("a.pdf", &encrypted);
        let mut pdf = opened(&ctx, &path);
        pdf.turn(Turns::from([(0, 1)]));
        assert!(pdf.changes().is_none() && pdf.runs(Command::Save) == Some(false));
        assert_eq!(pdf.runs(Command::Sketch), Some(false));
    }

    #[test]
    fn a_rotation_goes_to_the_viewer_and_leaves_the_kept_turns_alone() {
        let ctx = egui::Context::default();
        let (mut pdf, shared) = (pdf(&ctx), Shared::default());
        pdf.run(&ctx, Command::RotateLeft, "a.pdf", &shared);
        assert!(pdf.changes.is_empty());
    }

    #[test]
    fn a_pinch_that_the_viewer_reports_zooms_the_pdf_up_to_the_largest_zoom() {
        assert_eq!(read_pinch("1.5"), Some(1.5));
        assert_eq!(read_pinch("-2"), None);
        assert_eq!(read_pinch("inf"), None);
        let ctx = egui::Context::default();
        let mut pdf = pdf(&ctx);
        pdf.zoom.shown_scale = 1.0;
        pdf.pinch(1.5);
        assert_eq!(pdf.zoom.scale, ui::Scale::Factor(1.5));
        pdf.pinch(10.0);
        assert_eq!(pdf.zoom.scale, ui::Scale::Factor(MAX_ZOOM));
    }

    #[test]
    fn zoom_in_stops_at_the_largest_zoom() {
        let ctx = egui::Context::default();
        let (mut pdf, shared) = (pdf(&ctx), Shared::default());
        pdf.zoom.shown_scale = 3.0;
        pdf.run(&ctx, Command::ZoomIn, "a.pdf", &shared);
        assert_eq!(pdf.zoom.scale, ui::Scale::Factor(MAX_ZOOM));
        pdf.zoom.shown_scale = MAX_ZOOM;
        assert_eq!(pdf.runs(Command::ZoomIn), Some(false));
        assert_eq!(pdf.runs(Command::ZoomOut), Some(true));
    }
}
