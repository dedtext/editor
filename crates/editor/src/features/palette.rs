//! The command palette, which runs commands, goes to a file or a line, and picks a language or a theme.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::Ui;
use ui::input::{Choice, Mark, Mode, Tally};

use crate::features::files::tree::Destinations;
use crate::filetype::programs::ProgramSearch;
use crate::system::Limits;
use crate::system::work::{self, Work};
use crate::views::goto::{self, going};
use crate::window::{Command, Effect, Window};
use crate::workspace::FilePath;
use crate::workspace::{files, folders, paths};

mod pickers;
pub(crate) mod sections;

use pickers::Preview;
use sections::{Section, by_section};

/// The most files that Go to File lists.
pub(crate) const FOUND: usize = 200;

/// The most files and folders of a [`Scope`] that Go to File searches before it has found the rest.
const SCOPE_START: usize = 5_000;

/// The files of a walk that Go to File searches.
pub(crate) type FileCorpus = Arc<Vec<(Arc<str>, bool)>>;

/// The matches of a query of Go to File among the files that it searched.
pub(crate) struct FileMatches {
    pub(crate) query: String,
    pub(crate) corpus: FileCorpus,
    pub(crate) scope: Option<Arc<Scope>>,
    /// Every file that the query matches.
    pub(crate) matches: Arc<Vec<usize>>,
    /// The best [`FOUND`] files that the query matches.
    pub(crate) rows: Vec<(Arc<str>, Vec<usize>, bool)>,
    /// The count of the open files that lead `rows`.
    pub(crate) open_row_count: usize,
    pub(crate) tally: ui::input::Tally,
}

/// A folder outside the tree's walk that the query of Go to File names by its path and a slash.
#[derive(Default)]
pub(crate) struct Scope {
    /// The path of the folder and a slash.
    pub(crate) folder: String,
    /// Whether git ignores the folder.
    pub(crate) ignored: bool,
    /// The files found in the folder and then each folder of `folders`.
    pub(crate) entries: Vec<Arc<str>>,
    /// The folders inside that the search did not enter.
    pub(crate) folders: Vec<Arc<str>>,
}

impl Scope {
    /// Finds up to `max` files and folders in the folder.
    ///
    /// It returns whether the folder has more.
    fn search(&self, max: usize, stop: files::Stop) -> Result<(Scope, bool), String> {
        let base = self.folder.trim_end_matches('/');
        let base = if base.is_empty() { "/" } else { base };
        let found = files::list_left_out(base.as_ref(), self.ignored, max, stop)?;
        let absolute = |path: &str| Arc::<str>::from(paths::within(base, path));
        let folders: Vec<_> = found.pending.iter().map(|path| absolute(path)).collect();
        let files = found.files.iter().filter(|(_, ignored)| !ignored);
        let entries = files.map(|(path, _)| absolute(path)).chain(folders.iter().cloned());
        let (folder, entries) = (self.folder.clone(), entries.collect());
        Ok((Scope { folder, ignored: self.ignored, entries, folders }, found.full))
    }
}

/// The most commands that the palette remembers as run.
const RECENT_MOST: usize = 16;

/// A command of the palette.
pub(crate) struct CommandRow {
    pub(crate) command: Command,
    pub(crate) choice: Choice,
    /// The words besides those of the name of the command that find the command.
    pub(crate) keywords: &'static str,
    /// Whether it applies only to some views and so wins a tie of fit over a window's command.
    pub(crate) view_specific: bool,
}

/// The state that the palette borrows from the window to draw itself.
pub(crate) struct PaletteCtx<'a> {
    /// Each command that applies to the file shown, in the order of [`crate::window::commands::COMMANDS`].
    pub(crate) commands: Vec<CommandRow>,
    /// The name of the section of the commands on the tab shown.
    pub(crate) tab_label: &'static str,
    /// The findings of the tree's last walk.
    pub(crate) listing: &'a files::Listing,
    pub(crate) destinations: &'a Destinations,
    pub(crate) window: &'a mut Window,
    /// The places of the file shown that Go to Line… goes to.
    pub(crate) places: Option<going::Places>,
    /// The branches that Switch Branch… lists once git has listed them.
    pub(crate) branches: Option<Vec<BranchChoice>>,
    /// The shell that runs in the terminal shown.
    pub(crate) shell: Option<std::path::PathBuf>,
    /// The choice of Change Workspace Color for the window's folder.
    ///
    /// A window without a folder has none.
    pub(crate) tint: Option<crate::system::state::TintChoice>,
}

/// A branch that Switch Branch… lists.
pub(crate) struct BranchChoice {
    /// The branch's name.
    pub(crate) name: String,
    pub(crate) remote: bool,
    pub(crate) current: bool,
    pub(crate) behind: usize,
    pub(crate) ahead: usize,
    /// The folder of another worktree that has the branch checked out.
    pub(crate) worktree: Option<String>,
}

/// A list that the palette shows in place of files and commands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Picker {
    /// The languages of the file shown.
    Language,
    /// The themes of the window.
    Theme,
    /// The branches of the repository of the file shown, to switch to.
    Branch,
    /// The language servers of the kind of the file shown.
    Server,
    /// The contexts of the file shown, such as the environments of a Python file.
    Context,
    /// The formatters of the kind of the file that is shown.
    Formatter,
    /// The shells that a new terminal can start.
    Shell,
    /// The colors of the window's workspace.
    Tint,
    /// The decorations that Change Decorations… lists.
    Decorations,
    /// The looks of a server's hints in code.
    Typehints,
    /// The looks of the fields of a file's structure in its bytes.
    StructureMarks,
}

impl Picker {
    /// The list that Escape goes back to.
    pub(crate) fn parent(self) -> Option<Picker> {
        match self {
            Picker::Typehints | Picker::StructureMarks => Some(Picker::Decorations),
            _ => None,
        }
    }
}

/// The palette's state.
#[derive(Default)]
pub(crate) struct Palette {
    /// Whether the palette is open.
    pub(crate) open: bool,
    /// The list that the palette shows in place of files and commands.
    pub(crate) picker: Option<Picker>,
    pub(crate) query: String,
    /// The matches of the query of Go to File.
    ///
    /// It is kept while the palette is open, so that a frame matches only after the query or the paths change.
    pub(crate) found: Option<FileMatches>,
    /// The folder outside the tree's walk that the query of Go to File names.
    pub(crate) scope: Option<Arc<Scope>>,
    /// The job that searches the folder of `scope`.
    pub(crate) scoping: Option<Work<Scope>>,
    /// The job that matches a query of Go to File off the frame.
    ///
    /// One job runs at a time, and `found` shows the last matches until it ends.
    pub(crate) matching: Option<Work<FileMatches>>,
    /// The commands that the palette ran.
    pub(crate) recent: Vec<Command>,
    /// The preview of the open picker.
    preview: Option<Preview>,
    /// The programs of the servers or the formatters that the picker lists.
    programs: ProgramSearch,
    /// The shells that the picker of shells lists.
    shells: pickers::ShellSearch,
    /// The choice of Change Workspace Color that was picked and that the window has yet to keep.
    tint_picked: Option<crate::system::state::TintChoice>,
}

impl Palette {
    /// Opens the palette on `query`, showing `picker` where it is given.
    pub(crate) fn start(&mut self, query: &str, picker: Option<Picker>) {
        (self.open, self.picker, self.query) = (true, picker, query.into());
        self.programs = ProgramSearch::default();
        self.shells = pickers::ShellSearch::default();
    }

    /// Previews Change Workspace Color by the choice under the selection, while its picker is open.
    pub(crate) fn tint_preview(&self) -> Option<crate::system::state::TintChoice> {
        match self.preview {
            Some(Preview::Tint(pick)) if self.open => pick,
            _ => None,
        }
    }

    /// Hands over a pick of Change Workspace Color once, for the window to keep.
    pub(crate) fn take_tint(&mut self) -> Option<crate::system::state::TintChoice> {
        self.tint_picked.take()
    }

    /// Draws the palette where it is open, and gives the effect of its pick.
    pub(crate) fn show(&mut self, ui: &mut Ui, ctx: PaletteCtx) -> Option<Effect> {
        // A picker that closed or gave way to another list leaves no preview behind.
        let picker = self.picker.filter(|_| self.open);
        if let Some(preview) = self.preview.take_if(|preview| Some(preview.picker()) != picker) {
            preview.end(ui.ctx(), ctx.window);
        }
        if !self.open {
            // A closed palette lets go of its paths, which would otherwise outlive a new walk.
            (self.found, self.matching) = (None, None);
            (self.scope, self.scoping) = (None, None);
            return None;
        }
        match self.picker {
            Some(Picker::Language) => return self.show_languages(ui, &mut ctx.window.tabs),
            Some(Picker::Theme) => return self.show_themes(ui, &mut ctx.window.shared.settings),
            Some(Picker::Branch) => return self.show_branches(ui, ctx.branches.as_deref()),
            Some(Picker::Server) => return self.show_servers(ui, ctx.window),
            Some(Picker::Context) => return self.show_contexts(ui, ctx.window),
            Some(Picker::Formatter) => return self.show_formatters(ui, ctx.window),
            Some(Picker::Shell) => return self.show_shells(ui, ctx.window, ctx.shell.as_deref()),
            Some(Picker::Tint) => return self.show_tints(ui, ctx.tint),
            Some(Picker::Decorations) => {
                return self.show_decorations(ui, &ctx.window.shared.settings);
            }
            Some(Picker::Typehints) => {
                return self.show_looks::<ui::Typehints>(ui, &mut ctx.window.shared.settings);
            }
            Some(Picker::StructureMarks) => {
                return self.show_looks::<ui::Structure>(ui, &mut ctx.window.shared.settings);
            }
            None => {}
        }
        let actions = ctx.commands;
        // The commands that the choices of this frame's query list, in their order, which a pick indexes.
        let ranked = std::cell::RefCell::new(Vec::new());
        let egui = ui.ctx().clone();
        self.search_scope(
            &egui,
            (ctx.listing, ctx.destinations),
            &ctx.window.folders,
            &ctx.window.shared.limits,
        );
        if let Some(matches) = work::poll(&mut self.matching).0.pop() {
            self.found = Some(matches);
        }
        // The files of the open tabs by their order of use, the latest first, which lead the files that a query matches.
        let tabs = &ctx.window.tabs;
        let latest = tabs.recent.iter().filter_map(|&view| tabs.tab_by_id(view));
        let latest = latest.map(|t| t.path());
        let mut open = HashMap::new();
        let all = latest.chain(tabs.iter().map(|t| t.path()));
        for path in all.filter(|p| paths::on_disk(p) && std::path::Path::new(p).is_absolute()) {
            let next = open.len();
            open.entry(path.to_string()).or_insert(next);
        }
        let walked = Arc::clone(&ctx.destinations.entries);
        let folders = &ctx.window.folders;
        let scope = self.scope.clone();
        let scope = scope.map(|s| (paths::relative(&s.folder, folders).to_lowercase(), s));
        let scoping = self.scoping.is_some();
        let frame_files = ctx.window.shared.limits.frame_files;
        // The matches of the query that the box holds after this frame's keys, which `choose` is given.
        let found = std::cell::RefCell::new(self.found.take());
        // The query and the scope that a job must match off the frame, since they are too many for it.
        let wanted = std::cell::RefCell::new(None);
        let matched = |query: &str| -> Option<std::cell::Ref<'_, FileMatches>> {
            let lower = query.trim_start().to_lowercase();
            let scope = scope.as_ref().filter(|(folder, _)| lower.starts_with(folder.as_str()));
            let scope = scope.map(|(_, scope)| Arc::clone(scope));
            let same = |f: &FileMatches| {
                Arc::ptr_eq(&f.corpus, &walked)
                    && f.scope.as_ref().map(Arc::as_ptr) == scope.as_ref().map(Arc::as_ptr)
            };
            let fresh = found.borrow().as_ref().is_some_and(|f| f.query == query && same(f));
            let total = walked.len() + scope.as_ref().map_or(0, |scope| scope.entries.len());
            if !fresh && total > frame_files {
                *wanted.borrow_mut() = Some((query.to_string(), scope));
            } else if !fresh {
                // The last query's matches, where this one types on from it over the same files.
                let last =
                    found.borrow_mut().take().filter(|f| query.starts_with(&f.query) && same(f));
                let within = last.map(|f| f.matches);
                let within = within.as_deref().map(Vec::as_slice);
                let rows = best(query, &walked, scope.as_deref(), folders, within, &open);
                let (query, walked) = (query.to_string(), Arc::clone(&walked));
                *found.borrow_mut() = Some(FileMatches { query, corpus: walked, scope, ..rows });
            }
            std::cell::Ref::filter_map(found.borrow(), Option::as_ref).ok()
        };
        let choose = |query: &str| -> (Vec<Choice>, Option<Tally>) {
            if let Some(command) = query.strip_prefix('>') {
                let filter = files::Filter::new(command);
                if filter.is_empty() {
                    let found = by_section(&actions, &self.recent);
                    let label = |at: usize, section: Section| match section {
                        _ if at > 0 && found[at - 1].0 == section => "",
                        Section::Recent => "",
                        Section::Tab => ctx.tab_label,
                        Section::Window => "Window",
                    };
                    let choices = (found.iter().enumerate())
                        .map(|(at, &(section, row))| Choice {
                            label: label(at, section).into(),
                            ..row.choice.clone()
                        })
                        .collect();
                    *ranked.borrow_mut() = found.iter().map(|(_, row)| row.command).collect();
                    return (choices, None);
                }
                let found = rank(command, &actions, &self.recent);
                let choices = (found.iter())
                    .map(|l| Choice {
                        matched: filter.positions(&l.choice.name),
                        ..l.choice.clone()
                    })
                    .collect();
                *ranked.borrow_mut() = found.iter().map(|l| l.command).collect();
                return (choices, None);
            }
            let found = matched(query);
            let pending = wanted.borrow().is_some() || scoping;
            let Some(found) = found else {
                let tally = Tally { matched: 0, searched: 0, pending };
                return (Vec::new(), pending.then_some(tally));
            };
            // A file is shown by its label, whose folder's name leads its matched chars where several folders are open.
            let divided = found.open_row_count.checked_sub(1);
            let choices = (found.rows.iter().enumerate())
                .map(|(at, (p, matched, ignored))| {
                    let label = folders::label(folders, p);
                    let lead = label.chars().count() - paths::relative(p, folders).chars().count();
                    // A folder keeps the slash at its end, which sets it apart from a file.
                    let path = label.trim_end_matches('/');
                    let name = paths::name(path).len() + label.len() - path.len();
                    Choice {
                        name: label[label.len() - name..].to_string(),
                        folder: paths::parent(path).to_string(),
                        matched: matched.iter().map(|at| at + lead).collect(),
                        faint: *ignored,
                        divided: divided == Some(at),
                        ..Default::default()
                    }
                })
                .collect();
            (choices, Some(Tally { pending, ..found.tally }))
        };
        let places = ctx.places;
        let unit = places.as_ref().map_or(goto::Unit::Line, |places| places.unit);
        let choose = |query: &str| match query.strip_prefix(':') {
            Some(place) => (going::choices(place, places.as_ref()), None),
            None => choose(query),
        };
        let modes = [(Mode::Command, "Run a command"), (Mode::GoTo, unit.placeholder())];
        let placeholder = ("Go to file", &modes[..]);
        let response = ui::input::palette(ui, &mut self.open, &mut self.query, placeholder, choose);
        let picked = response.picked;
        // A pick indexes the choices of the query as this frame's keys left it.
        let query = self.query.clone();
        if let Some(place) = query.strip_prefix(':') {
            let places = places.as_ref().filter(|_| picked == Some(0));
            let place = places.and_then(|p| goto::resolve(place, p.unit, p.caret, p.count));
            self.found = found.into_inner();
            return place.map(Effect::Go);
        }
        let path = picked.and_then(|k| Some(Arc::clone(&matched(&query)?.rows.get(k)?.0)));
        let command = picked.filter(|_| query.starts_with('>'));
        let command = command.and_then(|k| ranked.borrow().get(k).copied());
        self.found = found.into_inner();
        if let Some((query, scope)) = wanted.into_inner()
            && self.matching.is_none()
        {
            let same = |f: &&FileMatches| {
                Arc::ptr_eq(&f.corpus, &walked)
                    && f.scope.as_ref().map(Arc::as_ptr) == scope.as_ref().map(Arc::as_ptr)
            };
            // The last query's matches, where this one types on from it over the same files.
            let last = self.found.as_ref().filter(same).filter(|f| query.starts_with(&f.query));
            let within = last.map(|f| Arc::clone(&f.matches));
            let folders = folders.clone();
            self.matching = Some(Work::start(&egui, None, move |job| {
                let within = within.as_deref().map(Vec::as_slice);
                let rows = best(&query, &walked, scope.as_deref(), &folders, within, &open);
                job.send(FileMatches { query, corpus: walked, scope, ..rows });
                Ok(())
            }));
        }
        if let Some(command) = command {
            // Settings… keeps its own place at the head of its section.
            if command != Command::Settings {
                self.recent.retain(|&c| c != command);
                self.recent.insert(0, command);
                self.recent.truncate(RECENT_MOST);
            }
            Some(Effect::Command(command))
        } else {
            let path = path.filter(|_| !query.starts_with('>'));
            // A pick of a folder goes on to search the files in it.
            if let Some(folder) = path.as_ref().filter(|path| path.ends_with('/')) {
                self.query = paths::relative(folder, &ctx.window.folders).to_string();
                self.open = true;
                egui.request_repaint();
                return None;
            }
            let path = path.map(FilePath::from);
            // A pick with the primary modifier (⌘ or Ctrl) opens the file in the other pane.
            match response.modified {
                true => path.map(|path| Effect::OpenOtherPane { path, at: None }),
                false => path.map(|path| Effect::Open { path, pinned: true }),
            }
        }
    }

    /// Draws the palette of Switch Branch… and switches to the branch that is picked.
    ///
    /// A branch of a remote shows the remote's name as a folder. Each branch shows its counts behind and ahead at the
    /// right. A branch that another worktree has checked out is marked with a plus and shows that worktree's folder.
    fn show_branches(&mut self, ui: &mut Ui, branches: Option<&[BranchChoice]>) -> Option<Effect> {
        let branches = branches.unwrap_or_default();
        let offered = std::cell::RefCell::new(Vec::new());
        let choose = |query: &str| -> (Vec<Choice>, Option<Tally>) {
            let filter = files::Filter::new(query);
            let found: Vec<&BranchChoice> =
                branches.iter().filter(|branch| filter.matches(&branch.name)).collect();
            let choice = |branch: &&BranchChoice| {
                let (folder, name) = match branch.remote {
                    true => branch.name.split_once('/').unwrap_or(("", &branch.name)),
                    false => ("", branch.name.as_str()),
                };
                let mark = match (branch.current, &branch.worktree) {
                    (true, _) => Mark::Check,
                    (false, Some(_)) => Mark::Elsewhere,
                    (false, None) => Mark::Blank,
                };
                Choice {
                    name: name.into(),
                    folder: folder.into(),
                    keys: branch.worktree.clone().unwrap_or_default(),
                    behind: branch.behind,
                    ahead: branch.ahead,
                    matched: filter.positions(&branch.name),
                    mark: Some(mark),
                    divided: branch.current && found.len() > 1,
                    ..Default::default()
                }
            };
            let choices = found.iter().map(choice).collect();
            let tally = Tally { matched: found.len(), searched: branches.len(), pending: false };
            *offered.borrow_mut() = found.iter().map(|branch| branch.name.clone()).collect();
            (choices, Some(tally))
        };
        let placeholder = ("Select a branch", &[][..]);
        let response = ui::input::palette(ui, &mut self.open, &mut self.query, placeholder, choose);
        let picked = response.picked.and_then(|k| offered.borrow().get(k).cloned());
        picked.map(Effect::Switch)
    }

    /// Searches the folder outside the tree's walk that the query of Go to File names.
    ///
    /// The folder is named by its path inside its folder of `folders`, and is searched within `limits`. A query that names
    /// a different folder, or none, lets go of the last one.
    pub(crate) fn search_scope(
        &mut self,
        ctx: &egui::Context,
        (listing, destinations): (&files::Listing, &Destinations),
        folders: &[PathBuf],
        limits: &Limits,
    ) {
        if let Some(scope) = work::poll(&mut self.scoping).0.pop() {
            self.scope = Some(Arc::new(scope));
        }
        let query = self.query.trim_start().to_lowercase();
        let ignored = listing.ignored.iter().filter(|p| p.ends_with('/')).map(String::as_str);
        // The folders that the last scope left out stay within reach only while the scope does.
        let last = self.scope.as_deref();
        let inner = last.into_iter().flat_map(|scope| scope.folders.iter().map(|folder| &**folder));
        let folder = (ignored.chain(destinations.folders.iter().map(|folder| &**folder)))
            .chain(last.map(|scope| scope.folder.as_str()))
            .chain(inner)
            .filter(|f| query.starts_with(&paths::relative(f, folders).to_lowercase()))
            .max_by_key(|f| f.len())
            .filter(|_| !self.query.starts_with('>'));
        if last.map(|scope| scope.folder.as_str()) == folder {
            return;
        }
        let ignored = |folder: &str| {
            let ancestor = last.filter(|scope| folder.starts_with(&scope.folder));
            listing.ignored.contains(folder) || ancestor.is_some_and(|scope| scope.ignored)
        };
        let scope = folder.map(|folder| Scope {
            folder: folder.to_string(),
            ignored: ignored(folder),
            ..Scope::default()
        });
        self.scope = scope.map(Arc::new);
        let max = limits.walk_paths;
        self.scoping = self.scope.clone().map(|scope| {
            Work::start(ctx, Some(limits.background), move |job| {
                for max in [SCOPE_START.min(max), max] {
                    let (found, full) = scope.search(max, &|| job.cancelled())?;
                    if !job.send(found) || !full {
                        break;
                    }
                }
                Ok(())
            })
        });
    }
}

/// Ranks the commands of `rows` that `query` matches, best first.
///
/// A command that cannot run follows every one that can. A match in a command's name comes before a match that needs its
/// other words, then by [`files::Fit`], then a command of some views before a window's. The commands of `recent` settle
/// a tie, and the order of `rows` settles the rest. `Settings…` is left out because it only starts a search.
pub(crate) fn rank<'a>(
    query: &str,
    rows: &'a [CommandRow],
    recent: &[Command],
) -> Vec<&'a CommandRow> {
    let filter = files::Filter::new(query);
    let recency = |command| recent.iter().position(|&r| r == command).unwrap_or(usize::MAX);
    let mut found: Vec<_> = (rows.iter().enumerate())
        .filter(|(_, l)| l.command != Command::Settings)
        .filter_map(|(at, l)| {
            let in_name = filter.matches(&l.choice.name);
            if !in_name && !filter.matches(&format!("{} {}", l.choice.name, l.keywords)) {
                return None;
            }
            let fit = if in_name { filter.fit(&l.choice.name) } else { files::Fit::default() };
            let tie = (recency(l.command), at);
            Some(((l.choice.muted, !in_name, fit, !l.view_specific, tie), l))
        })
        .collect();
    found.sort_by_key(|(key, _)| *key);
    found.into_iter().map(|(_, l)| l).collect()
}

/// Ranks the entries of `walked` and `scope` that `query` matches.
///
/// Only `scope` gives the entries of its folder where both have them. An empty query lists the files of `open` first, in its
/// order. Otherwise a better [`files::Fit`] comes first, and then the shorter path. Either way an ignored file comes
/// after the others, then a hidden file, and the order of the files settles the rest.
///
/// A search does not rank a folder of `walked` as hidden, since most folders that a walk leaves out are.
///
/// The files of `walked` and `scope` must be in the tree's order. A path is matched by the part inside its folder of
/// `folders`, and the matched chars are counted in that part.
///
/// If `within` gives the indices of the files that an earlier query matched, only those are matched again.
pub(crate) fn best(
    query: &str,
    walked: &[(Arc<str>, bool)],
    scope: Option<&Scope>,
    folders: &[PathBuf],
    within: Option<&[usize]>,
    open: &HashMap<String, usize>,
) -> FileMatches {
    // Whether a file is ignored, its fit, whether it is hidden and its length.
    type Rank = (bool, files::Fit, bool, usize);
    let filter = files::Filter::new(query);
    let empty = filter.is_empty();
    let scoped = scope.map_or(&[][..], |scope| &scope.entries);
    let muted = scope.is_some_and(|scope| scope.ignored);
    let file = |at: usize| match walked.get(at) {
        Some((path, ignored)) => (path, *ignored),
        None => (&scoped[at - walked.len()], muted),
    };
    let total = walked.len() + scoped.len();
    let candidates: Box<dyn Iterator<Item = usize>> = match within {
        Some(within) => Box::new(within.iter().copied()),
        None => Box::new(0..total),
    };
    let key = |path: &str, ignored: bool, left_out: bool| -> Rank {
        // The name of a folder comes before the slash at its end.
        let path = paths::relative(path, folders).trim_end_matches('/');
        let fit = if empty { files::Fit::default() } else { filter.fit(path) };
        let length = if empty { 0 } else { path.len() };
        (ignored, fit, files::hidden(path) && (empty || !left_out), length)
    };
    let inside = |at: usize| paths::relative(file(at).0, folders);
    let twice = |at: usize| {
        let folder = scope.filter(|_| at < walked.len());
        folder.is_some_and(|scope| file(at).0.starts_with(&scope.folder))
    };
    let matched: Vec<usize> =
        candidates.filter(|&at| filter.matches(inside(at)) && !twice(at)).collect();
    // The open files lead, by their order of use while nothing is searched and by their fit to a query.
    let mut opened: Vec<(Rank, usize, &str)> = (open.iter())
        .filter(|(path, _)| filter.matches(paths::relative(path, folders)))
        .map(|(path, &used)| {
            (if empty { Rank::default() } else { key(path, false, false) }, used, path.as_str())
        })
        .collect();
    opened.sort_unstable();
    // An open file outside every folder is not among the walked files, so the search counts it on its own.
    let outside = |path: &str| paths::relative(path, folders).len() == path.len();
    let loose = opened.iter().filter(|(_, _, path)| outside(path)).count();
    // The files come in the tree's order, so an index settles a tie as the tree would.
    let mut matches: Vec<(Rank, usize)> = (matched.iter())
        .map(|&at| file(at))
        .zip(matched.iter())
        .filter(|((p, _), _)| !open.contains_key(&***p))
        .map(|((p, ignored), &at)| (key(p, ignored, at < walked.len() && p.ends_with('/')), at))
        .collect();
    if matches.len() > FOUND {
        matches.select_nth_unstable(FOUND);
        matches.truncate(FOUND);
    }
    matches.sort_unstable();
    let open_rows = (opened.iter())
        .map(|&(_, _, p)| (Arc::from(p), filter.positions(paths::relative(p, folders)), false));
    let rows = open_rows
        .chain(matches.into_iter().map(|(_, at)| {
            let (p, ignored) = file(at);
            let path = paths::relative(p, folders);
            (Arc::clone(p), filter.positions(path), ignored)
        }))
        .collect();
    let (matched_count, searched) = (matched.len() + loose, total + loose);
    let tally = ui::input::Tally { matched: matched_count, searched, pending: false };
    let (query, walked, matches) = (String::new(), Arc::default(), Arc::new(matched));
    let open_row_count = opened.len();
    FileMatches { query, corpus: walked, scope: None, matches, rows, open_row_count, tally }
}
