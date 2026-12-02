//! A small, opinionated egui vocabulary for the editor.
//!
//! Every item is a free function over `&mut egui::Ui` and the value it edits.
//! Nothing here owns application state or knows what the editor does with it.
//!
//! Colors and sizes come from a [`Theme`], a dark and a light one, read back
//! with [`theme`] for the mode being drawn. An atom takes no style arguments,
//! so two callers cannot draw the same thing differently.

pub mod band;
pub mod button;
mod card;
mod change_mark;
pub mod code;
mod codemap;
mod copyable;
mod decorations;
pub mod diff;
pub mod drag;
mod face;
pub mod find;
mod frame_mark;
mod glyph;
mod heading;
pub mod hex;
pub mod icon;
mod image;
pub mod input;
mod layout;
mod link;
mod markup;
mod media;
pub mod menu;
pub mod modal;
pub mod multifile;
mod outcome;
mod output;
pub mod overlay;
pub mod page_find;
pub mod paper;
mod pill;
mod popover;
mod rendered;
pub mod shortcut;
pub mod sketch;
pub mod skip;
pub mod source_map;
mod specimen;
mod spinner;
pub mod split;
mod squiggle;
pub mod status;
pub mod table;
pub mod terminal;
mod text;
mod theme;
mod toast;
pub mod tree;
pub mod welcome;
mod window_corner;
mod window_memory;

#[cfg(test)]
mod fixtures;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use copyable::Offer;
pub use decorations::{Decorations, Structure, Typehints, decorations, install_decorations};
pub use face::{inset, matches};
pub use image::{Edits, Layer, Orientation, Raster, Scale, image, page as image_page, pinch};
pub use layout::{inset_column, scrolled};
pub use media::{Media, media_card};
pub use outcome::Outcome;
pub use output::{
    Colors, Drawer, DrawerEvents, drawer, failure, output, output_close, output_selection,
    output_tail, output_text, stale_run,
};
pub use rendered::{equation, rendered, unset};
pub use specimen::{Specimen, specimen};
pub use spinner::{loading, spinner};
pub use split::pane_line;
pub use text::{danger, hint};
pub use theme::{
    CARET_BLINK_FOR, COLORS, Diagram, Hue, Mode, Palette, Share, Theme, ThemeFile,
    hex as parse_hex, hex_text, inherited, install, install_serif, install_themes, key_cursor,
    resolve as resolve_themes, theme, tint, token_color,
};
pub use toast::{Action, ToastKey, Toasts};
pub use window_corner::set_window_radius;
pub use window_memory::forget_window;

use copyable::copyable;
use face::filter;
use link::{link, muted_link};
use popover::disabled;
pub use popover::note;
use text::{mono, title};

/// Salts `source` with the window that `ctx` draws now.
///
/// The windows of one process share a context, so state under a fixed id needs a salt for each window. The salt is read
/// from egui memory, so a call may not come while egui memory is borrowed.
pub fn window_id(ctx: &egui::Context, source: impl std::hash::Hash + std::fmt::Debug) -> egui::Id {
    window_id_of(ctx, ctx.viewport_id(), source)
}

/// Salts `source` with the window that draws in `viewport`.
pub fn window_id_of(
    ctx: &egui::Context,
    viewport: egui::ViewportId,
    source: impl std::hash::Hash + std::fmt::Debug,
) -> egui::Id {
    let salt = ctx.data(|d| d.get_temp::<u64>(salt_id(viewport)));
    let id = egui::Id::unique(source);
    salt.map_or_else(|| id.with(viewport), |salt| id.with(("window", salt)))
}

/// Names the window that draws in the current viewport by `salt`.
///
/// The state under [`window_id`] then moves with the window where the window moves to another viewport.
pub fn set_window_salt(ctx: &egui::Context, salt: u64) {
    let id = salt_id(ctx.viewport_id());
    ctx.data_mut(|d| d.insert_temp(id, salt));
}

fn salt_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique("window salt").with(viewport)
}
