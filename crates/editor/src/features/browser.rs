//! Web pages in tabs of their own, such as a link that a terminal printed.

use std::collections::BTreeMap;
use std::sync::Mutex;

use egui::Ui;

use crate::focus::ViewId;
use crate::system::state::WebTab;
use crate::system::work;
use crate::views::web::{Page, Site};
use crate::window::{Extension, Tab, TabContent, Window, WindowId};
use crate::workspace::FilePath;

/// The start of the path of a web page's tab.
///
/// No file has a path that starts so.
const PREFIX: &str = "\0\u{1}web/";

/// The web pages that a restart or a reopen hands to each window to open.
static ARRIVING: Mutex<Vec<(WindowId, Vec<WebTab>)>> = Mutex::new(Vec::new());

/// Whether `path` is the path of a web page's tab.
pub(crate) fn owns(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// Whether `text` is the address of a page on the web.
pub(crate) fn is_address(text: &str) -> bool {
    let scheme = text.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
    matches!(scheme.as_deref(), Some("http" | "https"))
}

/// Has the window `id` open `pages` once it draws.
pub(crate) fn arrive(id: WindowId, pages: Vec<WebTab>) {
    if !pages.is_empty() {
        work::lock(&ARRIVING).push((id, pages));
    }
}

/// The web pages of a window's tabs.
#[derive(Default)]
pub(crate) struct Browser {
    /// Maps the path of each tab to the address that the tab opened at and to its page.
    pages: BTreeMap<String, (String, Page)>,
    /// The number of the next tab.
    opened: usize,
}

impl Browser {
    /// Opens `url` in a new tab in the pane at `pane`, or shows the tab that opened at `url` already.
    pub(crate) fn open(
        &mut self,
        ctx: &egui::Context,
        window: &mut Window,
        pane: usize,
        url: &str,
    ) {
        let open = self.pages.iter().find(|(_, (start, _))| start == url).map(|(path, _)| path);
        if let Some(tab) = open.and_then(|path| window.tabs.iter().find(|t| t.path() == path)) {
            window.tabs.show_view(tab.id());
            return;
        }
        self.opened += 1;
        let path = format!("{PREFIX}{}", self.opened);
        let patience = window.shared.limits.background;
        let page = Page::new(Site::browsing(ctx, url.to_string(), patience));
        self.pages.insert(path.clone(), (url.to_string(), page));
        window.tabs.push_to(pane, Tab::new(path, None, TabContent::Page));
    }

    /// Titles the tab of `path` by the title of the page, or else by the host of the address.
    pub(crate) fn title(&self, path: &str) -> String {
        let Some((_, page)) = self.pages.get(path) else { return "Web".into() };
        page.title().unwrap_or_else(|| host(&page.url()).to_string())
    }

    /// Reads the address of the page that the tab of `path` shows.
    pub(crate) fn url(&self, path: &str) -> Option<String> {
        self.pages.get(path).map(|(_, page)| page.url())
    }

    /// Lists the pages of the window's tabs, for the window to open again.
    pub(crate) fn keep(&self, window: &Window) -> Vec<WebTab> {
        let panes = window.tabs.panes().iter().enumerate();
        let tabs = panes.flat_map(|(pane, tabs)| tabs.tabs.iter().map(move |tab| (pane, tab)));
        let active = window.tabs.active();
        tabs.filter_map(|(pane, tab)| {
            let shown = active == Some(tab.id());
            Some(WebTab { url: self.url(tab.path())?, pane, shown })
        })
        .collect()
    }

    /// Draws the page of the tab of `view`.
    pub(crate) fn page(&mut self, ui: &mut Ui, window: &Window, (view, page_keys): (ViewId, bool)) {
        let path = window.tabs.path(view).map(FilePath::to_string).unwrap_or_default();
        if let Some((_, page)) = self.pages.get_mut(&path) {
            page.show(ui, page_keys);
        }
    }
}

impl Extension for Browser {
    /// Opens the pages that arrived for the window, and drops the page of each tab that has closed.
    fn reconcile(&mut self, window: &mut Window) {
        let arriving = {
            let mut arriving = work::lock(&ARRIVING);
            let at = arriving.iter().position(|(id, _)| *id == window.id);
            at.map(|at| arriving.remove(at).1)
        };
        let (ctx, mut active) = (window.ctx.clone(), window.tabs.active());
        let arrives = arriving.is_some();
        for WebTab { url, pane, shown } in arriving.into_iter().flatten() {
            let pane = if pane == 0 { 0 } else { window.tabs.other_pane(0) };
            self.open(&ctx, window, pane, &url);
            if shown {
                window.tabs.focus(pane);
                active = window.tabs.active();
            }
        }
        if let Some(active) = active.filter(|_| arrives) {
            window.tabs.show_view(active);
        }
        self.pages.retain(|path, _| window.tabs.iter().any(|tab| tab.path() == path));
    }
}

/// Cuts `url` down to its host. An address without a host stays whole.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() { url } else { host }
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn a_tab_without_a_title_is_named_by_the_host_of_its_address() {
        assert_eq!(host("https://example.com/page?q=1"), "example.com");
        assert_eq!(host("http://localhost:8080"), "localhost:8080");
        assert_eq!(host("mailto:someone"), "mailto:someone");
    }
}
