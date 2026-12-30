//! Markdown with grid tables rewritten as pipe tables, line for line.
//!
//! A grid table is the one part of Pandoc and reStructuredText that CommonMark cannot read otherwise, because a line
//! that starts with `+-` is plain text in a paragraph. Every other line of the source stays as it is.

use std::ops::Range;
use std::path::Path;

use crate::drivers::rst::place;
use crate::drivers::rst::table::{grid_table, pipe_table};
use crate::filetype::Leads;
use crate::views::Preview;

/// The document of a Markdown file.
pub(crate) static PREVIEW: Preview = Preview {
    build: Some(|doc, _| {
        let source = String::from(doc.text());
        Box::new(ui::code::Document::page_from(grid_tables(&source), &source))
    }),
    ..crate::views::document::PREVIEW
};

/// Finds where the lines of a Markdown file link.
pub(crate) fn links(lines: &[&str], _: &Path, _: &str) -> Vec<(Range<usize>, Leads)> {
    let links = ui::code::links(&lines.join("\n")).into_iter();
    links.map(|(range, target)| (range, Leads::Link(target))).collect()
}

/// `source` with its grid tables as pipe tables, line for line.
///
/// - A grid table starts at its border, at the start of a line, after a blank line or at the start of `source`.
/// - The lines of a fenced code block stay as they are.
/// - A cell keeps the Markdown of its lines, which spaces join.
pub(crate) fn grid_tables(source: &str) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    // The mark and length of the fence of the code block that the line is in.
    let mut fence: Option<(char, usize)> = None;
    let mut at = 0;
    while let Some(&line) = lines.get(at) {
        let opener = fence_mark(line);
        match (fence, opener) {
            (Some((mark, length)), Some((closer, count, rest)))
                if closer == mark && count >= length && rest.trim().is_empty() =>
            {
                fence = None;
            }
            (Some(_), _) => {}
            (None, Some((mark, count, _))) => fence = Some((mark, count)),
            (None, None) => {
                let after_blank = at == 0 || lines[at - 1].trim().is_empty();
                let table = after_blank
                    .then(|| grid_table(&lines[at..], &mut |cell| cell.to_string()))
                    .flatten();
                if let Some((rows, used)) = table {
                    place(&mut out, pipe_table(&rows), used);
                    at += used;
                    continue;
                }
            }
        }
        out.push(line.to_string());
        at += 1;
    }
    out.join("\n")
}

/// The mark, the length and the rest of the fence that `line` opens or closes a code block with, as in ```` ```rust ````.
fn fence_mark(line: &str) -> Option<(char, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let count = trimmed.chars().take_while(|&c| c == mark).count();
    (count >= 3).then(|| (mark, count, &trimmed[count..]))
}

#[cfg(test)]
mod tests {
    use super::grid_tables;

    #[test]
    fn a_grid_table_becomes_a_pipe_table_line_for_line() {
        let source = "Before.\n\n+-----+---------+\n| x   | `f(x)`  |\n+=====+=========+\n| one | **yes** |\n| and | more    |\n+-----+---------+\n| two | no      |\n+-----+---------+\n\nAfter.";
        let rewritten = grid_tables(source);
        assert_eq!(rewritten.split('\n').count(), source.split('\n').count());
        assert!(
            rewritten.starts_with(
                "Before.\n\n| x | `f(x)` |\n| --- | --- |\n| one and | **yes** more |\n| two | no |\n"
            ),
            "{rewritten}"
        );
        assert!(rewritten.ends_with("\n\nAfter."), "{rewritten}");
    }

    #[test]
    fn a_grid_table_in_a_fenced_code_block_stays_as_it_is() {
        let source = "````text\n```\n\n+---+---+\n| a | b |\n+---+---+\n````\n";
        assert_eq!(grid_tables(source), source);
    }

    #[test]
    fn a_border_that_goes_on_from_a_paragraph_stays_text() {
        let source = "A paragraph\n+---+---+\n| a | b |\n+---+---+\n";
        assert_eq!(grid_tables(source), source);
    }

    #[test]
    fn a_line_of_equals_under_a_paragraph_stays_a_heading() {
        let source = "Title\n=====  =====\n\n=====  =====\na      b\n=====  =====\n";
        assert_eq!(grid_tables(source), source);
    }

    #[test]
    fn a_docstrings_grid_table_in_a_markdown_file_becomes_a_pipe_table() {
        let rewritten = grid_tables(include_str!("rst/isscalar.md"));
        assert!(
            rewritten
                .contains("| x | ``isscalar(x)`` | ``np.ndim(x) == 0`` |\n| --- | --- | --- |\n"),
            "{rewritten}"
        );
        assert!(rewritten.contains("```````````python\n>>> import numpy as np\n"), "{rewritten}");
    }
}
