//! A file open in a tab.

use std::borrow::Cow;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::system::work::{self, Outcome, Work};
use crate::workspace::FilePath;
use std::sync::Arc;

use lex::lines::Rules;
use ropey::Rope;

use crate::document::marks::{Context, Layers, Reset};
use crate::document::{BOM, Config, DocId, History, Syntax, Text, TextView, TransactionId};
use crate::focus::ViewId;
use crate::system::Revision;

/// The count of recent edits that a file keeps.
const EDITS: usize = 64;

use crate::document::history::Edit;
use crate::filetype::Kind;
use crate::filetype::sniff::START;

/// An edit of the text that its history keeps.
#[derive(Clone)]
enum TextEdit {
    Splice(Splice),
    /// A change of the whole text.
    Text(Rope),
}

impl Edit<Text<'_>> for TextEdit {
    /// Applies it to the text of a document, and moves what was read from the text before as any change does.
    fn apply(self, text: &mut Text<'_>) -> Result<TextEdit, TextEdit> {
        let Text { doc, view } = text;
        Ok(match self {
            TextEdit::Splice(splice) => {
                splice.apply(&mut doc.text);
                doc.changed(splice.clone(), view);
                TextEdit::Splice(splice.reversed())
            }
            TextEdit::Text(text) => {
                let other = std::mem::replace(&mut doc.text, text);
                doc.changed_whole(view);
                TextEdit::Text(other)
            }
        })
    }
}

impl Edit<Rope> for TextEdit {
    /// Applies the edit to the text of a closed file.
    fn apply(self, text: &mut Rope) -> Result<TextEdit, TextEdit> {
        Ok(match self {
            TextEdit::Splice(splice) => {
                splice.apply(text);
                TextEdit::Splice(splice.reversed())
            }
            TextEdit::Text(whole) => TextEdit::Text(std::mem::replace(text, whole)),
        })
    }
}

/// The selection that a step of the history restores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewSelection {
    /// The view that the selection is restored into.
    view: Option<ViewId>,
    selection: (usize, usize),
}

impl ViewSelection {
    /// Reads the selection of `view` as it is now.
    fn from_view(view: &TextView) -> ViewSelection {
        ViewSelection { view: Some(view.id), selection: view.selection }
    }

    /// A selection that no view owns.
    const ANY: ViewSelection = ViewSelection { view: None, selection: (0, 0) };
}

/// The undo history of a text that moves to another window.
#[derive(Clone)]
pub struct MovedHistory(History<TextEdit, ViewSelection>);

/// The history of a file whose tab closed.
///
/// The text is the file's on disk as the tab closed, and the history applies only while the file still has that text.
#[derive(Default)]
pub struct ClosedHistory {
    history: History<TextEdit, ViewSelection>,
    text: Rope,
}

impl ClosedHistory {
    /// Identifies the step that an undo takes back, or that a redo makes again where `redo`.
    pub fn next_id(&self, redo: bool) -> Option<TransactionId> {
        let next = if redo { self.history.next_redo() } else { self.history.next_undo() };
        next.and_then(|t| t.id)
    }

    /// Whether the file at `path` still has the text that it had as its tab closed.
    pub fn current(&self, path: &str) -> bool {
        on_disk(path).is_some_and(|text| text == self.text)
    }

    /// Undoes or redoes the newest step in the file at `path` and saves it.
    ///
    /// It refuses where the file no longer has the text that the history leads back from.
    pub fn step(&mut self, path: &str, redo: bool) -> Result<(), String> {
        let name = crate::workspace::paths::name(path);
        let changed = || format!("`{name}` changed since");
        let mut text = on_disk(path).filter(|text| *text == self.text).ok_or_else(changed)?;
        self.history.step(redo, &mut text, ViewSelection::ANY);
        if let Err(why) = crate::document::file::write_text(path, &String::from(&text)) {
            // The history steps back over the edit that the file never got.
            self.history.step(!redo, &mut text, ViewSelection::ANY);
            return Err(why);
        }
        self.text = text;
        Ok(())
    }
}

/// The text that is edited of the file at `path`.
fn on_disk(path: &str) -> Option<Rope> {
    crate::document::file::read_text(path).ok().map(|text| Rope::from(text.as_str()))
}

/// A change of a file on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct DiskChange {
    pub bytes: Range<usize>,
    pub inserted: String,
}

impl DiskChange {
    /// Finds the change that makes `before` into `after`.
    ///
    /// The change spans only the bytes between the start and the end that the two share, cut where chars start.
    pub fn between(before: &str, after: &str) -> Option<DiskChange> {
        let (a, b) = (before.as_bytes(), after.as_bytes());
        let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        if start == a.len() && start == b.len() {
            return None;
        }
        // The bytes that the two share are the same chars, so a char starts at the same place in either.
        while !before.is_char_boundary(start) {
            start -= 1;
        }
        let room = a.len().min(b.len()) - start;
        let ends = a.iter().rev().zip(b.iter().rev()).take(room);
        let mut end = ends.take_while(|(x, y)| x == y).count();
        while !before.is_char_boundary(a.len() - end) {
            end -= 1;
        }
        let inserted = after[start..b.len() - end].to_string();
        Some(DiskChange { bytes: start..a.len() - end, inserted })
    }
}

/// A change of the text.
#[derive(Clone)]
pub struct Splice {
    pub(crate) at: usize,
    pub(crate) removed: Arc<str>,
    pub(crate) inserted: Arc<str>,
}

impl Splice {
    fn reversed(self) -> Splice {
        Splice { at: self.at, removed: self.inserted, inserted: self.removed }
    }

    fn apply(&self, text: &mut Rope) {
        let [at, end] = [self.at, self.at + self.removed.len()].map(|byte| text.byte_to_char(byte));
        text.remove(at..end);
        text.insert(at, &self.inserted);
    }

    /// Undoes the splice in `text`.
    fn undo(&self, text: &mut Rope) {
        let [at, end] =
            [self.at, self.at + self.inserted.len()].map(|byte| text.byte_to_char(byte));
        text.remove(at..end);
        text.insert(at, &self.removed);
    }

    /// Moves the char ranges `ranges` to where they are after the splice.
    ///
    /// A range whose chars were all removed goes. A char inside the removed chars goes to their start, and every range
    /// stays at least one char long.
    pub(crate) fn moved<T>(&self, text: &Rope, ranges: &mut Vec<(Range<usize>, T)>) {
        if ranges.is_empty() {
            return;
        }
        let at = text.byte_to_char(self.at);
        let (removed, inserted) = (self.removed.chars().count(), self.inserted.chars().count());
        ranges.retain(|(range, _)| range.start < at || range.end > at + removed);
        let moved = |c: usize| after_splice(c, at, (removed, inserted), false);
        for (range, _) in ranges {
            let start = moved(range.start);
            *range = start..moved(range.end).max(start + 1);
        }
    }
}

impl Splice {
    /// Moves the chars `places` to where they are after the splice.
    ///
    /// A char inside the removed chars goes to their start, as a range's start does in [`Splice::moved`].
    fn moved_places(&self, text: &Rope, places: &mut [usize]) {
        let at = text.byte_to_char(self.at);
        let (removed, inserted) = (self.removed.chars().count(), self.inserted.chars().count());
        places.iter_mut().for_each(|c| *c = after_splice(*c, at, (removed, inserted), false));
    }
}

/// Maps `place` to where it is after a splice.
///
/// A unit is a byte, a char or a line, and `inserted_end` picks one of two rules for a unit that the splice reached:
///
///   - where it is true, `at` itself stays and a unit inside the removed ones goes to the end of the inserted ones;
///   - where it is false, `at` goes after a pure insertion and a unit inside the removed ones goes to their start.
pub fn after_splice(
    place: usize,
    at: usize,
    (removed, inserted): (usize, usize),
    inserted_end: bool,
) -> usize {
    match place {
        _ if place < at || (inserted_end && place == at) => place,
        _ if place >= at + removed => place + inserted - removed,
        _ if inserted_end => at + inserted,
        _ => at,
    }
}

/// Keeps the selection of `view`, whose step changed `text`, inside the text, and marks it as of `version`.
fn settle(text: &Rope, version: i32, view: &mut TextView) {
    let chars = text.len_chars();
    view.selection = (view.selection.0.min(chars), view.selection.1.min(chars));
    view.version = version;
}

/// Counts the lines from 0 before char `at` of `text`.
pub fn line(text: &Rope, at: usize) -> usize {
    text.char_to_line(at.min(text.len_chars()))
}

/// A line from 0 and a column.
pub type Position = (usize, usize);

/// A change of a text.
pub type ContentChange = (Option<(Position, Position)>, String);

/// An edit of a text.
pub type Replacement = (Position, Position, String);

/// Locates the char that starts `line` of `text`, or of the last line where `text` has fewer lines.
pub fn start(text: &Rope, line: usize) -> usize {
    text.line_to_char(line.min(text.len_lines() - 1))
}

/// Converts `line` and `column` of `text` to a char where `utf16` counts the column in UTF-16 units.
pub fn char_at(text: &Rope, (line, column): Position, utf16: bool) -> usize {
    if line >= text.len_lines() {
        return text.len_chars();
    }
    let start = text.line_to_char(line);
    let last = line + 1 == text.len_lines();
    let end = if last { text.len_chars() } else { text.line_to_char(line + 1) - 1 };
    if !utf16 {
        return (start + column).min(end);
    }
    let units = text.char_to_utf16_cu(start) + column;
    text.utf16_cu_to_char(units.min(text.char_to_utf16_cu(end)))
}

/// Converts char `at` of `text` to its line and column.
pub fn position(text: &Rope, at: usize, utf16: bool) -> Position {
    let (line, at) = (line(text, at), at.min(text.len_chars()));
    let start = text.line_to_char(line);
    let units = |at| if utf16 { text.char_to_utf16_cu(at) } else { at };
    (line, units(at) - units(start))
}

/// Applies `edits` to `text` unless two of them overlap.
pub fn edited(text: &Rope, edits: &[Replacement], utf16: bool) -> Option<String> {
    let mut edits: Vec<_> = (edits.iter())
        .map(|(start, end, new)| (char_at(text, *start, utf16), char_at(text, *end, utf16), new))
        .collect();
    edits.sort_by_key(|&(start, end, _)| (start, end));
    let (mut out, mut at) = (String::with_capacity(text.len_bytes()), 0);
    for (start, end, new) in edits {
        if start < at || end < start {
            return None;
        }
        out.extend(text.slice(at..start).chunks());
        out.push_str(new);
        at = end;
    }
    out.extend(text.slice(at..).chunks());
    Some(out)
}

#[derive(Default)]
pub struct Doc {
    id: DocId,
    /// Its absolute path, or for an untitled tab its title after a NUL.
    path: FilePath,
    /// The folder of the project of a file outside every folder of the workspace, found again by a rename.
    project: Option<std::path::PathBuf>,
    text: Rope,
    /// The text on disk.
    saved: Rope,
    /// The version whose text is `saved`.
    saved_version: Option<i32>,
    /// Counts each replacement of `saved`.
    saved_changes: u64,
    /// Whether the text differs from `saved`, found again by every change and save.
    differs: bool,
    history: History<TextEdit, ViewSelection>,
    /// Counts each change of the text.
    version: i32,
    /// The version since which every change only added to the end of the text.
    grows_since: i32,
    /// The recent edits, oldest first.
    edits: Vec<Splice>,
    /// The marks of every feature that follow the text.
    layers: Layers,
    /// Whether what a codec writes besides the text changed since the last save.
    pub(crate) extra_changed: bool,
    /// Its coloring by the lexer of its kind.
    syntax: Syntax,
    /// The kind that [`Doc::preview`] colors the text as and its coloring.
    preview: Option<(Option<Kind>, Syntax)>,
    /// Decided when the file is read and again when an edit adds or removes a line break at its start.
    kind: Option<Kind>,
    /// The indentation of the text once it is found.
    indent: Option<lex::lines::Indent>,
    /// The indentation picked in the status line.
    chosen_indent: Option<lex::lines::Indent>,
    /// The settings from `.editorconfig` files.
    config: Config,
    /// Whether the file started with a byte order mark.
    bom: bool,
    /// The kind chosen by Change Language Mode, `Some(None)` for plain text, which overrides its name and first line.
    choice: Option<Option<Kind>>,
    /// The save of the text.
    saving: Option<Save>,
    /// Whether a save was requested during the write in flight.
    again: bool,
    /// The file's stamp at the last read or write.
    stamp: Stamp,
    /// The file's stamp when the file was last read while clean.
    read_stamp: Stamp,
    /// The file's stamp at the end of its last write.
    saved_stamp: Stamp,
    /// The file's new text on disk while the typed text is dirty.
    disk_text: Option<String>,
}

/// Copies the first bytes of `text` that [`Kind::detect`] reads, cut at the start of a char.
fn opening(text: &Rope) -> String {
    let end = text.byte_to_char(text.len_bytes().min(START));
    text.slice(..end).to_string()
}

/// Applies the indent that a person picked over `rules`.
fn picked(rules: Rules, indent: Option<lex::lines::Indent>) -> Rules {
    match indent {
        Some(lex::lines::Indent::Tabs) => Rules { tabs: true, ..rules },
        Some(lex::lines::Indent::Spaces(width)) => Rules { tabs: false, width, ..rules },
        None => rules,
    }
}

/// Returns how the first lines of `text` are indented.
///
/// Each line is read only up to its first char of text, and that head is copied only where the head spans two chunks.
fn indent(text: &Rope) -> Option<lex::lines::Indent> {
    let heads = text.lines().map(|line| {
        let lead = line.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        let head = line.slice(..(lead + 1).min(line.len_chars()));
        head.as_str().map_or_else(|| Cow::Owned(head.to_string()), Cow::Borrowed)
    });
    lex::lines::detect_indent(heads)
}

/// The longest title that a buffer takes from its text, in chars.
const TITLE: usize = 40;

/// The title that a buffer takes from its text after any shebang.
pub fn heading(text: &Rope) -> Option<String> {
    let mut lines = text.lines().take(16).map(|line| line.chars().take(256).collect::<String>());
    let line = lines.find(|line| !line.trim().is_empty() && !line.starts_with("#!"))?;
    let line = line.trim();
    if line.chars().count() <= TITLE {
        return Some(line.to_string());
    }
    let cut: String = line.chars().take(TITLE - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// Picks the tag of the file at `path`.
///
/// A file whose name gives it no tag bears `01` in the hue of plain text, as a format's letters. A certificate that is
/// not text keeps a certificate's tag.
pub fn binary_tag(path: &str) -> ui::tree::Tag {
    let binary = ui::tree::Tag { mark: ui::tree::Mark::Text("01"), hue: ui::Hue::Text };
    Kind::tag_for(path, Kind::detect(path, "")).unwrap_or(binary)
}

/// The end of the reason that a file does not open as text.
pub const NOT_TEXT: &str = "is not text";

/// The bytes at the start of a file that decide whether it is text.
const SNIFF: usize = 8 << 10;

/// Whether the file at `path` is not text.
pub fn binary(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut head = vec![0; SNIFF];
    let Ok(read) = read_up_to(&mut file, &mut head) else { return false };
    binary_start(&head[..read])
}

/// Whether a file that starts with `head` is not text.
pub fn binary_start(head: &[u8]) -> bool {
    let head = &head[..head.len().min(SNIFF)];
    head.contains(&0) || std::str::from_utf8(head).is_err_and(|e| e.error_len().is_some())
}

/// Reads into `buffer` until it is full or the file ends, giving the bytes read.
pub(crate) fn read_up_to(file: &mut std::fs::File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match file.read(&mut buffer[read..])? {
            0 => break,
            n => read += n,
        }
    }
    Ok(read)
}

/// Writes a file of a codec from its text and the contents that the file had.
pub type Encode = Box<dyn FnOnce(&str, &str) -> String + Send>;

/// A save of a text.
enum Save {
    /// Written on the frame unless a step before the write defers it.
    Fresh,
    /// Deferred by a step before the write, such as formatting.
    Deferred,
    /// Let go by the step that deferred it, and written on the frame.
    Due,
    /// The write in flight.
    Writing(Work<Stamp>, Rope, i32, bool),
}

/// A file's modification time and size.
pub type Stamp = Option<(std::time::SystemTime, u64)>;

pub fn stamp(file: &Path) -> Stamp {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Doc {
    /// The file `path` in the folder `root`.
    ///
    /// A byte order mark that starts the file is left out of its text and kept to write back.
    pub fn read(root: &Path, path: &str) -> Result<Doc, String> {
        let (file, config) =
            (root.join(path), crate::document::Config::from_file(&root.join(path)));
        let (stamp, (text, bom)) = (stamp(&file), super::file::decode(&file, path)?);
        Ok(Doc { bom, config, ..Doc::new(path, Rope::from(text), stamp) })
    }

    /// Reads the file `path` and replaces its text as one unsaved edit.
    ///
    /// An untitled file, a missing file and a file that is not text start out empty.
    pub fn with_text(root: &Path, path: &str, text: &str) -> Result<Doc, String> {
        let file = root.join(path);
        let on_disk =
            crate::workspace::paths::untitled(path).is_none() && file.symlink_metadata().is_ok();
        let mut doc = match on_disk {
            true => Doc::read(root, path).or_else(|why| match why.ends_with(NOT_TEXT) {
                true => Ok(Doc::new(path, Rope::new(), stamp(&file))),
                false => Err(why),
            })?,
            false => Doc::new(path, Rope::new(), None),
        };
        if doc.text() != text {
            let all = 0..doc.text().len_bytes();
            Text { doc: &mut doc, view: &mut TextView::default() }.splice(all, text);
        }
        Ok(doc)
    }

    /// The file `path` whose text on disk is `text`.
    pub fn new(path: impl Into<FilePath>, text: Rope, stamp: Stamp) -> Doc {
        let path = path.into();
        let kind = Kind::detect(&path, &opening(&text));
        let syntax = Syntax::from_kind(kind);
        let mut doc =
            Doc { path, saved: text.clone(), text, kind, syntax, stamp, ..Doc::default() };
        (doc.saved_version, doc.read_stamp) = (Some(doc.version), stamp);
        doc.indent = indent(&doc.text);
        doc.reset(Reset::Path, None);
        doc
    }

    pub fn kind(&self) -> Option<Kind> {
        self.kind
    }

    pub(crate) fn id(&self) -> DocId {
        self.id
    }

    pub fn path(&self) -> &FilePath {
        &self.path
    }

    /// Reads the stamp of the file from its last read or write.
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }

    /// Reads the stamp of the file from its last read while clean.
    pub fn read_stamp(&self) -> Stamp {
        self.read_stamp
    }

    /// Reads the stamp of the file from the end of its last write.
    pub fn saved_stamp(&self) -> Stamp {
        self.saved_stamp
    }

    /// Names the file's project folder, if the file is outside every workspace folder.
    pub fn project(&self) -> Option<&Path> {
        self.project.as_deref()
    }

    pub fn set_project(&mut self, project: Option<PathBuf>) {
        self.project = project;
    }

    /// Locates the file's project folder by path and kind.
    pub fn find_project(&mut self, loose: bool) {
        let home = std::env::home_dir();
        let root =
            |kind| crate::workspace::project::root(kind, Path::new(&self.path), home.as_deref());
        self.project = self.kind.filter(|_| loose).and_then(root);
    }

    pub fn config(&self) -> Config {
        self.config
    }

    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }

    /// Counts each change of the marks of its layers.
    pub fn marks_revision(&self) -> Revision {
        self.layers.revision()
    }

    pub(crate) fn layers(&self) -> &Layers {
        &self.layers
    }

    pub(crate) fn layers_mut(&mut self) -> &mut Layers {
        &mut self.layers
    }

    pub fn disk_text(&self) -> Option<&str> {
        self.disk_text.as_deref()
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    pub fn version(&self) -> i32 {
        self.version
    }

    /// Whether the text is the text at `version` with nothing but more at its end.
    pub(crate) fn only_grew(&self, version: i32) -> bool {
        version >= self.grows_since
    }

    pub fn saved(&self) -> &Rope {
        &self.saved
    }

    pub fn saved_version(&self) -> Option<i32> {
        self.saved_version
    }

    pub fn saved_changes(&self) -> u64 {
        self.saved_changes
    }

    pub fn bom(&self) -> bool {
        self.bom
    }

    pub fn syntax(&self) -> &Syntax {
        self.preview.as_ref().map_or(&self.syntax, |(_, syntax)| syntax)
    }

    /// The kind that [`Doc::preview`] colors the text as.
    pub(crate) fn previewed(&self) -> Option<Option<Kind>> {
        self.preview.as_ref().map(|&(kind, _)| kind)
    }

    /// Colors the text as `kind` without choosing it.
    ///
    /// The kind, its server and the marks stay, so Change Language Mode can show a kind without choosing it.
    /// The server's coloring is not drawn over a preview, because it describes the doc's own kind.
    pub fn preview(&mut self, kind: Option<Option<Kind>>) {
        let kind = kind.filter(|&kind| kind != self.kind);
        if self.preview.as_ref().map(|&(kind, _)| kind) != kind {
            self.preview = kind.map(|kind| (kind, Syntax::from_kind(kind)));
        }
    }

    #[cfg(test)]
    pub fn syntax_mut(&mut self) -> &mut Syntax {
        &mut self.syntax
    }

    /// The rules for whole lines.
    ///
    /// Each indent overrides the ones before it:
    ///
    /// - `saved`, the indent kept for the file's kind in its folder, where the text's first lines do not show one;
    /// - the indent that the text's first lines show, as the kind's rules take it;
    /// - the settings of the file's `.editorconfig` files;
    /// - the indent picked in the status line, until the file closes.
    pub fn rules(&self, saved: Option<lex::lines::Indent>) -> Rules {
        let rules = self.kind.map_or_else(Rules::default, Kind::rules);
        let rules = match self.indent {
            Some(found) => rules.indented(Some(found)),
            None => picked(rules, saved),
        };
        picked(self.config.rules(rules), self.chosen_indent)
    }

    /// The indentation that Tab and Enter make.
    pub fn indentation(&self, saved: Option<lex::lines::Indent>) -> lex::lines::Indent {
        let rules = self.rules(saved);
        if rules.tabs { lex::lines::Indent::Tabs } else { lex::lines::Indent::Spaces(rules.width) }
    }

    /// Makes Tab and Enter indent by `indent` until the file closes, leaving the indentation of the text as it is.
    pub fn choose_indent(&mut self, indent: lex::lines::Indent) {
        self.chosen_indent = Some(indent);
    }

    /// Makes `kind` the kind whatever the name and first line say, plain text where `kind` is none.
    pub fn choose(&mut self, kind: Option<Kind>) {
        self.choice = Some(kind);
        if kind != self.kind {
            self.retype(kind);
        }
        self.reset(Reset::Path, None);
    }

    /// Decides its kind and colors again.
    pub fn restyle(&mut self) {
        match self.decided() {
            kind if kind != self.kind => self.retype(kind),
            kind => self.syntax = Syntax::from_kind(kind),
        }
    }

    fn decided(&self) -> Option<Kind> {
        self.choice.unwrap_or_else(|| Kind::detect(&self.path, &opening(&self.text)))
    }

    /// Makes `kind` the kind, colors the text again and drops the server's tokens and diagnostics.
    fn retype(&mut self, kind: Option<Kind>) {
        self.kind = kind;
        self.syntax = Syntax::from_kind(kind);
        self.reset(Reset::Kind, None);
    }

    /// Resets every layer of marks for `reset`.
    fn reset(&mut self, reset: Reset, view: Option<&mut TextView>) {
        let (text, kind, path) = (&self.text, self.kind, self.path.as_str());
        self.layers.reset(reset, &mut Context { text, kind, path, view });
    }

    /// Points the document at `path` and decides its kind again.
    ///
    /// Its settings are read again on the frame. Its diagnostics, which the store keeps by path, go until they are
    /// found at the new path.
    pub fn rename(&mut self, path: &FilePath) {
        (self.path, self.choice) = (path.clone(), None);
        self.set_diagnostics(Vec::new());
        if crate::workspace::paths::on_disk(path) {
            self.config = crate::document::Config::from_file(Path::new(path));
        }
        let kind = self.decided();
        if kind != self.kind {
            self.retype(kind);
        }
        self.reset(Reset::Path, None);
    }

    /// Whether the text differs from the file's or is being written to it.
    pub fn dirty(&self) -> bool {
        self.differs || self.saving.is_some() || self.extra_changed
    }

    /// Whether a save of the text is pending.
    pub fn writing(&self) -> bool {
        self.saving.is_some()
    }

    /// Asks for a save of the text.
    pub fn ask_save(&mut self) {
        match self.saving {
            None => self.saving = Some(Save::Fresh),
            Some(Save::Writing(..)) => self.again = true,
            Some(_) => {}
        }
    }

    /// Defers the save just requested until [`Doc::release_save`], and gives whether there was one.
    pub fn defer_save(&mut self) -> bool {
        let fresh = matches!(self.saving, Some(Save::Fresh));
        if fresh {
            self.saving = Some(Save::Deferred);
        }
        fresh
    }

    /// Lets the deferred save write.
    pub fn release_save(&mut self) {
        if let Some(Save::Deferred) = self.saving {
            self.saving = Some(Save::Due);
        }
    }

    /// Whether a save waits on nothing but its write.
    pub fn save_due(&self) -> bool {
        matches!(self.saving, Some(Save::Fresh | Save::Due))
    }

    /// Labels the newest step of its history with `id`.
    pub fn join(&mut self, id: TransactionId) {
        self.history.join(id);
    }

    /// Identifies the step that an undo takes back, or that a redo makes again where `redo`.
    pub fn next_id(&self, redo: bool) -> Option<TransactionId> {
        let next = if redo { self.history.next_redo() } else { self.history.next_undo() };
        next.and_then(|t| t.id)
    }

    /// Whether its history has a step for an undo to take back.
    pub fn can_undo(&self) -> bool {
        self.history.next_undo().is_some()
    }

    /// The history to keep as the tab closes.
    ///
    /// Unsaved changes are undone, which leaves them for a redo. Nothing is kept in these cases.
    ///
    ///   - the history is empty;
    ///   - the history does not lead back to the saved text;
    ///   - a write is in flight.
    ///
    /// A redo of each change restores the `selection` of its view, into whichever view opens the file again.
    pub fn into_closed(self, selection: (usize, usize)) -> Option<ClosedHistory> {
        let (mut history, mut text) = (self.history, self.text);
        if self.saving.is_some()
            || self.extra_changed
            || history.next_undo().is_none() && history.next_redo().is_none()
        {
            return None;
        }
        for selection in history.selections_mut() {
            selection.view = None;
        }
        let selection = ViewSelection { view: None, selection };
        while text != self.saved {
            history.step(false, &mut text, selection)?;
        }
        Some(ClosedHistory { history, text })
    }

    /// Copies its history for another window.
    ///
    /// An undo there restores each selection into whichever view shows the text.
    pub fn moved_history(&self) -> MovedHistory {
        let mut history = self.history.clone();
        history.selections_mut().for_each(|selection| selection.view = None);
        MovedHistory(history)
    }

    /// Adopts the history of the same text from another window.
    pub fn adopt_moved(&mut self, moved: MovedHistory) {
        self.history = moved.0;
    }

    /// Adopts `kept` as its history where its text is the text that `kept` leads back from.
    pub fn restore(&mut self, closed: ClosedHistory) {
        let fresh = self.history.next_undo().is_none() && self.history.next_redo().is_none();
        if fresh && !self.dirty() && self.text == closed.text {
            self.history = closed.history;
        }
    }

    /// Keeps the typed text over the changed file on disk, dirty against the disk.
    pub fn keep(&mut self) {
        if let Some(text) = self.disk_text.take() {
            (self.saved, self.saved_version) = (Rope::from(text), None);
            self.saved_changes += 1;
        }
        self.compare();
    }

    /// Finds whether the text differs from `saved`.
    fn compare(&mut self) {
        self.differs = self.text.len_bytes() != self.saved.len_bytes() || self.text != self.saved;
    }

    /// Counts `splice`, a step of `view`, and moves what was read from the text before it.
    fn changed(&mut self, splice: Splice, view: &mut TextView) {
        (self.version, self.preview) = (self.version + 1, None);
        let at_end = splice.at + splice.inserted.len() == self.text.len_bytes();
        if !(splice.removed.is_empty() && at_end) {
            self.grows_since = self.version;
        }
        self.compare();
        // Detection reads only the first lines, so a splice below them leaves its answer as it was.
        if self.indent.is_none() && self.text.byte_to_line(splice.at) < lex::lines::DETECT_LINES {
            self.indent = indent(&self.text);
        }
        // Detection reads the first statement within the start, so only a finished or joined line there changes its
        // answer, and a line half typed does not flicker between kinds.
        let line_break = splice.inserted.contains('\n') || splice.removed.contains('\n');
        let kind = if splice.at < START && line_break { self.decided() } else { self.kind };
        if kind == self.kind {
            self.syntax.edit(&self.text, splice.at);
        } else {
            self.retype(kind);
        }
        let (text, kind, path) = (&self.text, self.kind, self.path.as_str());
        let mut context = Context { text, kind, path, view: Some(&mut *view) };
        self.layers.moved(&splice, &mut context);
        self.edits.push(splice);
        if self.edits.len() > EDITS {
            self.edits.remove(0);
        }
        settle(&self.text, self.version, view);
    }

    /// Counts a change of the whole text and clears the recent edits.
    fn changed_whole(&mut self, view: &mut TextView) {
        (self.version, self.preview) = (self.version + 1, None);
        self.grows_since = self.version;
        self.compare();
        self.indent = self.indent.or_else(|| indent(&self.text));
        let kind = self.decided();
        self.syntax = Syntax::from_kind(kind);
        if kind != self.kind {
            self.retype(kind);
        }
        self.edits.clear();
        self.reset(Reset::Text, Some(&mut *view));
        settle(&self.text, self.version, view);
    }

    /// Reads the chars of the text as it is now at `spans`.
    ///
    /// The spans are positions in the server's encoding of the text at `version`, moved through every edit since.
    /// They are sorted by start, and none are given where `version` is newer than the text or older than its edits.
    pub fn regions<T>(
        &self,
        version: i32,
        spans: impl IntoIterator<Item = (Position, Position, T)>,
        utf16: bool,
    ) -> Vec<(Range<usize>, T)> {
        let Some((since, mut text)) = self.at(version) else { return Vec::new() };
        let spans = spans.into_iter().map(|(start, end, meaning)| {
            let [start, end] = [start, end].map(|at| char_at(&text, at, utf16));
            (start..end.max(start + 1), meaning)
        });
        let mut spans: Vec<_> = spans.collect();
        spans.sort_by_key(|(range, _)| range.start);
        for splice in &self.edits[since..] {
            splice.moved(&text, &mut spans);
            splice.apply(&mut text);
        }
        spans
    }

    /// Moves the chars `places` of the text at `version` through every edit since.
    ///
    /// A char inside removed chars goes to their start. It gives false and moves nothing where the edits do not reach
    /// back to `version`, as after a change of the whole text.
    pub fn moved_since(&self, version: i32, places: &mut [usize]) -> bool {
        let Some((since, mut text)) = self.at(version) else { return false };
        for splice in &self.edits[since..] {
            splice.moved_places(&text, places);
            splice.apply(&mut text);
        }
        true
    }

    /// The changes that bring a reader from `version` to the current text.
    ///
    /// They are the splices since, each with its range in the prior text, its columns in UTF-16 units where `utf16`.
    /// They are the whole text where the reader takes no ranges or `version` is older than the edits.
    pub fn changes(&self, version: i32, ranges: bool, utf16: bool) -> Vec<ContentChange> {
        let Some(since) = self.since(version).filter(|_| ranges) else {
            return vec![(None, String::from(&self.text))];
        };
        // Each splice is undone from the text as it is now, newest first, so that its range is read in the text
        // before it. The pasted text is then never inserted again.
        let mut text = self.text.clone();
        let mut changes: Vec<ContentChange> = (self.edits[since..].iter().rev())
            .map(|splice| {
                splice.undo(&mut text);
                let [start, end] = [splice.at, splice.at + splice.removed.len()]
                    .map(|byte| position(&text, text.byte_to_char(byte), utf16));
                (Some((start, end)), splice.inserted.to_string())
            })
            .collect();
        changes.reverse();
        changes
    }

    /// Locates the first edit since `version` and the text at `version`.
    fn at(&self, version: i32) -> Option<(usize, Rope)> {
        let since = self.since(version)?;
        let mut text = self.text.clone();
        self.edits[since..].iter().rev().for_each(|splice| splice.undo(&mut text));
        Some((since, text))
    }

    /// Locates the first edit since `version`.
    fn since(&self, version: i32) -> Option<usize> {
        let since = usize::try_from(self.version - version).ok();
        since.and_then(|n| self.edits.len().checked_sub(n))
    }
}

impl Doc {
    /// Encodes the text with the byte order mark that a save would write.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mark = if self.bom || self.config.bom { BOM.to_string() } else { String::new() };
        (mark + &String::from(&self.text)).into_bytes()
    }
}

/// The edits and the reads and writes of a text that move the selection of its view.
impl Text<'_> {
    /// Writes the text as it is now off the frame.
    ///
    /// The text is first tidied as its settings say, as one step of the history. `encode` writes a file of a codec,
    /// and a byte order mark starts any other file where the file started with one or its settings ask for one.
    pub(crate) fn write(&mut self, ctx: &egui::Context, root: &Path, encode: Option<Encode>) {
        if !self.doc.save_due() {
            return;
        }
        if let Some((range, tidied)) = self.doc.config.tidied(&self.doc.text) {
            self.respliced(range, &tidied);
        }
        let (file, text) = (root.join(&self.doc.path), self.doc.text.clone());
        let bom = (self.doc.bom || self.doc.config.bom) && encode.is_none();
        let is_new = self.doc.stamp.is_none();
        let write = move |job: &work::Job<Stamp>| {
            // The folder of a new file may be new too, such as the one of the first theme.
            if let Some(folder) = file.parent().filter(|_| is_new) {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            // A codec keeps the metadata and outputs of the file on disk, so that file is read before it is written.
            let original =
                encode.map(|encode| (encode, std::fs::read_to_string(&file).unwrap_or_default()));
            let mut out = std::io::BufWriter::new(File::create(&file).map_err(|e| e.to_string())?);
            let written = match original {
                Some((encode, original)) => {
                    out.write_all(encode(&String::from(&text), &original).as_bytes())
                }
                None if bom => write!(out, "{}", BOM).and_then(|()| text.write_to(&mut out)),
                None => text.write_to(&mut out),
            };
            written.and_then(|()| out.flush()).map_err(|e| e.to_string())?;
            job.send(stamp(&file));
            Ok(())
        };
        let extra = std::mem::take(&mut self.doc.extra_changed);
        let work = Work::start(ctx, None, write);
        self.doc.saving = Some(Save::Writing(work, self.doc.text.clone(), self.doc.version, extra));
    }

    /// Finishes the write in flight once it ends.
    ///
    /// Its text counts as saved on success. A save requested during the write is then due even while formatting.
    pub(crate) fn written(&mut self) -> Option<Result<(), String>> {
        let Some(Save::Writing(work, ..)) = self.doc.saving.as_mut() else { return None };
        if let Some(stamp) = work.take().pop() {
            self.doc.stamp = stamp;
        }
        let result = match work.outcome()? {
            Outcome::Done => Ok(()),
            outcome => Err(outcome.why()),
        };
        let Some(Save::Writing(_, text, version, extra)) = self.doc.saving.take() else {
            return None;
        };
        if result.is_ok() {
            (self.doc.saved, self.doc.saved_version, self.doc.disk_text) =
                (text, Some(version), None);
            self.doc.saved_changes += 1;
            self.doc.saved_stamp = self.doc.stamp;
            self.doc.compare();
        } else {
            self.doc.extra_changed |= extra;
        }
        if std::mem::take(&mut self.doc.again) {
            self.doc.saving = Some(Save::Due);
        }
        Some(result)
    }

    /// Replaces the text with `formatted` as one step of the history.
    ///
    /// It splices only what lies between the start and the end that they share, and keeps either end of the selection
    /// inside that span on its line and column.
    pub(crate) fn reformat(&mut self, formatted: &str) {
        let text = String::from(&self.doc.text);
        let (a, b) = (text.as_bytes(), formatted.as_bytes());
        let mut prefix = a.iter().zip(b).take_while(|(a, b)| a == b).count();
        while !text.is_char_boundary(prefix) || !formatted.is_char_boundary(prefix) {
            prefix -= 1;
        }
        let (rest, new) = (a[prefix..].iter().rev(), b[prefix..].iter().rev());
        let mut suffix = rest.zip(new).take_while(|(a, b)| a == b).count();
        while !text.is_char_boundary(text.len() - suffix)
            || !formatted.is_char_boundary(formatted.len() - suffix)
        {
            suffix -= 1;
        }
        if prefix + suffix == text.len() && prefix + suffix == formatted.len() {
            return;
        }
        let range = prefix..text.len() - suffix;
        self.respliced(range, &formatted[prefix..formatted.len() - suffix]);
    }

    /// Replaces the bytes `range` with `inserted` as one step of the history.
    fn respliced(&mut self, range: Range<usize>, inserted: &str) {
        let (before, (anchor, head)) = (self.doc.text.clone(), self.view.selection);
        self.splice(range.clone(), inserted);
        let at = before.byte_to_char(range.start);
        let removed = before.byte_to_char(range.end) - at;
        let inserted = self.doc.text.byte_to_char(range.start + inserted.len()) - at;
        let moved = |c: usize| match c {
            _ if c < at => c,
            _ if c >= at + removed => c + inserted - removed,
            _ => {
                char_at(&self.doc.text, position(&before, c, false), false).clamp(at, at + inserted)
            }
        };
        self.view.selection = (moved(anchor), moved(head));
    }

    /// Replaces the bytes `range` of the text with `inserted`.
    pub(crate) fn splice(&mut self, range: Range<usize>, inserted: &str) {
        let removed = self.doc.text.byte_slice(range.clone()).to_string();
        let splice = Splice { at: range.start, removed: removed.into(), inserted: inserted.into() };
        let back = vec![TextEdit::Splice(splice.clone().reversed())];
        self.doc.history.record(back, ViewSelection::from_view(self.view), None);
        self.apply(splice);
    }

    fn apply(&mut self, splice: Splice) {
        splice.apply(&mut self.doc.text);
        self.doc.changed(splice, self.view);
    }

    /// Makes `text` the whole text and derives everything from it again.
    pub(crate) fn replace(&mut self, text: Rope) {
        let before = std::mem::replace(&mut self.doc.text, text);
        self.doc.history.record(
            vec![TextEdit::Text(before)],
            ViewSelection::from_view(self.view),
            None,
        );
        self.doc.changed_whole(self.view);
    }

    /// Undoes the newest step of its history, or redoes the newest undone one.
    ///
    /// The selection that the step recorded is restored into its view where the step is its own. A step of another view
    /// leaves the selection of this view on the same chars, as any view keeps through other views' steps.
    pub(crate) fn undo(&mut self, redo: bool) {
        // The history is taken out while its edits apply to the rest of the document.
        let mut history = std::mem::take(&mut self.doc.history);
        let (now, version) = (ViewSelection::from_view(self.view), self.doc.version);
        let mut text = Text { doc: &mut *self.doc, view: &mut *self.view };
        let restored = history.step(redo, &mut text, now);
        self.doc.history = history;
        let Some(restored) = restored else { return };
        let mut ends = match restored.view.is_none_or(|owner| owner == self.view.id) {
            true => [restored.selection.0, restored.selection.1],
            false => {
                let mut ends = [now.selection.0, now.selection.1];
                _ = self.doc.moved_since(version, &mut ends);
                ends
            }
        };
        ends = ends.map(|end| end.min(self.doc.text.len_chars()));
        self.view.selection = (ends[0], ends[1]);
    }

    /// Adopts a change of the file on disk.
    ///
    /// For a dirty file, the text on disk is kept to ask about, and the result is whether that text is newly kept.
    /// Nothing is taken while a write is in flight.
    pub(crate) fn disk(&mut self, change: Option<DiskChange>, stamp: Stamp) -> bool {
        if self.doc.saving.is_some() {
            return false;
        }
        self.doc.stamp = stamp;
        self.doc.read_stamp = if self.doc.dirty() { self.doc.read_stamp } else { stamp };
        let Some(change) = change else { return false };
        if !self.doc.differs {
            self.take(change);
            return false;
        }
        let mut text = String::from(&self.doc.saved);
        text.replace_range(change.bytes, &change.inserted);
        let fresh = self.doc.disk_text.as_ref() != Some(&text);
        if fresh {
            self.doc.disk_text = Some(text);
        }
        fresh
    }

    /// Replaces the text with `text`.
    pub(crate) fn reload(&mut self, text: String) {
        let change = DiskChange::between(&String::from(&self.doc.text), &text);
        self.take(change.unwrap_or(DiskChange { bytes: 0..0, inserted: String::new() }));
    }

    /// Makes `change` of the file on disk in the text.
    ///
    /// Only the bytes that changed are spliced, and the view keeps its chars where they still fit the text.
    ///
    ///   - A change that only adds to the end, as a log's does, does not make a step.
    ///   - Any other change is one step of the history that its view makes.
    ///   - An empty change makes no step.
    fn take(&mut self, change: DiskChange) {
        let DiskChange { bytes, inserted } = change;
        let (end, empty) = (self.doc.text.len_bytes(), bytes.is_empty() && inserted.is_empty());
        // The indentation is sought again where the change reaches the lines that it is detected from.
        if !empty && self.doc.text.byte_to_line(bytes.start.min(end)) < lex::lines::DETECT_LINES {
            self.doc.indent = None;
        }
        if bytes == (end..end) && !empty {
            self.apply(Splice { at: end, removed: "".into(), inserted: inserted.into() });
        } else if !empty {
            self.splice(bytes, &inserted);
        }
        (self.doc.saved, self.doc.differs, self.doc.disk_text) =
            (self.doc.text.clone(), false, None);
        self.view.pending_marker = None;
        self.doc.saved_version = Some(self.doc.version);
        self.doc.saved_changes += 1;
    }

    /// Replaces the typed text with the text that changed on disk.
    pub(crate) fn reload_disk(&mut self) {
        if let Some(text) = self.doc.disk_text.take() {
            self.reload(text);
            self.doc.read_stamp = self.doc.stamp;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::file;

    #[test]
    fn a_disk_change_spans_only_the_bytes_that_differ_cut_where_chars_start() {
        let change = |bytes, inserted: &str| Some(DiskChange { bytes, inserted: inserted.into() });
        assert_eq!(DiskChange::between("same", "same"), None);
        assert_eq!(DiskChange::between("one\n", "one\ntwo\n"), change(4..4, "two\n"));
        assert_eq!(DiskChange::between("a b c", "a X c"), change(2..3, "X"));
        assert_eq!(DiskChange::between("ab", "aab"), change(1..1, "a"));
        assert_eq!(DiskChange::between("aé", "aè"), change(1..3, "è"));
        assert_eq!(DiskChange::between("éa", "èa"), change(0..2, "è"));
    }

    #[test]
    fn an_append_on_disk_is_no_step_of_the_history_and_any_other_change_is_one() {
        let path = file("file.bin", b"a\n");
        let mut doc = Doc::read(path.parent().unwrap(), "file.bin").unwrap();
        let mut view = TextView::default();
        let mut text = Text::new(&mut doc, &mut view);
        let stamp = stamp(&path);
        text.disk(Some(DiskChange { bytes: 2..2, inserted: "b\n".into() }), stamp);
        assert!(text.text() == "a\nb\n" && !text.dirty());
        text.undo(false);
        assert_eq!(text.text(), "a\nb\n");
        text.disk(Some(DiskChange { bytes: 0..1, inserted: "A".into() }), stamp);
        assert!(text.text() == "A\nb\n" && !text.dirty());
        text.undo(false);
        assert_eq!(text.text(), "a\nb\n");
    }

    #[test]
    fn a_selection_past_the_end_of_the_text_is_set_to_its_end() {
        let (mut doc, mut view) = (Doc::new("a.txt", Rope::from("é\n"), None), TextView::default());
        let mut text = Text::new(&mut doc, &mut view);
        text.set_selection((1, 9));
        assert_eq!(text.selection(), (1, 2));
    }

    #[test]
    fn a_file_is_binary_by_a_nul_or_bytes_that_are_not_utf8_in_its_start() {
        assert!(binary(&file("elf", b"ELF\0\x01")));
        assert!(binary(&file("latin", b"caf\xe9 au lait")));
        assert!(!binary(&file("text", "naïve text\n".as_bytes())));
        assert!(!binary(&file("empty", b"")));
    }

    #[test]
    fn a_char_cut_by_the_end_of_the_start_does_not_make_a_file_binary() {
        let mut bytes = vec![b'a'; SNIFF - 1];
        bytes.extend("é".as_bytes());
        assert!(!binary(&file("cut", &bytes)));
    }
}
