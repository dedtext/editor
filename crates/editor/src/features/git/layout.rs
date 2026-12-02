//! Lays out the lines of a diff and hides those far from a change.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ui::diff::Kind;
use ui::multifile::{Multifile, Sizes, Style};
use ui::skip::{self, Extent, Pick};

use super::changed::Changed;
use super::compare::Comparison;
use super::read::Body;
use crate::workspace::FilePath;

/// The unchanged lines that show on either side of a change.
const CONTEXT: usize = 3;

/// The file of a gap and the place of its first line in the last commit.
pub(super) type GapKey = (FilePath, Option<u32>);

/// The counts of hidden lines that show again at the start and the end of a gap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Revealed {
    start: usize,
    end: usize,
    all: bool,
}

/// The place of a gap among the changes of its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lies {
    Before,
    Between,
    After,
}

/// A run of lines of a file that are far from its changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Gap {
    pub(super) key: GapKey,
    lines: Range<usize>,
    lies: Lies,
}

impl Revealed {
    /// The lines that show after `pick` in `gap`. The 20 more are those nearest the changes.
    pub(super) fn after(self, pick: Pick, gap: &Gap) -> Revealed {
        match (pick, gap.lies) {
            (Pick::Hide, _) => Revealed::default(),
            (Pick::All, _) => Revealed { all: true, ..self },
            (Pick::More, Lies::Before) => Revealed { end: self.end + skip::STEP, ..self },
            (Pick::More, Lies::After) => Revealed { start: self.start + skip::STEP, ..self },
            (Pick::More, Lies::Between) => {
                let half = skip::STEP / 2;
                Revealed { start: self.start + half, end: self.end + half, ..self }
            }
        }
    }
}

/// A part of a file under its heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// These lines of the file.
    Lines(Range<usize>),
    /// The row of a gap with the count on it and the extent that shows.
    Skip(Gap, usize, Extent),
    /// Why the file has no lines to show.
    Note(&'static str),
}

/// The lines of a file of the page.
#[derive(Debug)]
pub(super) struct FileLines {
    /// The file's place among the changed files.
    pub(super) at: usize,
    /// The rows of the comparison on the left and the right of each line. An inline line uses only the left.
    pub(super) lines: Vec<[Option<u32>; 2]>,
    pub(super) digits: usize,
}

/// The inputs of a layout besides its files.
pub(super) struct Shape<'a> {
    pub(super) side_by_side: bool,
    /// Whether the diff is of a folder and so shows only the start of a new file.
    pub(super) folder: bool,
    pub(super) revealed: &'a HashMap<GapKey, Revealed>,
    pub(super) hidden: &'a HashSet<FilePath>,
    pub(super) sizes: Sizes,
}

/// Pairs the rows of `compared` into the lines of a diff.
fn lines(compared: &Comparison, side_by_side: bool) -> Vec<[Option<u32>; 2]> {
    let rows = || (0u32..).zip(&compared.rows);
    if !side_by_side {
        return rows().map(|(at, _)| [Some(at), None]).collect();
    }
    let mut lines = Vec::with_capacity(compared.rows.len());
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    let flush = |removed: &mut Vec<u32>, added: &mut Vec<u32>, lines: &mut Vec<_>| {
        let tall = removed.len().max(added.len());
        lines.extend((0..tall).map(|k| [removed.get(k).copied(), added.get(k).copied()]));
        removed.clear();
        added.clear();
    };
    for (at, row) in rows() {
        match row.kind {
            Kind::Removed => removed.push(at),
            Kind::Added => added.push(at),
            _ => {
                flush(&mut removed, &mut added, &mut lines);
                lines.push([Some(at), Some(at)]);
            }
        }
    }
    flush(&mut removed, &mut added, &mut lines);
    lines
}

/// Finds each run of `lines` that is far from every change.
fn gaps(
    file: &Changed,
    compared: &Comparison,
    lines: &[[Option<u32>; 2]],
    folder: bool,
) -> Vec<Gap> {
    if file.untracked() {
        // Every line of a new file is a change, so a folder shows only the first of them.
        let rest = CONTEXT..lines.len();
        let gap = Gap { key: (file.path.clone(), None), lines: rest, lies: Lies::After };
        return Some(gap).filter(|gap| folder && gap.lines.len() > 1).into_iter().collect();
    }
    let row = |line: &[Option<u32>; 2]| line[0].or(line[1]).map(|at| compared.rows[at as usize]);
    let is_change = |line: &[Option<u32>; 2]| row(line).is_some_and(|row| row.kind != Kind::Same);
    let changes = (0..lines.len()).filter(|&at| is_change(&lines[at]));
    let mut gaps = Vec::new();
    let mut first = 0;
    let ends = changes.map(|at| (at, at + 1)).chain([(usize::MAX, usize::MAX)]);
    for (start, end) in ends {
        let far = first..start.saturating_sub(CONTEXT).min(lines.len());
        // The row of one hidden line would take the place of the line.
        if far.len() > 1 {
            let key = row(&lines[far.start]).and_then(|row| row.old);
            let lies = match (far.start, start) {
                (0, _) => Lies::Before,
                (_, usize::MAX) => Lies::After,
                _ => Lies::Between,
            };
            gaps.push(Gap { key: (file.path.clone(), key), lines: far, lies });
        }
        first = end.saturating_add(CONTEXT);
    }
    gaps
}

/// Lays out `files` below each other.
pub(super) fn files<'a>(
    files: impl Iterator<Item = (usize, &'a Changed)>,
    shape: &Shape,
) -> Multifile<FileLines, Part> {
    // The last file of a folder can reach the top of the page as any other can.
    let style = Style { above: 0.5, under: 0.0, below: 2.0, pins: true, spare: shape.folder };
    let mut multifile = Multifile::new(shape.sizes, style);
    for (at, file) in files {
        let mut found = FileLines { at, lines: Vec::new(), digits: 1 };
        let mut parts = Vec::new();
        match &file.body {
            Body::Note(note) => parts.push((1, Part::Note(note))),
            Body::Lines(compared) => {
                found.lines = lines(compared, shape.side_by_side);
                let gaps = gaps(file, compared, &found.lines, shape.folder);
                parts = self::parts(&gaps, found.lines.len(), shape.revealed);
                let line_count = compared.head.len().max(compared.text.len()).max(1);
                found.digits = line_count.ilog10() as usize + 1;
            }
        }
        if shape.hidden.contains(&file.path) {
            parts.clear();
        }
        multifile.push(found, parts);
    }
    multifile
}

/// Lists the parts of a file of `count` lines after the height of each in lines.
///
/// The lines far from a change are the `gaps`.
fn parts(gaps: &[Gap], count: usize, revealed: &HashMap<GapKey, Revealed>) -> Vec<(usize, Part)> {
    let mut parts = Vec::new();
    let mut at = 0;
    for gap in gaps {
        let extra = revealed.get(&gap.key).copied().unwrap_or_default();
        let Range { start, end } = gap.lines;
        let skip = |lines, extent| (1, Part::Skip(gap.clone(), lines, extent));
        let lines = |range: Range<usize>| (range.len(), Part::Lines(range));
        parts.push(lines(at..start));
        if extra.all || extra.start + extra.end >= gap.lines.len() {
            // The row stays above the lines, so that they can be hidden again.
            parts.extend([skip(gap.lines.len(), Extent::All), lines(start..end)]);
        } else {
            let left = start + extra.start..end - extra.end;
            let some = if left.len() < gap.lines.len() { Extent::Some } else { Extent::None };
            parts.extend([lines(start..left.start), skip(left.len(), some), lines(left.end..end)]);
        }
        at = end;
    }
    parts.push((count - at, Part::Lines(at..count)));
    parts.retain(|(tall, _)| *tall > 0);
    parts
}

impl FileLines {
    /// The line that shows the line `new` of the text, or the first after it.
    pub(super) fn line_of(&self, compared: &Comparison, new: usize) -> usize {
        let shows = |line: &[Option<u32>; 2]| {
            let rows = line.iter().flatten().map(|&at| compared.rows[at as usize]);
            rows.filter_map(|row| row.new).any(|at| at as usize >= new)
        };
        self.lines.iter().position(shows).unwrap_or(self.lines.len().saturating_sub(1))
    }
}

impl Part {
    /// Counts the lines of the part before `line`, or none where the part neither shows nor hides `line`.
    pub(super) fn index_of(&self, line: usize) -> Option<usize> {
        match self {
            Part::Lines(lines) => lines.contains(&line).then(|| line - lines.start),
            Part::Skip(gap, _, shown) => {
                (*shown != Extent::All && gap.lines.contains(&line)).then_some(0)
            }
            Part::Note(_) => None,
        }
    }
}

/// Joins the selected text on one `side` between two places given by line and char.
pub(super) fn selected(
    compared: &Comparison,
    lines: &[[Option<u32>; 2]],
    side: usize,
    (from, to): ((usize, usize), (usize, usize)),
) -> String {
    let mut texts = Vec::new();
    let lines = lines.iter().enumerate().take(to.0 + 1).skip(from.0);
    for (at, line) in lines {
        let Some(row) = line[side].map(|row| compared.rows[row as usize]) else { continue };
        let text = compared.source(&row).line(row.at as usize);
        let first = if at == from.0 { from.1 } else { 0 };
        let last = if at == to.0 { to.1 } else { usize::MAX };
        texts.push(text.chars().take(last).skip(first).collect::<String>());
    }
    texts.join("\n")
}

/// Shares a comparison of the texts of a test.
#[cfg(test)]
pub(super) fn compared(head: &str, text: &str) -> std::sync::Arc<Comparison> {
    use std::sync::Arc;
    let source = |text: &str| Arc::new(super::compare::Source::new(text.to_owned()));
    let (head, text) = (source(head), source(text));
    Arc::new(Comparison::new(Arc::clone(&head), head, text, &[]))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::changed::Tracking;
    use super::*;

    /// Writes the lines `0` to `count` and capitalizes those at `changed`.
    fn text(count: usize, changed: &[usize]) -> String {
        let line =
            |at| if changed.contains(&at) { format!("LINE {at}\n") } else { format!("{at}\n") };
        (0..count).map(line).collect()
    }

    fn file(compared: Arc<Comparison>, tracking: Tracking) -> Changed {
        let body = Body::Lines(compared);
        Changed { path: "/a.rs".into(), tracking, staged: Some(false), body, gone: false }
    }

    /// Lists the parts of `file` after each pick on the gap at its index.
    fn outline(file: &Changed, folder: bool, picks: &[(usize, Pick)]) -> Vec<(usize, usize)> {
        let mut revealed = HashMap::new();
        let hidden = HashSet::new();
        for pick in picks.iter().map(Some).chain([None]) {
            let sizes = Sizes { heading: 22.0, line: 16.0, gap: 8.0 };
            let shape =
                Shape { side_by_side: false, folder, revealed: &revealed, hidden: &hidden, sizes };
            let multifile = files([(0, file)].into_iter(), &shape);
            let parts: Vec<Part> = multifile.files[0].parts().cloned().collect();
            let Some((at, pick)) = pick else {
                // The lines of a part, or the count of a row with 0 before it.
                return parts
                    .iter()
                    .map(|part| match part {
                        Part::Lines(lines) => (lines.start, lines.end),
                        Part::Skip(_, count, _) => (0, *count),
                        _ => (0, 0),
                    })
                    .collect();
            };
            let mut skips = parts.iter().filter_map(|part| match part {
                Part::Skip(gap, ..) => Some(gap.clone()),
                _ => None,
            });
            let gap = skips.nth(*at).unwrap();
            let shown = revealed.get(&gap.key).copied().unwrap_or_default();
            revealed.insert(gap.key.clone(), shown.after(*pick, &gap));
        }
        Vec::new()
    }

    #[test]
    fn only_the_lines_near_a_change_show() {
        let file = file(compared(&text(200, &[]), &text(200, &[50, 150])), Tracking::Tracked);
        let parts = outline(&file, false, &[]);
        assert_eq!(parts, [(0, 47), (47, 55), (0, 93), (148, 156), (0, 46)]);
    }

    #[test]
    fn twenty_more_are_the_lines_nearest_the_changes() {
        let file = file(compared(&text(200, &[]), &text(200, &[50, 150])), Tracking::Tracked);
        let more = |at| outline(&file, false, &[(at, Pick::More)]);
        assert_eq!(more(0)[..2], [(0, 27), (27, 47)]);
        assert_eq!(more(1)[2..5], [(55, 65), (0, 73), (138, 148)]);
        assert_eq!(more(2)[4..], [(156, 176), (0, 26)]);
    }

    #[test]
    fn hide_hides_every_line_that_was_shown_again() {
        let file = file(compared(&text(200, &[]), &text(200, &[50])), Tracking::Tracked);
        let all = outline(&file, false, &[(0, Pick::All)]);
        assert_eq!(all[..2], [(0, 47), (0, 47)], "the row stays above its lines");
        let hidden = outline(&file, false, &[(0, Pick::All), (0, Pick::Hide)]);
        assert_eq!(hidden, outline(&file, false, &[]));
    }

    #[test]
    fn a_folder_shows_only_the_start_of_a_new_file() {
        let file = file(compared("", &text(30, &[])), Tracking::Untracked);
        assert_eq!(outline(&file, true, &[]), [(0, 3), (0, 27)]);
        assert_eq!(outline(&file, false, &[]), [(0, 30)]);
    }

    #[test]
    fn side_by_side_pairs_removed_lines_with_added_ones_and_leaves_the_rest_blank() {
        let found = compared("a\nb\nc\n", "a\nB\nB2\nc\n");
        let sides: Vec<_> =
            lines(&found, true).iter().map(|l| (l[0].is_some(), l[1].is_some())).collect();
        assert_eq!(sides, [(true, true), (true, true), (false, true), (true, true)]);
    }
}
