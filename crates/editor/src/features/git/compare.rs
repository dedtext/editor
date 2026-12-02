//! Compares the text of a file with its text in git's index and in the last commit, all at once.
//!
//! A staged change is a hunk between the commit and the index, and an unstaged one is a hunk between the index and the
//! text. A line that was staged and then edited again belongs to both.

use std::ops::Range;
use std::sync::Arc;

use super::diff::{self, Hunk};
use crate::document::BOM;

/// A text of a file and its lines.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) text: String,
    /// The bytes of each line, without its line end or carriage return.
    lines: Vec<Range<usize>>,
    /// Whether the bytes are not UTF-8, so that `text` has other characters in place of some.
    pub(crate) lossy: bool,
    /// Whether the file starts with a byte order mark that `text` leaves out.
    bom: bool,
}

impl Source {
    pub(crate) fn new(text: String) -> Source {
        let start = text.as_ptr() as usize;
        let lines = diff::lines(&text).into_iter();
        let lines = lines.map(|line| line.as_ptr() as usize - start).zip(diff::lines(&text));
        let lines = lines.map(|(at, line)| at..at + line.len()).collect();
        Source { text, lines, lossy: false, bom: false }
    }

    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Source {
        match String::from_utf8(bytes) {
            Ok(text) => match text.strip_prefix(BOM) {
                Some(rest) => Source { bom: true, ..Source::new(rest.to_owned()) },
                None => Source::new(text),
            },
            Err(why) => {
                let text = String::from_utf8_lossy(why.as_bytes()).into_owned();
                Source { lossy: true, ..Source::new(text) }
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    /// The line `at`, or an empty one past the end.
    pub(crate) fn line(&self, at: usize) -> &str {
        self.lines.get(at).map_or("", |line| &self.text[line.clone()])
    }

    fn all(&self) -> Vec<&str> {
        self.lines.iter().map(|line| &self.text[line.clone()]).collect()
    }

    /// Finds the hunks that turn this text into `other`.
    pub(crate) fn hunks(&self, other: &Source) -> Vec<Hunk> {
        diff::hunks(&self.all(), &other.all())
    }

    /// Writes this text with the lines `range` replaced by the lines `with` of `other`.
    ///
    /// The new lines take the line ends of this text. The last of them has no line end where it is the last of both
    /// texts and `other` does not end in one.
    pub(crate) fn spliced(
        &self,
        range: Range<usize>,
        other: &Source,
        with: Range<usize>,
    ) -> String {
        let lines: Vec<&str> = match self.len() {
            0 => Vec::new(),
            _ => self.text.split_inclusive('\n').collect(),
        };
        let ending = if lines.first().is_some_and(|l| l.ends_with("\r\n")) { "\r\n" } else { "\n" };
        let mut written: String = lines[..range.start.min(lines.len())].concat();
        if !with.is_empty() && !written.is_empty() && !written.ends_with('\n') {
            written.push_str(ending);
        }
        let open = with.end == other.len() && !other.text.ends_with('\n');
        let ends = range.end >= lines.len();
        for at in with.clone() {
            written.push_str(other.line(at));
            if !(open && ends && at + 1 == with.end) {
                written.push_str(ending);
            }
        }
        written.push_str(&lines[range.end.min(lines.len())..].concat());
        if self.bom { format!("{BOM}{written}") } else { written }
    }
}

/// The text that a line of a [`Comparison`] is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum From {
    Head,
    Index,
    Text,
}

/// A line of a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) kind: ui::diff::Kind,
    /// The text that has the line, and its place there.
    pub(crate) from: From,
    pub(crate) at: u32,
    /// The line's place in the last commit and in the text.
    pub(crate) old: Option<u32>,
    pub(crate) new: Option<u32>,
    /// The chunk that the line belongs to.
    pub(crate) chunk: Option<u32>,
}

/// A change that is staged or unstaged as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chunk {
    pub(crate) staged: bool,
    /// The lines from the last commit to the index where `staged`, and else from the index to the text.
    pub(crate) hunk: Hunk,
}

/// A hunk around the current line and its chunk.
type OpenHunk<'a> = (&'a Hunk, u32);

/// A file's lines in the last commit, the index and the text.
#[derive(Debug, Default)]
pub(crate) struct Comparison {
    pub(crate) head: Arc<Source>,
    pub(crate) index: Arc<Source>,
    pub(crate) text: Arc<Source>,
    pub(crate) rows: Vec<Row>,
    pub(crate) chunks: Vec<Chunk>,
    pub(crate) added: usize,
    pub(crate) removed: usize,
}

impl Comparison {
    /// Compares `text` with `index` and `head` given the `staged` hunks between the last two.
    pub(crate) fn new(
        head: Arc<Source>,
        index: Arc<Source>,
        text: Arc<Source>,
        staged: &[Hunk],
    ) -> Comparison {
        let unstaged = index.hunks(&text);
        let mut out = Comparison { head, index, text, ..Comparison::default() };
        out.rows.reserve(out.text.len());
        let (mut staged, mut unstaged) = (staged.iter().peekable(), unstaged.iter().peekable());
        // The lines of the last commit and of the text that the rows have reached.
        let (mut old, mut new) = (0, 0);
        // The hunks that hold the line of the index, each with its chunk.
        let (mut in_staged, mut in_unstaged): (Option<OpenHunk>, Option<OpenHunk>) = (None, None);
        for at in 0..=out.index.len() {
            in_staged.take_if(|(hunk, _)| hunk.new.end <= at);
            if let Some((hunk, chunk)) = in_unstaged.take_if(|(hunk, _)| hunk.old.end <= at) {
                out.add(hunk.new.clone(), chunk, &mut new);
            }
            if let Some(hunk) = staged.next_if(|hunk| hunk.new.start == at) {
                let chunk = out.chunk(true, hunk);
                for line in hunk.old.clone() {
                    out.remove((From::Head, line), Some(line), chunk);
                }
                old = hunk.old.end;
                in_staged = Some((hunk, chunk)).filter(|(hunk, _)| !hunk.new.is_empty());
            }
            if let Some(hunk) = unstaged.next_if(|hunk| hunk.old.start == at) {
                let chunk = out.chunk(false, hunk);
                match hunk.old.is_empty() {
                    true => out.add(hunk.new.clone(), chunk, &mut new),
                    false => in_unstaged = Some((hunk, chunk)),
                }
            }
            if at == out.index.len() {
                break;
            }
            match (in_unstaged, in_staged) {
                (Some((_, chunk)), staged) => {
                    let old_line = staged.is_none().then_some(old);
                    old += usize::from(old_line.is_some());
                    out.remove((From::Index, at), old_line, chunk);
                }
                (None, Some((_, chunk))) => out.add(new..new + 1, chunk, &mut new),
                (None, None) => {
                    out.rows.push(Row {
                        kind: ui::diff::Kind::Same,
                        from: From::Text,
                        at: new as u32,
                        old: Some(old as u32),
                        new: Some(new as u32),
                        chunk: None,
                    });
                    (old, new) = (old + 1, new + 1);
                }
            }
        }
        out
    }

    fn chunk(&mut self, staged: bool, hunk: &Hunk) -> u32 {
        self.chunks.push(Chunk { staged, hunk: hunk.clone() });
        self.chunks.len() as u32 - 1
    }

    fn add(&mut self, lines: Range<usize>, chunk: u32, new: &mut usize) {
        self.added += lines.len();
        *new = lines.end;
        self.rows.extend(lines.map(|line| Row {
            kind: ui::diff::Kind::Added,
            from: From::Text,
            at: line as u32,
            old: None,
            new: Some(line as u32),
            chunk: Some(chunk),
        }));
    }

    fn remove(&mut self, (from, at): (From, usize), old: Option<usize>, chunk: u32) {
        self.removed += 1;
        self.rows.push(Row {
            kind: ui::diff::Kind::Removed,
            from,
            at: at as u32,
            old: old.map(|old| old as u32),
            new: None,
            chunk: Some(chunk),
        });
    }

    /// The text that has the line of `row`.
    pub(crate) fn source(&self, row: &Row) -> &Source {
        self.source_of(row.from)
    }

    pub(crate) fn source_of(&self, from: From) -> &Arc<Source> {
        match from {
            From::Head => &self.head,
            From::Index => &self.index,
            From::Text => &self.text,
        }
    }

    /// Counts the changes that are staged.
    pub(crate) fn staged(&self) -> usize {
        self.chunks.iter().filter(|chunk| chunk.staged).count()
    }

    /// Whether `row` is in a staged change.
    pub(crate) fn is_staged(&self, row: &Row) -> bool {
        row.chunk.is_some_and(|chunk| self.chunks[chunk as usize].staged)
    }

    /// Whether the row at `at` is the first of its run of removed or added lines, and whether it is the last.
    pub(crate) fn ends(&self, at: usize) -> (bool, bool) {
        let run = |at: usize| self.rows.get(at).map(|row| (row.chunk, row.kind));
        (at == 0 || run(at - 1) != run(at), run(at + 1) != run(at))
    }

    /// Lists the changes that the gutter of the text marks, in the order of their lines.
    ///
    /// A staged change whose lines were all edited again is left out, since the later change marks those lines.
    pub(crate) fn changes(&self) -> Vec<ui::code::Change> {
        #[derive(Default)]
        struct Found {
            /// The line of the text that the change starts at.
            at: Option<usize>,
            runs: Vec<Range<usize>>,
            old: Vec<String>,
        }
        let mut found: Vec<Found> = self.chunks.iter().map(|_| Found::default()).collect();
        let mut line = 0;
        for row in &self.rows {
            if let Some(chunk) = row.chunk {
                let found = &mut found[chunk as usize];
                found.at.get_or_insert(line);
                match row.new.map(|new| new as usize) {
                    None => found.old.push(self.source(row).line(row.at as usize).to_owned()),
                    Some(new) => match found.runs.last_mut().filter(|run| run.end == new) {
                        Some(run) => run.end += 1,
                        None => found.runs.push(new..new + 1),
                    },
                }
            }
            line = row.new.map_or(line, |new| new as usize + 1);
        }
        let mut changes = Vec::new();
        for (chunk, Found { at, mut runs, old }) in self.chunks.iter().zip(found) {
            let staged = chunk.staged;
            if runs.is_empty() {
                if staged && !chunk.hunk.new.is_empty() {
                    continue;
                }
                let at = at.unwrap_or_default();
                runs.push(at..at);
            }
            // The first of the lines left of a change stands for the lines that it replaced.
            let mut old = Some(old);
            let runs = runs.into_iter();
            changes.extend(runs.map(|lines| ui::code::Change {
                lines,
                old: old.take().unwrap_or_default(),
                staged,
            }));
        }
        changes.sort_by_key(|change| (change.lines.start, change.lines.end));
        changes
    }
}

#[cfg(test)]
mod tests {
    use ui::diff::Kind::{Added, Removed, Same};

    use super::*;

    fn compared(head: &str, index: &str, text: &str) -> Comparison {
        let [head, index, text] = [head, index, text].map(|t| Arc::new(Source::new(t.to_owned())));
        let staged = head.hunks(&index);
        Comparison::new(head, index, text, &staged)
    }

    /// Writes each line after its sign and doubles the sign of a staged line.
    fn signed_lines(comparison: &Comparison) -> Vec<String> {
        let sign = |row: &Row| match (row.kind, comparison.is_staged(row)) {
            (Removed, true) => "--",
            (Removed, false) => "-",
            (Added, true) => "++",
            (Added, false) => "+",
            _ => "",
        };
        let line = |row: &Row| comparison.source(row).line(row.at as usize).to_owned();
        comparison.rows.iter().map(|row| sign(row).to_owned() + &line(row)).collect()
    }

    #[test]
    fn staged_and_unstaged_changes_of_one_file_are_told_apart() {
        let found = compared("a\nb\nc\nd\n", "a\nB\nc\nd\n", "a\nB\nc\nD\ne\n");
        assert_eq!(signed_lines(&found), ["a", "--b", "++B", "c", "-d", "+D", "+e"]);
        assert_eq!((found.added, found.removed, found.staged()), (3, 2, 1));
        assert_eq!(found.chunks.len(), 2);
    }

    #[test]
    fn a_line_staged_and_edited_again_is_removed_from_both_and_added_once() {
        let found = compared("a\nb\nc\n", "a\nB\nc\n", "a\nBB\nc\n");
        assert_eq!(signed_lines(&found), ["a", "--b", "-B", "+BB", "c"]);
        let changes = found.changes();
        assert_eq!(changes.len(), 1, "the later change marks the line: {changes:?}");
        assert!(!changes[0].staged && changes[0].lines == (1..2));
    }

    #[test]
    fn each_line_keeps_its_place_in_the_last_commit_and_in_the_text() {
        let found = compared("a\nb\nc\nd\n", "a\nc\nd\n", "zero\na\nc\n");
        assert_eq!(signed_lines(&found), ["+zero", "a", "--b", "c", "-d"]);
        let places: Vec<_> = found.rows.iter().map(|row| (row.old, row.new)).collect();
        let want = [(None, Some(0)), (Some(0), Some(1)), (Some(1), None), (Some(2), Some(2))];
        assert_eq!(places[..4], want);
        assert_eq!(places[4], (Some(3), None));
    }

    #[test]
    fn every_comparison_has_each_line_of_the_text_and_of_the_commit_once_and_in_order() {
        // A small generator, so that the hunks overlap in every way.
        let mut seed = 7u32;
        let mut next = |bound: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % bound
        };
        let mut text = || {
            let lines = next(9);
            (0..lines).map(|_| format!("{}\n", next(4))).collect::<String>()
        };
        for _ in 0..2_000 {
            let [head, index, now] = [text(), text(), text()];
            let found = compared(&head, &index, &now);
            let new: Vec<_> = found.rows.iter().filter_map(|row| row.new).collect();
            assert!(
                new.iter().copied().eq(0..found.text.len() as u32),
                "{head:?} {index:?} {now:?}"
            );
            let old: Vec<_> = found.rows.iter().filter_map(|row| row.old).collect();
            assert!(
                old.iter().copied().eq(0..found.head.len() as u32),
                "{head:?} {index:?} {now:?}"
            );
            for row in found.rows.iter().filter(|row| row.kind == Same) {
                assert_eq!(
                    found.head.line(row.old.unwrap() as usize),
                    found.text.line(row.new.unwrap() as usize)
                );
            }
            let starts: Vec<_> = found.changes().iter().map(|c| c.lines.start).collect();
            assert!(starts.is_sorted());
        }
    }

    #[test]
    fn staging_a_chunk_writes_the_index_with_only_that_change() {
        let found = compared("a\nb\nc\nd\n", "a\nb\nc\nd\n", "A\nb\nc\nD\n");
        let hunk = &found.chunks[1].hunk;
        let written = found.index.spliced(hunk.old.clone(), &found.text, hunk.new.clone());
        assert_eq!(written, "a\nb\nc\nD\n");
        let staged = compared("a\nb\nc\nd\n", &written, "A\nb\nc\nD\n");
        let hunk = &staged.chunks.iter().find(|chunk| chunk.staged).unwrap().hunk;
        let back = staged.index.spliced(hunk.new.clone(), &staged.head, hunk.old.clone());
        assert_eq!(back, "a\nb\nc\nd\n");
    }

    #[test]
    fn a_spliced_text_keeps_its_line_ends_and_takes_a_missing_last_one() {
        let source = |text: &str| Source::new(text.to_owned());
        let crlf = source("a\r\nb\r\n");
        assert_eq!(crlf.spliced(1..2, &source("a\nB\n"), 1..2), "a\r\nB\r\n");
        assert_eq!(source("a").spliced(1..1, &source("a\nb"), 1..2), "a\nb");
        assert_eq!(source("a\nb\n").spliced(1..2, &source("a\nB"), 1..2), "a\nB");
        assert_eq!(source("a\nb\nc\n").spliced(1..2, &source("a\nB"), 1..2), "a\nB\nc\n");
        assert_eq!(source("").spliced(0..0, &source("a\n"), 0..1), "a\n");
    }
}
