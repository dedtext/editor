//! The window that fits itself to the file that it opens alone, such as an image, a video or a sound.
//!
//! Opening such a file alone marks the window as [`Shared::fitting`]. The file's view fits the window on the first
//! draw, because only then does the view know the room around the page.

use egui::{Ui, Vec2};

use super::{Command, Shared, Tab, WINDOW};
use crate::filetype::Kind;

/// The smallest window that a picture fits the window to, in points.
pub(crate) const MIN_WINDOW: Vec2 = Vec2::new(480.0, 320.0);

/// The room that a view needs in its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fit {
    /// A picture of a size in points.
    ///
    /// The picture keeps its shape and is never scaled up.
    Picture(Vec2),
    /// A page of a fixed size in points, such as the controls of a sound.
    #[cfg_attr(
        not(feature = "webview"),
        allow(dead_code, reason = "only the webview's player of sound fits its page")
    )]
    Page(Vec2),
}

impl Fit {
    /// Sizes a window of `window` points around a page of `page` points to this room.
    ///
    /// A window is at least as wide as [`MIN_WINDOW`], so that its tab band fits.
    pub(crate) fn window(self, window: Vec2, page: Vec2) -> Option<Vec2> {
        match self {
            Fit::Picture(size) => fitted_window(window, page, size),
            Fit::Page(size) => {
                let chrome = (window - page).max(Vec2::ZERO);
                let fitted = (chrome + size).min(Vec2::from(WINDOW)).round();
                Some(Vec2::new(fitted.x.max(MIN_WINDOW.x), fitted.y))
            }
        }
    }
}

/// Whether the window of `tab` fits itself to the tab's file.
pub(crate) fn fits(tab: &Tab) -> bool {
    let path = tab.path().as_str();
    crate::media::is_image(path)
        || tab.preview.is_some_and(|p| p.command == Command::ShowImage)
        || matches!(Kind::detect(path, ""), Some(Kind::Video | Kind::Audio))
}

/// Fits a window around a page that shows a picture of `size` points.
///
/// The picture keeps its shape and is never scaled up, and the window is at most [`WINDOW`] on either side and at
/// least [`MIN_WINDOW`]. A picture of no size fits no window.
pub fn fitted_window(window: Vec2, page: Vec2, size: Vec2) -> Option<Vec2> {
    if size.x <= 0.0 || size.y <= 0.0 {
        return None;
    }
    let chrome = (window - page).max(Vec2::ZERO);
    let room = (Vec2::from(WINDOW) - chrome).max(Vec2::splat(1.0));
    let scale = (room.x / size.x).min(room.y / size.y).min(1.0);
    Some((chrome + size * scale).max(MIN_WINDOW).round())
}

/// Fits the window to the view of `path` on a page of `page` points.
///
/// Only the first draw after the window is marked as fitting `path` fits it. A view without `room` leaves it alone.
pub(crate) fn fit(shared: &mut Shared, ui: &Ui, path: &str, page: Vec2, room: Option<Fit>) {
    if shared.fitting.take_if(|p| p == path).is_none() {
        return;
    }
    let (maximized, fullscreen) = ui.input(|i| (i.viewport().maximized, i.viewport().fullscreen));
    if maximized == Some(true) || fullscreen == Some(true) {
        return;
    }
    let window = ui.ctx().viewport_rect().size();
    if let Some(fitted) = room.and_then(|room| room.window(window, page)) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(fitted));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_fits_a_small_picture_at_its_size_around_the_tab_bar_and_status_line() {
        let (window, page) = (Vec2::new(1280.0, 840.0), Vec2::new(1268.0, 780.0));
        let fitted = fitted_window(window, page, Vec2::new(600.0, 400.0));
        assert_eq!(fitted, Some(Vec2::new(612.0, 460.0)));
    }

    #[test]
    fn a_window_fits_a_large_picture_in_its_default_size_keeping_its_shape() {
        let (window, page) = (Vec2::new(1280.0, 840.0), Vec2::new(1280.0, 800.0));
        assert_eq!(
            fitted_window(window, page, Vec2::new(4000.0, 1000.0)),
            Some(Vec2::new(1280.0, 360.0))
        );
        assert_eq!(
            fitted_window(window, page, Vec2::new(1000.0, 4000.0)),
            Some(Vec2::new(480.0, 840.0))
        );
    }

    #[test]
    fn a_window_is_never_fitted_smaller_than_its_tab_and_status_line_need() {
        let (window, page) = (Vec2::new(1280.0, 840.0), Vec2::new(1280.0, 800.0));
        assert_eq!(fitted_window(window, page, Vec2::new(16.0, 16.0)), Some(MIN_WINDOW));
    }

    #[test]
    fn a_page_of_a_fixed_size_fits_the_window_around_it_at_least_as_wide_as_the_tab_band() {
        let (window, page) = (Vec2::new(1280.0, 840.0), Vec2::new(1268.0, 780.0));
        let room = |x, y| Fit::Page(Vec2::new(x, y)).window(window, page);
        assert_eq!(room(600.0, 176.0), Some(Vec2::new(612.0, 236.0)));
        assert_eq!(room(200.0, 100.0), Some(Vec2::new(MIN_WINDOW.x, 160.0)));
    }

    #[test]
    fn a_picture_of_no_size_fits_no_window() {
        let (window, page) = (Vec2::new(1280.0, 840.0), Vec2::new(1280.0, 800.0));
        assert_eq!(fitted_window(window, page, Vec2::ZERO), None);
    }
}
