//! A spotlight on the parent of the focus.

use egui::Color32;

use super::{Field, Look, Marks};

/// The share of its strength that a byte outside the parent keeps.
///
/// It sets the text color near `subtle`.
const FADE: f32 = 0.35;

/// The bytes outside the parent faded, and the rows of the tree outside it receded.
pub(super) struct Spotlight<'a>(pub(super) Marks<'a>);

impl Look for Spotlight<'_> {
    fn color(&self, at: u64, color: Color32) -> Color32 {
        match self.0.parent.range.contains(&at) {
            true => color,
            false => color.gamma_multiply(FADE),
        }
    }

    fn recedes(&self, field: &Field) -> bool {
        !self.0.in_parent(field)
    }
}
