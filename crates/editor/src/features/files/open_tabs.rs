//! The rows of the open tabs in the sidebar.
//!
//! The Terminals section lists the terminals. The preference `view.sidebar_tabs` replaces it with a Tabs section of
//! every open tab.

use std::borrow::Cow;
use std::path::Path;

use ui::band::{Showing, TerminalMark};
use ui::tree::Entry;

use crate::features::terminal;
use crate::focus::ViewId;
use crate::window::{Extensions, Root, Tab, Window};
use crate::workspace::{FilePath, paths};

/// A row of the Tabs or Terminals section.
pub(crate) struct TabRow {
    pub(crate) view: ViewId,
    pub(crate) terminal: bool,
    title: String,
    /// The folder of a terminal's shell, or of a file while another file's tab has the same title.
    folder: String,
    /// The path in the row's note. A tab without a file has an empty path.
    path: String,
    file: Option<Entry>,
    pub(crate) glyph: Option<Cow<'static, str>>,
    mark: Option<TerminalMark>,
    showing: Showing,
    transient: bool,
    dirty: bool,
    removed: bool,
}

impl TabRow {
    /// Whether the tab shows a file or a folder on disk.
    pub(crate) fn on_disk(&self) -> bool {
        self.terminal || !self.path.is_empty()
    }

    pub(crate) fn tab(&self) -> ui::band::Tab<'_> {
        ui::band::Tab {
            label: &self.title,
            folder: &self.folder,
            path: &self.path,
            file: self.file,
            glyph: self.glyph.as_deref(),
            mark: self.mark,
            showing: self.showing,
            terminal: self.terminal,
            transient: self.transient,
            dirty: self.dirty,
            removed: self.removed,
            ..Default::default()
        }
    }
}

/// The action that a press on a row of the Tabs or Terminals section requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabAction {
    Show(ViewId),
    /// Keeps a transient tab open once another file opens.
    Pin(ViewId),
    /// Types a new name for the terminal in its row.
    Rename(ViewId),
    Reveal(ViewId),
    Restart(ViewId),
    CopyPath(ViewId),
    Close(ViewId),
}

impl Extensions {
    /// Lists the rows of the open tabs whose titles or folders match `filter`.
    ///
    /// Only the terminals have rows unless the preference shows every tab.
    pub(crate) fn tab_rows(
        &self,
        window: &Window,
        home: Option<&Path>,
        filter: &str,
    ) -> Vec<TabRow> {
        let every = window.shared.settings.sidebar_tabs();
        let tabs: Vec<&Tab> =
            (window.tabs.iter()).filter(|tab| every || terminal::owns(tab.path())).collect();
        let titles: Vec<String> = (tabs.iter())
            .map(|tab| match terminal::owns(tab.path()) {
                true => self.terminals.row_title(tab.path()),
                false => self.tab_title(window, tab),
            })
            .collect();
        let shares_title = |at: usize| {
            let mut others = tabs.iter().zip(&titles);
            others.any(|(tab, title)| *title == titles[at] && tab.path() != tabs[at].path())
        };
        let folders: Vec<String> = (tabs.iter().enumerate())
            .map(|(at, tab)| match terminal::owns(tab.path()) {
                true => self.terminals.row_folder(tab.path()),
                false if tab.on_disk() && shares_title(at) => {
                    let folder = tab.path().as_path().parent();
                    folder.map(terminal::folder_name).unwrap_or_default()
                }
                false => String::new(),
            })
            .collect();
        let filter = filter.trim().to_lowercase();
        (tabs.into_iter().zip(titles).zip(folders))
            .filter(|((_, title), folder)| {
                let matches = |text: &str| text.to_lowercase().contains(&filter);
                filter.is_empty() || matches(title) || matches(folder)
            })
            .map(|((tab, title), folder)| {
                let (glyph, mark) = self.tab_glyph(window, tab);
                let path = match tab.on_disk() {
                    true => paths::display_path(tab.path().as_path(), home),
                    false => String::new(),
                };
                TabRow {
                    view: tab.id(),
                    terminal: terminal::owns(tab.path()),
                    title,
                    folder,
                    path,
                    file: window.tab_entry(tab),
                    glyph,
                    mark,
                    showing: self.terminals.showing(window, (tab.id(), tab.path())),
                    transient: tab.transient,
                    dirty: window.tabs.tab_dirty(tab),
                    removed: tab.gone,
                }
            })
            .collect()
    }
}

impl Root {
    /// Does what a press on a row of the Tabs or Terminals section asks.
    pub(crate) fn act_on_tab(&mut self, ctx: &egui::Context, action: TabAction) {
        match action {
            TabAction::Show(view) => {
                self.window.tabs.show_view(view);
                self.window.tabs.raise(view);
                self.window.focus.move_to(Some(view));
            }
            TabAction::Pin(view) => {
                if let Some(tab) = self.window.tabs.tab_mut(view) {
                    tab.transient = false;
                }
            }
            TabAction::Restart(view) => self.ask_restart_terminal(view),
            TabAction::Rename(view) => {
                let title = self
                    .extensions
                    .terminals
                    .title(self.window.tabs.path(view).map_or("", FilePath::as_str));
                (self.sidebar_hidden, self.extensions.tree.layout.terminals_folded) =
                    (false, false);
                self.extensions.tree.terminal_naming = Some((view, title));
            }
            TabAction::Reveal(view) => {
                let Some(path) = self.path_on_disk(view) else { return };
                (self.window.shared.platform.reveal)(&[path.as_path().to_path_buf()]);
            }
            TabAction::Close(view) => self.ask_close_tab(view),
            TabAction::CopyPath(view) => {
                let Some(path) = self.path_on_disk(view) else { return };
                let text = paths::native(path.as_path());
                let label = format!("`{text}`");
                let content = crate::system::clipboard::Content::Text(text);
                self.window.shared.copy(ctx, content, label);
            }
        }
    }

    /// Resolves `view` to its file or to the folder that its shell is in.
    fn path_on_disk(&self, view: ViewId) -> Option<FilePath> {
        let path = self.window.tabs.path(view)?;
        match self.extensions.terminals.folder_of(path) {
            Some(folder) => Some(FilePath::from(folder)),
            None => Some(path.clone()),
        }
    }
}
