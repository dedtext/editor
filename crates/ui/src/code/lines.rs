//! Whole-line editing keys, which [`lex::lines`] applies.

use egui::{Event, Key, KeyboardShortcut, Modifiers, Ui};
use lex::lines::{Key as Line, Rules, pressed};
use ropey::Rope;

use super::{Edits, put};

/// Applies `key` to the lines of `selection` as one splice of them, giving whether it is the key's to take.
fn press(
    key: Line,
    rules: Rules,
    (text, edits): (&mut Rope, &mut Edits),
    selection: &mut (usize, usize),
) -> bool {
    let (low, high) = (selection.0.min(selection.1), selection.0.max(selection.1));
    let (first, last) = (text.char_to_line(low), text.char_to_line(high));
    let start = text.line_to_char(first);
    let end = text.line_to_char(last + 1) - usize::from(last + 1 < text.len_lines());
    let before = String::from(text.slice(start..end));
    let (mut lines, mut local) = (before.clone(), (selection.0 - start, selection.1 - start));
    if !pressed(key, rules, &mut lines, &mut local) {
        return false;
    }
    if lines != before {
        put((text, edits), start..end, &lines);
    }
    *selection = (start + local.0, start + local.1);
    true
}

/// Applies each line key as one change while the editor has focus.
///
/// `selection` contains the chars of its anchor and head. Cmd+/ is Ctrl+/ off a Mac.
pub(super) fn keys(
    ui: &Ui,
    rules: Rules,
    (text, edits): (&mut Rope, &mut Edits),
    selection: &mut (usize, usize),
) {
    // The most specific first, since a key matches whatever shift is also down.
    let presses = ui.input_mut(|i| {
        let dedents = i.count_and_consume_key(Modifiers::SHIFT, Key::Tab);
        let indents = i.count_and_consume_key(Modifiers::NONE, Key::Tab);
        let comment = KeyboardShortcut::new(Modifiers::COMMAND, Key::Slash);
        let comments = usize::from(crate::shortcut::consume(i, &comment));
        let breaks = i.count_and_consume_key(Modifiers::NONE, Key::Enter);
        [(Line::Break, breaks), (Line::Indent, indents), (Line::Dedent, dedents)]
            .into_iter()
            .chain([(Line::Comment, comments)])
    });
    // Each press taken while the caret is in an indent, the rest left to the editor, as they would delete something else.
    let backspace = |event: &Event| match event {
        Event::Key { key: Key::Backspace, pressed: true, modifiers, .. } => modifiers.is_none(),
        _ => false,
    };
    while let Some(at) = ui.input(|i| i.events.iter().position(backspace))
        && press(Line::Backspace, rules, (text, edits), selection)
    {
        ui.input_mut(|i| i.events.remove(at));
    }
    for (key, count) in presses {
        for _ in 0..count {
            press(key, rules, (text, edits), selection);
        }
    }
}
