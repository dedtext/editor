//! The `Modal` service asks the window's confirmations one at a time.
//!
//! An action never draws a dialog, but gives the service a [`Confirmation`] and the service decides how to show it.
//! The feature that asked takes the [`Reply`] back by the type of its prompt.

use std::any::Any;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;

use egui::Ui;
use ui::tree::{Check, Entry, Tag};

use crate::document::DocId;
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::workspace::paths;

/// The choices that a confirmation offers above Cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choices {
    /// One action, which cannot be undone.
    Confirm(String),
    /// An action and another one, which both act.
    Choose(String, String),
    /// One action on the folder that is picked from the subjects.
    Pick(String),
    /// One action with a box of this name. The reply carries the state of the box.
    WithCheck(String, String),
}

/// The identity of a subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SubjectKey {
    /// A file or folder.
    Path(String),
    /// A tab.
    View(ViewId),
    /// A text, which several tabs may show.
    Doc(DocId),
}

impl SubjectKey {
    /// Unwraps the path of a file or folder.
    pub(crate) fn into_path(self) -> Option<String> {
        if let SubjectKey::Path(path) = self { Some(path) } else { None }
    }
}

/// A thing that a confirmation asks about, such as a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Subject {
    pub(crate) key: SubjectKey,
    /// How the subject reads in the dialog.
    pub(crate) label: String,
    /// Whether its box is checked, or for [`Choices::Pick`] whether it is the one picked.
    pub(crate) checked: bool,
    /// The tag of its glyph in a list's tree.
    pub(crate) tag: Option<Tag>,
    /// Whether the subject is an untitled tab.
    pub(crate) untitled: bool,
}

impl Subject {
    /// Creates a checked subject for `path` that reads as `label`.
    pub(crate) fn new(path: impl Into<String>, label: impl Into<String>) -> Subject {
        let path = path.into();
        let tag = Kind::tag_for(&path, Kind::detect(&path, ""));
        let untitled = paths::untitled(&path).is_some();
        Subject { key: SubjectKey::Path(path), label: label.into(), checked: true, tag, untitled }
    }
}

/// A prompt that the [`Modal`] shows.
pub(crate) struct Confirmation {
    /// What the prompt asks.
    prompt: Box<dyn Any + Send>,
    /// Whether two prompts are equal.
    same: fn(&dyn Any, &dyn Any) -> bool,
    pub(crate) subjects: Vec<Subject>,
    pub(crate) title: String,
    /// The muted line under the title.
    pub(crate) detail: String,
    pub(crate) choices: Choices,
    /// The detail and choices of a list of several subjects.
    list: Option<(&'static str, Choices)>,
    /// Whether the box of [`Choices::WithCheck`] is checked.
    checked: bool,
}

impl Confirmation {
    /// Creates a confirmation of `prompt` with an empty list of subjects.
    pub(crate) fn new<P: Any + Send + PartialEq>(
        prompt: P,
        title: impl Into<String>,
        detail: impl Into<String>,
        choices: Choices,
    ) -> Self {
        let (prompt, title, detail) = (Box::new(prompt), title.into(), detail.into());
        let same = |a: &dyn Any, b: &dyn Any| a.downcast_ref::<P>() == b.downcast_ref::<P>();
        let subjects = Vec::new();
        Confirmation { prompt, same, subjects, title, detail, choices, list: None, checked: false }
    }

    /// Lists its subjects with a box each when there are several.
    pub(crate) fn with_list(self, detail: &'static str, choices: Choices) -> Self {
        Confirmation { list: Some((detail, choices)), ..self }
    }

    /// Lists `subjects` as the files or folders that it asks about.
    pub(crate) fn about(self, subjects: impl IntoIterator<Item = Subject>) -> Self {
        Confirmation { subjects: subjects.into_iter().collect(), ..self }
    }

    /// Whether it asks to save its subjects, so that the action saves the checked ones and the other choice saves none.
    fn asks_to_save(&self) -> bool {
        self.list.is_some() && matches!(self.choices, Choices::Choose(..))
    }

    /// The title that shows.
    fn heading(&self) -> String {
        match &self.subjects[..] {
            [one] if self.asks_to_save() => {
                let name = one.label.rsplit(['/', '\\']).next().unwrap_or(&one.label);
                format!("Save changes to {name}?")
            }
            all if self.asks_to_save() => {
                let checked = all.iter().filter(|s| s.checked).count();
                match checked == all.len() {
                    true => format!("Save changes to {checked} tabs?"),
                    false => format!("Save changes to {checked} of {} tabs?", all.len()),
                }
            }
            _ => self.title.clone(),
        }
    }
}

/// The choice other than Cancel that answered a confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Action,
    Other,
}

/// The answer to a confirmation.
#[derive(Debug, Clone)]
pub(crate) struct Reply {
    pub(crate) choice: Choice,
    /// The keys of the subjects that are checked or picked.
    pub(crate) subjects: Vec<SubjectKey>,
    /// The keys of the subjects that are listed but not checked.
    pub(crate) unchecked: Vec<SubjectKey>,
    /// Whether the confirmation asked to save its subjects, so that [`Choice::Action`] saves the checked ones.
    pub(crate) asks_to_save: bool,
    /// Whether the box of [`Choices::WithCheck`] was checked.
    pub(crate) checked: bool,
}

/// The confirmation that is open, and those that wait behind it in the order that they arrived.
#[derive(Default)]
pub(crate) struct Modal {
    open: Option<Confirmation>,
    waiting: VecDeque<Confirmation>,
    /// The paths of the closed folders of the open list's tree.
    folded: BTreeSet<String>,
    /// The prompt answered last and its reply.
    last_reply: Option<(Box<dyn Any + Send>, Reply)>,
}

impl Modal {
    /// Queues `confirmation` behind every confirmation asked before it.
    ///
    /// A confirmation is dropped where an unanswered one already asks it about the same subjects. So a second press of
    /// the window's close button asks nothing more. A confirmation of a prompt that lists its subjects merges into
    /// one of that prompt that waits, such as one asked in the same frame. A merged list of tabs to discard asks to
    /// save them instead.
    pub(crate) fn confirm(&mut self, confirmation: Confirmation) {
        let duplicate = |c: &Confirmation| {
            let has = |s: &Subject| c.subjects.iter().any(|o| o.key == s.key);
            (c.same)(&*c.prompt, &*confirmation.prompt) && confirmation.subjects.iter().all(has)
        };
        if self.open.iter().chain(&self.waiting).any(duplicate) {
            return;
        }
        let (prompt, lists) = (&*confirmation.prompt, confirmation.list.is_some());
        let merging = self.waiting.iter_mut().find(|c| (c.same)(&*c.prompt, prompt) && lists);
        match merging {
            Some(waiting) => {
                for subject in confirmation.subjects {
                    if !waiting.subjects.iter().any(|s| s.key == subject.key) {
                        waiting.subjects.push(subject);
                    }
                }
                if let Some((detail, choices)) =
                    waiting.list.clone().filter(|_| waiting.subjects.len() > 1)
                {
                    (waiting.detail, waiting.choices) = (detail.into(), choices);
                }
            }
            None => self.waiting.push_back(confirmation),
        }
    }

    /// Whether a confirmation of `prompt` is open or waits.
    pub(crate) fn asks<P: Any + PartialEq>(&self, prompt: &P) -> bool {
        let matches_prompt = |c: &Confirmation| c.prompt.downcast_ref::<P>() == Some(prompt);
        self.open.iter().chain(&self.waiting).any(matches_prompt)
    }

    /// Whether a reply to a prompt of `P` waits to be taken.
    pub(crate) fn has_reply<P: Any>(&self) -> bool {
        self.last_reply.as_ref().is_some_and(|(prompt, _)| prompt.is::<P>())
    }

    /// Keeps the subjects of the prompts of `P` that `keep` is true of.
    pub(crate) fn retain<P: Any + Copy>(&mut self, keep: impl Fn(&SubjectKey) -> bool) -> Vec<P> {
        let mut emptied = Vec::new();
        let mut prune = |c: &mut Confirmation| {
            let prompt = c.prompt.downcast_ref::<P>().copied().filter(|_| c.list.is_some());
            let had = !c.subjects.is_empty();
            c.subjects.retain(|s| prompt.is_none() || keep(&s.key));
            let empty = had && c.subjects.is_empty();
            if empty {
                emptied.extend(prompt);
            }
            !empty
        };
        if self.open.as_mut().is_some_and(|c| !prune(c)) {
            self.open = None;
        }
        self.waiting.retain_mut(&mut prune);
        emptied
    }

    /// Shows the open confirmation and keeps its reply.
    ///
    /// The next confirmation opens on the frame after the one that answers the last, so that one modal shows a frame.
    /// A reply requests a repaint.
    pub(crate) fn show(&mut self, ui: &mut Ui) {
        if self.open.is_none() {
            self.open = self.waiting.pop_front();
            self.folded = self.open.as_mut().map(fold).unwrap_or_default();
        }
        let Some(open) = self.open.as_mut() else { return };
        let mut visible = true;
        let checklist = open.list.is_some() && open.subjects.len() > 1;
        if open.list.is_some() && !checklist {
            open.subjects.iter_mut().for_each(|s| s.checked = true);
        }
        let title = open.heading();
        let (title, detail) = (title.as_str(), open.detail.as_str());
        let choice = match &open.choices {
            Choices::Confirm(action) => ui::modal::confirm(ui, &mut visible, title, detail, action)
                .then_some(Choice::Action),
            Choices::Choose(action, other) if checklist => {
                let action = format!("{action} Checked");
                let root = Row {
                    name: "All tabs".into(),
                    entry: None,
                    folder: None,
                    range: 0..open.subjects.len(),
                };
                let rows: Vec<Row> =
                    std::iter::once(root).chain(tree(&open.subjects, &self.folded)).collect();
                let state = |range: &Range<usize>| {
                    let subjects = &open.subjects[range.clone()];
                    let checked = subjects.iter().filter(|s| s.checked).count();
                    (checked % subjects.len() == 0).then_some(checked > 0)
                };
                let states: Vec<Option<bool>> = rows.iter().map(|row| state(&row.range)).collect();
                let mut checks: Vec<Check> = (rows.iter().zip(&states))
                    .map(|(row, &checked)| Check { name: &row.name, checked, entry: row.entry })
                    .collect();
                let header = (title, detail);
                let chosen =
                    ui::modal::choice(ui, &mut visible, header, (&action, other), &mut checks);
                for ((row, check), state) in rows.iter().zip(&checks).zip(states) {
                    if check.checked != state {
                        let checked = check.checked == Some(true);
                        open.subjects[row.range.clone()]
                            .iter_mut()
                            .for_each(|s| s.checked = checked);
                    }
                    if let (Some(path), Some((_, Entry::Folder { open: Some(open) }))) =
                        (&row.folder, check.entry)
                    {
                        _ = if open {
                            self.folded.remove(path)
                        } else {
                            self.folded.insert(path.clone())
                        };
                    }
                }
                chosen.map(|action| if action { Choice::Action } else { Choice::Other })
            }
            Choices::Choose(action, other) => {
                let chosen =
                    ui::modal::choice(ui, &mut visible, (title, detail), (action, other), &mut []);
                chosen.map(|action| if action { Choice::Action } else { Choice::Other })
            }
            Choices::Pick(action) => {
                let action = action.clone();
                pick(ui, &mut visible, open, &action).then_some(Choice::Action)
            }
            Choices::WithCheck(action, check) => {
                let check = (check.as_str(), &mut open.checked);
                ui::modal::with_check(ui, &mut visible, (title, detail), action, check)
                    .then_some(Choice::Action)
            }
        };
        let keys = |checked: bool| {
            let subjects = open.subjects.iter().filter(|s| s.checked == checked);
            subjects.map(|s| s.key.clone()).collect()
        };
        let reply = choice.map(|choice| Reply {
            choice,
            subjects: keys(true),
            unchecked: keys(false),
            asks_to_save: open.asks_to_save(),
            checked: open.checked,
        });
        if !visible || reply.is_some() {
            self.last_reply = self.open.take().zip(reply).map(|(c, reply)| (c.prompt, reply));
            if !self.waiting.is_empty() || self.last_reply.is_some() {
                ui.ctx().request_repaint();
            }
        }
    }

    /// Removes the last reply where it answers a prompt of `P`.
    pub(crate) fn take<P: Any>(&mut self) -> Option<(P, Reply)> {
        let (prompt, reply) = self.last_reply.take_if(|(p, _)| p.is::<P>())?;
        Some((*prompt.downcast().ok()?, reply))
    }
}

/// A row of the tree of a list's subjects.
struct Row {
    name: String,
    entry: Option<(usize, Entry)>,
    /// The path of the folder that the row shows.
    folder: Option<String>,
    range: Range<usize>,
}

/// Splits `subject` into folders and a name.
fn parts(subject: &Subject) -> Vec<&str> {
    match subject.untitled {
        true => vec![&subject.label],
        false => subject.label.split('/').collect(),
    }
}

/// Sorts the list of `confirmation` and gives the folders that start closed.
///
/// The list is sorted so that each folder's subjects lie together, with its folders before its files and the
/// untitled tabs last. An untitled tab starts unchecked, so that saving it is a choice. The folders start closed where
/// the open tree has more than 8 rows.
fn fold(confirmation: &mut Confirmation) -> BTreeSet<String> {
    let subjects = &mut confirmation.subjects;
    if confirmation.list.is_none() || subjects.len() < 2 {
        return BTreeSet::new();
    }
    subjects.sort_by_cached_key(|subject| {
        let parts = parts(subject);
        let ends =
            parts.iter().enumerate().map(|(at, &part)| (at + 1 == parts.len(), part.to_owned()));
        (subject.untitled, ends.collect::<Vec<_>>())
    });
    subjects.iter_mut().filter(|s| s.untitled).for_each(|s| s.checked = false);
    let rows = tree(subjects, &BTreeSet::new());
    match rows.len() + 1 > 8 {
        true => rows.into_iter().filter_map(|row| row.folder).collect(),
        false => BTreeSet::new(),
    }
}

/// Lays out `subjects` as rows under the root.
///
/// A folder of every subject has no row. A chain of folders, of which each contains only the next, makes one row.
fn tree(subjects: &[Subject], folded: &BTreeSet<String>) -> Vec<Row> {
    let parts: Vec<Vec<&str>> = subjects.iter().map(parts).collect();
    let shared = |k: usize, range: Range<usize>| {
        range.clone().all(|i| parts[i].len() > k + 1 && parts[i][k] == parts[range.start][k])
    };
    let mut rows = Vec::new();
    let mut stack =
        vec![(0..subjects.len(), (0..).find(|&k| !shared(k, 0..subjects.len())).unwrap_or(0), 0)];
    while let Some((range, k, depth)) = stack.pop() {
        let at = range.start;
        if at == range.end {
            continue;
        }
        let part = &parts[at];
        if part.len() == k + 1 {
            let entry = Some((depth, Entry::File { tag: subjects[at].tag }));
            rows.push(Row { name: part[k].to_owned(), entry, folder: None, range: at..at + 1 });
            stack.push((at + 1..range.end, k, depth));
            continue;
        }
        let end = (at..range.end).find(|&i| parts[i].len() == k + 1 || parts[i][k] != part[k]);
        let end = end.unwrap_or(range.end);
        let deep = (k + 1..).find(|&d| !shared(d, at..end)).unwrap_or(k + 1);
        let path = part[..deep].join("/");
        let open = !folded.contains(&path);
        let entry = Some((depth, Entry::Folder { open: Some(open) }));
        let name = part[k..deep].join("/");
        rows.push(Row { name, entry, folder: Some(path), range: at..end });
        stack.push((end..range.end, k, depth));
        if open {
            stack.push((at..end, deep, depth + 1));
        }
    }
    rows
}

/// Shows the form that picks one of the folders of `confirmation`, and gives whether its action was pressed.
fn pick(ui: &mut Ui, open: &mut bool, confirmation: &mut Confirmation, action: &str) -> bool {
    use ui::tree::{Entry, Highlight, Marks};
    let title = (confirmation.title.as_str(), confirmation.detail.as_str());
    let subjects = &mut confirmation.subjects;
    ui::modal::form(ui, open, title, (action, None), |ui| {
        ui::modal::choices(ui, |ui| {
            let mut picked = None;
            for (at, subject) in subjects.iter().enumerate() {
                let highlight = match subject.checked {
                    true => Highlight::Selected { active: false },
                    false => Highlight::None,
                };
                let entry = Entry::Folder { open: None };
                let marks = Marks::default();
                let (row, _) = ui::tree::entry(ui, highlight, 0, entry, &subject.label, marks);
                if row.clicked() {
                    picked = Some(at);
                }
            }
            if let Some(picked) = picked {
                subjects.iter_mut().enumerate().for_each(|(at, s)| s.checked = at == picked);
            }
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discard(path: &str) -> Confirmation {
        let choices = Choices::Confirm("Discard".into());
        Confirmation::new(crate::window::Unsaved::Discard, "Discard unsaved changes?", "", choices)
            .with_list("", Choices::Choose("Save".into(), "Don't Save".into()))
            .about([Subject::new(path, path)])
    }

    fn screenshot(modal: &mut Modal) -> ui::testing::Screenshot {
        let screen = ui::testing::Screen::new(egui::vec2(800.0, 600.0));
        screen.draw(Vec::new(), |ui| modal.show(ui));
        screen.draw(Vec::new(), |ui| modal.show(ui))
    }

    #[test]
    fn two_discards_asked_in_one_frame_show_one_list_of_both() {
        let mut modal = Modal::default();
        modal.confirm(discard("a.txt"));
        modal.confirm(discard("b.txt"));
        let shot = screenshot(&mut modal);
        assert_eq!(shot.count("Save changes to 2 tabs?"), 1, "{shot:?}");
        assert!(shot.has("a.txt") && shot.has("b.txt"), "{shot:?}");
        assert!(shot.has("Save Checked") && shot.has("Don't Save"), "{shot:?}");
        assert!(!shot.has("Discard unsaved changes?"), "{shot:?}");
    }

    #[test]
    fn one_discard_shows_its_plain_prompt() {
        let mut modal = Modal::default();
        modal.confirm(discard("a.txt"));
        let shot = screenshot(&mut modal);
        assert!(shot.has("Discard unsaved changes?") && shot.has("Discard"), "{shot:?}");
        assert!(!shot.has("Save Checked"), "{shot:?}");
    }

    fn save_list(paths: &[&str]) -> (ui::testing::Screen, Modal) {
        let mut modal = Modal::default();
        paths.iter().for_each(|path| modal.confirm(discard(path)));
        (ui::testing::Screen::new(egui::vec2(800.0, 600.0)), modal)
    }

    fn draw(
        screen: &ui::testing::Screen,
        modal: &mut Modal,
        events: Vec<egui::Event>,
    ) -> ui::testing::Screenshot {
        screen.draw(events, |ui| modal.show(ui));
        screen.draw(Vec::new(), |ui| modal.show(ui))
    }

    #[test]
    fn a_folder_bears_a_bar_while_only_some_of_its_files_are_checked() {
        let (screen, mut modal) = save_list(&["a/x.rs", "a/y.rs", "b/z.rs"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        let shot = draw(&screen, &mut modal, shot.click("x.rs"));
        let barred = |name: &str| {
            let row = shot.find(name).rect.y_range();
            shot.rects().any(|r| r.rect.height() == 1.5 && row.contains(r.rect.center().y))
        };
        assert!(barred("a") && !barred("b"), "{shot:?}");
        assert!(shot.has("Save changes to 2 of 3 tabs?"), "{shot:?}");
    }

    #[test]
    fn a_click_on_a_partial_folder_checks_all_of_it_and_another_unchecks_it() {
        let (screen, mut modal) = save_list(&["a/x.rs", "a/y.rs", "b/z.rs"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        let shot = draw(&screen, &mut modal, shot.click("x.rs"));
        let shot = draw(&screen, &mut modal, shot.click("a"));
        assert!(shot.has("Save changes to 3 tabs?"), "{shot:?}");
        let shot = draw(&screen, &mut modal, shot.click("a"));
        assert!(shot.has("Save changes to 1 of 3 tabs?"), "{shot:?}");
    }

    #[test]
    fn the_root_checks_or_unchecks_the_whole_list() {
        let (screen, mut modal) = save_list(&["a/x.rs", "b/y.rs"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        let shot = draw(&screen, &mut modal, shot.click("All tabs"));
        assert!(shot.has("Save changes to 0 of 2 tabs?"), "{shot:?}");
        let shot = draw(&screen, &mut modal, shot.click("y.rs"));
        let shot = draw(&screen, &mut modal, shot.click("All tabs"));
        assert!(shot.has("Save changes to 2 tabs?"), "{shot:?}");
    }

    #[test]
    fn untitled_tabs_start_unchecked_at_the_root_under_their_tabs_titles() {
        let mut modal = Modal::default();
        modal.confirm(discard("a/x.rs"));
        let mut draft = discard(&paths::untitled_path("Untitled 2"));
        draft.subjects[0].label = "draft".into();
        modal.confirm(draft);
        let shot = screenshot(&mut modal);
        assert!(shot.has("Save changes to 1 of 2 tabs?"), "{shot:?}");
        assert!(shot.has("draft") && !shot.has("Untitled 2"), "{shot:?}");
        assert!(shot.position("x.rs") < shot.position("draft"), "{shot:?}");
        let left = |name: &str| shot.find(name).rect.left();
        assert_eq!(left("draft"), left("a"), "{shot:?}");
    }

    #[test]
    fn a_chain_of_lone_folders_shows_as_one_row_that_checks_as_a_whole() {
        let (screen, mut modal) = save_list(&["src/a/x.rs", "src/a/y.rs", "b.rs"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        assert!(shot.has("src/a") && !shot.has("src"), "{shot:?}");
        let shot = draw(&screen, &mut modal, shot.click("src/a"));
        assert!(shot.has("Save changes to 1 of 3 tabs?"), "{shot:?}");
    }

    #[test]
    fn a_folder_with_files_of_its_own_beside_one_folder_keeps_its_own_row() {
        let (screen, mut modal) = save_list(&["src/a/x.rs", "src/y.rs", "b.rs"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        assert!(shot.has("src") && shot.has("a") && !shot.has("src/a"), "{shot:?}");
    }

    #[test]
    fn a_list_in_one_folder_shows_its_files_flat() {
        let (screen, mut modal) = save_list(&["many/a.txt", "many/b.txt"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        assert!(shot.has("a.txt") && shot.has("b.txt"), "{shot:?}");
        assert!(!shot.has("many"), "{shot:?}");
    }

    #[test]
    fn a_long_list_starts_with_its_folders_closed() {
        let paths: Vec<String> = (0..9).map(|n| format!("{}/f{n}.rs", n % 2)).collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let (screen, mut modal) = save_list(&paths);
        let shot = draw(&screen, &mut modal, Vec::new());
        assert!(shot.has("0") && !shot.has("f0.rs"), "{shot:?}");
    }

    #[test]
    fn a_click_on_a_folders_caret_closes_it_and_keeps_its_box() {
        let (screen, mut modal) = save_list(&["a/x.rs", "b/y.rs"]);
        let shot = draw(&screen, &mut modal, Vec::new());
        let caret = shot.find("a").rect.left_center() - egui::vec2(30.0, 0.0);
        let shot = draw(&screen, &mut modal, ui::testing::click(caret));
        assert!(!shot.has("x.rs") && shot.has("y.rs"), "{shot:?}");
        assert!(shot.has("Save changes to 2 tabs?"), "{shot:?}");
    }

    #[test]
    fn a_window_that_asks_whether_to_discard_a_change_stays_idle() {
        use crate::testing::{assert_window_idle, frames, opened_in, retype};
        let (screen, mut app) = opened_in("rest-modal", &[("a.txt", "a\n")], "a.txt");
        retype(&mut app.text("a.txt"), "typed\n");
        let close = ui::testing::key(egui::Key::W, egui::Modifiers::COMMAND);
        let shot = frames(&screen, &mut app, vec![vec![close]]);
        assert!(shot.has("Discard unsaved changes?"), "{shot:?}");
        assert_window_idle(&screen, &mut app);
    }
}
