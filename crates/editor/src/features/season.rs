//! The editor's icon, which turns cute at Hallowtide.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::system::season;
use crate::window::{Extension, Window};

/// The season that the icon shows.
#[derive(Default)]
pub(crate) struct Season {
    /// Whether the icon shows Hallowtide.
    shown: Option<bool>,
    /// Whether the day that was read is in Hallowtide.
    hallowtide: bool,
    /// When the day that was read ends, in seconds since the Unix epoch.
    ends: u64,
}

impl Extension for Season {
    /// Updates the Hallowtide icon each day or as `suppress.mascot` changes, and wakes the window as the day ends.
    ///
    /// The window starts with the icon of its first day, so the first frame only notes the icon.
    fn reconcile(&mut self, window: &mut Window) {
        let now = season::now();
        if now >= self.ends {
            let (day, left) = season::day_at(now);
            self.ends = now + left;
            self.hallowtide = day.is_hallowtide();
            wake_at_end(window, self.ends, left);
        }
        let hallowtide = self.hallowtide && !window.shared.settings.store.state().suppress.mascot;
        if self.shown.is_some_and(|was| was != hallowtide) {
            season::show_icon(&window.ctx, season::icon(hallowtide));
        }
        self.shown = Some(hallowtide);
    }
}

/// Repaints ROOT once the day ends in `left` seconds at `ends`.
///
/// One thread for the app waits for the day's end, so that a window does not ask for a frame until then. The icon
/// belongs to the app, so a frame of ROOT is enough to change it.
fn wake_at_end(window: &Window, ends: u64, left: u64) {
    if WAITS_UNTIL.fetch_max(ends, Ordering::AcqRel) >= ends {
        return;
    }
    let ctx = window.ctx.clone();
    let wait = std::time::Duration::from_secs(left + 1);
    _ = std::thread::Builder::new().name("season".into()).spawn(move || {
        std::thread::sleep(wait);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    });
}

/// The end of the day that the thread of [`Season`] waits for, in seconds since the Unix epoch.
static WAITS_UNTIL: AtomicU64 = AtomicU64::new(0);
