//! An editor's rules for the keys and indent guides of whole lines.
//!
//! Offsets are chars, and a selection is the chars of its anchor and head.

use std::ops::Range;

/// The default indent size in spaces.
pub const INDENT: usize = 4;

/// The maximum width indent in spaces.
const SPACES: &str = "        ";

/// How many lines [`detect_indent`] reads to infer a file's indentation.
pub const DETECT_LINES: usize = 1000;

/// A key that changes whole lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Enter breaks the line at the selection, keeping its indent, and adds one more after the language's block character.
    Break,
    /// Tab indents the selected lines, or types an indent to the next indent column when nothing is selected.
    Indent,
    /// Shift+Tab dedents the selected lines, or the line of the caret.
    Dedent,
    /// Cmd+/ comments the lines out at their shared indent, or back in where all are commented.
    Comment,
    /// Backspace with nothing selected and only spaces before the caret removes them back to the previous indent column.
    Backspace,
}

/// A language's rules for whole lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// The line comment mark followed by a space.
    pub comment: Option<&'static str>,
    /// Whether Backspace removes a whole indent of spaces.
    pub soft_tabs: bool,
    /// Whether the language is indented by spaces or tabs.
    pub tabs: bool,
    /// The last char of a line that starts a block.
    pub block: Option<char>,
    /// The number of spaces in an indent or size of the tab width (max 8)
    pub width: usize,
}

/// The indentation of the lines of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    Tabs,
    /// The columns of spaces per indent.
    Spaces(usize),
}

impl Default for Rules {
    fn default() -> Rules {
        Rules::DEFAULT
    }
}

impl Rules {
    /// A language with no comments or special spacing.
    pub const DEFAULT: Rules =
        Rules { comment: None, soft_tabs: false, block: None, width: INDENT, tabs: false };

    /// A language with `comment` as its line comment mark.
    pub const fn commented(comment: &'static str, block: Option<char>) -> Rules {
        Rules { comment: Some(comment), soft_tabs: true, block, width: INDENT, tabs: false }
    }

    /// Returns rules for a language without a line comment.
    pub const fn uncommented(block: Option<char>) -> Rules {
        Rules { comment: None, soft_tabs: true, block, width: INDENT, tabs: false }
    }

    /// Sets an indent style on the rules.
    pub fn indented(self, indent: Option<Indent>) -> Rules {
        match indent {
            Some(Indent::Tabs) => Rules { tabs: true, ..self },
            Some(Indent::Spaces(width)) if !self.tabs => Rules { width, ..self },
            _ => self,
        }
    }

    /// Counts the columns of one indent, cut to the width of [`SPACES`].
    fn columns(self) -> usize {
        self.width.clamp(1, SPACES.len())
    }

    /// The tab or the spaces of one indent.
    fn indent(self) -> &'static str {
        if self.tabs { "\t" } else { &SPACES[..self.columns()] }
    }
}

/// Applies `key` to `text` and `selection` as one change.
///
/// It returns whether the key is its to take. It is not where Backspace is outside an indent of a language
/// indented by spaces, or Cmd+/ is in a language without comments, or where every line selected is blank.
pub fn pressed(key: Key, rules: Rules, text: &mut String, selection: &mut (usize, usize)) -> bool {
    match key {
        Key::Break => broken(text, selection, rules),
        Key::Indent if selection.0 == selection.1 => spaced(text, selection, rules),
        Key::Indent => changed(text, selection, |line| {
            (!line.is_empty()).then_some(Change { at: 0, removed: 0, put: rules.indent() })
        }),
        Key::Dedent => changed(text, selection, |line| dedent(line, rules)),
        Key::Comment => {
            return rules.comment.is_some_and(|mark| commented(text, selection, mark));
        }
        Key::Backspace => {
            let Some(spaces) = unspaced(text, *selection, rules).filter(|_| rules.soft_tabs) else {
                return false;
            };
            let caret = selection.1 - spaces;
            *text = spliced(text, caret..selection.1, "");
            *selection = (caret, caret);
        }
    }
    true
}

/// A change to one line, removing `removed` chars from char `at` and inserting `put` in their place.
struct Change {
    at: usize,
    removed: usize,
    put: &'static str,
}

/// Converts char `at` of `text` to a byte offset, or `text.len()` past the last char.
pub fn byte_at(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(byte, _)| byte)
}

/// `text` with its chars in `range` replaced by `put`.
fn spliced(text: &str, range: Range<usize>, put: &str) -> String {
    [&text[..byte_at(text, range.start)], put, &text[byte_at(text, range.end)..]].concat()
}

/// Slices the line of char `at` in `text` up to that char.
fn before(text: &str, at: usize) -> &str {
    let end = byte_at(text, at);
    &text[text[..end].rfind('\n').map_or(0, |at| at + 1)..end]
}

/// Counts the spaces that Backspace removes back to the previous indent column.
///
/// It is none where anything other than spaces precedes the caret on its line, or the caret is at the line start.
fn unspaced(text: &str, selection: (usize, usize), rules: Rules) -> Option<usize> {
    let lead = before(text, selection.1);
    (selection.0 == selection.1 && !lead.is_empty() && lead.bytes().all(|b| b == b' '))
        .then(|| (lead.len() - 1) % rules.columns() + 1)
}

/// The line without its first indent.
fn dedent(line: &str, rules: Rules) -> Option<Change> {
    let removed = match line.starts_with('\t') {
        true => 1,
        false => line.chars().take(rules.columns()).take_while(|c| *c == ' ').count(),
    };
    (removed > 0).then_some(Change { at: 0, removed, put: "" })
}

/// Replaces the selection with a line break and the indent of the broken line.
///
/// One more indent is added where the remaining line ends in the language's block character outside a comment.
fn broken(text: &mut String, selection: &mut (usize, usize), rules: Rules) {
    let (from, to) = (selection.0.min(selection.1), selection.0.max(selection.1));
    let line = before(text, from);
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let comment = rules.comment.is_some_and(|mark| line.trim_start().starts_with(mark.trim_end()));
    let opens = !comment && rules.block.is_some_and(|ch| line.trim_end().ends_with(ch));
    let put = ["\n", indent, if opens { rules.indent() } else { "" }].concat();
    *text = spliced(text, from..to, &put);
    let caret = from + put.chars().count();
    *selection = (caret, caret);
}

/// Types a tab at the caret where the language indents by tabs, and otherwise spaces to the next indent column.
fn spaced(text: &mut String, selection: &mut (usize, usize), rules: Rules) {
    let (caret, width) = (selection.1, rules.columns());
    let put = match rules.tabs {
        true => "\t",
        false => &SPACES[..width - before(text, caret).chars().count() % width],
    };
    *text = spliced(text, caret..caret, put);
    let after = caret + put.chars().count();
    *selection = (after, after);
}

/// Comments out the selected non-blank lines at their shared indent where any is uncommented, otherwise uncomments all.
fn commented(text: &mut String, selection: &mut (usize, usize), comment: &'static str) -> bool {
    let mark = comment.trim_end();
    let lead = |line: &str| line.chars().take_while(|c| c.is_whitespace()).count();
    let lines = selected(text, *selection);
    let targets: Vec<&str> = (text.split('\n').enumerate())
        .filter(|(at, line)| lines.contains(at) && !line.trim().is_empty())
        .map(|(_, line)| line)
        .collect();
    let Some(shared) = targets.iter().map(|line| lead(line)).min() else { return false };
    let commenting = targets.iter().any(|line| !line.trim_start().starts_with(mark));
    changed(text, selection, |line| {
        if line.trim().is_empty() {
            return None;
        }
        if commenting {
            return Some(Change { at: shared, removed: 0, put: comment });
        }
        let at = lead(line);
        let spaced = line.trim_start()[mark.len()..].starts_with(' ');
        Some(Change { at, removed: mark.len() + usize::from(spaced), put: "" })
    });
    true
}

/// The zero-based lines under the selection, leaving out a last line whose start is the only part reached.
fn selected(text: &str, selection: (usize, usize)) -> Range<usize> {
    let (from, to) = (selection.0.min(selection.1), selection.0.max(selection.1));
    let line = |at: usize| text.chars().take(at).filter(|c| *c == '\n').count();
    let (first, last) = (line(from), line(to));
    let whole = last > first && before(text, to).is_empty();
    first..last + usize::from(!whole)
}

/// Applies `change` to every selected line as one change to `text`.
///
/// An end at a line start stays there, so a selection of whole lines still covers them.
fn changed(
    text: &mut String,
    selection: &mut (usize, usize),
    change: impl Fn(&str) -> Option<Change>,
) {
    let lines = selected(text, *selection);
    // Each line's first char before the change and after it, and what changed of it.
    let mut starts = Vec::new();
    let mut out = Vec::new();
    let (mut before, mut after) = (0, 0);
    for (at, line) in text.split('\n').enumerate() {
        let edit = lines.contains(&at).then(|| change(line)).flatten();
        let new = match &edit {
            Some(edit) => spliced(line, edit.at..edit.at + edit.removed, edit.put),
            None => line.to_string(),
        };
        starts.push((before, after, edit));
        before += line.chars().count() + 1;
        after += new.chars().count() + 1;
        out.push(new);
    }
    let moved = |char: usize| {
        // The first line starts at 0, so one starts at or before any char.
        let line = starts.partition_point(|(before, ..)| *before <= char).saturating_sub(1);
        let (before, after, edit) = &starts[line];
        let column = char - before;
        after
            + match edit {
                Some(edit) if column > 0 && column >= edit.at => {
                    let put = edit.put.chars().count();
                    match column < edit.at + edit.removed {
                        true => edit.at + put,
                        false => column - edit.removed + put,
                    }
                }
                _ => column,
            }
    };
    *selection = (moved(selection.0), moved(selection.1));
    *text = out.join("\n");
}

/// The indent guides for every line of `text`.
pub fn indents(text: &str, width: usize) -> Vec<usize> {
    let width = width.max(1);
    let levels: Vec<Option<usize>> = (text.split('\n'))
        .map(|line| {
            let lead = line.bytes().take_while(|b| matches!(b, b' ' | b'\t'));
            let columns: usize = lead.map(|b| if b == b'\t' { width } else { 1 }).sum();
            (!line.trim().is_empty()).then_some(columns / width)
        })
        .collect();
    let mut below = vec![0; levels.len()];
    let mut next = 0;
    for (at, level) in levels.iter().enumerate().rev() {
        next = level.unwrap_or(next);
        below[at] = next;
    }
    let mut above = 0;
    (levels.iter().zip(below))
        .map(|(level, below)| match level {
            Some(level) => {
                above = *level;
                *level
            }
            None => above.min(below),
        })
        .collect()
}

/// Detects how the lines of a text are indented.
///
/// A text with more lines indented by tabs than by spaces is indented by tabs. Otherwise each line that is indented by
/// more spaces than the line with text before it votes for the step between them. The step with the most votes wins,
/// and the narrower of two with as many. A step of one column is left out.
///
/// Only the first lines are read.
pub fn detect_indent(lines: impl IntoIterator<Item = impl AsRef<str>>) -> Option<Indent> {
    let (mut votes, mut tabbed, mut spaced) = ([0usize; SPACES.len() + 1], 0, 0);
    let mut previous = 0;
    for line in lines.into_iter().take(DETECT_LINES) {
        let line = line.as_ref();
        let text = line.trim_start_matches([' ', '\t']);
        if text.trim_end().is_empty() {
            continue;
        }
        let lead = &line[..line.len() - text.len()];
        if lead.starts_with('\t') {
            tabbed += 1;
            continue;
        }
        let columns = lead.len();
        spaced += usize::from(columns > 0);
        if let Some(step) =
            columns.checked_sub(previous).filter(|step| (2..votes.len()).contains(step))
        {
            votes[step] += 1;
        }
        previous = columns;
    }
    if tabbed > spaced {
        return Some(Indent::Tabs);
    }
    let (width, count) = (votes.iter().enumerate()).rev().max_by_key(|(_, count)| **count)?;
    (*count > 0).then_some(Indent::Spaces(width))
}

/// The place of a line in a conflict that a merge marked.
///
/// A line is on a side, the branch's named first, or a marker line, opening with `<<<<<<<`, parting with `=======` or
/// closing with `>>>>>>>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
    OursMarker,
    Middle,
    TheirsMarker,
}

impl Side {
    pub fn marks(self) -> bool {
        matches!(self, Side::OursMarker | Side::Middle | Side::TheirsMarker)
    }
}

/// Each line's side in the conflicts of `text`.
pub fn sides(text: &str) -> Vec<Option<Side>> {
    let mut within = None;
    let side = |line: &str| {
        let (side, next) = match within {
            None if line.starts_with("<<<<<<<") => (Side::OursMarker, Some(Side::Ours)),
            Some(Side::Ours) if line.starts_with("=======") => (Side::Middle, Some(Side::Theirs)),
            Some(Side::Theirs) if line.starts_with(">>>>>>>") => (Side::TheirsMarker, None),
            Some(side) => (side, Some(side)),
            None => return None,
        };
        within = next;
        Some(side)
    };
    text.split('\n').map(side).collect()
}
