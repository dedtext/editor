//! A notebook's sections, which fold under their headings.
//!
//! A heading is a code cell's title, which is set as a `##`, or a Markdown cell that starts with a heading. A section
//! runs from its heading to the next heading of its level or above. A `#` heading ends a section but never folds.

use ropey::Rope;

use super::session::Run;
use super::{Cell, Mark, RunState};
use crate::views::output::{ended_label, running_label};
use lex::notebook::CellKind;
use ui::code::Spine;

/// Reads the level of the heading that `cell` of `text` starts.
pub(crate) fn level(text: &Rope, cell: &Cell) -> Option<u8> {
    match cell.kind {
        CellKind::Code => (!cell.head.is_empty() && !cell.title.is_empty()).then_some(2),
        CellKind::Markdown => {
            let end = cell.body.end.min(text.len_chars());
            let body = text.slice(cell.body.start.min(end)..end);
            let line = body.lines().map(String::from).find(|line| !line.trim().is_empty())?;
            let line = line.trim_end();
            let line = line.strip_prefix("# ").or(line.strip_prefix('#')).unwrap_or(line);
            let marks = line.bytes().take_while(|&b| b == b'#').count();
            let spaced = line[marks..].starts_with(' ');
            (spaced && (1..=6).contains(&marks)).then_some(marks as u8)
        }
        CellKind::Raw => None,
    }
}

/// Finds where each section that a cell of `levels` heads ends.
pub(crate) fn ends(levels: &[Option<u8>]) -> Vec<Option<usize>> {
    let end = |k: usize, level: u8| {
        let next = levels[k + 1..].iter().position(|l| l.is_some_and(|l| l <= level));
        next.map_or(levels.len(), |n| k + 1 + n)
    };
    let section = |(k, level): (usize, &Option<u8>)| level.filter(|&l| l >= 2).map(|l| end(k, l));
    levels.iter().enumerate().map(section).collect()
}

/// The outermost folded heading that hides each cell.
pub(crate) fn covers(ends: &[Option<usize>], folded: impl Fn(usize) -> bool) -> Vec<Option<usize>> {
    let mut covered = vec![None; ends.len()];
    for (k, end) in ends.iter().enumerate() {
        let Some(end) = end.filter(|_| folded(k) && covered[k].is_none()) else { continue };
        covered[k + 1..end].iter_mut().filter(|c| c.is_none()).for_each(|c| *c = Some(k));
    }
    covered
}

/// The nearest heading over cell `k` whose section reaches it.
pub(crate) fn owner(ends: &[Option<usize>], k: usize) -> Option<usize> {
    (0..ends.len().min(k + 1)).rev().find(|&h| ends[h].is_some_and(|end| h == k || end > k))
}

/// Each folded heading that hides cell `k`, and `k` itself where it is folded.
pub(crate) fn hiding(
    ends: &[Option<usize>],
    folded: impl Fn(usize) -> bool,
    k: usize,
) -> Vec<usize> {
    // A cell that had the focus may be gone from a file that changed on disk.
    (0..ends.len().min(k + 1))
        .filter(|&h| folded(h) && ends[h].is_some_and(|end| h == k || end > k))
        .collect()
}

/// Lists the headings of `cells` that have something to fold: a code cell's title, or a section with cells under it.
pub(crate) fn foldable<'a>(
    cells: &'a [Cell],
    ends: &'a [Option<usize>],
) -> impl Iterator<Item = usize> + 'a {
    let code = |k: usize| cells[k].kind == CellKind::Code;
    (0..cells.len()).filter(move |&k| ends[k].is_some_and(|end| end > k + 1 || code(k)))
}

/// Lists the code cells of the section that `k` heads.
pub(crate) fn code_cells(cells: &[Cell], ends: &[Option<usize>], k: usize) -> Vec<usize> {
    let end = ends[k].unwrap_or(k + 1);
    (k..end).filter(|&j| cells[j].kind == CellKind::Code).collect()
}

/// Picks the stretch into a folded heading's key from its cells' `stretches`.
///
/// A run going in the section shows first, then a failure, then a run that passed through.
pub(crate) fn spine(stretches: impl Iterator<Item = Spine>) -> Spine {
    let rank = |s: &Spine| match s {
        Spine::Running => 3,
        Spine::Failed => 2,
        Spine::Passed => 1,
        Spine::Rest => 0,
    };
    stretches.max_by_key(rank).unwrap_or(Spine::Rest)
}

/// Returns what a section's heading shows of its code cells.
///
/// It returns the state that the section's key shows, whether that is faded, and the status. A run going in it
/// shows its time, a failure shows first after that, then cells that wait. A section whose every cell passed shows the
/// time that they took together, and one with a stale cell says so.
pub(crate) fn status(marks: &[Option<&Mark>]) -> (RunState, bool, Option<(RunState, String)>) {
    let running = marks.iter().flatten().find_map(|m| match &m.run {
        Run::Running(time) => Some(running_label(*time).unwrap_or_default()),
        _ => None,
    });
    if let Some(time) = running {
        return (RunState::Running, false, Some((RunState::Running, time)));
    }
    let failed = marks
        .iter()
        .flatten()
        .find(|m| m.state == RunState::Failed && !matches!(m.run, Run::Waiting));
    if let Some(m) = failed {
        return (RunState::Failed, m.faded, Some((RunState::Failed, "failed".to_string())));
    }
    if marks.iter().flatten().any(|m| m.run == Run::Waiting) {
        return (RunState::Ready, false, Some((RunState::Ready, "waiting".to_string())));
    }
    if marks.iter().flatten().any(|m| m.run == Run::Stale) {
        return (RunState::Changed, false, Some((RunState::Changed, "stale".to_string())));
    }
    let times: Option<Vec<_>> = marks
        .iter()
        .map(|m| match m.map(|m| (&m.run, m.state)) {
            Some((Run::Done(time), RunState::Passed)) => Some(*time),
            _ => None,
        })
        .collect();
    match times.filter(|t| !t.is_empty()) {
        Some(times) => {
            let faded = marks.iter().flatten().any(|m| m.faded);
            (RunState::Passed, faded, Some((RunState::Passed, ended_label(times.iter().sum()))))
        }
        None => (RunState::Ready, false, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::notebook::cells;

    fn levels(text: &str) -> Vec<Option<u8>> {
        let rope = Rope::from(text);
        cells(&rope).iter().map(|cell| level(&rope, cell)).collect()
    }

    #[test]
    fn a_title_is_a_second_level_heading_and_a_markdown_cell_is_headed_by_its_first_line() {
        let text = "# %% Setup\nx = 1\n# %%\ny = 2\n# %% [markdown]\n# ### Notes\n# %% [markdown]\n# Some *text*\n# %% [markdown]\n# # Title\n";
        assert_eq!(levels(text), [Some(2), None, Some(3), None, Some(1)]);
    }

    #[test]
    fn a_section_runs_to_the_next_heading_of_its_level_or_above_and_a_top_heading_heads_none() {
        let levels = [Some(1), Some(2), None, Some(3), None, Some(2), None, Some(1), None];
        assert_eq!(ends(&levels), [None, Some(5), None, Some(5), None, Some(7), None, None, None]);
    }

    #[test]
    fn a_folded_heading_hides_its_section_and_the_outermost_fold_covers_a_nested_one() {
        let ends = ends(&[Some(2), Some(3), None, Some(2), None]);
        assert_eq!(covers(&ends, |k| k == 0 || k == 1), [None, Some(0), Some(0), None, None]);
        assert_eq!(covers(&ends, |k| k == 1), [None, None, Some(1), None, None]);
        assert_eq!(hiding(&ends, |k| k == 0 || k == 1, 2), [0, 1]);
        assert_eq!(hiding(&ends, |k| k == 3, 3), [3]);
        assert_eq!(
            (owner(&ends, 2), owner(&ends, 3), owner(&ends, 4)),
            (Some(1), Some(3), Some(3))
        );
    }

    #[test]
    fn a_cell_past_the_last_is_in_no_folded_section() {
        let ends = ends(&[None, Some(2), None]);
        let folded = |k: usize| [false, true, false][k];
        assert_eq!((hiding(&ends, folded, 3), owner(&ends, 3)), (Vec::new(), None));
        assert_eq!((hiding(&[], folded, 0), owner(&[], 0)), (Vec::new(), None));
    }
}
