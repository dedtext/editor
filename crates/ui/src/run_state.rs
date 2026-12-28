//! The state of a run, and the glyph, color and words that say so.

use crate::icon;
use crate::theme::{self, SMALL, theme};
use egui::{Color32, FontId, Galley, Pos2, Rect, Ui};
use std::sync::Arc;

/// The state that a gutter key shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RunState {
    #[default]
    Ready,
    Running,
    Passed,
    /// Its action failed, drawn in `danger`.
    Failed,
    /// Its action was stopped before coming to anything.
    Stopped,
    /// Its action found a change still to make, such as a plan's change to a resource, drawn in `warn`.
    Changed,
}

pub(crate) fn glyph(t: &crate::Theme, state: RunState, faded: bool) -> (&'static str, Color32) {
    match state {
        RunState::Ready => (icon::PLAY, t.muted),
        RunState::Running => (icon::CIRCLE_NOTCH, t.accent),
        RunState::Stopped => (icon::STOP, t.muted),
        RunState::Passed if faded => (icon::CHECK_CIRCLE, t.subtle),
        RunState::Failed if faded => (icon::X_CIRCLE, t.subtle),
        RunState::Changed if faded => (icon::WARNING_CIRCLE, t.subtle),
        RunState::Passed => (icon::CHECK_CIRCLE, t.success),
        RunState::Failed => (icon::X_CIRCLE, t.danger),
        RunState::Changed => (icon::WARNING_CIRCLE, t.warn),
    }
}

/// Lays out a run's status of `state` leftward from `right`.
///
/// The words are in the state's color and the glyph in the color of its key, so a pass is green while its words
/// stay muted. Each part comes back with its rect and text.
pub(crate) fn status<'a>(
    ui: &Ui,
    right: &mut Pos2,
    (state, faded): (RunState, bool),
    words: impl IntoIterator<Item = (&'a str, FontId)>,
) -> Vec<(Rect, Arc<Galley>, Color32, &'a str)> {
    let t = theme(ui);
    let (color, (glyph, tone)) = match state {
        RunState::Ready => (t.muted, ("", t.muted)),
        RunState::Running => (t.accent, glyph(&t, state, faded)),
        RunState::Failed => (t.danger, glyph(&t, state, faded)),
        RunState::Changed => (t.warn, glyph(&t, state, faded)),
        _ => (t.muted, glyph(&t, state, faded)),
    };
    // The glyph is half a gap from the words, which follow each other without one.
    let icons = FontId::new(SMALL, theme::icons());
    let glyph = (!glyph.is_empty()).then_some((glyph, icons, tone, t.gap * 0.5));
    let parts = words.into_iter().map(|(text, font)| (text, font, color, 0.0)).chain(glyph);
    let mut placed = Vec::new();
    for (k, (text, font, color, gap)) in parts.enumerate() {
        if k > 0 {
            right.x -= gap;
        }
        let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
        let at = egui::Align2::RIGHT_CENTER.anchor_size(*right, galley.size());
        right.x = at.left();
        placed.push((at, galley, color, text));
    }
    placed
}
