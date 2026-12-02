//! Finds the runs of lines that differ between two texts by Myers's algorithm.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// The most edits that the diff seeks before it calls the rest one change.
///
/// The search keeps a row of its frontier for each edit, so its memory grows with the square of this.
const EDITS_MAX: usize = 2_000;

/// A run of lines that differs between the old text and the new.
///
/// An empty `new` is a deletion before `new.start`, and an empty `old` is an addition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hunk {
    pub(crate) old: Range<usize>,
    pub(crate) new: Range<usize>,
}

/// Each line of `text` without its line end or carriage return.
pub(crate) fn lines(text: &str) -> Vec<&str> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect()
}

/// The hunks that turn the lines `old` into the lines `new`, in order.
pub(crate) fn hunks<A: AsRef<str>, B: AsRef<str>>(old: &[A], new: &[B]) -> Vec<Hunk> {
    let hash = |line: &str| {
        let mut hasher = DefaultHasher::new();
        line.hash(&mut hasher);
        hasher.finish()
    };
    let a: Vec<u64> = old.iter().map(|line| hash(line.as_ref())).collect();
    let b: Vec<u64> = new.iter().map(|line| hash(line.as_ref())).collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail =
        a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a_middle, b_middle) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    // Past the most edits nothing is matched, so the whole middle is one hunk.
    let pairs = matched(a_middle, b_middle).unwrap_or_default();
    // The hunks are the gaps between the matched lines, of which the shared ends are the first and last.
    let mut found = Vec::new();
    let (mut x, mut y) = (0, 0);
    for (i, j) in pairs.into_iter().chain([(a_middle.len(), b_middle.len())]) {
        if i > x || j > y {
            found.push(Hunk { old: head + x..head + i, new: head + y..head + j });
        }
        (x, y) = (i + 1, j + 1);
    }
    found
}

/// Finds the old line that matches line `line` of the new text outside a hunk.
pub(crate) fn old_line(hunks: &[Hunk], line: usize) -> Option<usize> {
    let after = hunks.partition_point(|hunk| hunk.new.start <= line);
    match after.checked_sub(1).map(|k| &hunks[k]) {
        None => Some(line),
        Some(hunk) => Some(hunk.old.end + line.checked_sub(hunk.new.end)?),
    }
}

/// Pairs up the lines that a shortest edit from `a` to `b` keeps, in order, or none past [`EDITS_MAX`] edits.
fn matched(a: &[u64], b: &[u64]) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 || m == 0 {
        return Some(Vec::new());
    }
    let ceiling = (n + m) as usize;
    let offset = ceiling as isize + 1;
    let mut v = vec![0isize; 2 * ceiling + 3];
    // The frontier before each step `d`, from diagonal `-d - 1` through `d + 1`.
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut end = None;
    'search: for d in 0..=ceiling.min(EDITS_MAX) as isize {
        let at = |k: isize| (offset + k) as usize;
        trace.push(v[at(-d - 1)..=at(d + 1)].to_vec());
        for k in (-d..=d).step_by(2) {
            let down = k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]);
            let mut x = if down { v[at(k + 1)] } else { v[at(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                (x, y) = (x + 1, y + 1);
            }
            v[at(k)] = x;
            if x >= n && y >= m {
                end = Some(d);
                break 'search;
            }
        }
    }
    let last = end?;
    let mut pairs = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (0..=last).rev() {
        let row = &trace[d as usize];
        let at = |k: isize| (k + d + 1) as usize;
        let k = x - y;
        let previous =
            if k == -d || (k != d && row[at(k - 1)] < row[at(k + 1)]) { k + 1 } else { k - 1 };
        let start_x = row[at(previous)];
        let start_y = start_x - previous;
        while x > start_x && y > start_y {
            (x, y) = (x - 1, y - 1);
            pairs.push((x as usize, y as usize));
        }
        (x, y) = (start_x, start_y);
    }
    pairs.reverse();
    Some(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunk(old: Range<usize>, new: Range<usize>) -> Hunk {
        Hunk { old, new }
    }

    #[test]
    fn the_same_lines_have_no_hunks() {
        assert_eq!(hunks(&["a", "b"], &["a", "b"]), []);
    }

    #[test]
    fn added_modified_and_deleted_lines_are_each_a_hunk() {
        let old = ["fn a() {", "  one();", "  two();", "  three();", "}"];
        let new = ["fn a() {", "  zero();", "  one();", "  TWO();", "}"];
        assert_eq!(hunks(&old, &new), [hunk(1..1, 1..2), hunk(2..4, 3..4)]);
        assert_eq!(hunks(&["a", "b", "c"], &["a", "c"]), [hunk(1..2, 1..1)]);
        assert_eq!(hunks::<&str, &str>(&[], &["a"]), [hunk(0..0, 0..1)]);
    }

    #[test]
    fn a_line_outside_the_hunks_is_found_in_the_old_text() {
        let old = ["a", "b", "c", "d", "e"];
        let new = ["a", "B", "B2", "c", "e"];
        let hunks = hunks(&old, &new);
        let found: Vec<Option<usize>> = (0..5).map(|line| old_line(&hunks, line)).collect();
        assert_eq!(found, [Some(0), None, None, Some(2), Some(4)]);
    }

    #[test]
    fn lines_drop_their_ends_and_a_last_empty_line() {
        assert_eq!(lines("a\r\nb\n"), ["a", "b"]);
        assert_eq!(lines(""), Vec::<&str>::new());
        assert_eq!(lines("a\n\n"), ["a", ""]);
    }

    #[test]
    fn a_diff_past_its_most_edits_is_one_hunk_between_the_shared_ends() {
        let old: Vec<String> = (0..EDITS_MAX + 10).map(|n| format!("old {n}")).collect();
        let new: Vec<String> = (0..EDITS_MAX + 10).map(|n| format!("new {n}")).collect();
        let (mut old, mut new) = (old, new);
        old.insert(0, "same".into());
        new.insert(0, "same".into());
        assert_eq!(hunks(&old, &new), [hunk(1..old.len(), 1..new.len())]);
    }
}
