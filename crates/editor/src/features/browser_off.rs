//! The web pages of a build without the webview.

use egui::Ui;

use crate::focus::ViewId;
use crate::system::state::WebTab;
use crate::window::{Extension, Window, WindowId};

/// No tab is a web page.
pub(crate) fn owns(_: &str) -> bool {
    false
}

/// No address moves to a tab of this window.
pub(crate) fn is_address(_: &str) -> bool {
    false
}

/// Drops the pages of a build that had the webview.
pub(crate) fn arrive(_: WindowId, _: Vec<WebTab>) {}

#[derive(Default)]
pub(crate) struct Browser;

impl Browser {
    /// Opens `url` in the system's browser.
    pub(crate) fn open(&mut self, ctx: &egui::Context, _: &mut Window, _: usize, url: &str) {
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }

    pub(crate) fn title(&self, _: &str) -> String {
        String::new()
    }

    pub(crate) fn url(&self, _: &str) -> Option<String> {
        None
    }

    pub(crate) fn keep(&self, _: &Window) -> Vec<WebTab> {
        Vec::new()
    }

    pub(crate) fn page(&mut self, _: &mut Ui, _: &Window, _: (ViewId, bool)) {}
}

impl Extension for Browser {}
