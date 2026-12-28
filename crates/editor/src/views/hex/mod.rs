//! A file that is not text, shown as its bytes in a hex view.

use std::collections::{BTreeMap, HashMap};
use std::io::{Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dissect::{Field, magic};
use egui::{Key, Modifiers, Ui};
use regex::bytes::{Regex, RegexBuilder};
use ui::hex::{Bytes, Class, Form, Found, Hex, Request, Sample, Value};

use crate::document::doc::{Stamp, read_up_to, stamp};
use crate::document::history::{Edit, History};
use crate::filetype::{FieldReader, Kind};
use crate::focus::Focused;
use crate::system::clipboard::Content;
use crate::system::work::{self, Job, Work};
use crate::system::{ClipboardResult, Clipping};
use crate::views::file::{EditState, dot, downcast};
use crate::views::paged::PageCache;
use crate::views::{FileCtx, FileView, Opener, Place, Unit, View};
use crate::window::{Command, Effect, Shared, primary, quantity, thousands};

pub(crate) mod fields;
mod inspection;
#[cfg(test)]
mod tests;

use fields::Linked;

/// The bytes of a page.
const PAGE: u64 = 64 << 10;
/// The pages kept besides those in view.
const CACHE: usize = 32;
/// The most stretches that the codemap samples.
const SAMPLES: u64 = 2048;
/// The most bytes read of each stretch that the codemap samples.
const SAMPLE: u64 = 4096;
/// The most matches that a search keeps, though it counts them all.
const MAX_MATCHES: usize = if cfg!(test) { 100 } else { 100_000 };
/// The bytes of a file that a search reads at once.
const CHUNK: u64 = if cfg!(test) { 64 } else { 4 << 20 };
/// The bytes that each chunk of a search reads past its end.
const OVERLAP: u64 = if cfg!(test) { 16 } else { 4096 };
/// The time that a search goes between sending what it found.
const PACE: Duration = Duration::from_millis(100);
/// Reads the bytes `range` of the file at `path`, fewer where the file ends first.
fn read(path: &Path, range: Range<u64>) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(range.start)).map_err(|e| e.to_string())?;
    let mut buffer = vec![0; (range.end - range.start) as usize];
    let read = read_up_to(&mut file, &mut buffer).map_err(|e| e.to_string())?;
    buffer.truncate(read);
    Ok(buffer)
}

/// Writes each byte of `bytes` over the file at `path`.
pub fn overwrite(path: &Path, bytes: &[(u64, u8)]) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new().write(true).open(path).map_err(|e| e.to_string())?;
    let mut from = 0;
    while from < bytes.len() {
        let at = bytes[from].0;
        let count =
            bytes[from..].iter().enumerate().take_while(|(k, b)| b.0 == at + *k as u64).count();
        let run: Vec<u8> = bytes[from..from + count].iter().map(|b| b.1).collect();
        file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        file.write_all(&run).map_err(|e| e.to_string())?;
        from += count;
    }
    file.sync_all().map_err(|e| e.to_string())
}

/// A byte that an overwrite wrote.
#[derive(Clone, Copy, Debug)]
struct Written {
    /// The file's byte, as last read or saved.
    was: u8,
    /// The byte that the view shows.
    now: u8,
}

/// The bytes that overwrites wrote by their offsets.
type Overwrites = BTreeMap<u64, Written>;

/// An overwrite of the byte at `at` with `byte`.
pub(crate) struct Overwrite {
    at: u64,
    byte: u8,
}

impl Edit<Overwrites> for Overwrite {
    fn apply(self, written: &mut Overwrites) -> Result<Overwrite, Overwrite> {
        let Some(entry) = written.get_mut(&self.at) else { return Err(self) };
        let back = Overwrite { at: self.at, byte: entry.now };
        entry.now = self.byte;
        Ok(back)
    }
}

/// The pages of a file read so far.
struct Pages {
    path: PathBuf,
    len: u64,
    page_cache: PageCache<Vec<u8>>,
    written: Overwrites,
    /// The overwrites that an undo takes back.
    history: History<Overwrite, u64>,
}

impl Pages {
    /// The bytes that differ from the file's.
    fn changes(&self) -> Vec<(u64, u8)> {
        self.written.iter().filter(|(_, w)| w.was != w.now).map(|(at, w)| (*at, w.now)).collect()
    }

    fn dirty(&self) -> bool {
        self.written.values().any(|w| w.was != w.now)
    }
}

impl Bytes for Pages {
    fn len(&self) -> u64 {
        self.len
    }

    fn prepare(&mut self, visible: Range<u64>) {
        let first = visible.start / PAGE;
        let in_view = first..visible.end.div_ceil(PAGE).max(first + 1).min(self.len.div_ceil(PAGE));
        let (path, len) = (&self.path, self.len);
        let read = |at: u64| {
            let (path, range) = (path.clone(), at * PAGE..((at + 1) * PAGE).min(len));
            move || read(&path, range)
        };
        self.page_cache.prepare(in_view, read, |_| ());
    }

    fn byte(&self, at: u64) -> Option<u8> {
        if let Some(written) = self.written.get(&at) {
            return Some(written.now);
        }
        self.page_cache.get(at / PAGE)?.get((at % PAGE) as usize).copied()
    }

    fn values(&self, selection: Range<u64>) -> Vec<Value> {
        let end = selection.end.min(selection.start + ui::hex::LEAD);
        let lead: Option<Vec<u8>> = (selection.start..end).map(|at| self.byte(at)).collect();
        let count = selection.end - selection.start;
        lead.map_or_else(Vec::new, |lead| inspection::values(&lead, count))
    }

    fn changed(&self, at: u64) -> bool {
        self.written.get(&at).is_some_and(|w| w.was != w.now)
    }

    fn write(&mut self, at: u64, byte: u8, joined: bool) -> bool {
        let Some(shown) = self.byte(at).filter(|_| at < self.len) else { return false };
        // The first write at an offset finds the file's byte there, since nothing was written over it yet.
        let entry = self.written.entry(at).or_insert(Written { was: shown, now: shown });
        let back = Overwrite { at, byte: entry.now };
        entry.now = byte;
        if !joined {
            self.history.record(vec![back], at, None);
        }
        true
    }

    fn revert(&mut self, range: Range<u64>) -> bool {
        let mut back = Vec::new();
        for (at, written) in self.written.range_mut(range.clone()) {
            if written.was != written.now {
                back.push(Overwrite { at: *at, byte: written.now });
                written.now = written.was;
            }
        }
        if !back.is_empty() {
            self.history.record(back, range.start, None);
        }
        true
    }
}

/// The matches that a search has found so far.
#[derive(Clone, Debug, Default)]
pub struct Matches {
    pub ranges: Vec<Range<u64>>,
    pub total: u64,
    pub done: bool,
}

/// A search of the file for the query of the find bar.
struct Search {
    work: Option<Work<Matches>>,
    found: Matches,
    /// Why the query cannot be searched.
    wrong: Option<String>,
}

/// The end of a save.
type Saved = Result<(Stamp, Vec<(u64, u8)>), String>;

/// A binary file in a tab.
pub struct Binary {
    pub view: Hex,
    pages: Pages,
    /// The file's format, which its first bytes name.
    pub format: String,
    sampling: Option<Work<Vec<Sample>>>,
    samples: Vec<Sample>,
    search: Option<Search>,
    saving: Option<Work<Saved>>,
    /// The read of the fields of the file's structure, for a file whose type has a reader of them.
    reading: Option<Work<Field>>,
    fields: Option<Arc<Field>>,
    /// The path of a field and the read of the fields inside it.
    loading: Option<(Vec<usize>, Work<Vec<Field>>)>,
    /// What the view shares with a Structure tab of the file.
    pub(crate) link: Linked,
}

impl Binary {
    /// The file at `path` with the format read from its first bytes.
    pub fn open(path: &Path, ctx: &egui::Context) -> Result<Binary, String> {
        let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        let head = read(path, 0..(magic::HEAD as u64).min(len))?;
        let format = magic::name(&head, len).unwrap_or_else(|| "Binary".into());
        let owned = path.to_path_buf();
        let sampling = Work::start(ctx, None, move |job| {
            job.send(sample(&owned, len, job)?);
            Ok(())
        });
        // The readers of the file's own type come first, and the rest find a file whose name does not tell its type.
        let type_reader = Kind::detect(&crate::workspace::FilePath::from(path), "")
            .and_then(|kind| kind.filetype().fields);
        let readers: Vec<FieldReader> = type_reader
            .into_iter()
            .chain(Kind::ALL.iter().filter_map(|kind| kind.filetype().fields))
            .collect();
        let owned = path.to_path_buf();
        let reading = Some(Work::start(ctx, None, move |job| {
            if let Some(fields) = readers.iter().find_map(|reader| reader(&owned)) {
                job.send(fields);
            }
            Ok(())
        }));
        let link = Linked::default();
        link.lock().reading = true;
        let pages = Pages {
            path: path.to_path_buf(),
            len,
            page_cache: PageCache::new(ctx, CACHE),
            written: Overwrites::new(),
            history: History::default(),
        };
        Ok(Binary {
            view: Hex::default(),
            pages,
            format,
            sampling: Some(sampling),
            samples: Vec::new(),
            search: None,
            saving: None,
            reading,
            fields: None,
            loading: None,
            link,
        })
    }

    pub fn len(&self) -> u64 {
        self.pages.len
    }

    /// Keeps the state of `old`'s view, and its fields until the file's are read again.
    ///
    /// A Structure tab of `old` follows the view.
    pub fn keep(&mut self, old: &Binary) {
        self.view = old.view.clone();
        self.fields.clone_from(&old.fields);
        self.link = old.link.clone();
        self.link.lock().reading = self.reading.is_some();
        let last = self.len().saturating_sub(1);
        (self.view.anchor, self.view.head) = (old.view.anchor.min(last), old.view.head.min(last));
    }

    /// Whether it shows bytes that its file does not have.
    pub fn dirty(&self) -> bool {
        self.pages.dirty()
    }

    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Writes the bytes that changed over its file off the frame.
    pub fn save(&mut self, ctx: &egui::Context) {
        if self.saving() {
            return;
        }
        let (path, changes) = (self.pages.path.clone(), self.pages.changes());
        self.saving = Some(Work::start(ctx, None, move |job| {
            job.send(overwrite(&path, &changes).map(|()| (stamp(&path), changes)));
            Ok(())
        }));
    }

    /// Settles a save that ended and makes the bytes that it wrote the file's own.
    pub fn saved(&mut self) -> Option<Result<Stamp, String>> {
        let ended = self.saving.as_mut()?.result("the save ended without writing the file")?;
        self.saving = None;
        Some(ended.map(|(stamp, changes)| {
            for (at, byte) in changes {
                if let Some(written) = self.pages.written.get_mut(&at) {
                    written.was = byte;
                }
            }
            stamp
        }))
    }

    /// Undoes the newest overwrite, or redoes the newest undone one where `redo`.
    pub fn undo(&mut self, redo: bool) {
        let Pages { written, history, .. } = &mut self.pages;
        if let Some(at) = history.step(redo, written, self.view.head) {
            self.view.select(at..at + 1);
        }
    }

    /// Starts a search for the find bar's query.
    fn seek(&mut self, ctx: &egui::Context) {
        self.search = None;
        if self.view.find.query.text.is_empty() {
            return;
        }
        let regex = match pattern(&self.view.find.query, self.view.bytes) {
            Ok(regex) => regex,
            Err(why) => {
                self.search =
                    Some(Search { work: None, found: Matches::default(), wrong: Some(why) });
                return;
            }
        };
        let (path, len) = (self.pages.path.clone(), self.len());
        let work = Work::start(ctx, None, move |job| {
            search(&path, len, &regex, Some(job))?;
            Ok(())
        });
        self.search = Some(Search { work: Some(work), found: Matches::default(), wrong: None });
    }

    /// Copies the bytes selected in `form`.
    ///
    /// A selection whose text could pass `copy_size` is refused before it is read.
    pub fn copy(&self, form: Form, copy_size: usize) -> Result<(String, String), String> {
        let range = self.view.selection(self.len());
        let count = range.end - range.start;
        if (count as usize).saturating_mul(widest(form)) > copy_size {
            let byte_count = thousands(copy_size / widest(form));
            return Err(format!("A copy as {form:?} takes at most {byte_count} bytes"));
        }
        let mut bytes = read(&self.pages.path, range.clone())?;
        for (at, written) in self.pages.written.range(range.clone()) {
            if let Some(byte) = bytes.get_mut((at - range.start) as usize) {
                *byte = written.now;
            }
        }
        Ok((written(form, &bytes), quantity(count as usize, "byte")))
    }

    /// Receives the fields once they are read, and selects the bytes of a field that a Structure tab picked.
    fn settle_fields(&mut self) {
        let (mut read, outcome) = work::poll(&mut self.reading);
        let mut link = self.link.lock();
        if let Some(fields) = read.pop().map(Arc::new) {
            (self.fields, link.fields) = (Some(Arc::clone(&fields)), Some(fields));
        }
        if outcome.is_some() {
            link.reading = false;
        }
        if let Some(range) = link.picked.take() {
            self.view.select(range);
        }
    }

    /// Reads the fields inside a field that the cursor is in or that a Structure tab shows open.
    fn load_members(&mut self, ctx: &egui::Context) {
        // The fields of a file that changed are of its old bytes until they are read again.
        if self.reading.is_some() {
            self.loading = None;
            return;
        }
        if let Some((path, work)) = self.loading.take() {
            let mut work = Some(work);
            let (mut read, outcome) = work::poll(&mut work);
            match (read.pop(), outcome, work) {
                (None, None, Some(work)) => self.loading = Some((path, work)),
                // A read that fails leaves the field without any inside it, so that it is not read again.
                (members, ..) => self.fill(&path, members.unwrap_or_default()),
            }
        }
        let Some(root) = self.fields.as_ref().filter(|_| self.loading.is_none()) else { return };
        let tab_path = self.link.lock().unread.take();
        let cursor = root.focus(&self.view.selection(self.len()), self.view.head);
        let path = tab_path.into_iter().chain([cursor]).find(|path| root.at(path).is_unread());
        if let Some(path) = path {
            let (field, file) = (root.at(&path).clone(), self.pages.path.clone());
            let work = Work::start(ctx, None, move |job| {
                job.send(field.load(&file));
                Ok(())
            });
            self.loading = Some((path, work));
        }
    }

    /// Puts `members` inside the field at `path`.
    fn fill(&mut self, path: &[usize], members: Vec<Field>) {
        let mut link = self.link.lock();
        // The fields are not cloned while the view has the only reference to them.
        link.fields = None;
        if let Some(fields) = &mut self.fields {
            Arc::make_mut(fields).fill(path, members);
        }
        link.fields.clone_from(&self.fields);
    }

    /// Shares the selection with a Structure tab, and draws the tab again where it changed.
    fn share(&self, ctx: &egui::Context) {
        let selection = self.view.selection(self.len());
        let mut link = self.link.lock();
        if link.selection != selection || link.head != self.view.head {
            (link.selection, link.head) = (selection, self.view.head);
            ctx.request_repaint();
        }
    }

    #[cfg(test)]
    pub(crate) fn field_is_unread(&self, path: &[usize]) -> bool {
        self.fields.as_ref().is_some_and(|root| root.at(path).is_unread())
    }

    /// Whether the file has fields that a Structure tab can list.
    pub(crate) fn has_fields(&self) -> bool {
        self.fields.is_some()
    }

    /// Formats the offset of the selection in hexadecimal.
    pub fn offset(&self) -> String {
        format!("0x{:X}", self.view.selection(self.len()).start)
    }
}

/// The bytes `bytes` written in `form`.
pub fn written(form: Form, bytes: &[u8]) -> String {
    let array = |open: &str, close: &str| {
        let items: Vec<String> = bytes.iter().map(|b| format!("0x{b:02x}")).collect();
        match items.len() <= 16 {
            true => format!("{open}{}{close}", items.join(", ")),
            false => {
                let lines: Vec<String> =
                    items.chunks(16).map(|c| format!("    {},", c.join(", "))).collect();
                format!("{}\n{}\n{}", open.trim_end(), lines.join("\n"), close.trim_start())
            }
        }
    };
    match form {
        Form::Hex => bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "),
        Form::Text => String::from_utf8_lossy(bytes).into_owned(),
        Form::C => array("{ ", " }"),
        Form::Rust => array("[", "]"),
        Form::Base64 => base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes),
    }
}

/// Counts the most bytes of text that [`written`] gives for one byte in `form`.
///
/// A byte that is not UTF-8 reads as U+FFFD, and an array puts 16 bytes of `0x00, ` on a line of 100 bytes.
fn widest(form: Form) -> usize {
    match form {
        Form::Hex | Form::Text => 3,
        Form::C | Form::Rust => 7,
        Form::Base64 => 2,
    }
}

/// Builds the regex that `query` searches for and reads `??` in a query of bytes as any byte.
fn pattern(query: &ui::code::Query, bytes: bool) -> Result<Regex, String> {
    if bytes {
        let digits: String = query.text.chars().filter(|c| !c.is_whitespace()).collect();
        let wrong = || "Not bytes in hexadecimal".to_string();
        if digits.is_empty() || digits.len() % 2 == 1 {
            return Err(wrong());
        }
        let mut pattern = String::from("(?s-u)");
        for pair in digits.as_bytes().chunks(2) {
            match pair {
                b"??" => pattern.push('.'),
                pair => {
                    let pair = std::str::from_utf8(pair).map_err(|_| wrong())?;
                    let byte = u8::from_str_radix(pair, 16).map_err(|_| wrong())?;
                    pattern.push_str(&format!("\\x{byte:02x}"));
                }
            }
        }
        return Regex::new(&pattern).map_err(|_| wrong());
    }
    let source = if query.regex { query.text.clone() } else { regex::escape(&query.text) };
    let regex = RegexBuilder::new(&source).case_insensitive(!query.case).build();
    regex.map_err(|_| "Not a regular expression".to_string())
}

/// Searches the file at `path` for `regex` a chunk at a time.
///
/// It sends the matches to `job`, keeps at most [`MAX_MATCHES`] and counts every match, none of them empty.
pub fn search(
    path: &Path,
    len: u64,
    regex: &Regex,
    job: Option<&Job<Matches>>,
) -> Result<Matches, String> {
    let mut found = Matches::default();
    let mut sent = Instant::now();
    // The end of the last match counted, which a match that the next chunk finds again starts before.
    let (mut from, mut last_end) = (0, 0);
    while from < len && !job.is_some_and(Job::cancelled) {
        let end = (from + CHUNK + OVERLAP).min(len);
        let chunk = read(path, from..end)?;
        let last = end == len;
        for m in regex.find_iter(&chunk) {
            let start = from + m.start() as u64;
            // A match that starts in the overlap is the next chunk's, and one that overlaps the last match is not new.
            let next_chunk = !last && start >= from + CHUNK;
            let repeated = start < last_end;
            if m.is_empty() || next_chunk || repeated {
                continue;
            }
            found.total += 1;
            last_end = from + m.end() as u64;
            if found.ranges.len() < MAX_MATCHES {
                found.ranges.push(start..from + m.end() as u64);
            }
        }
        from += CHUNK;
        if let Some(job) = job.filter(|_| sent.elapsed() >= PACE) {
            job.send(found.clone());
            sent = Instant::now();
        }
    }
    found.done = from >= len;
    if let Some(job) = job {
        job.send(found.clone());
    }
    Ok(found)
}

/// Samples the `len` bytes of the file at `path` for the codemap.
///
/// Each sample is the class and the entropy of the start of a stretch of the file.
pub fn sample(path: &Path, len: u64, job: &Job<Vec<Sample>>) -> Result<Vec<Sample>, String> {
    let count = len.div_ceil(256).clamp(1, SAMPLES);
    let stretch = len.div_ceil(count).max(1);
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buffer = vec![0; SAMPLE.min(stretch) as usize];
    let mut samples = Vec::with_capacity(count as usize);
    for k in 0..count {
        if job.cancelled() {
            break;
        }
        file.seek(SeekFrom::Start(k * stretch)).map_err(|e| e.to_string())?;
        let read = read_up_to(&mut file, &mut buffer).map_err(|e| e.to_string())?;
        samples.push(sampled(&buffer[..read]));
    }
    Ok(samples)
}

/// Classifies most of `bytes` and measures their entropy.
fn sampled(bytes: &[u8]) -> Sample {
    let mut counts = [0u32; 256];
    bytes.iter().for_each(|&b| counts[b as usize] += 1);
    let mut classes: HashMap<Class, u32> = HashMap::new();
    for (byte, &n) in counts.iter().enumerate().filter(|(_, n)| **n > 0) {
        *classes.entry(Class::from(byte as u8)).or_default() += n;
    }
    let order = [Class::Null, Class::Printable, Class::Whitespace, Class::Control, Class::High];
    let class = order
        .into_iter()
        .max_by_key(|c| classes.get(c).copied().unwrap_or(0))
        .unwrap_or(Class::Null);
    let total = bytes.len().max(1) as f32;
    let bits: f32 = counts
        .iter()
        .filter(|n| **n > 0)
        .map(|&n| {
            let p = n as f32 / total;
            -p * p.log2()
        })
        .sum();
    Sample { class, entropy: bits / 8.0 }
}

/// Whether `view` shows a file's bytes.
pub(crate) fn is_hex(view: &dyn FileView) -> bool {
    downcast::<Binary>(view).is_some()
}

/// The opener of a file's bytes, for a file that is not text and whose row does not name a view.
pub(crate) const OPENER: Opener =
    Opener { open: |file, ctx| Ok(Box::new(Binary::open(file, ctx.ctx)?)), verb: "read" };

impl View for Binary {
    /// Draws the codemap's mode as a key that cycles it.
    fn status_mode(&mut self, ui: &mut Ui) {
        dot(ui);
        let mode = self.view.codemap;
        if ui::button::status(ui, &format!("Codemap: {}", mode.name())).clicked() {
            let all = ui::hex::Codemap::ALL;
            let at = all.iter().position(|m| *m == mode).unwrap_or(0);
            self.view.codemap = all[(at + 1) % all.len()];
        }
    }

    /// Draws what the bytes say beyond their selection and format.
    fn status(&mut self, ui: &mut Ui) {
        // The way to the field of the cursor shows whether or not a Structure tab does.
        if let Some(root) = &self.fields {
            let path = root.focus(&self.view.selection(self.len()), self.view.head);
            if !path.is_empty() {
                dot(ui);
                ui::hex::tree::trail(ui, &root.trail(&path));
            }
        }
        let changed = self.pages.changes().len();
        if changed > 0 {
            dot(ui);
            ui::hint(ui, &format!("{} changed", quantity(changed, "byte")));
        }
        if let Some(why) = self.pages.page_cache.failed.as_deref() {
            dot(ui);
            ui::danger(ui, &format!("Could not read: {why}"));
        }
    }

    fn places(&self) -> Option<(Unit, u64, u64)> {
        Some((Unit::Byte, self.view.head, self.len()))
    }

    fn go(&mut self, place: Place) {
        self.view.select(place.at..place.at + 1);
        self.view.focus();
    }

    fn runs(&self, command: Command) -> Option<bool> {
        match command {
            Command::Save => Some(self.dirty() && !self.saving()),
            _ => None,
        }
    }

    fn run(&mut self, ctx: &egui::Context, command: Command, _: &str, _: &Shared) {
        if command == Command::Save {
            self.save(ctx);
        }
    }
}

/// The bytes of a file.
impl FileView for Binary {
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect> {
        if ctx.focus.takes(ui.ctx(), ctx.id) {
            self.view.focus();
        }
        // The view answers ⌘Z itself while it has the keys, and the page's history takes it while nothing has them.
        if ctx.undo {
            let pressed =
                |modifiers| ui.input_mut(|i| ui::shortcut::consume(i, &primary(modifiers, Key::Z)));
            match (pressed(Modifiers::SHIFT), pressed(Modifiers::NONE)) {
                (true, _) => self.undo(true),
                (false, true) => self.undo(false),
                (false, false) => {}
            }
        }
        if let Some(samples) = work::poll(&mut self.sampling).0.pop() {
            self.samples = samples;
        }
        self.settle_fields();
        self.load_members(ui.ctx());
        if let Some(search) = &mut self.search {
            let (mut found, outcome) = work::poll(&mut search.work);
            if let Some(found) = found.pop() {
                search.found = found;
            }
            search.found.done |= outcome.is_some();
        }
        let found = self.search.as_ref().map(|s| Found {
            matches: &s.found.ranges,
            total: s.found.total,
            searching: !s.found.done && s.wrong.is_none(),
            wrong: s.wrong.as_deref(),
        });
        let found = found.filter(|_| !self.view.find.query.text.is_empty());
        // Toggle Structure Marks leaves the bytes plain, and the trail and a Structure tab still show.
        self.view.plain = !ctx.shared.settings.hex_structure();
        let fields = self.fields.as_deref();
        let requests =
            ui::hex::view(ui, &mut self.view, &mut self.pages, &self.samples, (found, fields));
        self.share(ui.ctx());
        if requests.contains(&Request::Seek) {
            self.seek(ui.ctx());
        }
        let opening = requests.contains(&Request::OpenStructure);
        for request in requests {
            let copied = match request {
                Request::Copy(form) => self.copy(form, ctx.shared.limits.copy_size),
                Request::CopyOffset => {
                    let offset = self.offset();
                    Ok((offset.clone(), format!("`{offset}`")))
                }
                Request::Undo | Request::Redo => {
                    self.undo(request == Request::Redo);
                    continue;
                }
                Request::Seek | Request::OpenStructure => continue,
            };
            match copied {
                Ok((text, note)) => ctx.shared.copy(ui.ctx(), Content::Text(text), note),
                Err(why) => ctx.shared.toasts.push(crate::system::clipboard::copied(Err(why))),
            }
        }
        opening.then_some(Effect::Command(Command::OpenStructure)).into_iter().collect()
    }

    fn tag(&self, path: &str) -> Option<ui::tree::Tag> {
        Some(crate::document::doc::binary_tag(path))
    }

    fn format(&self) -> Option<&str> {
        Some(&self.format)
    }

    fn selection(&mut self) -> Option<Box<dyn crate::focus::Selection + '_>> {
        Some(Box::new(self))
    }

    fn changes(&self) -> Option<EditState> {
        Some(EditState { unsaved: self.dirty(), saving: self.saving() })
    }

    /// Returns what the save in flight ended with.
    fn settle(&mut self, _: &egui::Context, _: &mut Shared) -> Option<Result<Stamp, String>> {
        self.saved()
    }

    /// Keeps the place and the find of the view of the bytes before they were read again.
    fn keep(&mut self, old: &dyn FileView) {
        if let Some(old) = downcast::<Binary>(old) {
            Binary::keep(self, old);
        }
    }
}

/// The bytes selected from the anchor to the cursor.
impl crate::focus::Selection for &mut Binary {
    fn is_empty(&self) -> bool {
        self.len() == 0 || self.view.anchor == self.view.head
    }

    /// The cursor's offset, or the bytes selected and their count.
    fn summary(&self) -> Option<String> {
        let (len, view) = (self.len(), &self.view);
        let range = view.selection(len);
        let thousands = |n: u64| thousands(n as usize);
        Some(match range.end - range.start {
            _ if len == 0 => "No bytes".into(),
            1 if view.anchor == view.head => {
                format!("Offset 0x{:X} ({})", range.start, thousands(range.start))
            }
            count => {
                let count = quantity(count as usize, "byte");
                format!("0x{:X}–0x{:X} ({count})", range.start, range.end - 1)
            }
        })
    }

    fn select_all(&mut self) {
        if let Some(last) = self.len().checked_sub(1) {
            (self.view.anchor, self.view.head) = (0, last);
        }
    }

    fn clear(&mut self) {
        self.view.anchor = self.view.head;
    }

    /// Copies the bytes selected in the form of the column where the selection started, while they have egui's focus.
    fn copy(&mut self, clipping: &Clipping) -> Option<ClipboardResult> {
        let focused = clipping.focused == Focused::Widget;
        if !focused || !self.view.has_focus(clipping.ctx) {
            return None;
        }
        Some(match Binary::copy(self, self.view.form(), clipping.copy_size) {
            Ok((text, note)) => ClipboardResult::Copied {
                content: crate::system::clipboard::Content::Text(text),
                note: Some(note),
            },
            Err(why) => ClipboardResult::Failed(why),
        })
    }
}
