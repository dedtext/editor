//! How a run went, and the glyph, color and words that say so.

use crate::icon;
use crate::theme::{self, SMALL, theme};
use egui::{Color32, FontId, Galley, Pos2, Rect, Ui};
use std::sync::Arc;

/// The state that a gutter key shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Outcome {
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

pub(crate) fn outcome_face(
    t: &crate::Theme,
    outcome: Outcome,
    faded: bool,
) -> (&'static str, Color32) {
    match outcome {
        Outcome::Ready => (icon::PLAY, t.muted),
        Outcome::Running => (icon::CIRCLE_NOTCH, t.accent),
        Outcome::Stopped => (icon::STOP, t.muted),
        Outcome::Passed if faded => (icon::CHECK_CIRCLE, t.subtle),
        Outcome::Failed if faded => (icon::X_CIRCLE, t.subtle),
        Outcome::Changed if faded => (icon::WARNING_CIRCLE, t.subtle),
        Outcome::Passed => (icon::CHECK_CIRCLE, t.success),
        Outcome::Failed => (icon::X_CIRCLE, t.danger),
        Outcome::Changed => (icon::WARNING_CIRCLE, t.warn),
    }
}

/// Lays out a run's status of `outcome` leftward from `right`.
///
/// The words are in the outcome's color and the glyph in the color of its key, so a pass is green while its words
/// stay muted. Each part comes back with its rect and text.
pub(crate) fn status<'a>(
    ui: &Ui,
    right: &mut Pos2,
    (outcome, faded): (Outcome, bool),
    words: impl IntoIterator<Item = (&'a str, FontId)>,
) -> Vec<(Rect, Arc<Galley>, Color32, &'a str)> {
    let t = theme(ui);
    let (color, (glyph, tone)) = match outcome {
        Outcome::Ready => (t.muted, ("", t.muted)),
        Outcome::Running => (t.accent, outcome_face(&t, outcome, faded)),
        Outcome::Failed => (t.danger, outcome_face(&t, outcome, faded)),
        Outcome::Changed => (t.warn, outcome_face(&t, outcome, faded)),
        _ => (t.muted, outcome_face(&t, outcome, faded)),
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
