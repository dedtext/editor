//! The window's folders.

use std::path::{Path, PathBuf};

use crate::document::Doc;
use crate::focus::ViewId;
use crate::system::instance::Sent;
use crate::system::work;
use crate::window::directory::{self, Arrival};
use crate::window::{
    Choices, Confirmation, Extensions, Panel, Purpose, Root, Scope, Subject, Window, suggested_name,
};
use crate::workspace::FilePath;
use crate::workspace::folders::{
    CloseFolder, Section, innermost, label, name, project_folder, run_folder, sections,
};
use crate::workspace::paths;

impl Window {
    /// Picks the workspace's first folder.
    #[cfg(test)]
    pub(crate) fn root(&self) -> &Path {
        self.folders.first().map_or(Path::new(""), PathBuf::as_path)
    }

    /// Joins `path` to the first folder of the workspace.
    #[cfg(test)]
    pub(crate) fn at(&self, path: &str) -> FilePath {
        FilePath::from(self.root().join(path))
    }

    /// The folders that the tree shows, in the order that they were opened.
    pub(crate) fn sections(&self) -> Vec<Section> {
        sections(&self.folders)
    }

    /// Locates which workspace folder contains `path`.
    pub(crate) fn section_of(&self, path: &str) -> Option<&Path> {
        innermost(&self.folders, path)
    }

    /// The server that serves the file `path`, or the one that would start.
    ///
    /// It is none where the file's kind has no server or none was picked.
    pub(crate) fn server_id(&self, path: &str) -> Option<crate::workspace::folders::ServerId> {
        let project = self.tabs.doc(path).and_then(Doc::project);
        let served = (path, self.tabs.kind(path), project);
        self.shared.settings.serving(&self.folders, served).map(|(_, id)| id)
    }

    /// The kind and the folder of the file `path`.
    pub(crate) fn scope(&self, path: &str) -> Scope {
        let project = self.tabs.doc(path).and_then(Doc::project);
        Scope::new(self.tabs.kind(path), project_folder(&self.folders, path, project))
    }

    /// Resolves the context of the file `path`.
    pub(crate) fn context(&self, path: &str) -> Option<crate::window::InContext<'_>> {
        self.shared.settings.context(&self.scope(path), path)
    }

    /// The folder that the tools of the file `path` run in.
    pub(crate) fn folder_of(&self, path: &str) -> PathBuf {
        run_folder(&self.folders, path, self.tabs.doc(path).and_then(Doc::project))
    }

    /// Strips the folder of the workspace from `path`.
    pub(crate) fn relative<'p>(&self, path: &'p str) -> &'p str {
        paths::relative(path, &self.folders)
    }

    /// Prefixes the path of `path` within its workspace folder with that folder's name, and keeps `path` whole outside them all.
    pub(crate) fn with_folder(&self, path: &str) -> String {
        let Some(folder) = self.section_of(path) else { return path.to_string() };
        paths::within(&name(folder), self.relative(path))
    }

    /// Returns how `path` reads in a message or a list.
    pub(crate) fn label(&self, path: &str) -> String {
        label(&self.folders, path)
    }

    /// Warns that the command line opened `path` without its trailing `marks`.
    ///
    /// The path as typed is plain rather than code where a backtick is among its marks, which would end a span of code.
    pub(crate) fn warn_trimmed(&mut self, path: &Path, marks: &str) {
        if marks.is_empty() {
            return;
        }
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let typed = match marks.contains('`') {
            true => format!("{name}{marks}"),
            false => format!("`{name}{marks}`"),
        };
        let message = format!("Opened `{name}` instead of {typed}");
        self.shared.toasts.push_warning(message, Vec::new());
    }

    /// Asks which folder to close.
    pub(crate) fn ask_close_folder(&mut self, on: &str) {
        let preselected = self.section_of(on).map(FilePath::from);
        let sections = self.sections();
        let twin = |s: &Section| sections.iter().filter(|o| o.name == s.name).count() > 1;
        let mut subjects: Vec<Subject> = (sections.iter())
            .map(|section| {
                let name = if twin(section) { &section.path } else { &section.name };
                let checked = preselected.as_deref() == Some(section.path.as_str());
                Subject { checked, ..Subject::new(&section.path, name) }
            })
            .collect();
        if let Some(first) = subjects.first_mut().filter(|_| preselected.is_none()) {
            first.checked = true;
        }
        let choices = Choices::Pick("Close Folder".into());
        let confirmation = Confirmation::new(CloseFolder, "Close Folder", "", choices);
        self.modal.confirm(confirmation.about(subjects));
    }
}

impl Root {
    /// Saves the untitled tab of `from` where the platform's save panel says.
    ///
    /// The panel starts in the home folder on the name that the tab's first line suggests. A file that another tab
    /// has open is refused once the panel answers.
    pub(crate) fn ask_save(&mut self, ctx: &egui::Context, from: ViewId) {
        let Window { tabs, shared, .. } = &mut self.window;
        let name = tabs.doc_in(from).map(suggested_name).unwrap_or_default();
        let start = std::env::home_dir().unwrap_or_default();
        let answer = (shared.platform.pick_save)(ctx, &start, &name);
        shared.panel = Some(Panel { purpose: Purpose::Save(from), answer });
    }

    /// Carries out the purpose of a panel that has answered.
    pub(crate) fn picked(&mut self, ctx: &egui::Context) {
        let Some((purpose, path)) = self.window.shared.take_picked() else { return };
        match purpose {
            Purpose::Open => self.open_sent(ctx, &path),
            Purpose::Save(from) => self.save_picked(from, path),
            Purpose::Context(scope) => {
                self.window.shared.settings.choose_context(&scope, Some(&path));
            }
        }
    }

    /// Saves the untitled tab of `from` at `file`.
    ///
    /// The tab may have closed or been saved elsewhere while the panel was open.
    fn save_picked(&mut self, from: ViewId, file: PathBuf) {
        let Window { tabs, shared, .. } = &mut self.window;
        if tabs.path(from).is_none_or(|path| paths::untitled(path).is_none()) {
            return;
        }
        let path = FilePath::from(file);
        if tabs.contains(&path) {
            let why = format!("Could not save\n`{}` is open in another tab", paths::name(&path));
            return shared.toasts.push(Err(why));
        }
        self.files().1.save_as(from, &path);
    }

    /// Adds a folder or opens a file picked in the platform's open panel.
    ///
    /// The panel starts in the parent of the first folder of the workspace, or in the home folder where there is none.
    pub(crate) fn ask_open(&mut self, ctx: &egui::Context) {
        let first = self.window.folders.first().and_then(|f| f.parent()).map(Path::to_path_buf);
        let start = first.or_else(std::env::home_dir).unwrap_or_default();
        self.window.shared.ask_path(ctx, Purpose::Open, &start);
    }

    /// Opens the folders, files and tabs that runs of `ded` and other windows sent since the last frame.
    ///
    /// It also advances the tabs moving between windows, and releases each `ded --wait` whose tab has closed.
    pub(crate) fn sent(&mut self, ctx: &egui::Context) {
        let id = self.window.id;
        let number = crate::system::desktop::window_number(ctx);
        directory::update(id, &self.window.folders, number, work::Waker::new(ctx));
        // A window for `ded --wait` lists no files, so that no other run of `ded` goes to it.
        if !self.window.waiting && self.directory_tabs.changed(self.window.tabs.revision()) {
            let files = self.window.tabs.iter().map(|tab| PathBuf::from(&tab.path)).collect();
            directory::show_files(id, files);
            let mut projects: Vec<PathBuf> = self
                .window
                .tabs
                .docs()
                .filter_map(|doc| doc.project().map(Path::to_path_buf))
                .collect();
            projects.sort();
            projects.dedup();
            directory::serve_projects(id, projects);
        }
        for arrival in directory::take(id) {
            match arrival {
                Arrival::Open(sent) => {
                    self.open_sent(ctx, &sent.path);
                    self.window.warn_trimmed(&sent.path, &sent.marks);
                }
                Arrival::Tab(handoff, reply) => self.receive_tab(ctx, handoff, reply),
            }
        }
        self.poll_incoming_tabs(ctx);
        self.send_dropped_tab(ctx);
        self.poll_outgoing_tabs(ctx);
        directory::release(id, |path| self.window.tabs.contains(path));
        if self.window.waiting {
            let shown = self.window.tabs.iter().next().is_some();
            if shown {
                self.wait_shown = true;
            } else if self.wait_shown && !self.closes {
                self.close_window(ctx);
            }
        }
    }

    /// Opens the folder `path` in the tree as Open File/Folder… does, or else the file `path` in a pinned tab.
    ///
    /// A file of the settings that is not on disk opens as a new settings file.
    pub(crate) fn open_sent(&mut self, ctx: &egui::Context, path: &Path) {
        if path.is_dir() {
            return self.add_folder(ctx, path);
        }
        let settings = crate::system::storage::settings();
        if let Some(file) = path.strip_prefix(&settings).ok().filter(|_| !path.exists()) {
            let file = crate::window::SettingsFile::new(&FilePath::from(file));
            return self.open_settings_file(ctx, file);
        }
        let file = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.open(ctx, &FilePath::from(file), true);
    }

    /// Adds `folder` to the workspace unless a folder of the workspace contains `folder`.
    ///
    /// The tree then reveals the folder.
    ///
    /// A folder that another window has open goes to that window instead.
    pub(crate) fn add_folder(&mut self, ctx: &egui::Context, folder: &Path) {
        let toasts = &mut self.window.shared.toasts;
        let folder = match dunce::canonicalize(folder) {
            Ok(folder) if folder.is_dir() => folder,
            Ok(_) => {
                return toasts.push(Err(format!("`{}` is not a folder", FilePath::from(folder))));
            }
            Err(why) => {
                return toasts
                    .push(Err(format!("Could not open `{}`\n{why}", FilePath::from(folder))));
            }
        };
        let path = FilePath::from(&folder);
        let section = match self.window.section_of(&path) {
            Some(section) => FilePath::from(section),
            None => {
                let sent = Sent { path: folder.clone(), marks: String::new() };
                let other = directory::having(&folder, self.window.id);
                if other.is_some_and(|other| directory::post(other, Arrival::Open(sent))) {
                    return;
                }
                self.join(ctx, folder);
                path.clone()
            }
        };
        self.sidebar_hidden = false;
        self.extensions.tree.reveal(path, &section);
        ctx.request_repaint();
    }

    /// Adds the canonical `folder`.
    pub(crate) fn join(&mut self, ctx: &egui::Context, folder: PathBuf) {
        let Extensions { tree, backups, .. } = &mut self.extensions;
        // The walk of an empty folder may find nothing new, and then does not update what is watched.
        work::lock(&tree.watched).insert(FilePath::from(&folder).to_string());
        tree.watcher.watch(&folder);
        tree.track(&folder);
        backups.restore(ctx, &folder);
        self.window.folders.push(folder);
        (tree.roots, tree.stirred) = (None, true);
    }

    /// Closes the folder `on` where a header names it, or else asks which folder to close.
    pub(crate) fn close_folder_of(&mut self, ctx: &egui::Context, on: &str) {
        match crate::workspace::folders::position(&self.window.folders, on).is_some() {
            true => self.close_folder(ctx, on),
            false => self.window.ask_close_folder(on),
        }
    }

    /// Removes the folder `path` from the workspace but not from disk.
    ///
    /// - The folder is no longer watched, walked or listened on, and its servers stop.
    /// - Its open tabs stay open, as files outside every folder are, and their servers change.
    pub(crate) fn close_folder(&mut self, ctx: &egui::Context, path: &str) {
        let Root { window: Window { folders, .. }, extensions, .. } = self;
        let Some(at) = crate::workspace::folders::position(folders, path) else { return };
        let folder = folders.remove(at);
        extensions.tree.watcher.unwatch(&folder);
        extensions.backups.forget(&folder);
        extensions.servers.stop_folder(&folder);
        extensions.tree.forget_folder(path, folders);
        extensions.explorer.unselect();
        ctx.request_repaint();
    }
}
