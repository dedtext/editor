//! The tree of changed files in the sidebar, while a diff is open.

use std::path::Path;
use std::sync::Arc;

use egui::Ui;
use ui::button::{Sidebar, SidebarMenu, SidebarPick};
use ui::tree::ChangedEntry;

use super::Git;
use super::changed::{Changed, Tracking};
use super::page::{self, DIFF, Scope};
use crate::window::{Effect, Window};
use crate::workspace::{FilePath, paths};

/// A row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    /// The header of the files that git tracks, or of those that it does not.
    Section(bool),
    /// A folder, and whether the files under its row are untracked.
    Folder(FilePath, bool),
    /// A file by its place among the changed files, and whether it is under a folder's row.
    File(usize, bool),
}

impl Git {
    /// Describes the menu of the sidebar's key while a diff is open.
    pub(crate) fn sidebar_menu<'a>(
        &self,
        window: &Window,
        (hidden, key): (bool, &'a str),
    ) -> Option<SidebarMenu<'a>> {
        let tree = self.diff.tree.filter(|_| window.tabs.contains(DIFF))?;
        let switched = self.diff.switched.map(|at| at.elapsed().as_secs_f32());
        Some(SidebarMenu { tree, hidden, key, switched })
    }

    /// Whether the sidebar hides or shows after `pick` in its menu.
    pub(crate) fn pick_sidebar(&mut self, pick: SidebarPick, hidden: bool) -> bool {
        match pick {
            SidebarPick::Toggle => true,
            SidebarPick::Show(tree) => {
                self.diff.tree = Some(tree);
                hidden
            }
        }
    }

    /// Whether the sidebar shows the changed files in place of the workspace's.
    pub(crate) fn lists_changes(&self, window: &Window) -> bool {
        self.diff.tree == Some(Sidebar::Diff) && window.tabs.contains(DIFF)
    }

    /// The folder whose changed files the tree lists.
    ///
    /// It is the folder of the workspace that the diff is in, or else the top of the repository.
    fn root(&self, window: &Window) -> Option<FilePath> {
        let path = self.diff.scope.as_ref()?.path();
        let top = FilePath::from(&self.known_repo(path)?.top);
        let folders = window.folders.iter().map(FilePath::from);
        let ancestors = folders.filter(|folder| paths::under(path, folder));
        let nearest = ancestors.max_by_key(|folder| folder.len());
        // A folder of the workspace around the whole repository lists the repository.
        Some(nearest.filter(|folder| paths::under(folder, &top)).unwrap_or(top))
    }

    /// Draws the tree of changed files, and gives what its rows ask.
    pub(crate) fn tree(&mut self, ui: &mut Ui, window: &mut Window) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some(scope) = self.diff.scope.clone() else { return effects };
        let Some(root) = self.root(window) else { return effects };
        let Some(files) = self.changed(window, scope.path()) else {
            _ = ui::tree::placeholder_loading(ui, "Comparing…", window.shared.limits.refresh);
            return effects;
        };
        let words = self.diff.filter.trim().to_lowercase();
        let matches = |file: &Changed| {
            let within = paths::inside(&file.path, &root);
            within.is_some_and(|within| within.to_lowercase().contains(&words))
        };
        let rows = rows(&files, &root, matches);
        if rows.is_empty() {
            let empty = if words.is_empty() { "No changed files" } else { "No matching files" };
            _ = ui::tree::placeholder(ui, empty);
            return effects;
        }
        let t = ui::theme(ui);
        let led = page::led(&window.tabs);
        let shown = led.and_then(|at| window.tabs.panes().get(at)?.active_tab());
        let shown = match &scope {
            Scope::File(path) => Some(path.clone()),
            Scope::Folder(_) => shown.map(|tab| tab.path().clone()),
        };
        let reach = ui.available_rect_before_wrap().with_max_x(ui.max_rect().right() + t.gap);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(reach));
        child.spacing_mut().item_spacing.y = 0.0;
        let right = (t.gap * 2.0) as i8;
        let area = egui::ScrollArea::vertical()
            .id_salt("changed files")
            .auto_shrink(false)
            .content_margin(egui::Margin { right, ..egui::Margin::ZERO });
        area.show_rows(&mut child, t.row, rows.len(), |ui, range| {
            for row in &rows[range] {
                match row {
                    Row::Section(untracked) => {
                        let name = if *untracked { "Untracked" } else { "Tracked" };
                        if ui::tree::changed_section(ui, name, *untracked).clicked() {
                            self.diff.set(Scope::Folder(root.clone()));
                        }
                    }
                    Row::Folder(folder, untracked) => {
                        let within: Vec<&Changed> = files
                            .iter()
                            .filter(|file| file.untracked() == *untracked && matches(file))
                            .filter(|file| paths::parent(&file.path) == folder.as_str())
                            .collect();
                        let staged = staged(&within);
                        let look = ui::tree::Changed {
                            name: paths::inside(folder, &root).unwrap_or_default(),
                            entry: ChangedEntry::Folder,
                            nested: false,
                            counts: (0, 0),
                            staged,
                            active: scope == Scope::Folder(folder.clone()),
                        };
                        let (row, tick) = ui::tree::changed(ui, &look);
                        if tick.clicked() {
                            // A file in conflict is staged only by its own box, which marks it as resolved.
                            let plain = |file: &&Changed| file.tracking != Tracking::Conflict;
                            let some: Vec<&Changed> =
                                within.iter().copied().filter(plain).collect();
                            let some = if some.is_empty() { within } else { some };
                            self.stage_files(window, &some, staged != Some(true));
                        } else if row.clicked() {
                            self.diff.set(Scope::Folder(folder.clone()));
                        }
                    }
                    Row::File(at, nested) => {
                        let file = &files[*at];
                        let look = ui::tree::Changed {
                            name: paths::name(&file.path),
                            entry: match file.tracking {
                                Tracking::Untracked => ChangedEntry::Untracked,
                                _ => ChangedEntry::Tracked,
                            },
                            nested: *nested,
                            counts: file.counts(),
                            staged: file.staged,
                            active: shown.as_ref() == Some(&file.path),
                        };
                        let (row, tick) = ui::tree::changed(ui, &look);
                        if tick.clicked() {
                            self.stage_files(window, &[file], file.staged != Some(true));
                        } else if row.clicked() || row.double_clicked() {
                            self.view(window, (file, led), row.double_clicked(), &mut effects);
                        }
                    }
                }
            }
        });
        effects
    }

    /// Opens `file` in the pane `led` or else narrows the diff to the file.
    fn view(
        &mut self,
        window: &mut Window,
        (file, led): (&Changed, Option<usize>),
        pinned: bool,
        effects: &mut Vec<Effect>,
    ) {
        let on_disk = !file.gone && Path::new(&file.path).exists();
        match led.filter(|_| on_disk) {
            Some(pane) => {
                window.tabs.focus(pane);
                effects.push(Effect::Open { path: file.path.clone(), pinned });
            }
            None => self.diff.set(Scope::File(file.path.clone())),
        }
    }
}

/// Lists the rows of the `files` under `root` that `matches` keeps.
fn rows(
    files: &Arc<Vec<Changed>>,
    root: &FilePath,
    matches: impl Fn(&Changed) -> bool,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut section = None;
    let mut folder: Option<&str> = None;
    for (at, file) in files.iter().enumerate().filter(|(_, file)| matches(file)) {
        if section != Some(file.untracked()) {
            rows.push(Row::Section(file.untracked()));
            (section, folder) = (Some(file.untracked()), None);
        }
        let parent = paths::parent(&file.path);
        let nested = parent != root.as_str();
        if nested && folder != Some(parent) {
            rows.push(Row::Folder(parent.into(), file.untracked()));
        }
        folder = Some(parent);
        rows.push(Row::File(at, nested));
    }
    rows
}

/// Whether every change of `files` is staged, or none where only some of them are.
fn staged(files: &[&Changed]) -> Option<bool> {
    let mut plain = files.iter().filter(|file| file.tracking != Tracking::Conflict).peekable();
    let first = plain.peek().map_or(Some(false), |file| file.staged);
    if plain.all(|file| file.staged == first) { first } else { None }
}
