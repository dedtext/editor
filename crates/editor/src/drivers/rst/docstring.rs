//! A docstring's reStructuredText rewritten as CommonMark.

use super::table::{pipe_table, table};

/// `text` as CommonMark.
///
/// - A line ends at `\n` or `\r\n`, and a line of whitespace is blank.
/// - A line of at least three of one adornment under a one-line paragraph makes it a heading. A blank line may part them
///   where the adornment is at least as long as the title.
/// - The adornment sets the level as Python's documentation does, `=` a `#`, `~` and `^` a `###`, `"` a `####` and any
///   other a `##`. NumPy's sections, such as `Parameters` over dashes, are therefore a `##` under the docstring's title.
/// - A paragraph ending in `::` ends in `:`, and the indented lines directly under it are fenced code.
/// - A grid table or a simple table becomes a pipe table, with the lines of each cell joined.
pub(crate) fn docstring(text: &str) -> String {
    let text = rewrapped(text);
    let lines: Vec<&str> =
        text.lines().map(|line| if line.trim().is_empty() { "" } else { line }).collect();
    let adorned = |at: usize| {
        let line = *lines.get(at)?;
        let mark = line.chars().next().filter(|c| "=-~^\"*+#".contains(*c))?;
        (line.len() >= 3 && line.chars().all(|c| c == mark)).then_some((mark, line.len()))
    };
    let (mut out, mut at) = (String::new(), 0);
    // The indent that the code under a `::` is set in by, unknown until its first line, and its lines so far.
    let mut code: Option<(Option<usize>, Vec<&str>)> = None;
    while let Some(&line) = lines.get(at) {
        let (indent, title) = (line.len() - line.trim_start().len(), line.trim());
        let titled = !title.is_empty() && indent == 0 && adorned(at).is_none();
        let under = match (adorned(at + 1), lines.get(at + 1)) {
            (Some(mark), _) => Some((mark.0, at + 1)),
            (None, Some(&"")) => {
                adorned(at + 2).filter(|a| a.1 >= title.len()).map(|a| (a.0, at + 2))
            }
            _ => None,
        };
        let under = under.filter(|_| titled && (at == 0 || lines[at - 1].is_empty()));
        if let Some((set, code)) = code.as_mut().filter(|_| title.is_empty() || indent > 0) {
            let set = if title.is_empty() { 0 } else { *set.get_or_insert(indent) };
            code.push(line.get(set.min(indent)..).unwrap_or(line));
            at += 1;
            continue;
        }
        if let Some((_, code)) = code.take() {
            fence(&mut out, &code);
        }
        let table = (indent == 0 && (at == 0 || lines[at - 1].is_empty()))
            .then(|| table(&lines[at..], &mut |cell| cell.to_string()))
            .flatten();
        if let Some((rows, used)) = table {
            for row in pipe_table(&rows) {
                out.push_str(&row);
                out.push('\n');
            }
            at += used;
            continue;
        }
        if let Some((mark, end)) = under {
            out.push_str(match mark {
                '=' => "# ",
                '~' | '^' => "### ",
                '"' => "#### ",
                _ => "## ",
            });
            out.push_str(title);
            (at, code) = (end, None);
        } else if let Some(stem) = line.trim_end().strip_suffix("::") {
            out.push_str(stem);
            out.push_str(":\n");
            code = Some((None, Vec::new()));
        } else {
            out.push_str(line);
        }
        out.push('\n');
        at += 1;
    }
    if let Some((_, code)) = code {
        fence(&mut out, &code);
    }
    out
}

/// `text` with the source's wrapping undone and its fences set flush left.
///
/// A server that turns a docstring into Markdown, as ty does, may end every line in two spaces, which CommonMark reads
/// as a hard break. A paragraph then breaks where the docstring's source wrapped rather than where its pane does.
/// A hard break stays where it may mean something, which is in these cases:
///
/// - the line is shorter than half of a typical line, the longest of the shortest three quarters of the lines, as a
///   term over its description is;
/// - its line ends in `:` or starts with `**`, as the name of a parameter does;
/// - the next line starts a list, a quote, a table, a heading, a fence or an underline;
/// - the next line is set in, by spaces or by `&nbsp;`.
///
/// The lines inside a fence lose the indent that they all share, such as the two spaces before a doctest's `>>>`.
fn rewrapped(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let fence = |line: &str| {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    };
    let mut inside = vec![false; lines.len()];
    let mut open = false;
    for (k, line) in lines.iter().enumerate() {
        if fence(line) {
            open = !open;
        } else {
            inside[k] = open;
        }
    }
    // A typical line rather than the longest.
    let mut lengths: Vec<usize> = (lines.iter().zip(&inside))
        .filter(|(line, inside)| !**inside && !line.trim().is_empty())
        .map(|(line, _)| line.trim_end().chars().count())
        .collect();
    lengths.sort_unstable();
    let typical = lengths.get(lengths.len() * 3 / 4).copied().unwrap_or(0);
    let structural = |line: &str| {
        let trimmed = line.trim_start();
        let numbered = trimmed
            .split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        line.starts_with([' ', '\t'])
            || line.starts_with("&nbsp;")
            || ["- ", "* ", "+ ", ">", "|", "#", "**"].iter().any(|m| trimmed.starts_with(m))
            || numbered
            || fence(line)
            || trimmed.trim_end().len() >= 3
                && trimmed.trim_end().chars().all(|c| "=-~^".contains(c))
    };
    let mut out = String::with_capacity(text.len());
    let mut k = 0;
    while k < lines.len() {
        if fence(lines[k]) {
            let end = (k + 1..lines.len()).find(|&j| fence(lines[j])).unwrap_or(lines.len());
            let body = &lines[k + 1..end];
            let indent = (body.iter())
                .filter(|line| !line.trim().is_empty())
                .map(|line| line.len() - line.trim_start_matches(' ').len())
                .min()
                .unwrap_or(0);
            out.push_str(lines[k]);
            out.push('\n');
            for line in body {
                out.push_str(line.get(indent..).unwrap_or(""));
                out.push('\n');
            }
            if let Some(close) = lines.get(end) {
                out.push_str(close);
                out.push('\n');
            }
            k = end + 1;
            continue;
        }
        let line = lines[k];
        let stem = line.trim_end_matches(' ');
        let hard = line.len() - stem.len() >= 2 && !stem.is_empty();
        let next = lines.get(k + 1).filter(|next| !next.trim().is_empty());
        let wrapped = next.is_some_and(|next| {
            hard && stem.chars().count() * 2 >= typical
                && !stem.ends_with(':')
                && !stem.starts_with("**")
                && !structural(stem)
                && !structural(next)
        });
        out.push_str(if wrapped { stem } else { line });
        out.push('\n');
        k += 1;
    }
    out
}

/// Writes `lines` to `out` as a fenced block of code.
///
/// The blank lines that start them are dropped. The fence is longer than any run of backticks in the lines.
fn fence(out: &mut String, lines: &[&str]) {
    let before = lines.iter().take_while(|line| line.is_empty()).count();
    let blank = lines[before..].iter().rev().take_while(|line| line.is_empty()).count();
    let lines = &lines[before..lines.len() - blank];
    if !lines.is_empty() {
        let longest = lines.iter().flat_map(|line| line.split(|c| c != '`')).map(str::len).max();
        let fence = "`".repeat(longest.unwrap_or(0).max(2) + 1);
        out.push_str(&fence);
        out.push('\n');
        for line in lines {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&fence);
        out.push('\n');
    }
    out.push_str(&"\n".repeat(blank));
}

#[cfg(test)]
mod tests {
    use super::*;

    // A spec sees a heading's text but not its size, so the level that each underline gives is checked here.
    #[test]
    fn an_underline_directly_or_a_blank_line_under_a_title_makes_a_heading_of_its_level() {
        let text = "Usage\n  \n-----\n\nSix\n===\n\nA long title\n\n---";
        assert_eq!(docstring(text), "## Usage\n\n# Six\n\nA long title\n\n---\n");
    }

    #[test]
    fn an_underline_of_tildes_or_carets_is_a_third_level_heading_and_of_quotes_a_fourth() {
        let text = "Notes\n~~~~~\n\nMore\n^^^^\n\nFine\n\"\"\"\"";
        assert_eq!(docstring(text), "### Notes\n\n### More\n\n#### Fine\n");
    }

    #[test]
    fn a_docstrings_literal_block_is_fenced_longer_than_any_run_of_backticks_in_it() {
        let text = "Run it::\n\n    make ``` x\n\nDone.";
        assert_eq!(docstring(text), "Run it:\n\n````\nmake ``` x\n````\n\nDone.\n");
    }

    #[test]
    fn a_literal_block_keeps_a_line_whose_wide_space_crosses_the_shared_indent() {
        let text = "Run it::\n\n a\n\u{a0}b\n\nDone.";
        assert_eq!(docstring(text), "Run it:\n\n```\na\n\u{a0}b\n```\n\nDone.\n");
    }

    // ty ends every line of a docstring in two spaces, so its paragraphs broke where the docstring's source wrapped.
    #[test]
    fn a_docstrings_hard_breaks_where_its_source_wrapped_read_as_soft_breaks() {
        let hover = "```python\ndef dedent(text: str) -> str\n```\n---\nRemove any common leading whitespace from every line in `text`.  \n  \nThis can be used to make triple-quoted strings line up with the left  \nedge of the display, while still presenting them in the source code  \nin indented form.  \n  \nNote that tabs and spaces are both treated as whitespace, but they  \nare not equal: the lines \"  hello\" and \"\\thello\" are  \nconsidered to have no common leading whitespace.  \n  \nEntirely blank lines are normalized to a newline character.";
        let rewritten = docstring(hover);
        assert!(
            rewritten.contains("line up with the left\nedge of the display, while still presenting them in the source code\nin indented form."),
            "{rewritten}"
        );
        assert!(rewritten.contains("but they\nare not equal"), "{rewritten}");
    }

    #[test]
    fn a_numpy_docstring_keeps_its_terms_and_rewrites_its_table_and_examples() {
        let doc = include_str!("isscalar.md");
        let rewritten = docstring(doc);
        assert!(rewritten.contains("**element**: `any`  \nInput argument"), "{rewritten}");
        assert!(
            rewritten.contains("use\n``isinstance(x, numbers.Number)``, as that returns"),
            "{rewritten}"
        );
        assert!(
            rewritten
                .contains("| x | ``isscalar(x)`` | ``np.ndim(x) == 0`` |\n| --- | --- | --- |\n"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains(
                "| other builtin objects, like `pathlib.Path`, `Exception`, the result of `re.compile` | ``False`` | ``True`` |"
            ),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("```````````python\n>>> from fractions import Fraction\n"),
            "{rewritten}"
        );
    }
}
