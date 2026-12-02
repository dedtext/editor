//! The status line's items of git.
//!
//! The branch is muted at rest. The counts of commits behind and ahead of its upstream show only where they are not
//! zero, behind in `warn` and ahead in the accent. A rebase or a merge under way takes the branch's place in purple,
//! because a person must finish it before anything else. A branch switch shows the new name after a ring, which fills
//! with the files that git has written.

use std::sync::Arc;

use egui::{FontId, Galley, Response, Ui, Vec2};

use super::{Lead, foot, inset, opened, word_padding};
use crate::theme::{HINT, SMALL, Theme};
use crate::{icon, link, theme};

/// The branch of the repository of the file shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Branch<'a> {
    /// The branch's name, or the short hash of a detached head.
    pub name: &'a str,
    /// The commits of the upstream that the branch does not have.
    pub behind: usize,
    /// The commits of the branch that the upstream does not have.
    pub ahead: usize,
    /// What git is in the middle of, such as `Rebasing 3/7`.
    pub operation: Option<&'a str>,
    /// The new branch's name and the percentage done during a switch.
    pub switching: Option<(&'a str, Option<u8>)>,
}

/// Shows `branch` and gives the response of a click on it.
pub fn branch(ui: &mut Ui, branch: &Branch) -> Response {
    let t = theme(ui);
    let (words, color) = match (branch.switching, branch.operation) {
        (Some((name, _)), _) => (format!("Switching to {name}"), t.muted),
        (None, Some(operation)) => (operation.to_string(), t.conflicted()),
        (None, None) => (branch.name.to_string(), t.muted),
    };
    let font = FontId::proportional(HINT);
    let mut parts = vec![(ui.painter().layout_no_wrap(words, font, color), 0.0)];
    if branch.switching.is_none() {
        parts.extend(distance(ui, branch.behind, branch.ahead));
    }
    let lead = match branch.switching {
        Some((_, percentage)) => Lead::Ring(percentage),
        None => Lead::Glyph(icon::GIT_BRANCH, color),
    };
    super::item(ui, lead, parts, false)
}

/// Lays out the counts behind and ahead that are not zero.
///
/// Behind is in `warn` and ahead in the accent. An arrow stands a little apart from its count, and a gap apart from
/// the part before it.
pub(crate) fn distance(ui: &Ui, behind: usize, ahead: usize) -> Vec<(Arc<Galley>, f32)> {
    let t = theme(ui);
    let font = FontId::proportional(HINT);
    let layout = |text: String, color| ui.painter().layout_no_wrap(text, font.clone(), color);
    let counts = [("↓", behind, t.warn), ("↑", ahead, t.accent)];
    let shown = counts.into_iter().filter(|(_, count, _)| *count > 0);
    let pairs = shown.map(|(arrow, count, color)| {
        [(layout(arrow.into(), color), t.gap), (layout(count.to_string(), color), 2.0)]
    });
    pairs.flatten().collect()
}

/// The state in git of the file shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// The counts of lines since the last commit and of the changes that are staged.
    Changed {
        added: usize,
        removed: usize,
        staged: usize,
        changes: usize,
    },
    Untracked,
    Conflict,
}

impl FileState {
    /// Words how much of the file is staged, or nothing where none is.
    fn word(self) -> String {
        match self {
            FileState::Changed { staged: 0, .. } => String::new(),
            FileState::Changed { staged, changes, .. } if staged < changes => {
                format!("Staged {staged}/{changes}")
            }
            FileState::Changed { .. } => "Staged".into(),
            FileState::Untracked => "Untracked".into(),
            FileState::Conflict => "Conflict".into(),
        }
    }
}

/// Shows the state of a file after its branch and a dot, and gives the response of a click on the state.
///
/// The counts are as dense as the arrows of the branch.
pub fn file(ui: &mut Ui, state: FileState) -> Response {
    let t = theme(ui);
    let font = FontId::proportional(HINT);
    let layout = |text: String, color| ui.painter().layout_no_wrap(text, font.clone(), color);
    let mut parts = Vec::new();
    if let FileState::Changed { added, removed, .. } = state {
        for (count, gain) in crate::diff::counts(added, removed) {
            let before = if parts.is_empty() { 0.0 } else { t.gap * 0.5 };
            parts.push((layout(count, if gain { t.success } else { t.danger }), before));
        }
    }
    let color = match state {
        FileState::Changed { .. } => t.muted,
        FileState::Untracked => t.subtle,
        FileState::Conflict => t.conflicted(),
    };
    let word = state.word();
    if !word.is_empty() {
        let before = if parts.is_empty() { 0.0 } else { t.gap };
        parts.push((layout(word, color), before));
    }
    ui.spacing_mut().item_spacing.x = 0.0;
    crate::hint(ui, "·");
    ui.add_space(t.gap);
    super::item(ui, Lead::Nothing, parts, false)
}

/// The commit that last changed a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Commit<'a> {
    pub subject: &'a str,
    /// The files that the commit changed, and the lines that it added and removed in them.
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    /// The commit's full hash.
    pub hash: &'a str,
    /// Whether the repository's remote is a host whose page of the commit can be linked to.
    pub linked: bool,
}

/// The request of a click on the note of a commit, or in the commit's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitPick {
    /// The card opened, and needs the commit's details where it has none.
    Opened,
    CopyHash,
    CopyLink,
}

/// Shows `note` and the card of `commit` once the note is clicked.
pub fn commit(ui: &mut Ui, note: &str, commit: Option<&Commit>) -> Option<CommitPick> {
    let response = crate::button::status(ui, note);
    let t = theme(ui);
    let picked =
        opened(ui, &response, ((t.row * 14.0).round(), 0.0), |_| true, |ui| card(ui, commit));
    picked.or(response.clicked().then_some(CommitPick::Opened))
}

/// Draws the card of `commit`: the subject over the counts, then the hash and the links that copy the hash or a link.
fn card(ui: &mut Ui, commit: Option<&Commit>) -> Option<CommitPick> {
    let t = theme(ui);
    let Vec2 { x: across, y: down } = word_padding(&t);
    let Some(commit) = commit else {
        inset(ui, (across, down, down), |ui| _ = crate::spinner(ui));
        return None;
    };
    inset(ui, (across, down, down), |ui| {
        let subject = egui::RichText::new(commit.subject).size(HINT).family(theme::semibold());
        ui.add(egui::Label::new(subject.color(t.text)).wrap());
        ui.add_space(t.gap * 0.5);
        ui.add(egui::Label::new(counts(&t, commit)).wrap());
    });
    let mut picked = None;
    foot(ui, |ui| {
        let short: String = commit.hash.chars().take(8).collect();
        ui.label(egui::RichText::new(short).font(FontId::monospace(SMALL)).color(t.muted));
        if link::action_link(ui, "Copy Hash").clicked() {
            picked = Some(CommitPick::CopyHash);
        }
        if commit.linked && link::action_link(ui, "Copy Link").clicked() {
            picked = Some(CommitPick::CopyLink);
        }
    });
    picked
}

/// Lays out the counts of `commit`, such as `3 files +221 −3`.
fn counts(t: &Theme, commit: &Commit) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let format = |color| egui::TextFormat::simple(FontId::proportional(HINT), color);
    let files =
        if commit.files == 1 { "1 file".to_string() } else { format!("{} files", commit.files) };
    job.append(&files, 0.0, format(t.muted));
    job.append(&format!("+{}", commit.added), t.gap, format(t.success));
    job.append(&format!("−{}", commit.removed), t.gap * 0.5, format(t.danger));
    job
}

#[cfg(test)]
mod tests {
    use crate::fixtures::WINDOW;
    use crate::testing::Screen;

    use super::*;

    #[test]
    fn a_branch_in_step_with_its_upstream_shows_its_name_alone() {
        let screen = Screen::new(WINDOW);
        let at = Branch { name: "main", ..Branch::default() };
        let shot = screen.draw(Vec::new(), |ui| _ = branch(ui, &at));
        assert!(shot.has("main") && !shot.has("↓") && !shot.has("↑"), "{shot:?}");
    }

    #[test]
    fn a_branch_shows_behind_in_warn_before_ahead_in_the_accent() {
        let screen = Screen::new(WINDOW);
        let at = Branch { name: "feat", behind: 1, ahead: 2, ..Branch::default() };
        let shot = screen.draw(Vec::new(), |ui| _ = branch(ui, &at));
        let t = crate::Theme::dark();
        let (down, up) = (shot.text_shape("↓"), shot.text_shape("↑"));
        assert!(down.pos.x < up.pos.x);
        let color = |text: &str| shot.text_shape(text).galley.job.sections[0].format.color;
        assert_eq!(color("↓"), t.warn);
        assert_eq!(color("2"), t.accent);
    }

    #[test]
    fn a_rebase_shows_in_place_of_the_branch_in_purple() {
        let screen = Screen::new(WINDOW);
        let at = Branch { name: "feat", operation: Some("Rebasing 3/7"), ..Branch::default() };
        let shot = screen.draw(Vec::new(), |ui| _ = branch(ui, &at));
        assert!(shot.has("Rebasing 3/7") && !shot.has("feat"), "{shot:?}");
        let color = shot.text_shape("Rebasing 3/7").galley.job.sections[0].format.color;
        assert_eq!(color, crate::Theme::dark().conflicted());
    }

    #[test]
    fn a_switch_shows_the_branch_that_it_goes_to_in_place_of_the_branch_and_its_counts() {
        let screen = Screen::new(WINDOW);
        let switching = Some(("spike", Some(40)));
        let at = Branch { name: "main", ahead: 2, switching, ..Branch::default() };
        let shot = screen.draw(Vec::new(), |ui| _ = branch(ui, &at));
        assert!(shot.has("Switching to spike"), "{shot:?}");
        assert!(!shot.has("main") && !shot.has("↑"), "{shot:?}");
        assert!(!shot.has(icon::GIT_BRANCH), "{shot:?}");
    }

    fn drawn_words(state: FileState) -> Vec<(String, egui::Color32)> {
        let screen = Screen::new(WINDOW);
        let shot = screen.draw(Vec::new(), |ui| _ = file(ui, state));
        shot.texts.iter().skip(1).map(|text| (text.text.clone(), text.color)).collect()
    }

    #[test]
    fn a_file_shows_its_counts_and_how_many_of_its_changes_are_staged() {
        let t = crate::Theme::dark();
        let words =
            |staged| drawn_words(FileState::Changed { added: 5, removed: 2, staged, changes: 2 });
        let counts = [("+5".to_string(), t.success), ("−2".to_string(), t.danger)];
        assert_eq!(words(0), counts);
        assert_eq!(words(1)[2], ("Staged 1/2".into(), t.muted));
        assert_eq!(words(2)[2], ("Staged".into(), t.muted));
        assert_eq!(drawn_words(FileState::Untracked), [("Untracked".into(), t.subtle)]);
        assert_eq!(drawn_words(FileState::Conflict), [("Conflict".into(), t.conflicted())]);
    }

    #[test]
    fn a_click_on_a_commits_note_opens_its_card_with_its_counts_and_hash() {
        let screen = Screen::new(WINDOW);
        let shown = Commit {
            subject: "Draw the band's foot",
            files: 3,
            added: 221,
            removed: 3,
            hash: "7965ad04c0ffee",
            linked: true,
        };
        let mut picks = Vec::new();
        let mut draw = |events| {
            screen
                .draw(events, |ui| picks.extend(commit(ui, "Mira Chen · 2 days ago", Some(&shown))))
        };
        let shot = draw(Vec::new());
        draw(shot.click("Mira Chen · 2 days ago"));
        let shot = draw(Vec::new());
        assert!(shot.has("Draw the band's foot") && shot.has("7965ad04"), "{shot:?}");
        assert!(shot.starts("3 files") && shot.has("Copy Link"), "{shot:?}");
        assert_eq!(picks, [CommitPick::Opened]);
    }
}
