//! Opening, publishing and reporting on the files of the editor's settings.

use std::path::Path;

use crate::document::Doc;
use crate::document::doc::Position;
use crate::system::jsonc;
use crate::system::preferences::Problem;
use crate::system::storage;
use crate::system::work;
use crate::views::preview;
use crate::window::{Root, Tab, Window, WindowId};
use crate::workspace::FilePath;

/// The window that last published the tables of the process.
static PUBLISHER: std::sync::Mutex<Option<WindowId>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) fn publisher() -> Option<WindowId> {
    *work::lock(&PUBLISHER)
}

/// A file of the editor's settings to open.
pub(crate) struct SettingsFile {
    /// Its path in the settings, such as `themes/nord.json`.
    file: String,
    in_other_pane: bool,
    /// The unsaved text of a new file.
    text: Option<String>,
}

impl SettingsFile {
    pub(crate) fn new(file: &str) -> SettingsFile {
        SettingsFile { file: file.into(), in_other_pane: false, text: None }
    }

    /// Opens the file in the other pane.
    pub(crate) fn in_other_pane(file: &str) -> SettingsFile {
        SettingsFile { in_other_pane: true, ..SettingsFile::new(file) }
    }

    pub(crate) fn starting_as(file: &str, value: &serde_json::Value) -> SettingsFile {
        let text = jsonc::pretty(value, "") + "\n";
        SettingsFile { text: Some(text), ..SettingsFile::in_other_pane(file) }
    }
}

impl Window {
    /// Publishes the settings that changed, and the window's own again where it takes the keys with other drafts.
    pub(super) fn publish_settings(&mut self) {
        let mut publisher = work::lock(&PUBLISHER);
        let newly_focused = self.ctx.input(|i| i.focused) && *publisher != Some(self.id);
        let settings = &self.shared.settings;
        if settings.stale() || (newly_focused && !settings.published_here()) {
            *publisher = Some(self.id);
            drop(publisher);
            self.publish_tables();
        } else if newly_focused {
            *publisher = Some(self.id);
        }
        if self.shared.settings.kinds_styled.changed(crate::filetype::overlay::revision()) {
            self.tabs.docs_mut().for_each(Doc::restyle);
        }
    }

    /// Hands each table this window's settings and toasts the problems that are new.
    fn publish_tables(&mut self) {
        let (problems, _) = self.shared.settings.publish(&self.ctx);
        for Problem { file, at: (line, column), why } in problems {
            let path = FilePath::from(storage::settings().join(&file));
            if self.tabs.doc(&path).is_none() {
                let label = format!("Open `{file}`");
                let action = ui::Action { label, id: format!("{OPEN}{line}:{column}:{path}") };
                let message = format!("Could not read `{file}`\n{why}");
                self.shared.toasts.push_failure(message, vec![action]);
            }
        }
    }
}

impl Root {
    pub(crate) fn open_settings_file(&mut self, ctx: &egui::Context, file: SettingsFile) {
        let SettingsFile { file, in_other_pane, text } = file;
        let path = storage::settings().join(file);
        let (on_disk, path) = (path.is_file(), FilePath::from(path));
        if in_other_pane {
            self.window.focus_other_pane();
        }
        if !on_disk && !self.window.tabs.contains(&path) {
            let doc = match text {
                Some(text) => Doc::with_text(Path::new(""), &path, &text),
                None => Ok(Doc::new(path.clone(), ropey::Rope::from("{}\n"), None)),
            };
            if let Ok(doc) = doc {
                let view = preview::opening(doc.kind(), &path);
                let content = self.window.tabs.add_doc(doc);
                self.window.tabs.place(Tab::new(path.clone(), view, content));
            }
        }
        self.open(ctx, &path, true);
    }
}

/// The start of the id of a toast's link that opens a file.
const OPEN: &str = "open:";

/// Parses the path and the position from the id of a toast's link.
pub(super) fn linked_problem(id: &str) -> Option<(FilePath, std::ops::Range<Position>)> {
    let mut parts = id.strip_prefix(OPEN)?.splitn(3, ':');
    let at = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    Some((FilePath::from(parts.next()?), at..at))
}
