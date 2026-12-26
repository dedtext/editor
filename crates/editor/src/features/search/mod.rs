//! Finding a query in every file of the workspace off the frame.
//!
//! An open file is searched in its open text, and any other file as it is on disk. The files that git ignores are left
//! out, as are a file larger than [`LARGEST`] and one that is not UTF-8 text.

pub(crate) mod workspace;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use regex::Regex;
use ropey::Rope;
use ui::code::Query;

use crate::document::Position;
use crate::system::work::Job;
use crate::workspace::FilePath;
use crate::workspace::{files, paths};

/// The lines shown on each side of a match.
pub const CONTEXT: usize = 1;
/// The largest number of matches that a search keeps, though it counts every match.
pub const MAX_HITS: usize = 10_000;
/// The most files with matches that a thread of a search sends at once.
const BATCH: usize = 64;
/// The longest that a thread of a search keeps a file with matches before sending the file.
const BATCH_TIME: Duration = Duration::from_millis(30);
/// The size in bytes of the largest file that is searched, open or on disk.
pub const LARGEST: u64 = 16 << 20;

/// One match and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub start: Position,
    pub end: Position,
    pub text: String,
}

/// The matches of the query in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hits {
    pub path: FilePath,
    /// The version of the open file that was searched.
    pub version: Option<i32>,
    /// The matches in order up to the limit of [`MAX_HITS`] for the whole search.
    pub hits: Vec<Hit>,
    /// The count of every match in the file.
    pub total: usize,
    /// The text of each line within [`CONTEXT`] lines of a stored match.
    pub lines: BTreeMap<usize, String>,
}

/// The text and version of every open file.
pub type Open = HashMap<FilePath, (i32, Rope)>;

/// The open files and the files of the folder that git does not ignore.
pub struct Corpus {
    /// The folders of the workspace, inside which a filter matches a path.
    pub folders: Vec<PathBuf>,
    /// The sorted paths of the last walk.
    pub paths: Arc<Vec<Arc<str>>>,
    /// The paths that git ignores.
    pub ignored: BTreeSet<String>,
    pub open: Open,
}

impl Corpus {
    /// The files to search that pass `filter`.
    ///
    /// A path passes where it contains every word of the filter. A word that starts with `!` leaves out the paths that
    /// contain it instead.
    fn files(&self, filter: &str) -> Vec<Arc<str>> {
        let (mut including, mut excluding) = (Vec::new(), Vec::new());
        for word in filter.split_whitespace() {
            match word.strip_prefix('!') {
                Some(word) => {
                    excluding.extend((!word.is_empty()).then(|| files::Filter::new(word)))
                }
                None => including.push(word),
            }
        }
        let including = files::Filter::new(&including.join(" "));
        // A folder's path ends in a `/`, so each folder that holds a path is the path up to and with one of its `/`.
        let ignored = |path: &str| {
            let mut folders = path.match_indices('/').map(|(at, _)| &path[..=at]);
            self.ignored.contains(path) || folders.any(|folder| self.ignored.contains(folder))
        };
        let passes = |path: &str| {
            let path = paths::relative(path, &self.folders);
            including.matches(path) && !excluding.iter().any(|f| f.matches(path))
        };
        let walked = self.paths.iter().filter(|p| !p.ends_with('/') && !ignored(p) && passes(p));
        let mut found: Vec<Arc<str>> = walked.cloned().collect();
        // An open file that the last walk has not listed yet is searched too, though not a buffer or a library class.
        let unlisted = self.open.keys().filter(|p| paths::on_disk(p) && passes(p));
        let unlisted =
            unlisted.filter(|p| found.binary_search_by(|f| (**f).cmp(p.as_str())).is_err());
        let unlisted: Vec<Arc<str>> = unlisted.map(|p| Arc::from(p.as_str())).collect();
        found.extend(unlisted);
        found.sort();
        found
    }
}

/// Searches every file of `corpus` that passes `filter` for `query`.
///
/// The files are read on a thread for each CPU but one, so the files with matches arrive out of order. Each thread
/// sends its files in batches of [`BATCH`] or every [`BATCH_TIME`].
pub fn search(
    corpus: &Corpus,
    query: &Query,
    filter: &str,
    job: &Job<Vec<Hits>>,
) -> Result<(), String> {
    let Some(regex) = query.pattern().filter(|_| !query.text.is_empty()) else { return Ok(()) };
    let paths = corpus.files(filter);
    let (next, stored) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let threads = crate::system::threads(paths.len());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let (mut batch, mut sent) = (Vec::new(), Instant::now());
                while !job.cancelled() {
                    let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let Some((version, text)) = read(corpus, path) else { continue };
                    let found = hits(path, version, &text, (query, &regex), &stored);
                    if found.total > 0 {
                        batch.push(found);
                    }
                    if batch.len() >= BATCH || !batch.is_empty() && sent.elapsed() >= BATCH_TIME {
                        job.send(std::mem::take(&mut batch));
                        sent = Instant::now();
                    }
                }
                if !batch.is_empty() {
                    job.send(batch);
                }
            });
        }
    });
    Ok(())
}

/// Reads the version and text of the file `path`.
///
/// The text from disk is the text that is edited, after a byte order mark and through the file's codec. It is none
/// for a file that cannot be read, is larger than [`LARGEST`], contains a NUL, or is not text.
fn read(corpus: &Corpus, path: &str) -> Option<(Option<i32>, String)> {
    if let Some((version, text)) = corpus.open.get(path) {
        let small = text.len_bytes() as u64 <= LARGEST;
        return small.then(|| (Some(*version), String::from(text)));
    }
    let file = std::path::Path::new(path);
    if std::fs::metadata(file).ok()?.len() > LARGEST {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    crate::document::file::decode_bytes(bytes, path).ok().map(|(text, _)| (None, text))
}

/// Matches `query` in the file `path` at `version` with `text`.
///
/// It keeps only as many as fit under [`MAX_HITS`] with the count `stored` of the matches that the search stored so far.
pub fn hits(
    path: &str,
    version: Option<i32>,
    text: &str,
    (query, regex): (&Query, &Regex),
    stored: &AtomicUsize,
) -> Hits {
    let spans: Vec<Range<usize>> = query.spans(regex, text).collect();
    let total = spans.len();
    let room = match stored.fetch_add(total, Ordering::Relaxed) {
        before if before >= MAX_HITS => 0,
        before => (MAX_HITS - before).min(total),
    };
    let mut found =
        Hits { path: path.into(), version, hits: Vec::new(), total, lines: BTreeMap::new() };
    if room == 0 {
        return found;
    }
    // The byte where each line starts, and the text's end after the last.
    let starts: Vec<usize> =
        std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let place = |byte: usize| {
        let line = starts.partition_point(|&start| start <= byte) - 1;
        (line, text[starts[line]..byte].chars().count())
    };
    let line_text = |line: usize| {
        let end = starts.get(line + 1).map_or(text.len(), |next| next - 1);
        let start = starts[line].min(end);
        text[start..end].strip_suffix('\r').unwrap_or(&text[start..end]).to_owned()
    };
    // A text that ends in a line break has no line after it, though the break starts one.
    let last = starts.len() - 1 - usize::from(text.ends_with('\n') && starts.len() > 1);
    for span in spans.into_iter().take(room) {
        let (start, end) = (place(span.start), place(span.end));
        for line in start.0.saturating_sub(CONTEXT)..=(end.0 + CONTEXT).min(last) {
            found.lines.entry(line).or_insert_with(|| line_text(line));
        }
        found.hits.push(Hit { start, end, text: text[span].to_owned() });
    }
    found
}

/// The text that replaces `hit` of `found`, filling in the groups of a regular expression from the lines around it.
pub fn replacement(
    found: &Hits,
    hit: &Hit,
    (query, regex): (&Query, &Regex),
    with: &str,
) -> String {
    let lines = hit.start.0..=hit.end.0;
    let text: Vec<&str> = lines.filter_map(|l| found.lines.get(&l).map(String::as_str)).collect();
    let text = text.join("\n");
    let line = found.lines.get(&hit.start.0).map_or("", String::as_str);
    let at: usize = line.chars().take(hit.start.1).map(char::len_utf8).sum();
    let mut out = String::new();
    query.expand(regex, &text, at, with, &mut out);
    out
}

#[cfg(test)]
mod tests;
