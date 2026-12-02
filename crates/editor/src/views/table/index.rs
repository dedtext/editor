//! Where the rows of a text are, in pages that are each read at once.

use std::ops::Range;

/// The most rows of a page.
pub(super) const PAGE_ROWS: usize = 256;
/// The bytes of a page past which its next row starts another.
pub(super) const PAGE_BYTES: usize = 1 << 20;
/// The pages that a table keeps besides those in view.
pub(super) const PAGES: usize = 16;

/// The rows that a scan of a text found so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Index {
    /// The first row of each page and the byte that it starts at.
    pub(super) pages: Vec<(usize, usize)>,
    pub(super) rows: usize,
    /// The byte up to which the rows are counted.
    pub(super) scanned: usize,
}

impl Index {
    /// Adds the next row at byte `start`.
    pub(super) fn add(&mut self, start: usize) {
        let full = |&(row, byte): &(usize, usize)| {
            self.rows - row >= PAGE_ROWS || start - byte >= PAGE_BYTES
        };
        if self.pages.last().is_none_or(full) {
            self.pages.push((self.rows, start));
        }
        self.rows += 1;
    }

    /// Drops the last row at byte `start` so that a scan goes on from there.
    pub(super) fn reopen(&mut self, start: usize) {
        (self.rows, self.scanned) = (self.rows - 1, start);
        self.pages.pop_if(|page| page.0 == self.rows);
    }

    /// Locates page `at` in the text, up to where the next page starts.
    pub(super) fn page(&self, at: usize) -> Range<usize> {
        let end = self.pages.get(at + 1).map_or(self.scanned, |page| page.1);
        self.pages[at].1..end
    }

    /// The page that has row `r`.
    pub(super) fn page_of(&self, r: usize) -> usize {
        self.pages.partition_point(|page| page.0 <= r) - 1
    }

    /// The page that has byte `at` of the text.
    pub(super) fn page_at(&self, at: usize) -> Option<usize> {
        self.pages.partition_point(|page| page.1 <= at).checked_sub(1)
    }

    /// Lists the pages of the rows `visible` after the first `leading`, and the page on either side of them.
    pub(super) fn in_view(&self, visible: Range<usize>, leading: usize) -> Range<u64> {
        let first = visible.start.max(leading);
        if first >= visible.end {
            return 0..0;
        }
        let last = self.page_of(visible.end - 1);
        self.page_of(first).saturating_sub(1) as u64..(last + 2).min(self.pages.len()) as u64
    }
}
