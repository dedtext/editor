//! The drawing of the file tree in the sidebar.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use egui::Ui;
use ui::tree::{Entry, Highlight, Marks};

use crate::document::doc;
use crate::features::files::explorer::{Explorer, RowCtx};
use crate::features::files::open_tabs::{TabAction, TabRow};
use crate::features::files::skeleton::{self, Skeleton};
use crate::features::files::tree::{FileTree, Start};
use crate::features::git::Git;
use crate::filetype::Kind;
use crate::window::{Command, Effect, Window, about};
use crate::workspace::FilePath;
use crate::workspace::{files, folders, paths};

/// The window state that the tree borrows to draw itself.
pub(crate) struct SidebarCtx<'a> {
    /// The selection of the tree's rows, with the renaming, the drags and the operations on files.
    pub(crate) explorer: &'a mut Explorer,
    pub(crate) window: &'a mut Window,
    /// The hue that tints the head of the sidebar.
    pub(crate) tint: Option<ui::Hue>,
    /// The rows of the files with matches and the count of the matches under each path, while the tree shows them.
    pub(crate) search: Option<(&'a [files::Row], &'a Counts)>,
    /// The changes that take the place of the tree while a diff is open.
    pub(crate) git: &'a mut Git,
    /// The rows of the Tabs or Terminals section. The section shows while it has a row.
    pub(crate) tabs: &'a [TabRow],
    /// What a press on a tab's row asks.
    pub(crate) acted: Option<TabAction>,
    /// The terminal whose name was typed in its row, and the name.
    pub(crate) renamed: Option<(crate::focus::ViewId, String)>,
}

/// The count of the matches under each path of a search.
type Counts = HashMap<FilePath, usize>;

impl FileTree {
    /// Draws the filter and the rows of the tree and gives the effects that they ask for in order.
    pub(crate) fn sidebar(&mut self, ui: &mut Ui, ctx: &mut SidebarCtx) -> Vec<Effect> {
        let t = ui::theme(ui);
        let mut effects = Vec::new();
        // The window's buttons on macOS take the top of the tree, so the filter moves up into it only without them.
        let lights = ui::band::lights(ui);
        self.skeleton.update(ui);
        let room = if lights { 0.0 } else { self.skeleton.room(ui) };
        let shortcut = about(ui.ctx(), Command::ToggleSidebar).1;
        let menu = ctx.git.sidebar_menu(ctx.window, (false, &shortcut));
        // The files with matches of a search that is shown come first.
        let changes = ctx.search.is_none() && ctx.git.lists_changes(ctx.window);
        let filter = match changes {
            true => (&mut ctx.git.diff.filter, "Filter changed files"),
            false => (&mut self.filter, "Filter files"),
        };
        let mut picked = None;
        // The head's ground goes under the filter and its hairline, once the band says where the hairline is.
        let ground = ui.painter().add(egui::Shape::Noop);
        let visuals = ui.visuals().clone();
        if let Some(hue) = ctx.tint {
            ui::tint(ui, hue, ui::Share::Full);
        }
        let (response, actions) = ui::band::band_filter(ui, lights, room, filter, |ui| {
            if let Some(menu) = &menu {
                picked = ui::button::sidebar_menu(ui, menu).1;
            } else if ui::button::sidebar(ui, "Hide Sidebar", &shortcut).clicked() {
                effects.push(Effect::Command(Command::ToggleSidebar));
            }
        });
        self.filter_id = Some(response.id);
        if picked.is_some_and(|pick| ctx.git.pick_sidebar(pick, false)) {
            effects.push(Effect::Command(Command::ToggleSidebar));
        }
        *ui.visuals_mut() = visuals;
        let (x, y) = (ui.clip_rect().x_range(), ui.max_rect().top()..=ui.cursor().top() - 1.0);
        let head = egui::Rect::from_x_y_ranges(x, y);
        self.tinted_head = ctx.tint.map(|hue| (head, hue));
        if let Some(hue) = ctx.tint {
            let fill = ui::theme(ui).tinted(hue, ui::Share::Full).bg;
            ui.painter().set(ground, egui::Shape::rect_filled(head, 0.0, fill));
        }
        let id = ctx.window.id.of("sidebar head menu");
        if let Some(command) = crate::window::tint_menu(ui, head, id) {
            effects.push(Effect::Command(command));
        }
        if self.filter.trim() == skeleton::CALL && !self.skeleton.suppressed() {
            self.filter.clear();
            self.skeleton.call(ui.input(|i| i.time));
        }
        // The mascot sits on the filter's top left of the toggle under the window's buttons, since the toggle stands
        // over the filter's right end. Otherwise the mascot sits in the middle of the room between the filter and the
        // toggle.
        let top = ui.max_rect().top();
        let middle = match lights {
            true => actions.left() - t.gap * 2.0 - Skeleton::width(ui, true) / 2.0,
            false => actions.left() - (room.max(t.gap) + t.gap) / 2.0,
        };
        // A press on the window outside the tree, though not on a menu or a modal over it, leaves the tree's selection.
        let area = ui.available_rect_before_wrap();
        let press = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        let layer = |p| ui.ctx().layer_id_at(p).is_none_or(|l| l == ui.layer_id());
        if let Some(at) = press.flatten().filter(|&p| layer(p)) {
            match area.contains(at) {
                // The press leaves the page, so a view that is yet to take the keys lets them go.
                true => ctx.window.focus.forget(),
                false => ctx.explorer.unselect(),
            }
        }
        if changes {
            effects.extend(ctx.git.tree(ui, ctx.window));
            self.skeleton.draw(ui, middle, top, lights);
            return effects;
        }
        self.follow(&ctx.window.tabs, &ctx.window.folders);
        let sections = folders::sections(&ctx.window.folders);
        let mut fresh = self.roots.is_none();
        let every = |paths: &[Arc<str>]| files::sections(paths, "", &sections);
        let mut tree = self.roots.take().unwrap_or_else(|| every(&self.paths));
        if self.sync_open_ignored(ui.ctx(), &tree, &ctx.window.folders, &mut ctx.window.shared) {
            (tree, fresh) = (every(&self.paths), true);
        }
        let scrolls = self.build_rows(&tree, fresh);
        let searching = ctx.search.is_some();
        let filtering = searching || !self.filter.trim().is_empty();
        if searching {
        } else if filtering {
            self.match_filter(ui.ctx(), sections.clone());
        } else {
            (self.filtered, self.filter_job) = (None, None);
        }
        let revealed = self.revealed(ctx);
        let rows = self.rows_of(ctx.search);
        let groups = groups(rows);
        // The head that an arrow moved may be outside the rows drawn, so its place is found from its index.
        let reveal = ctx.explorer.reveal.take();
        let place = |path: &str| rows.iter().position(|row| row.path() == Some(path));
        let peeked = self.peek.scroll.as_deref().filter(|_| !filtering).and_then(place);
        let reveal = reveal.as_deref().and_then(place).or(peeked);
        // The hint lies under the last header while no folder shows a row, so it speaks for that folder and shows only
        // while the folder is open.
        let bare = groups.iter().all(|group| group.body.is_empty());
        let folders = groups.iter().map(|group| Section::Folder(group.path.clone()));
        let order = self.order(folders, !ctx.tabs.is_empty());
        let group = |section: &Section| match section {
            Section::Folder(path) => groups.iter().position(|group| group.path == *path),
            Section::Tabs => None,
        };
        let splits: Vec<ui::split::Section> = order
            .iter()
            .map(|section| {
                let (open, rows) = match group(section).map(|at| (at, &groups[at])) {
                    Some((at, group)) => {
                        let open = matches!(rows[group.header].item, files::Item::Section(_, true));
                        let hint = bare && at + 1 == groups.len();
                        (open, group.body.len().max(usize::from(hint)))
                    }
                    None => (!self.layout.terminals_folded, ctx.tabs.len()),
                };
                let id = egui::Id::unique(("tree section", section));
                ui::split::Section { id, open, content: rows as f32 * t.row }
            })
            .collect();
        // The sections reach over the panel's margin to its border, so that each bar stands at the pane's edge under
        // the rows' bands. A margin inside each body keeps the rows where the panel's margin would. It is a child that
        // takes no room from the panel, which would otherwise widen by the margin on every frame.
        let reach = ui.available_rect_before_wrap().with_max_x(ui.max_rect().right() + t.gap);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(reach));
        if peeked.is_some() {
            self.peek.scroll = None;
        }
        let mut picked = None;
        let rest = child.scope(|ui| {
            // The rows abut, so that each takes exactly the height that the scroll area counts for it.
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut spans = vec![egui::Rect::NOTHING; order.len()];
            let rest = ui::split::sections(ui, "tree", &splits, |ui, at, part| {
                spans[at] = spans[at].union(ui.max_rect());
                let Some(group) = group(&order[at]).map(|at| &groups[at]) else {
                    return self.tabs(ui, ctx, part, at == 0, filtering);
                };
                match part {
                    ui::split::Part::Header => {
                        let header = [self.rows_of(ctx.search)[group.header].clone()];
                        let drawn =
                            self.draw_rows(ui, ctx, (&header, at == 0), filtering, &mut effects);
                        picked = picked.take().or(drawn);
                    }
                    ui::split::Part::Body(area) => {
                        let right = (t.gap * 2.0) as i8;
                        let mut area =
                            area.content_margin(egui::Margin { right, ..egui::Margin::ZERO });
                        let local =
                            |at: usize| group.body.contains(&at).then(|| at - group.body.start);
                        // The rows on screen stay in place as folders above them open or close for another file.
                        let steady = scrolls.get(&group.path).filter(|_| !filtering);
                        if let Some(rows) = steady {
                            let height = group.body.len() as f32 * t.row - ui.available_height();
                            let top = (rows * t.row).clamp(0.0, height.max(0.0));
                            area = area.vertical_scroll_offset(top);
                        }
                        // A folder revealed is scrolled to a third of the way down its section, or as near as the
                        // section's ends allow.
                        if let Some(at) = revealed.and_then(local) {
                            let top = at as f32 * t.row - ui.available_height() / 3.0;
                            area = area.vertical_scroll_offset(top.max(0.0));
                        }
                        let count = group.body.len();
                        let scrolled = area.show_rows(ui, t.row, count, |ui, range| {
                            let (start, end) = (range.start, range.end);
                            if let Some(at) = reveal.and_then(local) {
                                let top = ui.max_rect().top() + (at as f32 - start as f32) * t.row;
                                let x = ui.max_rect().x_range();
                                ui.scroll_to_rect(
                                    egui::Rect::from_x_y_ranges(x, top..=top + t.row),
                                    None,
                                );
                            }
                            let body = group.body.start + start..group.body.start + end;
                            let rows = self.rows_of(ctx.search)[body].to_vec();
                            let drawn =
                                self.draw_rows(ui, ctx, (&rows, false), filtering, &mut effects);
                            picked = picked.take().or(drawn);
                            // The headers of the folders show though no file does, and the hint under the last says why.
                            if count == 0 {
                                let empty = match &self.walked {
                                    None => None,
                                    Some(Err(_)) => Some("Could not list files"),
                                    _ if searching => Some("No files with matches"),
                                    _ if filtering => Some("No matching files"),
                                    _ => Some("No files in this folder"),
                                };
                                let refresh = ctx.window.shared.limits.refresh;
                                _ = match empty {
                                    Some(empty) => ui::tree::placeholder(ui, empty),
                                    None => {
                                        ui::tree::placeholder_loading(ui, "Listing files…", refresh)
                                    }
                                };
                            }
                            // The space under the rows is the folder's row, which takes what is dropped and offers its
                            // menu.
                            //
                            // It reaches the bottom of the section. The bottom is measured from the top of the rows
                            // rather than from the clip, because a filter that shrinks the rows leaves the clip at the
                            // old scroll offset, and a space that reached it would hold the offset.
                            if end == count {
                                let top = ui.max_rect().top() - start as f32 * t.row;
                                let height = top + ui.clip_rect().height() - ui.cursor().top();
                                space(ui, ctx, height, &group.path, &mut effects);
                            }
                        });
                        if !filtering {
                            let rows = scrolled.state.clamped_offset().y / t.row;
                            self.scrolls.insert(group.path.clone(), rows);
                        }
                    }
                }
            });
            // The last section reaches the foot, so that a drop under every section puts a section last.
            if let Some(last) = spans.last_mut() {
                last.max.y = ui.max_rect().bottom();
            }
            if !filtering {
                // The line where a section lands is in the window's hue, though the rows stay plain.
                let visuals = ui.visuals().clone();
                if let Some(hue) = ctx.tint {
                    ui::tint(ui, hue, ui::Share::Full);
                }
                let contents = spans.iter().zip(&splits).map(|(span, split)| {
                    let content = if split.open { split.content } else { 0.0 };
                    span.with_max_y(span.bottom().min(span.top() + t.row + content))
                });
                let places: Vec<_> = spans.iter().copied().zip(contents).collect();
                self.reorder(ui, ctx, &order, &places);
                *ui.visuals_mut() = visuals;
            }
            rest
        });
        // The room under the headers while every folder is folded is the last folder's row.
        if let (Some(rest), Some(last)) = (rest.inner, groups.last()) {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rest));
            space(&mut ui, ctx, rest.height(), &last.path, &mut effects);
        }
        match picked {
            Some((path, _)) if searching => self.shown = Some(path.into()),
            Some((path, pinned)) => {
                if !filtering {
                    self.pick(&path);
                }
                effects.push(Effect::Open { path: path.into(), pinned });
            }
            None => {}
        }
        // The mascot's paws reach over the hairline, so it is drawn over the rows once they are drawn.
        self.skeleton.draw(ui, middle, top, lights);
        self.roots = Some(tree);
        effects
    }

    /// The rows that the tree shows.
    fn rows_of<'s>(&'s self, search: Option<(&'s [files::Row], &Counts)>) -> &'s [files::Row] {
        search.map_or_else(|| self.shown_rows(), |(rows, _)| rows)
    }

    /// Finds the tree row that shows the folder being revealed, and stops revealing it.
    ///
    /// A folder's row shows the folder, as does a row that the folder leads. It returns none until such a row shows.
    fn revealed(&mut self, ctx: &mut SidebarCtx) -> Option<usize> {
        let at = self.revealed_in(self.rows_of(ctx.search))?;
        if let Some(path) = self.revealing.take() {
            ctx.explorer.select_alone(&path);
        }
        Some(at)
    }

    /// Counts the matches in `path` or in every file under the folder `path`.
    fn found_in(ctx: &SidebarCtx, path: &str) -> usize {
        ctx.search.and_then(|(_, counts)| counts.get(path)).copied().unwrap_or(0)
    }

    /// Draws `rows`, returning the file clicked and whether it was double-clicked.
    ///
    /// The rows start at the top of the tree while `top`, so that the first of them is the tree's first header.
    fn draw_rows(
        &mut self,
        ui: &mut Ui,
        ctx: &mut SidebarCtx,
        (rows, top): (&[files::Row], bool),
        filtering: bool,
        effects: &mut Vec<Effect>,
    ) -> Option<(String, bool)> {
        let mut picked = None;
        let mut unread = BTreeSet::new();
        for (at, files::Row { depth, item }) in rows.iter().enumerate() {
            match item {
                // A header takes what is dropped on its folder and offers the folder's menu, as the folder's row would.
                files::Item::Section(head, open) => {
                    let mut row_ctx = RowCtx {
                        rows: &[],
                        folders: &ctx.window.folders,
                        toasts: &mut ctx.window.shared.toasts,
                    };
                    let look = (*open, top && at == 0);
                    if ctx.explorer.header_naming(ui, &mut row_ctx, &head.path, look) {
                        continue;
                    }
                    let selected = ctx.explorer.selection.contains(head.path.as_str());
                    let section = Section::Folder(head.path.clone());
                    let look = (&head.name[..], selected, *open, top && at == 0);
                    let row = self.header(ui, ctx, &section, look, filtering);
                    let mut row_ctx = RowCtx {
                        rows: &[],
                        folders: &ctx.window.folders,
                        toasts: &mut ctx.window.shared.toasts,
                    };
                    let look = (Entry::Folder { open: None }, 0);
                    let row = ctx.explorer.drag(ui, &mut row_ctx, row, (&head.path, &[]), look);
                    ctx.explorer.reach(row.rect, &head.path);
                    menu(effects, row, || head.path.clone());
                }
                files::Item::Folder(head, open) => {
                    let files::Heading { path, name, chain } = &**head;
                    let found = Self::found_in(ctx, path);
                    let marks = Marks { found, ..self.folder_marks(ctx, (path, chain), *open) };
                    let look =
                        (Entry::Folder { open: Some(*open) }, &name[..], marks, Highlight::None);
                    let mut row_ctx = RowCtx {
                        rows: self.rows_of(ctx.search),
                        folders: &ctx.window.folders,
                        toasts: &mut ctx.window.shared.toasts,
                    };
                    let drawn = ctx.explorer.row(ui, &mut row_ctx, *depth, (path, chain), look);
                    let Some((row, segment, extending)) = drawn else { continue };
                    if row.clicked() && !extending && !filtering && !self.fold(path) {
                        self.unfold(path);
                    }
                    // A right click on a leading folder of the row opens that folder's menu.
                    if row.secondary_clicked() {
                        self.leading = segment.and_then(|at| chain.get(at)).cloned();
                    }
                    let leading = || self.leading.clone().filter(|p| chain.contains(p));
                    menu(effects, row, || leading().unwrap_or_else(|| path.clone()));
                }
                files::Item::File(path) => {
                    let highlight =
                        match ctx.window.tabs.active_path().is_some_and(|active| *active == **path)
                        {
                            true => Highlight::Active,
                            false => Highlight::None,
                        };
                    let marks = Marks {
                        ignored: self.listing.ignored.contains(&**path),
                        found: Self::found_in(ctx, path),
                        ..marks(ctx, path)
                    };
                    let start = match ctx.window.tabs.doc(path) {
                        Some(doc) => Start::Kind(doc.kind()),
                        None => self.start(path, &mut unread),
                    };
                    let tag = match start {
                        Start::Kind(kind) => Kind::tag_for(path, kind),
                        Start::Binary => Some(doc::binary_tag(path)),
                    };
                    let file = Entry::File { tag };
                    let look = (file, paths::name(path), marks, highlight);
                    let mut row_ctx = RowCtx {
                        rows: self.rows_of(ctx.search),
                        folders: &ctx.window.folders,
                        toasts: &mut ctx.window.shared.toasts,
                    };
                    let drawn = ctx.explorer.row(ui, &mut row_ctx, *depth, (path, &[]), look);
                    let Some((row, _, extending)) = drawn else { continue };
                    if (row.clicked() || row.double_clicked()) && !extending {
                        picked = picked.or(Some((path.to_string(), row.double_clicked())));
                    }
                    menu(effects, row, || path.to_string());
                }
                files::Item::Note(note) => _ = ui::tree::entry_note(ui, *depth, note),
            }
        }
        self.read_heads(ui.ctx(), unread, &ctx.window.shared.limits);
        picked
    }

    /// Collects the marks of a folder's row.
    ///
    /// The row is ignored where git ignores `path` or a folder of `chain`.
    fn folder_marks(
        &self,
        ctx: &SidebarCtx,
        (path, chain): (&str, &[String]),
        open: bool,
    ) -> Marks {
        let files::Listing { ignored, ignored_within, .. } = &self.listing;
        let ignored = chain.iter().map(String::as_str).chain([path]).any(|folder| {
            let folder = format!("{folder}/");
            ignored.contains(&folder) || ignored_within.contains(&folder)
        });
        let (tabs, diagnostics) = (&ctx.window.tabs, &ctx.window.diagnostics);
        let dirty = tabs.iter().filter(|t| tabs.tab_dirty(t) && !diagnostics.has_tallied(t.path()));
        let marked =
            diagnostics.paths().map(String::as_str).chain(dirty.map(|t| t.path().as_str()));
        let marked = marked.filter(|_| !open);
        let under = marked.filter(|p| paths::ancestors(p).any(|f| f == path));
        under.fold(Marks { ignored, locked: self.denied(path), ..Marks::default() }, |m, p| {
            m.and(marks(ctx, p))
        })
    }
}

/// The rows of a folder of the workspace among the rows of the tree.
struct Group {
    /// The folder's path.
    path: String,
    /// The index of the folder's header.
    header: usize,
    /// The indices of the rows under the header.
    body: std::ops::Range<usize>,
}

/// Parts `rows` into the folders that their headers start.
fn groups(rows: &[files::Row]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        match &row.item {
            files::Item::Section(head, _) => {
                let path = head.path.clone();
                groups.push(Group { path, header: at, body: at + 1..at + 1 });
            }
            _ => match groups.last_mut() {
                Some(group) => group.body.end = at + 1,
                None => debug_assert!(false, "the rows of a tree start with a header"),
            },
        }
    }
    groups
}

/// Allocates `height` under the rows of `folder` as the folder's row.
///
/// The row takes the files that a drop on it brings, and offers the folder's menu.
fn space(ui: &mut Ui, ctx: &mut SidebarCtx, height: f32, folder: &str, effects: &mut Vec<Effect>) {
    let rest = egui::vec2(ui.available_width(), height.max(ui::theme(ui).row));
    let space = ui.allocate_response(rest, egui::Sense::click());
    let mut row_ctx =
        RowCtx { rows: &[], folders: &ctx.window.folders, toasts: &mut ctx.window.shared.toasts };
    let look = (Entry::Folder { open: None }, 0);
    let space = ctx.explorer.drag(ui, &mut row_ctx, space, (folder, &[]), look);
    ctx.explorer.reach(space.rect, folder);
    menu(effects, space, || folder.to_string());
}

/// Requests the menu of the row `row` while the menu opens or is open.
///
/// A row whose menu is shut asks nothing, which spares a path and an effect for every row on every frame.
fn menu(effects: &mut Vec<Effect>, row: egui::Response, path: impl FnOnce() -> String) {
    if ui::menu::context_open(&row) {
        effects.push(Effect::Menu(row, path()));
    }
}

/// Collects the marks of the file `path`.
fn marks(ctx: &SidebarCtx, path: &str) -> Marks {
    let (mut errors, mut warnings) = (0, 0);
    for found in ctx.window.diagnostics.tallied(path) {
        *if found.error() { &mut errors } else { &mut warnings } += 1;
    }
    let counts = [errors, warnings, 0];
    let unsaved =
        ctx.window.tabs.iter().any(|tab| tab.path() == path && ctx.window.tabs.tab_dirty(tab));
    Marks { counts, unsaved, ..Marks::default() }
}

/// A section of the sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Section {
    /// The folder of the workspace at the path.
    Folder(String),
    /// The open tabs, or only the terminals.
    Tabs,
}

/// The section whose header is dragged to another place among the sections.
struct SectionDrag(Section);

impl FileTree {
    /// Puts the Tabs section among `folders` at its last drop, while `tabs` shows the section.
    fn order(&self, folders: impl Iterator<Item = Section>, tabs: bool) -> Vec<Section> {
        let mut order: Vec<Section> = folders.collect();
        if tabs {
            let at = self.layout.terminals_at.unwrap_or(0).min(order.len());
            order.insert(at, Section::Tabs);
        }
        order
    }

    /// Draws the header of `section` as `(name, selected, open, first)`.
    ///
    /// A click folds the section and a drag lifts it to another place, which [`Self::reorder`] takes. A filter shows every folder's rows in the
    /// order that it matched them in, so neither does anything while one is typed.
    fn header(
        &mut self,
        ui: &mut Ui,
        ctx: &mut SidebarCtx,
        section: &Section,
        (name, selected, open, first): (&str, bool, bool, bool),
        filtering: bool,
    ) -> egui::Response {
        let id = ctx.window.id.of(("tree header", section));
        let row = ui::drag::lifted::<SectionDrag, _>(ui, id, |ui, lifted| {
            ui::tree::section(ui, id, name, selected || lifted, open, first)
        });
        if filtering {
            return row;
        }
        if row.clicked() {
            match section {
                Section::Folder(path) if !self.layout.folded.remove(path) => {
                    self.layout.folded.insert(path.clone());
                }
                Section::Folder(_) => {}
                Section::Tabs => self.layout.terminals_folded = !self.layout.terminals_folded,
            }
        }
        ui::drag::source(ui, &row, || {
            Some((SectionDrag(section.clone()), ui::drag::Ghost::Lifted))
        });
        row
    }

    /// Moves the section that is dropped on the span of one of `sections` to that section's place.
    ///
    /// `places` are each section's span and the part that its header and rows fill, whose edge bears the drop line.
    fn reorder(
        &mut self,
        ui: &Ui,
        ctx: &mut SidebarCtx,
        sections: &[Section],
        places: &[(egui::Rect, egui::Rect)],
    ) {
        let at = |s: &Section| sections.iter().position(|o| o == s);
        let dropped =
            sections.iter().zip(places).enumerate().find_map(|(to, (section, (span, content)))| {
                let id = ctx.window.id.of(("tree section drop", section));
                let target = ui.interact(*span, id, egui::Sense::hover());
                let landing = |SectionDrag(from): &SectionDrag| match at(from)? {
                    from if from < to => Some(ui::drag::Landing::Below),
                    from if from > to => Some(ui::drag::Landing::Above),
                    _ => None,
                };
                let (dropped, _) = ui::drag::target_in(ui, &target, *content, landing)?;
                Some((at(&dropped.0)?, to))
            });
        let Some((from, to)) = dropped else { return };
        let mut sections = sections.to_vec();
        let moved = sections.remove(from);
        sections.insert(to, moved);
        let folders = &mut ctx.window.folders;
        let place = |path: &str| folders::position(folders, path).map(|at| folders[at].clone());
        *folders = (sections.iter())
            .filter_map(|s| match s {
                Section::Folder(path) => place(path),
                Section::Tabs => None,
            })
            .collect();
        if !ctx.tabs.is_empty() {
            // The section at the end stays there as folders join.
            let at = sections.iter().position(|s| *s == Section::Tabs);
            self.layout.terminals_at = match at {
                Some(0) | None => None,
                Some(at) if at + 1 == sections.len() => Some(usize::MAX),
                at => at,
            };
        }
        ui.ctx().request_repaint();
    }

    /// Draws the header or the rows of the Tabs or Terminals section.
    fn tabs(
        &mut self,
        ui: &mut Ui,
        ctx: &mut SidebarCtx,
        part: ui::split::Part,
        first: bool,
        filtering: bool,
    ) {
        match part {
            ui::split::Part::Header => {
                let every = ctx.window.shared.settings.sidebar_tabs();
                let name = if every { "Tabs" } else { "Terminals" };
                let look = (name, false, !self.layout.terminals_folded, first);
                self.header(ui, ctx, &Section::Tabs, look, filtering);
            }
            ui::split::Part::Body(area) => {
                let active = ctx.window.tabs.active();
                area.show(ui, |ui| {
                    for row in ctx.tabs {
                        if let Some((view, name)) = &mut self.terminal_naming
                            && *view == row.view
                        {
                            let glyph = row.glyph.as_deref().unwrap_or_default();
                            match ui::tree::terminal_naming(ui, glyph, name) {
                                Some(true) => ctx.renamed = self.terminal_naming.take(),
                                Some(false) => self.terminal_naming = None,
                                None => {}
                            }
                            continue;
                        }
                        let shown = Some(row.view) == active;
                        let response = ui::tree::tab_row(ui, &row.tab(), shown);
                        if response.double_clicked() {
                            ctx.acted = Some(TabAction::Pin(row.view));
                        } else if response.clicked() {
                            ctx.acted = Some(TabAction::Show(row.view));
                        } else if response.middle_clicked() {
                            ctx.acted = Some(TabAction::Close(row.view));
                        }
                        ctx.acted = tab_menu(ui, &response, row).or(ctx.acted);
                    }
                });
            }
        }
    }
}

/// Shows the menu of a tab's row on a right click, and gives the action picked.
fn tab_menu(ui: &mut Ui, response: &egui::Response, row: &TabRow) -> Option<TabAction> {
    use ui::menu::Action;
    let terminal = [
        Action::new(TabAction::Rename(row.view), "Rename…"),
        Action::new(TabAction::Restart(row.view), "Restart"),
    ];
    let copy = [Action::new(TabAction::CopyPath(row.view), "Copy Path")];
    let actions: Vec<_> = (terminal.into_iter().filter(|_| row.terminal))
        .chain(copy.into_iter().filter(|_| row.on_disk()))
        .collect();
    let reveal = [Action::new(TabAction::Reveal(row.view), "Reveal in Finder")];
    let reveals = cfg!(target_os = "macos") && row.on_disk();
    let reveal: &[_] = if reveals { &reveal } else { &[] };
    let close = [Action::new(TabAction::Close(row.view), "Close")];
    let groups: [&[_]; 3] = [&actions, reveal, &close];
    ui::menu::context_in(ui, response.rect, response.id.with("menu"), &groups)
}
