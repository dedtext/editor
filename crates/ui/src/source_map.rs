//! The heights at which the parts of a rendered text were drawn.
//!
//! A document of Markdown and a TeX paper keep one, so that a linked code view can bring the same line to its top.
//!
//! Within a part, a source line takes a share of the part's height by its rows in a code view, as the line's length
//! estimates them. A long line of prose takes many rows of the share and a blank line one row.
//! A preview that follows its code then moves at one speed through a part.

/// The columns of a row of code that a line's length is counted in.
const COLUMNS: f32 = 80.0;

/// The height of each part's top as last drawn.
///
/// The last entry of the tops is the foot of the text, with the line after the text.
#[derive(Clone, Debug, Default)]
pub struct SourceMap {
    tops: Vec<(f32, f32)>,
    /// The rows above each line of the source and then the rows of the whole source.
    rows: Vec<f32>,
}

impl SourceMap {
    /// Counts the rows of each line of `source`.
    pub fn from_source(source: &str) -> SourceMap {
        let mut rows = vec![0.0];
        for line in source.split('\n') {
            let above = rows.last().copied().unwrap_or_default();
            rows.push(above + 1.0 + (line.chars().count() as f32 / COLUMNS).floor());
        }
        SourceMap { tops: Vec::new(), rows }
    }

    /// Forgets the parts, before they are drawn again.
    pub(crate) fn clear(&mut self) {
        self.tops.clear();
    }

    /// Notes that the next part starts on source `line` at the height `top`.
    ///
    /// A part never starts before the part above it, so that the map only goes down.
    pub(crate) fn mark(&mut self, top: f32, line: usize) {
        let above = self.tops.last().map_or(0.0, |&(_, row)| row);
        self.tops.push((top, self.row_of(line as f32).max(above)));
    }

    /// Moves the parts after the one at `index` down by `by`.
    pub(crate) fn grow(&mut self, index: usize, by: f32) {
        self.tops.iter_mut().skip(index + 1).for_each(|(top, _)| *top += by);
    }

    /// Interpolates the source line at the height `y` between the parts around it.
    ///
    /// A height above the first part, such as in a page's margin, is the first part's line, and one past the foot is
    /// the line after the text.
    pub fn line_at(&self, y: f32) -> Option<f32> {
        let (first, last) = (self.tops.first()?, self.tops.last()?);
        if y <= first.0 || y >= last.0 {
            return Some(self.line_of(if y <= first.0 { first.1 } else { last.1 }));
        }
        let after = self.tops.partition_point(|&(top, _)| top <= y);
        let (&(top, row), &(next_top, next_row)) =
            (self.tops.get(after.checked_sub(1)?)?, self.tops.get(after)?);
        let through = if next_top > top { (y - top) / (next_top - top) } else { 0.0 };
        Some(self.line_of(row + through * (next_row - row)))
    }

    /// Interpolates the height of the source `line` between its parts.
    ///
    /// A line before the first part, such as one of a TeX preamble, which draws nothing, is at the first part's top.
    pub fn height_of(&self, line: f32) -> Option<f32> {
        let first = self.tops.first()?;
        let row = self.row_of(line);
        if row <= first.1 {
            return Some(first.0);
        }
        let after = self.tops.partition_point(|&(_, start)| start <= row);
        let (&(top, start), next) = (self.tops.get(after.checked_sub(1)?)?, self.tops.get(after));
        let Some(&(next_top, next_row)) = next else { return Some(top) };
        let through = if next_row > start { (row - start) / (next_row - start) } else { 0.0 };
        Some(top + through * (next_top - top))
    }

    /// Counts the rows above the source `line`.
    fn row_of(&self, line: f32) -> f32 {
        let Some(last) = self.rows.len().checked_sub(2) else { return line };
        let whole = (line.max(0.0) as usize).min(last);
        let (above, below) = (self.rows[whole], self.rows[whole + 1]);
        above + (line - whole as f32).clamp(0.0, 1.0) * (below - above)
    }

    /// Finds the source line that has `row` rows above it.
    fn line_of(&self, row: f32) -> f32 {
        let Some(last) = self.rows.len().checked_sub(2) else { return row };
        let whole = self.rows.partition_point(|&above| above <= row).saturating_sub(1).min(last);
        let (above, below) = (self.rows[whole], self.rows[whole + 1]);
        whole as f32 + ((row - above) / (below - above).max(f32::EPSILON)).clamp(0.0, 1.0)
    }
}
