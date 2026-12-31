//! A code editor with numbered, colored lines, diagnostics and find.

pub(crate) mod color;
pub use color::Styles;
pub(crate) use color::{SIDE as SWATCH_SIDE, picked_swatch, swatch};
mod complete;
pub use complete::{Completion, CompletionCause, CompletionKind, Completions, in_name};
mod context;
pub(crate) mod find;
pub use find::{FindRequests, FindResults, Found, ReplaceAll, Search, request as request_find};
mod hover;
mod html;
mod image;
mod inlay;
mod lines;
mod links;
pub use html::first_media;
pub use image::{CodeFence, ImageState, Images, Request, media_name};
pub use links::{headings, links};
mod query;
pub mod recall;
mod scrollbar;
#[cfg(test)]
mod tests;
mod view;
pub mod workspace_search;

pub use query::Query;
pub use view::{Lexing, Runs};

use lex::lines::{Rules, Side, sides};
use lex::{Fences, Lang, Lexed, Token};

use std::ops::Range;
use std::sync::Arc;

use egui::epaint::StrokeKind;
use egui::text::{CharIndex, LayoutJob, TextFormat};
use egui::text_selection::visuals::paint_text_cursor;
use egui::{
    Align, Align2, Color32, Context, CursorIcon, FontFamily, FontId, Galley, Id, Label, Layout,
    Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};
use ropey::Rope;

use crate::markup::append;
use crate::menu::MenuItem;
use crate::run_state::RunState;
use crate::squiggle;
use crate::theme::{self, BODY, CODE, GUTTER, HINT, SMALL, SUBTITLE, Theme, theme};

/// The settings of a code editor besides its text, selection and runs.
///
/// [`CodeEditor::show`] draws a text with them, as egui's `TextEdit` draws a text with its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodeEditor {
    /// The language of the coloring, `None` for text without coloring.
    pub lang: Option<Lang>,
    /// The rules for whole lines, such as the comment mark that Cmd+/ toggles and the width of an indent.
    pub rules: Rules,
    /// Where its text is CSS.
    pub styles: Styles,
    /// Whether the first line names the columns.
    pub header: bool,
    /// The colored and marked ranges by char.
    pub regions: Arc<Vec<(Range<usize>, Meaning)>>,
    /// A char to scroll to the middle of the page this frame.
    pub reveal: Option<usize>,
    /// The fractional zero-based line to scroll to the top this frame.
    pub scroll_to: Option<f32>,
    pub keys: Vec<LineKey>,
    /// Whether the text is read-only.
    pub fixed: bool,
    /// The names by char, shared as `regions` is.
    pub names: Arc<Vec<NameSpan>>,
    /// Whether Cmd+click on a word that is none of `names` goes to its definition.
    pub definitions: bool,
    /// Whether the menu of a right click on a name offers to rename it.
    pub renames: bool,
    /// Whether the server cannot answer yet.
    ///
    /// It mutes Go to Definition and Rename Symbol…, shows the first of them waiting, and leaves Cmd+click and F12 inert.
    pub waiting: bool,
    /// The completions of the word at the caret.
    pub completions: Option<Completions>,
    /// Whether a name typed in a string or a comment asks for completions, as in a format whose names are strings.
    pub completes_strings: bool,
    /// The first line of a text within a file and the file's line count.
    ///
    /// The text's lines are numbered as the file's, and the text is a block as tall as its lines, like a notebook cell.
    pub within: Option<(usize, usize)>,
    pub bands: Vec<Band>,
    /// The chars of the matches in a text that is part of a whole that [`find`] searches.
    pub found: Option<Vec<Range<usize>>>,
    /// The results of the last frame's [`CodeResponse::find_requests`] that have arrived.
    pub find_results: FindResults,
    /// The caller's own actions that a right click offers after the line's.
    ///
    /// Each group is ruled apart from the next. The one picked is reported as [`CodeResponse::picked_action`] by its
    /// place among all of them in order, such as an action on a notebook's cell.
    pub actions: Vec<Vec<MenuItem>>,
    /// The caller's actions that a right click offers after the edits.
    pub last_actions: Vec<Vec<MenuItem>>,
    /// The width at the right of the first row that the caller draws over.
    ///
    /// The first row wraps short of that width, and the later rows take the whole width.
    pub first_room: f32,
    /// The chars that a status under the pointer points at.
    ///
    /// They cause a notebook cell's `stale`, such as a changed name, in that cell and the cell that changed the name.
    pub pointing: Vec<Range<usize>>,
    /// The hints that a server puts between chars, such as a name's type, in the order of their chars.
    pub inlays: Arc<Vec<Inlay>>,
    /// The text that would follow the caret, drawn in place without being part of the text.
    pub ghost: Option<Ghost>,
    /// The chars whose hover was requested from a server that has not answered yet.
    pub hovering: Option<Range<usize>>,
    /// The chars that the hover card under the pointer describes.
    pub hovered: Option<Range<usize>>,
    /// The span whose card a key opened wherever the pointer is.
    pub described: Option<Range<usize>>,
    /// Whether every space and tab is marked.
    pub whitespace: bool,
    /// What a line too long for the view does.
    pub long_lines: LongLines,
    /// The runs of lines that differ from git's last commit, in the order of their lines.
    ///
    /// Each is marked in the gutter right of its numbers. A block of a file, such as a notebook's cell, marks none.
    pub changes: Arc<Vec<Change>>,
}

/// A run of lines that differs from git's last commit.
///
/// It is an addition where `old` is empty, a deletion where `lines` is empty, and a modification otherwise.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    /// The lines from 0 of the text that were added or modified.
    pub lines: Range<usize>,
    /// The lines before the change in place of `lines`, without their line ends, and empty where lines were only added.
    pub old: Vec<String>,
    /// Whether the change is in git's index already. Its mark is then an outline.
    pub staged: bool,
}

/// A hint of a server that is drawn before a char as if it were text, without being part of the text.
#[derive(Debug, Clone, PartialEq)]
pub struct Inlay {
    /// The char that the hint is drawn before, or one past the last char at the end of the text.
    pub at: usize,
    pub label: String,
    pub kind: InlayKind,
    /// Whether the hint may drop below a line that has no room for it, or else is given up there.
    pub droppable: bool,
    /// Whether the hint shows only on request, because it is true but seldom needed.
    ///
    /// Such a hint never drops below its line, so the lines do not move when it shows. A full row gives it up first.
    pub peek: bool,
}

/// The way that a line too long for its view is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LongLines {
    /// The line wraps onto as many rows as it needs.
    #[default]
    Wrap,
    /// The view scrolls sideways to show a line past the right edge.
    ///
    /// Every hint then stays in its line, since no row is too full for one.
    Scroll,
}

/// The kind of inlay hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlayKind {
    /// The type of the name before it.
    Type,
    /// The name of the parameter that the argument after it is given to.
    Parameter,
    Other,
}

/// Text that would follow the caret, such as the rest of a completion or the parameters of a call still to come.
#[derive(Debug, Clone, PartialEq)]
pub struct Ghost {
    /// The char that the text is drawn before.
    pub at: usize,
    pub text: String,
    /// The chars of the argument being typed.
    pub active: Option<Range<usize>>,
}

/// Lines of the text that are a notebook's cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    /// The lines from 0 from its first through its last that is not blank.
    pub lines: Range<usize>,
    /// Whether the caret is in the band.
    pub current: bool,
    /// The state of the band's run.
    ///
    /// The words are in `danger` where the run failed, in the accent while running, in `warn` where it found a change,
    /// and in `muted` otherwise. Its glyph is in the color of the key's glyph, so a pass is in `success` though its
    /// words are muted. A ready status has no glyph. A count in brackets that starts the words, such as a notebook
    /// cell's `[7]`, is in the code's face, and so is a time after it, such as `[*] 15s`.
    pub status: Option<(RunState, String)>,
    /// Whether the status is from the text before its last change.
    pub faded: bool,
}

/// A key next to a line in the gutter of an editor.
#[derive(Debug, Clone, PartialEq)]
pub struct LineKey {
    pub line: usize,
    pub label: String,
    /// Its action's glyph.
    pub glyph: &'static str,
    /// The label of another right-click action for the line.
    pub alternate: Option<String>,
    pub state: RunState,
    /// Whether the result is from the text before its last change.
    pub faded: bool,
    /// The note that the pointer on the key shows, such as the state of what the key started, or none where empty.
    pub note: String,
    /// The groups of actions of the key's own menu.
    ///
    /// Where there are any, the menu offers these in place of the label and alternate. The one picked is reported as
    /// [`CodeResponse::key_action`] by its place among all of them in order.
    pub actions: Vec<Vec<MenuItem>>,
    /// Whether a click opens the key's menu.
    pub menu: bool,
}

impl LineKey {
    pub fn new(line: usize, label: impl Into<String>) -> LineKey {
        LineKey {
            line,
            label: label.into(),
            glyph: crate::icon::PLAY,
            alternate: None,
            state: RunState::Ready,
            faded: false,
            note: String::new(),
            actions: Vec::new(),
            menu: false,
        }
    }
}

/// A name that the caller of an editor documents.
#[derive(Debug, Clone, PartialEq)]
pub struct NameSpan {
    pub range: Range<usize>,
    pub doc: Option<Arc<HoverDoc>>,
    /// Whether Cmd+click (Ctrl+click elsewhere) or F12 goes to its definition.
    pub goes: bool,
    /// Whether it is where the name is defined, so that its menu does not offer Go to Definition.
    pub defines: bool,
    /// Whether it comes from a library outside the project, so that its menu does not offer Rename Symbol….
    pub foreign: bool,
    /// Whether it is a link, so that its menu offers Open Link.
    pub link: bool,
}

impl NameSpan {
    /// Makes a span of `range` that goes to its definition and has no doc.
    pub fn going(range: Range<usize>) -> NameSpan {
        NameSpan { range, doc: None, goes: true, defines: false, foreign: false, link: false }
    }

    /// Makes a span of `range` that opens a link and cannot be renamed.
    pub fn link(range: Range<usize>) -> NameSpan {
        NameSpan { foreign: true, link: true, ..NameSpan::going(range) }
    }
}

/// A server's words about a name under the pointer, drawn in a card under the name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HoverDoc {
    /// The type or signature that heads the card, such as `def scale(v: Vec) -> float`.
    pub header: String,
    /// The language that the header is colored as.
    pub lang: Option<Lang>,
    /// The documentation under the header, as Markdown.
    pub doc: String,
    /// The parts of the card's foot.
    pub foot: Vec<FootPart>,
    /// The muted text after the header, such as the size `1,204 × 6` of the name's value in a running program.
    pub note: String,
    /// The first rows of the name's value in a running program.
    pub sample: Option<Arc<crate::table::Sample>>,
    /// Whether the note and the sample may no longer match the code.
    pub faded: bool,
}

/// A part of a card's foot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FootPart {
    pub text: String,
    pub href: Option<String>,
}

/// The meaning of a range of the text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Meaning {
    /// An error, with its reason shown on hover.
    Error(Explanation),
    /// Advice, with its reason shown on hover.
    Warning(Explanation),
    /// Information about the code.
    Info(Explanation),
    /// A hint that the code could be better.
    Hint(Explanation),
    /// The name of a kind.
    Kind,
    Function,
    Builtin,
    Module,
    Constant,
    Field,
}

impl Meaning {
    fn token(&self) -> Option<Token> {
        match self {
            Meaning::Kind => Some(Token::Type),
            Meaning::Function => Some(Token::Function),
            Meaning::Builtin => Some(Token::Builtin),
            Meaning::Module => Some(Token::Module),
            Meaning::Constant => Some(Token::Number),
            Meaning::Error(_)
            | Meaning::Warning(_)
            | Meaning::Info(_)
            | Meaning::Hint(_)
            | Meaning::Field => None,
        }
    }

    /// Splits out a finding's severity and reason, or none where the meaning only colors the text.
    pub fn finding(&self) -> Option<(Severity, &Explanation)> {
        match self {
            Meaning::Error(why) => Some((Severity::Error, why)),
            Meaning::Warning(why) => Some((Severity::Warning, why)),
            Meaning::Info(why) => Some((Severity::Info, why)),
            Meaning::Hint(why) => Some((Severity::Hint, why)),
            _ => None,
        }
    }

    /// Borrows a finding's reason mutably, or none where the meaning only colors the text.
    pub fn finding_mut(&mut self) -> Option<&mut Explanation> {
        match self {
            Meaning::Error(why)
            | Meaning::Warning(why)
            | Meaning::Info(why)
            | Meaning::Hint(why) => Some(why),
            _ => None,
        }
    }
}

/// The severity of a finding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    #[default]
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    /// Wraps `why` in the meaning that a finding of this severity has.
    pub fn meaning(self, why: Explanation) -> Meaning {
        match self {
            Severity::Error => Meaning::Error(why),
            Severity::Warning => Meaning::Warning(why),
            Severity::Info => Meaning::Info(why),
            Severity::Hint => Meaning::Hint(why),
        }
    }
}

/// A line of code that a finding sets apart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CodeLine {
    /// The words before the code, such as `Expected`.
    ///
    /// Without code they are a line of their own, set in by the spaces that they start with.
    pub label: String,
    /// The code that `code` would follow, such as `def f`. It sets the colors of `code` and is not drawn.
    pub lead: &'static str,
    pub code: String,
}

/// Why a range is wrong or advised against, then each place that the reason relates to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Explanation {
    pub headline: String,
    /// The lines of code that are set apart under the headline, each after its label, as a type and its name are.
    pub code_lines: Vec<CodeLine>,
    /// The paragraphs that explain the headline, drawn under it.
    pub detail: Vec<String>,
    pub related: Vec<Related>,
    /// Advice on how to fix the finding, drawn after the related places.
    pub help: Option<String>,
    /// The name of the rule that reported the finding, drawn at the foot of its card.
    pub code: Option<DiagnosticCode>,
    /// Whether the code is unused.
    pub unused: bool,
    /// Whether the code is deprecated.
    pub deprecated: bool,
    /// Whether the finding describes an older version of the text.
    pub stale: bool,
    /// Whether a chip at the end of its line says the finding.
    pub chip: bool,
}

impl From<String> for Explanation {
    fn from(headline: String) -> Explanation {
        Explanation { headline, ..Explanation::default() }
    }
}

impl From<&str> for Explanation {
    fn from(headline: &str) -> Explanation {
        Explanation::from(headline.to_string())
    }
}

/// The name of the rule that reported a finding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiagnosticCode {
    pub text: String,
    pub href: Option<String>,
}

/// A place that a diagnostic relates to, such as an earlier definition of the name that it is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Related {
    /// The message of the server about the place.
    pub message: String,
    /// The code that the server suggests putting there.
    pub replacements: Vec<String>,
    /// Its place as a label, file, and line and column, which a click opens, or none on the line pointed at.
    pub at: Option<(String, String, (usize, usize))>,
}

#[non_exhaustive]
pub struct CodeResponse {
    pub response: Response,
    /// Whether the undo key was pressed.
    pub undo: bool,
    pub redo: bool,
    /// The zero-based line whose gutter key action was clicked or picked from the menu this frame.
    pub keyed: Option<usize>,
    /// The keyed line whose additional context-menu action was picked.
    pub alternate: Option<usize>,
    /// Each band whose block is drawn and the block's area.
    pub blocks: Vec<(usize, Rect)>,
    /// The caller's name whose definition the person requested this frame by Cmd+click, F12 at the caret, or the menu.
    pub go_to: Option<usize>,
    /// The first char of a word whose definition the person requested this frame.
    pub definition: Option<usize>,
    /// The place among every group of [`CodeEditor::actions`] of the caller's action picked from the menu this frame.
    pub picked_action: Option<usize>,
    /// The place among the rows of [`CodeEditor::last_actions`] of the action picked from the right-click menu.
    pub picked_last: Option<usize>,
    /// The char under a right click whose menu's Rename Symbol… was picked this frame.
    pub rename: Option<usize>,
    /// The chars of the word under the pointer.
    pub hovered_word: Option<Range<usize>>,
    /// The token of the char clicked on this frame.
    pub clicked: Option<Token>,
    /// The file and the line and column of a place in a diagnostic that was clicked this frame.
    pub open: Option<(String, (usize, usize))>,
    /// The work that the editor's own find needs the caller to run off the frame.
    pub find_requests: FindRequests,
    /// The typed edits for the caller to apply in turn.
    pub edits: Edits,
    /// The whole text that replace all wrote off the frame, for the caller to take as one change before `edits`.
    pub replaced: Option<Rope>,
    /// The zero-based lines that have a row on screen.
    pub lines: Range<usize>,
    /// The zero-based line at the view's top.
    pub top_line: f32,
    /// The line that would be at the view's top once the view is scrolled to the text's end.
    pub end_line: f32,
    /// How far the view's top is from the text's start and its bottom from the text's end, in screens up to one.
    pub ends: (f32, f32),
    /// The band whose status is under the pointer.
    pub status: Option<usize>,
    /// The line of the key action picked this frame and its place in [`LineKey::actions`].
    pub key_action: Option<(usize, usize)>,
    /// The caret and why the typing of this frame asks the caller for completions there.
    pub completion_cause: Option<(usize, CompletionCause)>,
    /// The index among [`CodeEditor::completions`] of the item chosen in the list shown.
    pub completing: Option<usize>,
    /// The index among [`CodeEditor::completions`] of the item picked this frame.
    pub picked_completion: Option<usize>,
    /// The index among [`CodeEditor::changes`] of the change that the caller reverts because its key was clicked.
    pub reverted: Option<usize>,
}

/// Splices of a text.
pub type Edits = Vec<(Range<usize>, String)>;

impl CodeEditor {
    /// Shows `text` monospaced and scrolled.
    ///
    /// - Only the lines on screen are laid out, each colored by its tokens or else its language.
    /// - Lines are numbered in a gutter, the caret line in the text color and lines with errors in `danger`.
    /// - The caret line is banded and indent guides are ruled behind the text, colored as it says.
    /// - Errors are squiggled, and documented names show docs on hover.
    /// - A name with a definition is underlined under a pointing hand while Cmd (Ctrl elsewhere) is down.
    /// - Undo and redo are taken before the text sees them and reported, so the caller keeps the history.
    /// - Tab, Shift+Tab, Backspace and Cmd+/ (Ctrl+/) act on whole lines as one change.
    /// - A right click opens a menu, which separators divide into groups:
    ///   - the line's key action and its alternate, such as Run Test and Clear Output;
    ///   - Go to Definition, unless on a name's own definition or a line's key, and Rename Symbol…, unless on a name
    ///     from a library outside the project;
    ///   - Cut, Copy and Paste, or only Copy if read-only.
    /// - Cmd+F (Ctrl+F) opens find filled with the selection, and Cmd+Option+F (Ctrl+H) adds the replace row.
    ///
    /// A right click within the selection keeps the selection for the menu to act on. In find, Enter, Shift+Enter, Cmd+G
    /// and Cmd+Shift+G (F3 and Shift+F3) select and scroll to matches, which are shaded and ticked on the scrollbar.
    /// The match that the selection is on is shaded in gold. Replace all is one edit, so the caller records one change.
    ///
    /// Each line drawn is colored by `runs`, which the caller computes for its bytes.
    pub fn show(
        &self,
        ui: &mut Ui,
        text: &Rope,
        selection: &mut (usize, usize),
        runs: &dyn Runs,
    ) -> CodeResponse {
        self.show_with_blocks(ui, text, selection, runs, &mut |_, _| {})
    }

    /// Shows `text` as [`CodeEditor::show`] does.
    pub fn show_with_blocks(
        &self,
        ui: &mut Ui,
        text: &Rope,
        selection: &mut (usize, usize),
        runs: &dyn Runs,
        block: &mut dyn FnMut(&mut Ui, usize),
    ) -> CodeResponse {
        let chars = text.len_chars();
        *selection = (selection.0.min(chars), selection.1.min(chars));
        let sorted = self.regions.is_sorted_by_key(|(range, _)| range.start);
        let editor = match sorted {
            true => std::borrow::Cow::Borrowed(self),
            false => {
                let mut editor = self.clone();
                Arc::make_mut(&mut editor.regions).sort_by_key(|(range, _)| range.start);
                std::borrow::Cow::Owned(editor)
            }
        };
        view::view(ui, text, selection, &editor, runs, block)
    }
}

impl CodeEditor {
    /// Copies the editor with its hints, regions and ghost moved through `edits`.
    ///
    /// - A place at an insertion goes after the inserted chars, which extend the name before the place.
    /// - A place inside removed chars goes to their start.
    /// - A region whose chars were all removed goes, and every other region stays at least one char long.
    ///
    /// This is the rule by which the editor moves what it places, so nothing jumps when the caller's own moved places
    /// replace these in the next frame.
    fn follow_edits(&self, source: &Rope, edits: &Edits) -> CodeEditor {
        let mut text = source.clone();
        let mut splices = Vec::new();
        for (bytes, put) in edits {
            let [at, end] =
                [bytes.start, bytes.end].map(|b| text.byte_to_char(b.min(text.len_bytes())));
            splices.push((at, end, put.chars().count()));
            text.remove(at..end);
            text.insert(at, put);
        }
        let place = |c: usize, (at, end, inserted): (usize, usize, usize)| match c {
            _ if c < at => c,
            _ if c >= end => c + inserted - (end - at),
            _ => at,
        };
        let moved = |c: usize| splices.iter().fold(c, |c, &splice| place(c, splice));
        let range = |r: &Range<usize>| {
            let start = moved(r.start);
            start..moved(r.end).max(start + 1)
        };
        let mut regions = (*self.regions).clone();
        for &splice in &splices {
            let (at, end, _) = splice;
            regions.retain(|(r, _)| r.start < at || r.end > end);
            for (r, _) in &mut regions {
                let start = place(r.start, splice);
                *r = start..place(r.end, splice).max(start + 1);
            }
        }
        let inlays = self.inlays.iter().map(|i| Inlay { at: moved(i.at), ..i.clone() }).collect();
        let ghost = self.ghost.as_ref().map(|g| Ghost {
            at: moved(g.at),
            text: g.text.clone(),
            active: g.active.as_ref().map(range),
        });
        CodeEditor { inlays: Arc::new(inlays), regions: Arc::new(regions), ghost, ..self.clone() }
    }
}

/// Replaces the chars `range` of `text` with `put` and gives the char after it.
fn put(
    (text, edits): (&mut Rope, &mut Edits),
    range: Range<usize>,
    put: impl Into<String>,
) -> usize {
    let put = put.into();
    let bytes = text.char_to_byte(range.start)..text.char_to_byte(range.end);
    if range.is_empty() && put.is_empty() {
        return range.start;
    }
    text.remove(range.clone());
    text.insert(range.start, &put);
    let end = text.byte_to_char(bytes.start + put.len());
    edits.push((bytes, put));
    end
}

/// The chars of the matches of a find in order.
pub type Matches = Arc<Vec<Range<usize>>>;

/// The matches of a find in one frame and what its keys and bar did.
#[derive(Default)]
#[non_exhaustive]
pub struct Finding {
    pub matches: Matches,
    /// The index of the match selected.
    pub current: Option<usize>,
    /// The char that a step asks to reveal.
    pub reveal: Option<usize>,
    /// The replacements as splices of bytes.
    pub edits: Edits,
    /// The whole text that a replace of every match wrote off the frame, in place of splices.
    pub replaced: Option<Rope>,
    pub requests: FindRequests,
}

/// Finds in `text` by the bar of `id` at the top right of `over`.
///
/// The caller runs [`Finding::requests`] off the frame and gives what has arrived as `results`. It takes the text of
/// [`Finding::replaced`] as one change.
///
/// A caller that draws the text in parts, such as a notebook's cells, gives each part its share of the matches as
/// [`CodeEditor::found`].
pub fn find(
    ui: &Ui,
    [id, typed]: [Id; 2],
    text: &Rope,
    selection: &mut (usize, usize),
    over: Rect,
    fixed: bool,
    results: &FindResults,
) -> Finding {
    let mut find = find::Find::load(ui, id);
    let acts = find.keys(ui, [id, typed], text, *selection);
    find.replacing &= !fixed;
    let mut edits = Edits::new();
    // The text replaced off the frame is taken even after the bar has closed, and keeps the caret where it was.
    let whole = find.replaced(text, results);
    if let Some(whole) = &whole {
        let caret = selection.0.min(selection.1).min(whole.len_chars());
        *selection = (caret, caret);
    }
    if !find.open || whole.is_some() {
        find.rest();
        let requests = find.requests();
        find.store(ui, id);
        return Finding { replaced: whole, requests, ..Finding::default() };
    }
    // The acts are answered by the matches of the query as the bar left it, and wait while their search runs.
    let caret = selection.0.min(selection.1);
    let bar_matches = find.searched(text, caret, results);
    let bar = find.bar(ui, [id, typed], over, bar_matches, *selection);
    let acts: Vec<_> = acts.into_iter().chain(bar).collect();
    find.remember(ui.ctx(), &acts);
    find.waiting.extend(acts);
    let found = find.searched(text, caret, results);
    find.answer(ui, found, (text, &mut edits), selection);
    let matches = found.filter(|_| edits.is_empty()).map(|f| f.chars.clone()).unwrap_or_default();
    let (current, reveal) = (find::current(&matches, *selection), find.reveal.take());
    let requests = find.requests();
    find.store(ui, id);
    Finding { matches, current, reveal, edits, replaced: None, requests }
}

/// Measures the width of the gutter of an editor of `lines` lines under `editor`.
pub fn gutter(ui: &Ui, editor: &CodeEditor, lines: usize) -> f32 {
    let t = theme(ui);
    let lines = editor.within.map_or(lines, |(_, lines)| lines);
    let digits = lines.to_string().len().max(2);
    let width = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(GUTTER), '0')) * digits as f32;
    // A cell before the numbers for the keys, where any line has one and the text is not a block, whose keys are drawn
    // beside it.
    let cell = if editor.keys.is_empty() || editor.within.is_some() { 0.0 } else { key(&t) };
    // The numbers leave room for a change's revert key to the left of the change's mark.
    let numbers = (width + t.gap * 2.0).max(inset(ui).x + key(&t) + t.gap);
    (numbers + cell).round()
}

/// Measures the inset of the keys of an editor of a whole file from the left edge, and of the first line from the top.
pub fn inset(ui: &Ui) -> Vec2 {
    vec2(theme(ui).gap * 0.5, 2.0)
}

/// Outlines the block at `rect` in the color of a focused control's outline.
pub fn focus_ring(ui: &Ui, rect: Rect) {
    let t = theme(ui);
    ui.painter().rect_stroke(rect, t.radius, Stroke::new(1.0, t.accent), StrokeKind::Inside);
}

/// Outlines the block that a status under the pointer points at in `warn`, such as a cell that left another stale.
pub fn pointed_ring(ui: &Ui, rect: Rect) {
    let t = theme(ui);
    ui.painter().rect_stroke(rect, t.radius, Stroke::new(1.0, t.warn), StrokeKind::Inside);
}

/// Adds dots under the chars of `placed` that `pointing` marks to `dots`.
fn dotted(
    dots: &mut Vec<Shape>,
    (pointing, color): (&[bool], Color32),
    placed: &egui::epaint::text::PlacedRow,
    row: Rect,
    chars: usize,
) {
    let end = (chars + placed.char_count_excluding_newline().0).min(pointing.len());
    let x = |at: usize| row.left() + placed.x_offset(CharIndex(at - chars));
    let mut at = chars;
    while at < end {
        if !pointing[at] {
            at += 1;
            continue;
        }
        let stop = (at..end).find(|&c| !pointing[c]).unwrap_or(end);
        let (mut dot, y) = (x(at) + 0.5, row.bottom() - 0.5);
        while dot < x(stop) {
            dots.push(Shape::circle_filled(pos2(dot, y), 0.75, color));
            dot += 3.0;
        }
        at = stop;
    }
}

/// Lays out what `add` draws from the right of the first line inside the block at `block`.
pub fn block_corner<R>(ui: &mut Ui, block: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = theme(ui);
    let line = crate::multifile::line_height(ui);
    // The first line starts a gap below the block's top, as a block's editor sets it.
    let top = block.top() + t.gap;
    let row = Rect::from_x_y_ranges(block.left()..=block.right() - t.gap * 0.25, top..=top + line);
    let layout = Layout::right_to_left(Align::Center);
    let keys = &mut ui.new_child(UiBuilder::new().max_rect(row).layout(layout));
    keys.set_clip_rect(row.intersect(keys.clip_rect()));
    add(keys)
}

/// Draws a key the size of a one-line block that shows under the pointer.
///
/// Under the pointer it is outlined as a block is and says `label` after a plus in its middle in `muted`. The whole of it
/// takes the click. At rest its words are painted transparent, so that a test still finds them.
pub fn add_block(ui: &mut Ui, label: &str) -> Response {
    let t = theme(ui);
    let line = crate::multifile::line_height(ui);
    let size = vec2(ui.available_width(), line + t.gap * 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(theme::key_cursor());
    let ink = if response.hovered() { t.muted } else { Color32::TRANSPARENT };
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_stroke(rect, t.radius, Stroke::new(1.0, t.line), StrokeKind::Inside);
    }
    let font = |family| FontId::new(HINT, family);
    let glyph = painter.layout_no_wrap(crate::icon::PLUS.into(), font(theme::icons()), ink);
    let words = painter.layout_no_wrap(label.into(), font(FontFamily::Proportional), ink);
    let space = t.gap * 0.5;
    let mut left = rect.center().x - (glyph.size().x + space + words.size().x) / 2.0;
    for galley in [glyph, words] {
        let top = rect.center().y - galley.size().y / 2.0;
        let width = galley.size().x;
        painter.galley(pos2(left, top), galley, ink);
        left += width + space;
    }
    response
}

/// The action that the keys of a deleted cell's line request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deleted {
    /// Shows the cell's code, or hides the code where shown.
    Toggle,
    /// Puts the cell back where it was.
    Restore,
    /// Deletes its names from the kernel.
    Forget,
}

/// The line that a deleted cell leaves while its names are in the kernel.
///
/// The line is a dashed outline around `label` in muted words, with keys at the right to show the cell's code, restore
/// the cell or forget its names. Its `code` shows while open. Where a status under the pointer points at the line,
/// its outline is `warn`.
pub fn deleted(
    ui: &mut Ui,
    id: Id,
    (label, code): (&str, Option<&str>),
    targeted: bool,
) -> Option<Deleted> {
    let t = theme(ui);
    let line = crate::multifile::line_height(ui);
    let lines: Vec<&str> = code.map(|code| code.trim_end().lines().collect()).unwrap_or_default();
    let height = line + t.gap * 2.0 + lines.len() as f32 * line;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    let edge = rect.shrink(0.5);
    let corners = [
        edge.left_top(),
        edge.right_top(),
        edge.right_bottom(),
        edge.left_bottom(),
        edge.left_top(),
    ];
    let stroke = Stroke::new(1.0, if targeted { t.warn } else { t.line });
    painter.extend(Shape::dashed_line(&corners, stroke, 3.0, 3.0));
    let row = Rect::from_min_size(rect.min, vec2(rect.width(), line + t.gap * 2.0));
    let font = FontId::proportional(HINT);
    let words = painter.layout_no_wrap(label.into(), font.clone(), t.muted);
    let at = pos2(rect.left() + t.gap * 2.0, row.center().y - words.size().y / 2.0);
    painter.galley(at, words, t.muted);
    let mut right = row.right() - t.gap * 2.0;
    let mut picked = None;
    let keys = [(Deleted::Forget, "Forget"), (Deleted::Restore, "Restore")];
    let toggle = (Deleted::Toggle, if code.is_some() { "Hide" } else { "Show" });
    for (key, name) in keys.into_iter().chain([toggle]) {
        let galley = ui.painter().layout_no_wrap(name.into(), font.clone(), t.muted);
        let size = galley.size();
        let area = Rect::from_min_size(pos2(right - size.x, row.center().y - size.y / 2.0), size);
        let response = ui.interact(area.expand(t.gap * 0.5), id.with(name), Sense::click());
        let response = response.on_hover_cursor(theme::key_cursor());
        let ink = if response.hovered() { t.accent } else { t.muted };
        ui.painter().galley_with_override_text_color(area.min, galley, ink);
        if response.clicked() {
            picked = Some(key);
        }
        right = area.left() - t.gap * 2.0;
    }
    let mono = FontId::monospace(CODE);
    for (n, text) in lines.iter().enumerate() {
        let at = pos2(rect.left() + t.gap * 2.0, row.bottom() + n as f32 * line);
        ui.painter().text(at, Align2::LEFT_TOP, *text, mono.clone(), t.muted);
    }
    picked
}

/// Measures the width of the rail of keys at the left of a block of a file, a key and a gap.
pub fn rail(ui: &Ui) -> f32 {
    let t = theme(ui);
    key(&t) + t.gap
}

/// The style of the stretch of a [`spine`] into a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spine {
    Rest,
    /// A run goes through its key, drawn in `accent`.
    Running,
    /// A finished run passed through its key, drawn in [`Theme::passed`](theme::Theme::passed).
    Passed,
    /// A run failed at its key, drawn in `danger`.
    Failed,
}

/// A hairline down the rail through the rects of the blocks' `keys`.
///
/// The stretch into each key is drawn as its [`Spine`] says. It is cut around each of `holes` with the same gap.
/// A hole is a key that shows over a stretch, such as an open heading's under the pointer.
pub fn spine(ui: &Ui, keys: &[(Rect, Spine)], holes: &[Rect]) {
    let t = theme(ui);
    for pair in keys.windows(2) {
        let [(above, _), (below, stretch)] = pair else { continue };
        let color = match stretch {
            Spine::Rest => t.line,
            Spine::Running => t.accent,
            Spine::Passed => t.passed(),
            Spine::Failed => t.danger,
        };
        let x = below.center().x.round() + 0.5;
        let ends = (above.bottom() + t.gap * 0.5, below.top() - t.gap * 0.5);
        for (top, bottom) in cut(ends, x, holes, t.gap * 0.5) {
            let ends = [pos2(x, top), pos2(x, bottom)];
            ui.painter().line_segment(ends, Stroke::new(1.0, color));
        }
    }
}

/// Cuts the stretch from `top` to `bottom` down `x` around `holes`.
fn cut((top, bottom): (f32, f32), x: f32, holes: &[Rect], gap: f32) -> Vec<(f32, f32)> {
    let mut stretches = vec![(top, bottom)];
    for hole in holes.iter().filter(|hole| hole.x_range().contains(x)) {
        let (over, under) = (hole.top() - gap, hole.bottom() + gap);
        stretches = stretches
            .into_iter()
            .flat_map(|(top, bottom)| [(top, bottom.min(over)), (top.max(under), bottom)])
            .filter(|(top, bottom)| top < bottom)
            .collect();
    }
    stretches
}

/// A line's key on its own, such as in the rail at the left of a block of a file.
pub fn line_key(ui: &mut Ui, found: &LineKey) -> Response {
    let cell = key(&theme(ui));
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
    face(ui, rect, response, found)
}

/// The code cells of a notebook's section and how their runs went.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// The state of the runs of its cells, and the words that say it, such as a time or `waiting`.
    pub status: Option<(RunState, String)>,
    /// The count of its code cells.
    pub cells: Option<usize>,
    pub folded: bool,
    /// Whether the status is from the text before its last change.
    pub faded: bool,
}

/// The chars that the count of a [`Summary`] takes.
const SUMMARY_COUNT: usize = 8;

/// Draws the toggle that folds a notebook's section at the right of `row`.
///
/// From the right it shows a caret, the count of the section's code cells in a column of fixed width, and how their
/// runs went. The count stays put while the words at its left change, as a run counts up or ends. The words and glyph
/// are in the tones of a run's status, the count in `subtle`, and the caret in `text` under the pointer.
pub fn section_toggle(ui: &mut Ui, row: Rect, id: Id, summary: &Summary) -> Response {
    let t = theme(ui);
    let toggle = toggle_parts(ui, summary, pos2(row.right() - t.gap, row.center().y));
    let area = (toggle.covered.expand2(vec2(t.gap * 0.5, t.gap * 0.5)))
        .with_max_x(row.right() - t.gap * 0.5);
    let response = ui.interact(area, id, Sense::click()).on_hover_cursor(theme::key_cursor());
    if response.hovered() {
        ui.painter().rect_filled(area, f32::from(t.radius), t.surface);
    }
    for (at, galley, color, glyph) in toggle.parts {
        ui.painter().add(crate::glyph::glyph_shape(ui, glyph, at.min, galley, color));
    }
    let tone = if response.hovered() { t.text } else { t.subtle };
    let (at, galley) = toggle.caret;
    ui.painter().galley_with_override_text_color(at.min, galley, tone);
    response
}

/// The width that a [`section_toggle`] showing `summary` takes at the right of its row.
pub fn section_toggle_width(ui: &Ui, summary: &Summary) -> f32 {
    let t = theme(ui);
    -toggle_parts(ui, summary, Pos2::ZERO).covered.left() + t.gap * 1.5
}

/// The parts of a [`section_toggle`] laid out leftward from `right`.
struct ToggleParts<'a> {
    caret: (Rect, Arc<Galley>),
    parts: Vec<(Rect, Arc<Galley>, Color32, &'a str)>,
    covered: Rect,
}

fn toggle_parts<'a>(ui: &Ui, summary: &'a Summary, mut right: Pos2) -> ToggleParts<'a> {
    let t = theme(ui);
    let mono = FontId::monospace(HINT);
    let place = |text: &str, font: FontId, color: Color32, right: &mut Pos2, after: f32| {
        let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
        let at = Align2::RIGHT_CENTER.anchor_size(*right, galley.size());
        right.x = at.left() - after;
        (at, galley)
    };
    let caret = crate::tree::caret(!summary.folded);
    let caret = place(caret, FontId::new(SMALL, theme::icons()), t.subtle, &mut right, t.gap);
    let (mut covered, mut parts) = (caret.0, Vec::new());
    if let Some(cells) = summary.cells {
        let count = format!("{cells} {}", if cells == 1 { "cell" } else { "cells" });
        let column = ui.painter().layout_no_wrap("0".repeat(SUMMARY_COUNT), mono.clone(), t.subtle);
        let (at, galley) = place(&count, mono.clone(), t.subtle, &mut right.clone(), 0.0);
        covered = covered.union(at);
        parts.push((at, galley, t.subtle, ""));
        right.x -= column.size().x + t.gap;
    }
    if let Some((state, words)) = &summary.status {
        // A time is in the code's face, and a word is in Inter.
        let timed = words.starts_with(|c: char| c.is_ascii_digit());
        let face = if timed { mono.clone() } else { FontId::proportional(HINT) };
        let status = (*state, summary.faded);
        for part in crate::run_state::status(ui, &mut right, status, [(words.as_str(), face)]) {
            covered = covered.union(part.0);
            parts.push(part);
        }
    }
    ToggleParts { caret, parts, covered }
}

/// Draws `found` in `rect` as sensed by `response`.
fn face(ui: &Ui, rect: Rect, response: Response, found: &LineKey) -> Response {
    let t = theme(ui);
    let response = response.on_hover_cursor(theme::key_cursor());
    let (glyph, color) = match (response.hovered(), found.state) {
        (true, _) => (found.glyph, t.accent),
        (false, RunState::Ready | RunState::Stopped) => (found.glyph, t.muted),
        (false, state) => crate::run_state::glyph(&t, state, found.faded),
    };
    crate::glyph::glyph(ui, rect, glyph, SMALL, color);
    crate::note(response, &found.note)
}

/// Adds the marks under `placed` to `shapes`.
fn squiggled(
    shapes: &mut Vec<Shape>,
    marks: &[Option<Mark>],
    placed: &egui::epaint::text::PlacedRow,
    row: Rect,
    chars: usize,
    (reach, trailing): (&dyn Fn(usize) -> (f32, f32), f32),
) {
    let end = chars + placed.char_count_excluding_newline().0;
    let x = |at: usize| row.left() + placed.x_offset(CharIndex(at - chars));
    // What is found is marked under its range in its severity, over the text.
    let mut at = chars;
    while at < end {
        let Some(mark) = marks.get(at).copied().flatten() else {
            at += 1;
            continue;
        };
        let mut stop = at + 1;
        while stop < end && marks.get(stop).copied().flatten() == Some(mark) {
            stop += 1;
        }
        // A hint that goes on from the row before starts there, so it has no dots of its own here.
        let started = at > 0 && marks.get(at - 1).copied().flatten() == Some(mark);
        // The room that a hint or ghost text takes between two chars is not code, so the mark breaks around it.
        // A pill can also reach over part of the char on either side.
        let mut from = at;
        let mut over = reach(at).1;
        for within in at + 1..=stop {
            let (room, past) = reach(within);
            if room > 0.0 || within == stop {
                let left = x(from) + over;
                let right = (x(within) - room).max(left);
                marked(shapes, mark, (left, right), row.bottom(), started || from > at);
                (from, over) = (within, past);
            }
        }
        at = stop;
    }
    // A diagnostic at the end of the line marks the newline, which has no glyph, so it is drawn one character past the
    // text, and past the ghost text that follows the text.
    if let Some(mark) = marks.get(end).copied().flatten() {
        let started = end > 0 && marks.get(end - 1).copied().flatten() == Some(mark);
        let past = x(end) + trailing;
        marked(shapes, mark, (past, past), row.bottom(), started);
    }
}

/// Adds `mark` between `left` and `right` over `under` to `shapes`.
///
/// A hint's dots go under its first chars, so a hint that `started` on an earlier row adds none.
fn marked(
    shapes: &mut Vec<Shape>,
    mark: Mark,
    (left, right): (f32, f32),
    under: f32,
    started: bool,
) {
    match mark {
        Mark::Wave(color) => squiggle::shapes(shapes, left, right, under, color),
        Mark::Dotted(color) => {
            // A dot as wide as the gap after it, and at least one under a span of no width.
            let mut dot = left + 0.75;
            loop {
                shapes.push(Shape::circle_filled(pos2(dot, under - 0.5), 0.75, color));
                dot += 3.0;
                if dot > right {
                    break;
                }
            }
        }
        Mark::Hinted(_) if started => {}
        Mark::Hinted(color) => {
            // Three dots under the first ten points, whatever the span's width.
            for k in 0..3 {
                let at = pos2(left + 2.0 + 4.0 * k as f32, under - 2.0);
                shapes.push(Shape::circle_filled(at, 1.0, color));
            }
        }
    }
}

/// Adds an indent guide down `row` at each indent before column `columns`, to `shapes`.
///
/// The text starts at `left` in a font whose space is `space` wide, and each indent is `width` columns.
fn ruled(
    shapes: &mut Vec<Shape>,
    t: &Theme,
    left: f32,
    (columns, width): (usize, usize),
    space: f32,
    row: Rect,
) {
    for column in (0..columns).step_by(width.max(1)) {
        let x = (left + column as f32 * space).round() + 0.5;
        let rule = [pos2(x, row.top()), pos2(x, row.bottom())];
        shapes.push(Shape::line_segment(rule, Stroke::new(1.0, t.line)));
    }
}

/// Adds a mark for each space and tab of `chars` to `shapes`.
///
/// Each char comes with its left and right on `row`, in a font whose space is `space` wide.
fn blanks(
    shapes: &mut Vec<Shape>,
    t: &Theme,
    (row, space): (Rect, f32),
    chars: impl Iterator<Item = (char, (f32, f32))>,
) {
    let (y, color, stroke) = (row.center().y, t.blank(), Stroke::new(1.0, t.blank()));
    for (c, (left, right)) in chars {
        match c {
            ' ' => {
                let at = pos2((left + right) * 0.5, y);
                shapes.push(Shape::circle_filled(at, 1.0, color));
            }
            '\t' => {
                // The arrow is a space wide at the start of the tab, however wide the tab is drawn.
                let inset = space * 0.15;
                let (from, to) = (left + inset, (left + space).min(right) - inset);
                let head = ((to - from) * 0.4).min(3.0);
                shapes.push(Shape::line_segment([pos2(from, y), pos2(to, y)], stroke));
                let tip = [pos2(to - head, y - head), pos2(to, y), pos2(to - head, y + head)];
                shapes.push(Shape::line(tip.to_vec(), stroke));
            }
            _ => {}
        }
    }
}

/// Numbers `line` in the gutter in `color`.
fn numbered(painter: &Painter, t: &Theme, at: Pos2, line: usize, color: Color32) {
    let at = pos2(at.x - t.gap, at.y);
    let (digits, font) = ((line + 1).to_string(), FontId::monospace(GUTTER));
    painter.text(at, Align2::RIGHT_CENTER, digits, font, color);
}

/// Paints the caret of the editor `id` at char `at` in `rect`.
fn caret(ui: &Ui, painter: &Painter, id: Id, at: usize, rect: Rect) {
    let (now, moved) = (ui.input(|i| i.time), id.with("moved"));
    let since = ui.data(|d| d.get_temp::<(usize, f64)>(moved));
    let since = since.filter(|(was, _)| *was == at).map_or(now, |(_, since)| since);
    ui.data_mut(|d| d.insert_temp(moved, (at, since)));
    paint_text_cursor(ui, painter, rect, now - since);
}

/// Paints a match's tick on a scrollbar `bar` wide.
fn ticked(painter: &Painter, t: &Theme, at: Pos2, bar: f32, current: bool) {
    let tick = Rect::from_min_size(at - vec2(0.0, 1.0), vec2(bar, 2.0));
    painter.rect_filled(tick, 0.0, if current { t.warn } else { t.muted });
}

/// Measures the side of a line's key in the gutter.
fn key(t: &Theme) -> f32 {
    (t.row * 0.8).round()
}

/// Reads the text and language of the fence that fills the block `text`.
///
/// The fence's own indent is taken from each line inside it, as CommonMark does for a fence that is set in less.
fn indented_fence(text: &str, fences: Fences) -> Option<(String, Option<Lang>)> {
    let lines: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
    let (open, rest) = lines.split_first()?;
    let (close, inner) = rest.split_last()?;
    let indent = open.len() - open.trim_start_matches(' ').len();
    let opening = &open[indent..];
    let mark = opening.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = opening.len() - opening.trim_start_matches(mark).len();
    let info = &opening[len..];
    let closes = |line: &str| {
        let line = line.trim_matches([' ', '\t']);
        line.len() >= len && line.chars().all(|c| c == mark)
    };
    let opens = len >= 3 && !(mark == '`' && info.contains('`'));
    if !opens || !closes(close) || inner.iter().any(|line| closes(line)) {
        return None;
    }
    let unindent = |line: &str| {
        line[(line.len() - line.trim_start_matches(' ').len()).min(indent)..].to_string()
    };
    Some((
        inner.iter().map(|line| unindent(line)).collect::<Vec<_>>().join("\n"),
        fences.lang(info),
    ))
}

/// Puts `fences` in `ctx`.
pub fn install_fences(ctx: &Context, fences: Fences) {
    ctx.data_mut(|data| data.insert_temp(Id::NULL, fences));
}

/// The fences that [`install_fences`] put in `ctx`, or [`Fences::default`] where it put none.
///
/// Reading them locks the context's data, so a closure of `data` or `data_mut` never calls this.
pub fn fences(ctx: &Context) -> Fences {
    ctx.data(|data| data.get_temp(Id::NULL)).unwrap_or_default()
}

/// Draws the CommonMark docs `text` of a name.
///
/// It is parsed and laid out again on every call, so a text drawn frame after frame is kept as a [`Document`].
pub fn document(ui: &mut Ui, text: &str) {
    Document::new(text).show(ui);
}

/// Draws a notebook's docstring.
pub fn docstring(ui: &mut Ui, title: &str, lede: &str) {
    let text = format!("# {title}\n\n{lede}");
    Document::set(text, Prose { rule: 0, ..Prose::CELL }).show(ui);
}

/// The setting of a document's prose, in ems of its body size where a field is a length.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Prose {
    size: f32,
    /// The distance from one line's baseline to the next, or the font's own where it is zero.
    leading: f32,
    /// The sizes of the `#`, `##` and `###` headings, and of the deeper ones.
    headings: [f32; 4],
    /// The space above a heading and the space below.
    above: f32,
    below: f32,
    /// The deepest heading with a hairline under it, where `0` draws none, `1` the `#` and `2` the `##` too.
    rule: u8,
    /// The space between blocks, and between the items of a list.
    gap: f32,
    item: f32,
    /// The indent of each level of a list from the one around it.
    step: f32,
    code: Fence,
    /// Whether code in a line of prose is set smaller.
    inline: bool,
}

/// The setting of a fenced block of code apart from the prose around it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fence {
    /// Flush with the prose.
    Flush,
    /// On a faint ground of its own.
    Panel { pad: f32 },
}

impl Prose {
    /// The docs of a name in a card.
    const COMPACT: Prose = Prose {
        size: HINT,
        leading: 0.0,
        headings: [SUBTITLE / HINT, BODY / HINT, BODY / HINT, BODY / HINT],
        above: 1.0,
        below: 0.25,
        rule: 0,
        gap: 0.5,
        item: 0.25,
        step: 1.5,
        code: Fence::Flush,
        inline: false,
    };

    /// A page to read, set larger than its code and led apart.
    const PAGE: Prose = Prose {
        size: 14.0,
        leading: 1.5,
        headings: [1.65, 1.4, 1.15, 1.0],
        above: 1.6,
        below: 0.7,
        rule: 2,
        gap: 1.0,
        item: 0.25,
        step: 1.5,
        code: Fence::Panel { pad: 0.85 },
        inline: true,
    };

    /// A notebook's Markdown cell.
    const CELL: Prose = Prose { rule: 1, ..Prose::PAGE };

    /// Measures a prose line's height at `size`, or `None` for the font's own.
    fn line(&self, size: f32) -> Option<f32> {
        (self.leading > 0.0).then(|| (size * self.leading).round())
    }
}

/// Measures a `##` heading in a notebook's Markdown cell.
pub(crate) fn cell_heading() -> f32 {
    (Prose::CELL.headings[1] * Prose::CELL.size).round()
}

/// Measures the row of a heading that starts a notebook's Markdown cell.
pub fn cell_heading_row(level: u8) -> f32 {
    let step = usize::from(level.clamp(1, 4) - 1);
    let size = (Prose::CELL.headings[step] * Prose::CELL.size).round();
    (size * 1.25).round()
}

/// A document of Markdown text.
///
/// A part out of view is not laid out. Its size is the one last drawn at the same width, or else an estimate from
/// the length of the part's lines. A part in view is laid out through egui's cache, which drops its galleys
/// whenever their font atlas is rebuilt.
///
/// A `#` heading is a title and a deeper one a document's heading. Its prose sets the space around each part, and how
/// a fenced block of code is set apart, colored as Python only where fenced as `python`.
///
/// An indented block is always set in by four columns on no ground. Where the whole block is a fence, such as a fence
/// that a tab sets in, it is that fenced block instead.
///
/// A block quote is muted and set in past one bar, as tall as all of its parts. One that starts with a tag such as
/// `[!NOTE]` is an alert, whose title and bar are in the color of its kind and whose words are not muted.
///
/// A link is in the accent and underlined. A click on one to a web address opens it, and [`Document::show`] gives any
/// other target to its caller, such as a file in the document's folder.
pub struct Document {
    text: String,
    prose: Prose,
    /// The parts and the hash, width and room of their layout.
    parts: Option<(u64, (f32, f32), Vec<Part>)>,
    /// The height on screen of each part's top as last drawn.
    drawn: crate::source_map::SourceMap,
    /// The folds of `<details>` that a click turned from how they start.
    toggled: std::collections::HashSet<usize>,
}

/// The chars of a part's text that a link covers, and the link's target.
type Link = (Range<usize>, String);

/// A part of a document as parsed.
#[derive(Default)]
struct Part {
    space: f32,
    /// The indent of its text, past any bullet, and the indent of the bullet.
    lead: f32,
    indent: f32,
    bullet: Option<LayoutJob>,
    links: Vec<Link>,
    /// The chars of its text that each span of code covers.
    codes: Vec<Range<usize>>,
    text: LayoutJob,
    /// The look that sets it apart from the prose.
    look: PartLook,
    /// Its size at the document's width, and whether it was laid out in that size rather than estimated.
    size: Option<(Vec2, bool)>,
    /// The width of a typical glyph and the height of a row in the font that it starts in.
    glyph: f32,
    row: f32,
    /// The depth that its text is set down in each line.
    drop: f32,
    /// The count of chars of each of its lines.
    lines: Vec<u32>,
    /// The zero-based line of the source text that the part starts on.
    line: usize,
    /// The cells of a table.
    table: Option<crate::table::Rich>,
    /// The images of a row of them.
    images: Vec<image::DocImage>,
    /// The language and text hash of a fence that the caller draws.
    ///
    /// The block draws the image that the caller gives in place of its code.
    fence: Option<(Lang, u64)>,
    /// The alignment of its lines in the width of the document.
    align: Align,
    /// The fold of `<details>` that it is the summary of, by its order, and whether the fold starts open.
    summary: Option<(usize, bool)>,
    /// The folds around the part.
    within: Vec<usize>,
    /// The block quotes around the part, outermost first.
    quotes: Vec<Quote>,
    /// The left edge of its ground or hairline.
    edge: f32,
}

/// A block quote around a part.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quote {
    id: usize,
    /// The count of lists around it.
    depth: usize,
    /// The left edge of its bar.
    bar: f32,
    /// The kind of alert that it is, or `None` for a plain quote.
    alert: Option<pulldown_cmark::BlockQuoteKind>,
}

/// Picks the glyph, title and color of an alert.
fn alert_face(
    t: &Theme,
    kind: pulldown_cmark::BlockQuoteKind,
) -> (&'static str, &'static str, Color32) {
    use pulldown_cmark::BlockQuoteKind;
    match kind {
        BlockQuoteKind::Note => (crate::icon::INFO, "Note", t.accent),
        BlockQuoteKind::Tip => (crate::icon::LIGHTBULB, "Tip", t.success),
        BlockQuoteKind::Important => (crate::icon::WARNING_CIRCLE, "Important", t.accent),
        BlockQuoteKind::Warning => (crate::icon::WARNING, "Warning", t.warn),
        BlockQuoteKind::Caution => (crate::icon::WARNING_OCTAGON, "Caution", t.danger),
    }
}

/// The width of the bar at the left of a block quote.
const QUOTE_BAR: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum PartLook {
    #[default]
    Plain,
    /// A heading with a hairline `below` points under its text.
    Ruled { below: f32 },
    /// A block of code on a ground of its own.
    Fenced { pad: f32 },
    /// A thematic break.
    Rule,
}

impl Part {
    fn new(space: f32, lead: f32, bullet: Option<LayoutJob>, text: LayoutJob, ui: &Ui) -> Part {
        let format = text.sections.first().map(|s| s.format.clone()).unwrap_or_default();
        let font = format.font_id;
        let typical = if font.family == FontFamily::Proportional { 'n' } else { ' ' };
        let (glyph, natural) =
            ui.fonts_mut(|f| (f.glyph_width(&font, typical), f.row_height(&font)));
        let row = format.line_height.unwrap_or(natural);
        let drop = ((row - natural) * 0.5).max(0.0).round();
        let lines = text.text.split('\n').map(|line| line.chars().count() as u32).collect();
        Part { space, lead, bullet, text, glyph, row, drop, lines, ..Part::default() }
    }

    /// The space that its look takes around its text.
    fn margin(&self) -> Vec2 {
        match self.look {
            PartLook::Plain => Vec2::ZERO,
            PartLook::Ruled { below } => vec2(0.0, below),
            PartLook::Fenced { pad } => Vec2::splat(pad),
            PartLook::Rule => vec2(0.0, 1.0),
        }
    }

    /// The space that its look takes above its text.
    fn inset(&self) -> f32 {
        match self.look {
            PartLook::Fenced { pad } => pad,
            _ => 0.0,
        }
    }

    /// Wraps the part's bullet and text to the document's `width` and measures the part.
    fn layout(
        &self,
        ui: &Ui,
        width: f32,
        first_room: f32,
    ) -> (Option<Arc<Galley>>, Arc<Galley>, Vec2) {
        let layout = |mut job: LayoutJob, width: f32| {
            job.wrap.max_width = width;
            job.halign = self.align;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let margin = self.margin();
        let bullet = self.bullet.clone().map(|mut bullet| {
            bullet.wrap.max_width = f32::INFINITY;
            ui.fonts_mut(|f| f.layout_job(bullet))
        });
        let text = layout(self.text.clone(), width - self.lead - margin.x * 2.0 - first_room);
        let height = bullet.as_ref().map_or(0.0, |bullet| bullet.size().y).max(text.size().y);
        let size = match self.look {
            PartLook::Fenced { .. } => vec2(width, height + margin.y * 2.0),
            _ if self.align != Align::Min => vec2(width, height + margin.y),
            _ => vec2(self.lead + text.size().x, height + margin.y),
        };
        (bullet, text, size)
    }

    /// Estimates the part's size wrapped to `width` from the length of its lines.
    fn estimate(&self, width: f32) -> Vec2 {
        if let Some(table) = &self.table {
            return table.estimate(width);
        }
        if !self.images.is_empty() {
            return image::estimate(self, width);
        }
        let margin = self.margin();
        let columns = ((width - self.lead - margin.x * 2.0) / self.glyph.max(1.0)).max(1.0);
        let rows: f32 =
            self.lines.iter().map(|&chars| (chars as f32 / columns).ceil().max(1.0)).sum();
        vec2(width, rows * self.row + margin.y + self.inset())
    }
}

impl Document {
    fn set(text: impl Into<String>, prose: Prose) -> Document {
        Document {
            text: text.into(),
            prose,
            parts: None,
            drawn: crate::source_map::SourceMap::default(),
            toggled: Default::default(),
        }
    }

    /// A document set as compactly as the docs of a name in a popover.
    pub fn new(text: &str) -> Document {
        Document::set(text, Prose::COMPACT)
    }

    /// A Markdown file set as a page to read.
    pub fn page(text: &str) -> Document {
        Document::page_from(text.to_string(), text)
    }

    /// Sets the CommonMark `markdown` as a page.
    pub fn page_from(markdown: String, source: &str) -> Document {
        let drawn = crate::source_map::SourceMap::from_source(source);
        Document { drawn, ..Document::set(markdown, Prose::PAGE) }
    }

    /// A notebook's Markdown cell.
    pub fn cell(text: &str) -> Document {
        Document::set(text, Prose::CELL)
    }

    /// Finds the source line at the height `y` on screen as the document was last drawn.
    pub fn line_at(&self, y: f32) -> Option<f32> {
        self.drawn.line_at(y)
    }

    /// Lays out the part of the source `line` so that its height is exact.
    ///
    /// A table, a row of images and a fence drawn as an image keep their estimates until drawn.
    pub fn measure(&mut self, ui: &Ui, line: f32) {
        let Some((_, (width, room), parts)) = &mut self.parts else { return };
        let Some(index) = parts.iter().rposition(|part| part.line as f32 <= line) else { return };
        let part = &mut parts[index];
        let drawn_only = part.table.is_some() || !part.images.is_empty() || part.fence.is_some();
        if drawn_only || part.look == PartLook::Rule || part.size.is_some_and(|(_, exact)| exact) {
            return;
        }
        let first_room = if index == 0 { *room } else { 0.0 };
        let size = part.layout(ui, *width, first_room).2;
        let grown = size.y - part.size.map_or(size.y, |(estimate, _)| estimate.y);
        part.size = Some((size, true));
        // The parts after it were last drawn where its estimate left them.
        self.drawn.grow(index, grown);
    }

    /// Finds the height on screen where the source `line` was last drawn.
    pub fn height_of(&self, line: f32) -> Option<f32> {
        self.drawn.height_of(line)
    }

    /// Whether it has no text but white space.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// Draws the parts in view, opens clicked web links and gives other clicked targets.
    pub fn show(&mut self, ui: &mut Ui) -> Option<String> {
        self.show_with(ui, 0.0, &mut |_, _| ImageState::Unshown)
    }

    /// Draws it as [`Document::show`] does.
    ///
    /// Its first part is wrapped `room` short of the right edge, for a control at the right of the first row, such as
    /// the toggle of a heading's section.
    ///
    /// An image is requested from `images` only while in view.
    pub fn show_with(&mut self, ui: &mut Ui, room: f32, images: &mut Images<'_>) -> Option<String> {
        let width = ui.available_width().round();
        let scale = ui.ctx().pixels_per_point();
        let key = egui::util::hash((scale.to_bits(), ui.visuals().dark_mode));
        if self.parts.as_ref().is_none_or(|(parsed, ..)| *parsed != key) {
            self.parts = Some((key, (width, room), parse(ui, &self.text, &self.prose)));
        }
        let Some((_, sized, parts)) = &mut self.parts else { return None };
        if *sized != (width, room) {
            parts.iter_mut().for_each(|part| part.size = None);
            *sized = (width, room);
        }
        let t = theme(ui);
        let mut clicked = None;
        self.drawn.clear();
        // Whether each fold is open, which its summary notes before the parts in it.
        let mut open = Vec::new();
        // The quotes around the part drawn last, each with the height that its bar starts at.
        let mut bars: Vec<(Quote, f32)> = Vec::new();
        let left = ui.cursor().min.x;
        let end_bar = |ui: &Ui, (quote, top): (Quote, f32)| {
            let bottom = ui.cursor().min.y - ui.spacing().item_spacing.y;
            let at = pos2(left + quote.bar, top);
            let bar = Rect::from_min_max(at, pos2(at.x + QUOTE_BAR, bottom));
            let color = quote.alert.map_or(t.line, |kind| alert_face(&t, kind).2);
            ui.painter().rect_filled(bar, 0.0, color);
        };
        for (index, part) in parts.iter_mut().enumerate() {
            if part.within.iter().any(|&fold| !open.get(fold).copied().unwrap_or(true)) {
                self.drawn.mark(ui.cursor().min.y, part.line);
                continue;
            }
            if let Some((fold, starts_open)) = part.summary {
                open.resize(open.len().max(fold + 1), true);
                open[fold] = starts_open != self.toggled.contains(&fold);
                let caret = crate::tree::caret(open[fold]);
                // Both carets take the same bytes, so the bullet's one section still covers its text.
                part.bullet.iter_mut().for_each(|bullet| bullet.text = caret.to_string());
            }
            let shared = bars.iter().zip(&part.quotes).take_while(|((a, _), b)| a == *b).count();
            bars.drain(shared..).for_each(|bar| end_bar(ui, bar));
            ui.add_space(part.space);
            let top = ui.cursor().min.y;
            bars.extend(part.quotes[shared..].iter().map(|&quote| (quote, top)));
            self.drawn.mark(top, part.line);
            let (size, _) = match part.size {
                Some(size) => size,
                None => *part.size.insert((part.estimate(width), false)),
            };
            if !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, size)) {
                ui.allocate_exact_size(size, Sense::hover());
                continue;
            }
            if let Some(table) = &part.table {
                let lead = vec2(part.lead, 0.0);
                let room = vec2(width - part.lead, f32::INFINITY);
                let room = Rect::from_min_size(ui.cursor().min + lead, room);
                let mut inside = ui.new_child(UiBuilder::new().max_rect(room));
                let id = ui.scope_id().with(("table", index));
                let (response, target) = crate::table::rich(&mut inside, id, table);
                let size = lead + response.rect.size();
                ui.allocate_exact_size(size, Sense::hover());
                (part.size, clicked) = (Some((size, true)), clicked.or(target));
                continue;
            }
            if !part.images.is_empty() {
                let (size, target) = image::row(ui, part, index, width, images);
                (part.size, clicked) = (Some((size, true)), clicked.or(target));
                continue;
            }
            if let Some(size) = fenced(ui, part, width, images) {
                part.size = Some((size, true));
                continue;
            }
            if part.look == PartLook::Rule {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
                let across = rect.left() + part.edge..=rect.right();
                ui.painter().hline(across, rect.center().y, Stroke::new(1.0, t.line));
                part.size = Some((rect.size(), true));
                continue;
            }
            let margin = part.margin();
            let first_room = if index == 0 { room } else { 0.0 };
            let (bullet, text, size) = part.layout(ui, width, first_room);
            part.size = Some((size, true));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            match part.look {
                PartLook::Plain => {}
                PartLook::Ruled { .. } => {
                    let y = rect.bottom() - 0.5;
                    let stroke = Stroke::new(1.0, t.line);
                    ui.painter().hline(rect.left() + part.edge..=rect.left() + width, y, stroke);
                }
                PartLook::Fenced { .. } => {
                    let ground = rect.with_min_x(rect.left() + part.edge);
                    ui.painter().rect_filled(ground, t.radius, t.panel());
                }
                PartLook::Rule => {}
            }
            // A child that is not allocated in `ui`, so that a label above the bottom of the part leaves the cursor below it.
            let mut inside = ui.new_child(UiBuilder::new().max_rect(rect));
            let top = rect.min + vec2(margin.x, part.inset() + part.drop);
            if let Some(bullet) = bullet {
                let at = top + vec2(part.indent, 0.0);
                inside.put(Rect::from_min_size(at, bullet.size()), Label::new(bullet));
            }
            let free = width - part.lead - margin.x * 2.0 - first_room - text.size().x;
            let shift = free.max(0.0) * align_share(part.align);
            let at = top + vec2(part.lead + shift, 0.0);
            clicked = clicked.or(spans(ui, &mut inside, text, at, &part.codes, &part.links));
            // The summary senses a click after its words do, so that it lies over them.
            if let Some((fold, _)) = part.summary {
                let response =
                    ui.interact(rect, ui.scope_id().with(("summary", index)), Sense::click());
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked()
                    && !self.toggled.remove(&fold)
                {
                    self.toggled.insert(fold);
                }
            }
        }
        bars.into_iter().for_each(|bar| end_bar(ui, bar));
        let end = self.text.matches('\n').count() + 1;
        self.drawn.mark(ui.cursor().min.y, end);
        let target = clicked?;
        if web(&target) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(target.clone()));
        }
        Some(target)
    }
}

/// Measures how much of the free width of a row goes left of the row's content.
fn align_share(align: Align) -> f32 {
    match align {
        Align::Min => 0.0,
        Align::Center => 0.5,
        Align::Max => 1.0,
    }
}

/// Draws the image of the fence `part` and gives its size.
///
/// The image is scaled down to fit the width of the pane, as an image of a paragraph is.
fn fenced(ui: &mut Ui, part: &Part, width: f32, images: &mut Images<'_>) -> Option<Vec2> {
    let (lang, hash) = part.fence?;
    let colors = theme(ui).diagram();
    let request = Request::Fence(image::CodeFence { lang, text: &part.text.text, hash, colors });
    let ImageState::Ready(texture, size) = images(&ui.ctx().clone(), request) else { return None };
    if size.x <= 0.0 || size.y <= 0.0 {
        return None;
    }
    let fitted = size * ((width - part.lead) / size.x).min(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, fitted.y), Sense::hover());
    let area = Rect::from_min_size(rect.min + vec2(part.lead, 0.0), fitted);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(texture, area, uv, Color32::WHITE);
    Some(rect.size())
}

/// Draws `text` at `at` and gives the target of a clicked link.
///
/// A ground lies behind every span of code that `codes` covers, and a line lies under each link. Both fit the glyphs
/// rather than the line.
pub(crate) fn spans(
    ui: &Ui,
    inside: &mut Ui,
    text: Arc<Galley>,
    at: Pos2,
    codes: &[Range<usize>],
    links: &[Link],
) -> Option<String> {
    let t = theme(ui);
    // The origin of the galley's rows, which lies right of its box where its rows are aligned right or centered.
    let (origin, at) = (at - vec2(text.rect.min.x, 0.0), at);
    let painter = inside.painter();
    let clip = painter.clip_rect().translate(-origin.to_vec2()).y_range();
    for (run, _) in runs(&text, clip, codes.iter().cloned()) {
        let ground = run.translate(origin.to_vec2()).expand2(vec2(2.0, 1.0));
        painter.rect_filled(ground, t.radius - 1, t.panel());
    }
    let ranges = links.iter().map(|(range, _)| range.clone());
    for (run, baseline) in runs(&text, clip, ranges) {
        let (run, y) = (run.translate(origin.to_vec2()), origin.y + baseline + 2.5);
        painter.hline(run.x_range(), y, Stroke::new(1.0, t.accent.gamma_multiply(0.5)));
    }
    let target = linked(ui, &text, origin, links);
    // The label shows the text cursor over its words, so the hand over a link is set after it.
    inside.put(Rect::from_min_size(at, text.size()), Label::new(text));
    let mut clicked = None;
    if let Some(target) = target {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        if ui.input(|i| i.pointer.primary_clicked()) {
            clicked = Some(target.to_string());
        }
    }
    clicked
}

/// Whether the link `target` is a web address rather than a file.
pub fn web(target: &str) -> bool {
    target.contains("://") || target.starts_with("mailto:")
}

/// Hit-tests `links` for the target under the pointer.
///
/// The pointer is under a link only on one of its glyphs, not past the end of the line that the link ends.
fn linked<'a>(ui: &Ui, galley: &Galley, at: Pos2, links: &'a [Link]) -> Option<&'a str> {
    if links.is_empty() {
        return None;
    }
    let pointer = ui.ctx().pointer_hover_pos()?;
    if !ui.is_rect_visible(Rect::from_min_size(pointer, Vec2::ZERO)) {
        return None;
    }
    let local = pointer - at;
    let row = galley.rows.iter().find(|row| row.rect().y_range().contains(local.y))?;
    if !row.rect().x_range().contains(local.x) {
        return None;
    }
    let cursor = galley.cursor_from_pos(local);
    let before = galley.pos_from_cursor(cursor).min.x > local.x;
    let char = if before { cursor.index.0.checked_sub(1)? } else { cursor.index.0 };
    links.iter().find(|(range, _)| range.contains(&char)).map(|(_, target)| target.as_str())
}

/// Measures the boxes of the glyphs that `ranges` cover in the rows of `galley` that touch `clip`.
///
/// A range that reaches several rows has a box in each.
/// A box is as tall as the face of its font rather than its line.
fn runs(
    galley: &Galley,
    clip: egui::Rangef,
    ranges: impl Iterator<Item = Range<usize>>,
) -> Vec<(Rect, f32)> {
    let (mut boxes, mut rows, mut next) = (Vec::new(), Vec::new(), 0);
    for placed in &galley.rows {
        let start = next;
        next += placed.row.glyphs.len() + usize::from(placed.ends_with_newline);
        // A box can reach past its row by less than the row's height.
        let reach = placed.rect().y_range().expand(placed.rect().height());
        if reach.intersects(clip) {
            rows.push((start, placed));
        }
    }
    for range in ranges {
        let first = rows.partition_point(|(start, p)| start + p.row.glyphs.len() <= range.start);
        for (start, placed) in rows[first..].iter().take_while(|(start, _)| *start < range.end) {
            let mut run: Option<(Rect, f32)> = None;
            let len = placed.row.glyphs.len();
            let from = range.start.saturating_sub(*start).min(len);
            for glyph in &placed.row.glyphs[from..(range.end - start).min(len).max(from)] {
                let top = placed.pos.y + glyph.pos.y - glyph.font_face_ascent;
                let min = pos2(placed.pos.x + glyph.pos.x, top);
                let size = vec2(glyph.advance_width, glyph.font_face_height);
                let rect = Rect::from_min_size(min, size);
                let baseline = placed.pos.y + glyph.pos.y;
                run = Some(run.map_or((rect, baseline), |(run, _)| (run.union(rect), baseline)));
            }
            boxes.extend(run);
        }
    }
    boxes
}

/// Measures the height of the top of a line above the baseline of `font`.
///
/// The height is read at a large size and scaled down, since egui rounds a glyph's place to a pixel.
fn ascent(ui: &Ui, font: &FontId) -> f32 {
    let large = FontId::new(100.0, font.family.clone());
    let galley = ui.fonts_mut(|f| f.layout_no_wrap("x".into(), large, Color32::PLACEHOLDER));
    let top =
        galley.rows.first().and_then(|row| row.glyphs.first()).map_or(0.0, |glyph| glyph.pos.y);
    top * font.size / 100.0
}

/// The state of [`parse`] between events.
#[derive(Default)]
struct Reader {
    parts: Vec<Part>,
    job: LayoutJob,
    /// The bullet of the item being read and the kind of the part set last.
    pending: (Option<String>, Option<&'static str>),
    /// The links of the part being read, and its spans of inline code.
    links: Vec<Link>,
    codes: Vec<Range<usize>>,
    /// The start of each list around the part being read.
    lists: Vec<Option<u64>>,
    /// The row of images being read.
    row: Vec<image::DocImage>,
    /// Whether a hard break came after the last image of the row.
    row_break: bool,
    /// The blocks of raw HTML around the part being read.
    blocks: Vec<(&'static str, Align)>,
    /// The block quotes around the part being read, and the count of quotes read so far.
    quotes: Vec<Quote>,
    quote_count: usize,
    /// The folds of `<details>` around the part being read.
    folds: Vec<Fold>,
    /// The count of folds read so far.
    fold_count: usize,
    /// Whether the part being read is the summary of the innermost fold.
    summarizing: bool,
}

/// A fold of `<details>` being read.
struct Fold {
    id: usize,
    open: bool,
    summarized: bool,
}

impl Reader {
    /// Returns the space above a part of the kind `part`.
    fn space(&mut self, prose: &Prose, part: &'static str) -> f32 {
        let space = match (self.pending.1, part) {
            (None, _) => 0.0,
            (Some("heading"), _) => prose.below,
            (Some(_), "heading") => prose.above,
            (Some("item"), "item") => prose.item,
            _ => prose.gap,
        };
        self.pending.1 = Some(part);
        (space * prose.size).round()
    }

    /// Consumes the pending bullet of the item being read and lays it out.
    fn bulleted(&mut self, ui: &Ui, prose: &Prose) -> (Option<LayoutJob>, f32, f32) {
        let (t, em, depth) = (theme(ui), prose.size, self.lists.len());
        let step = (prose.step * em).round();
        let format = TextFormat {
            line_height: prose.line(em),
            ..TextFormat::simple(FontId::proportional(em), t.muted)
        };
        let bullet = self.pending.0.take().map(|bullet| LayoutJob::single_section(bullet, format));
        // An item is set in a step for each list around it, and a paragraph after an item's first is set in with it.
        let indent = step * depth.saturating_sub(1) as f32;
        let lead = match &bullet {
            Some(bullet) => {
                let wide = ui.fonts_mut(|f| f.layout_job(bullet.clone())).size().x + t.gap;
                indent + wide.max(step)
            }
            None => step * depth as f32,
        };
        (bullet, indent, lead)
    }

    /// Ends the row of images being read as a part of its own.
    fn close(&mut self, ui: &Ui, prose: &Prose) {
        if self.row.is_empty() {
            return;
        }
        let space = self.space(prose, if self.pending.0.is_some() { "item" } else { "block" });
        let (bullet, indent, lead) = self.bulleted(ui, prose);
        let mut part = Part::new(space, lead, bullet, LayoutJob::default(), ui);
        (part.indent, part.images) = (indent, std::mem::take(&mut self.row));
        self.row_break = false;
        self.push(ui, prose, part);
    }

    /// Ends the words being read as a part of their own.
    fn end(&mut self, ui: &Ui, prose: &Prose, heading: Option<pulldown_cmark::HeadingLevel>) {
        use pulldown_cmark::HeadingLevel;
        if self.job.is_empty() {
            return;
        }
        let part = match (&self.pending.0, heading) {
            (Some(_), _) => "item",
            (None, Some(_)) => "heading",
            (None, None) => "block",
        };
        let space = self.space(prose, part);
        let mut text = std::mem::take(&mut self.job);
        crate::markup::stepped(&mut text, &theme(ui));
        let (bullet, indent, lead) = self.bulleted(ui, prose);
        let mut part = Part::new(space, lead, bullet, text, ui);
        (part.indent, part.links, part.codes) =
            (indent, std::mem::take(&mut self.links), std::mem::take(&mut self.codes));
        let ruled = match heading {
            Some(HeadingLevel::H1) => prose.rule >= 1,
            Some(HeadingLevel::H2) => prose.rule >= 2,
            _ => false,
        };
        if ruled {
            part.look = PartLook::Ruled { below: (0.6 * prose.size).round() };
        }
        self.push(ui, prose, part);
    }

    /// Starts a block quote inside the lists and quotes around it.
    ///
    /// The title of an `alert` is its first part.
    fn quote(&mut self, ui: &Ui, prose: &Prose, alert: Option<pulldown_cmark::BlockQuoteKind>) {
        let depth = self.lists.len();
        let lists = (prose.step * prose.size).round() * depth as f32;
        let bar = lists + prose.size * self.quotes.len() as f32;
        self.quotes.push(Quote { id: self.quote_count, depth, bar, alert });
        self.quote_count += 1;
        let Some(kind) = alert else { return };
        let t = theme(ui);
        let (glyph, title, color) = alert_face(&t, kind);
        let format = |family| TextFormat {
            line_height: prose.line(prose.size),
            ..TextFormat::simple(FontId::new(prose.size, family), color)
        };
        self.job.append(glyph, 0.0, format(theme::icons()));
        self.job.append(title, t.gap, format(theme::semibold()));
        self.end(ui, prose, None);
        // The words under the title are as near to it as those under a heading are.
        self.pending.1 = Some("heading");
    }

    /// Adds `part` in the alignment, quotes and folds around it.
    ///
    /// A fold whose first part is not its summary gets the summary "Details" first, as a browser gives it.
    fn push(&mut self, ui: &Ui, prose: &Prose, mut part: Part) {
        part.align = self.blocks.last().map_or(Align::Min, |(_, align)| *align);
        // A quote that starts inside an item leaves the item's bullet outside its bar.
        let around_bullet = self.quotes.iter().filter(|q| q.depth < self.lists.len()).count();
        part.indent += prose.size * around_bullet as f32;
        part.lead += prose.size * self.quotes.len() as f32;
        part.edge = self.quotes.last().map_or(0.0, |quote| quote.bar + prose.size);
        part.quotes = self.quotes.clone();
        if std::mem::take(&mut self.summarizing)
            && let Some(fold) = self.folds.last_mut()
        {
            fold.summarized = true;
            part.summary = Some((fold.id, fold.open));
            part.within = self.folds[..self.folds.len() - 1].iter().map(|f| f.id).collect();
            let t = theme(ui);
            let caret = FontId::new(prose.size, theme::icons());
            let bullet = LayoutJob::single_section(
                crate::icon::CARET_RIGHT.to_string(),
                TextFormat {
                    line_height: prose.line(prose.size),
                    ..TextFormat::simple(caret, t.muted)
                },
            );
            let wide = ui.fonts_mut(|f| f.layout_job(bullet.clone())).size().x + t.gap;
            part.indent = part.lead;
            part.lead += wide.max((prose.step * prose.size).round());
            part.bullet = Some(bullet);
            self.parts.push(part);
            return;
        }
        if self.folds.last().is_some_and(|fold| !fold.summarized) {
            self.summarize(ui, prose);
        }
        part.within = self.folds.iter().map(|fold| fold.id).collect();
        self.parts.push(part);
    }

    /// Adds the summary "Details" to the innermost fold.
    fn summarize(&mut self, ui: &Ui, prose: &Prose) {
        let t = theme(ui);
        let format = TextFormat {
            line_height: prose.line(prose.size),
            ..TextFormat::simple(FontId::proportional(prose.size), t.text)
        };
        let text = LayoutJob::single_section("Details".to_string(), format);
        let space = self.space(prose, "block");
        let part =
            Part::new(space, prose.step * prose.size * self.lists.len() as f32, None, text, ui);
        self.summarizing = true;
        self.push(ui, prose, part);
    }

    /// Ends the row of images and the words being read.
    fn break_block(&mut self, ui: &Ui, prose: &Prose) {
        self.close(ui, prose);
        trim_end(&mut self.job);
        self.end(ui, prose, None);
    }
}

/// Parses the CommonMark `text` into parts in the theme of `ui`, set as `prose` says.
fn parse(ui: &Ui, text: &str, prose: &Prose) -> Vec<Part> {
    let fences = fences(ui.ctx());
    use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Tag, TagEnd};
    let (t, em) = (theme(ui), prose.size);
    let columns = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(CODE), ' ')) * 4.0;
    let step = (prose.step * em).round();
    let mut r = Reader::default();
    let (mut code, mut size, mut strong, mut slanted) = (None::<(String, _)>, em, 0, 0);
    // The link being read, from the char that it starts at.
    let mut link = None::<(usize, String)>;
    // The table being read, as the alignment of its columns and its rows, whose last takes each cell as it ends.
    let mut table = None::<(Vec<Align>, Vec<Vec<crate::table::RichCell>>)>;
    // The image being read, which gathers its alt text and joins the row of images once it ends.
    let mut image = None::<image::DocImage>;
    // The reader of raw HTML, the HTML block being read, the size that the next image is set at and the depth of
    // underlined elements around the text being read.
    let (mut html, mut block) = (html::Reader::default(), String::new());
    let mut image_size = (None, None);
    // The kind of medium that the next image stands for, where an `<audio>` or a `<video>` names it.
    let mut image_media = None;
    let mut underlined = 0usize;
    // The byte that each line starts at, which finds the line of a part's first event.
    let starts: Vec<usize> =
        std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let line_at = |byte: usize| starts.partition_point(|&start| start <= byte).saturating_sub(1);
    // The byte that the events of the part being read start at, the furthest byte that an event started at, and the
    // count of parts that have their line.
    let (mut first, mut read, mut lined) = (None::<usize>, 0, 0);
    use pulldown_cmark::Options;
    let options = Options::ENABLE_TABLES | Options::ENABLE_GFM;
    let events = pulldown_cmark::Parser::new_ext(text, options);
    for (event, range) in pulldown_cmark::TextMergeWithOffset::new(events.into_offset_iter()) {
        // A part that the event before pushed starts on the line where the part's first event did.
        let line = line_at(first.unwrap_or(read));
        r.parts[lined..].iter_mut().for_each(|part| part.line = line);
        if r.parts.len() > lined {
            (lined, first) = (r.parts.len(), None);
        }
        // An end event spans its whole element, such as a list, so it starts where the element did and starts no part.
        if !matches!(event, Event::End(_)) {
            read = read.max(range.start);
            first.get_or_insert(range.start);
        }
        // Raw HTML is read whole, since a tag may span the lines of a block, and its elements are read as steps.
        let steps = match event {
            Event::Start(Tag::HtmlBlock) => continue,
            Event::Html(s) => {
                block.push_str(&s);
                continue;
            }
            Event::End(TagEnd::HtmlBlock) => html.steps(&std::mem::take(&mut block)),
            Event::InlineHtml(s) => html.steps(&s),
            // The words inside an `<audio>` or a `<video>` of a paragraph are what a browser shows that cannot play it.
            Event::Text(_) | Event::Code(_) | Event::SoftBreak if html.in_media() => continue,
            event => vec![html::Step::Event(event)],
        };
        for item in steps {
            let event = match item {
                html::Step::Event(event) => event,
                html::Step::Space => {
                    // White space between elements separates words, but never starts a part or a line.
                    let after_words = r.job.text.ends_with(|c: char| !c.is_whitespace());
                    if code.is_some() || !after_words || !r.row.is_empty() || image.is_some() {
                        continue;
                    }
                    Event::Text(" ".into())
                }
                html::Step::Size(width, height) => {
                    image_size = (width, height);
                    continue;
                }
                html::Step::Media(media) => {
                    image_media = Some(media);
                    continue;
                }
                html::Step::Underline => {
                    underlined += 1;
                    continue;
                }
                html::Step::EndUnderline => {
                    underlined = underlined.saturating_sub(1);
                    continue;
                }
                html::Step::Block { name, align } => {
                    r.break_block(ui, prose);
                    let parent_align = r.blocks.last().map_or(Align::Min, |(_, align)| *align);
                    r.blocks.push((name, align.unwrap_or(parent_align)));
                    continue;
                }
                html::Step::EndBlock(name) => {
                    r.break_block(ui, prose);
                    if let Some(at) = r.blocks.iter().rposition(|(open, _)| *open == name) {
                        r.blocks.truncate(at);
                    }
                    continue;
                }
                html::Step::Details { open } => {
                    r.break_block(ui, prose);
                    r.folds.push(Fold { id: r.fold_count, open, summarized: false });
                    r.fold_count += 1;
                    continue;
                }
                html::Step::Summary => {
                    r.break_block(ui, prose);
                    r.summarizing = r.folds.last().is_some_and(|fold| !fold.summarized);
                    continue;
                }
                html::Step::EndSummary => {
                    r.break_block(ui, prose);
                    r.summarizing = false;
                    continue;
                }
                html::Step::EndDetails => {
                    r.break_block(ui, prose);
                    r.summarizing = false;
                    if r.folds.last().is_some_and(|fold| !fold.summarized) {
                        r.summarize(ui, prose);
                    }
                    r.folds.pop();
                    continue;
                }
            };
            if let Some(doc_image) = &mut image {
                match &event {
                    Event::End(TagEnd::Image) => {}
                    Event::Text(s) | Event::Code(s) => {
                        let format = TextFormat {
                            italics: true,
                            ..TextFormat::simple(FontId::proportional(em), t.muted)
                        };
                        doc_image.alt.append(s, 0.0, format);
                        continue;
                    }
                    _ => continue,
                }
            }
            // White space and links between the images of a paragraph keep them on one row.
            let between = match &event {
                Event::Text(s) => s.trim().is_empty(),
                Event::SoftBreak | Event::HardBreak => true,
                Event::Start(Tag::Image { .. } | Tag::Link { .. }) => true,
                Event::End(TagEnd::Image | TagEnd::Link) => true,
                _ => false,
            };
            if !r.row.is_empty() {
                if !between {
                    r.close(ui, prose);
                } else if matches!(event, Event::HardBreak) {
                    // A hard break, such as `<br>`, puts the next image of the row on a line of its own.
                    r.row_break = true;
                    continue;
                } else if matches!(event, Event::Text(_) | Event::SoftBreak) {
                    continue;
                }
            }
            let starts_image = matches!(event, Event::Start(Tag::Image { .. }));
            let after_break = r.job.text.ends_with('\n');
            let mut run = |text: &str, code: bool, linked: bool| {
                // The words after a row of images start the part of their own without the space between them.
                let text = if r.job.is_empty() && !code { text.trim_start() } else { text };
                let family = if strong > 0 { theme::semibold() } else { FontFamily::Proportional };
                let line = prose
                    .line(em)
                    .map(|line| if size == em { line } else { (size * 1.25).round() });
                let quoted = r.quotes.last().is_some_and(|quote| quote.alert.is_none());
                let color = if quoted { t.muted } else { t.text };
                let mut format = TextFormat {
                    line_height: line,
                    italics: slanted > 0,
                    ..TextFormat::simple(FontId::new(size, family), color)
                };
                let start = r.job.text.chars().count();
                if code && prose.inline {
                    // A shorter line puts the smaller code on the body's baseline. egui sets a shorter line at the
                    // bottom of its row and centers each glyph in the height of its line.
                    let smaller = FontId::new(size * 0.875, FontFamily::Monospace);
                    let rise = ascent(ui, &format.font_id) - ascent(ui, &smaller);
                    let (body_height, code_height) =
                        ui.fonts_mut(|f| (f.row_height(&format.font_id), f.row_height(&smaller)));
                    format.line_height =
                        line.map(|line| line - 2.0 * rise + body_height - code_height);
                    format.font_id.size = smaller.size;
                }
                if linked {
                    format.color = t.accent;
                }
                if underlined > 0 {
                    format.underline = Stroke::new(1.0, format.color);
                }
                append(&mut r.job, text, format, code);
                let chars = start..r.job.text.chars().count();
                if code && prose.inline {
                    r.codes.push(chars.clone());
                }
                chars
            };
            let linked = link.is_some();
            match event {
                Event::Text(s) if code.is_some() => code.iter_mut().for_each(|c| c.0.push_str(&s)),
                Event::Text(s) => {
                    let mut end = 0;
                    let bare = if linked { Vec::new() } else { links::addresses(&s) };
                    for (address, target) in bare {
                        run(&s[end..address.start], false, false);
                        end = address.end;
                        r.links.push((run(&s[address], false, true), target));
                    }
                    run(&s[end..], false, linked);
                }
                Event::Code(s) => _ = run(&s, true, linked),
                // A line of source after a break, such as `<br>`, starts its line without a space.
                Event::SoftBreak if after_break => {}
                Event::SoftBreak => _ = run(" ", false, linked),
                Event::HardBreak => _ = run("\n", false, linked),
                Event::Start(Tag::Heading { level, .. }) => {
                    let step = match level {
                        HeadingLevel::H1 => 0,
                        HeadingLevel::H2 => 1,
                        HeadingLevel::H3 => 2,
                        _ => 3,
                    };
                    (size, strong) = ((prose.headings[step] * em).round(), strong + 1);
                }
                Event::End(TagEnd::Heading(level)) => {
                    r.end(ui, prose, Some(level));
                    (size, strong) = (em, strong - 1);
                }
                Event::Start(Tag::Strong) => strong += 1,
                Event::End(TagEnd::Strong) => strong -= 1,
                Event::Start(Tag::Emphasis) => slanted += 1,
                Event::End(TagEnd::Emphasis) => slanted -= 1,
                Event::Start(Tag::Link { dest_url, .. }) => {
                    link = Some((r.job.text.chars().count(), dest_url.to_string()));
                }
                Event::End(TagEnd::Link) => {
                    if let Some((start, target)) = link.take() {
                        let end = r.job.text.chars().count();
                        if start < end {
                            r.links.push((start..end, target));
                        }
                    }
                }
                // An image in a table's cell is its alt text.
                Event::Start(Tag::Image { dest_url, .. }) if table.is_none() => {
                    let (source, alt) = (dest_url.to_string(), LayoutJob::default());
                    let target = link.as_ref().map(|(_, target)| target.clone());
                    let (width, height) = std::mem::take(&mut image_size);
                    image = Some(image::DocImage {
                        source,
                        alt,
                        target,
                        width,
                        height,
                        new_line: false,
                        media: image_media.take(),
                    });
                }
                Event::End(TagEnd::Image) if image.is_some() => {
                    // The words before the image are a part of their own, and white space before it is dropped.
                    if r.job.text.trim().is_empty() {
                        r.job = LayoutJob::default();
                    } else {
                        trim_end(&mut r.job);
                        r.end(ui, prose, None);
                    }
                    if let Some((start, _)) = &mut link {
                        *start = 0;
                    }
                    let new_line = std::mem::take(&mut r.row_break) && !r.row.is_empty();
                    r.row.extend(image.take().map(|image| image::DocImage { new_line, ..image }));
                }
                Event::Start(Tag::BlockQuote(alert)) => {
                    r.break_block(ui, prose);
                    r.quote(ui, prose, alert);
                }
                Event::End(TagEnd::BlockQuote(_)) => {
                    r.break_block(ui, prose);
                    r.quotes.pop();
                }
                Event::Start(Tag::List(start)) => {
                    // An item's text before its own list is a part of its own, set in at the item's depth.
                    r.end(ui, prose, None);
                    r.lists.push(start);
                }
                Event::End(TagEnd::List(_)) => _ = r.lists.pop(),
                Event::Start(Tag::Item) => {
                    r.end(ui, prose, None);
                    let depth = r.lists.len();
                    r.pending.0 = r.lists.last_mut().map(|start: &mut Option<u64>| match start {
                        Some(n) => (format!("{n}."), *n += 1).0,
                        None => ["•", "◦", "▪"][(depth.max(1) - 1).min(2)].to_string(),
                    });
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let fenced = match &kind {
                        CodeBlockKind::Fenced(info) => Some(fences.lang(info)),
                        CodeBlockKind::Indented => None,
                    };
                    code = Some((String::new(), fenced));
                }
                Event::End(TagEnd::CodeBlock) => {
                    r.end(ui, prose, None);
                    let space = r.space(prose, "block");
                    let (text, fenced) = code.take().unwrap_or_default();
                    let (text, fenced) = match fenced {
                        Some(lang) => (text, Some(lang)),
                        None => indented_fence(&text, fences)
                            .map_or((text, None), |(t, l)| (t, Some(l))),
                    };
                    let text = text.trim_end_matches('\n');
                    let mut colored = highlighted(ui, text, fenced.flatten());
                    // Prose set smaller than code, as in a card, sets its code at its own size.
                    sized(&mut colored, prose.size.min(CODE));
                    // An indented block is set in as plain text often is, such as for a formula, and only a fence that
                    // says it is code puts it on a panel.
                    let (lead, look) = match (prose.code, fenced) {
                        (Fence::Panel { pad }, Some(_)) => {
                            (0.0, PartLook::Fenced { pad: (pad * em).round() })
                        }
                        (Fence::Flush, Some(_)) => (0.0, PartLook::Plain),
                        _ => (columns, PartLook::Plain),
                    };
                    let mut part =
                        Part::new(space, lead + step * r.lists.len() as f32, None, colored, ui);
                    part.look = look;
                    part.fence =
                        fenced.flatten().map(|lang| (lang, egui::util::hash((lang, text))));
                    r.push(ui, prose, part);
                }
                Event::Start(Tag::Table(aligns)) => {
                    use pulldown_cmark::Alignment;
                    let aligns = aligns.into_iter().map(|align| match align {
                        Alignment::Right => Align::RIGHT,
                        Alignment::Center => Align::Center,
                        Alignment::Left | Alignment::None => Align::LEFT,
                    });
                    table = Some((aligns.collect(), Vec::new()));
                }
                Event::Start(Tag::TableHead) => {
                    table.iter_mut().for_each(|(_, rows)| rows.push(Vec::new()));
                    strong += 1;
                }
                Event::End(TagEnd::TableHead) => strong -= 1,
                Event::Start(Tag::TableRow) => {
                    table.iter_mut().for_each(|(_, rows)| rows.push(Vec::new()));
                }
                Event::End(TagEnd::TableCell) => {
                    let mut text = std::mem::take(&mut r.job);
                    crate::markup::stepped(&mut text, &t);
                    let (links, codes) =
                        (std::mem::take(&mut r.links), std::mem::take(&mut r.codes));
                    if let Some(row) = table.as_mut().and_then(|(_, rows)| rows.last_mut()) {
                        row.push(crate::table::RichCell { text, links, codes });
                    }
                }
                Event::End(TagEnd::Table) => {
                    let space = r.space(prose, "block");
                    let lead = step * r.lists.len() as f32;
                    let mut part = Part::new(space, lead, None, LayoutJob::default(), ui);
                    part.table = table
                        .take()
                        .map(|(aligns, rows)| crate::table::Rich::new(ui, aligns, rows));
                    r.push(ui, prose, part);
                }
                Event::End(TagEnd::Paragraph | TagEnd::Item) => {
                    r.end(ui, prose, None);
                }
                Event::Rule => {
                    r.end(ui, prose, None);
                    let space = r.space(prose, "block");
                    let mut part = Part::new(space, 0.0, None, LayoutJob::default(), ui);
                    (part.look, part.lines) = (PartLook::Rule, Vec::new());
                    r.push(ui, prose, part);
                }
                _ => {}
            }
            // An image in a table's cell does not take the size that `<img>` gives.
            if starts_image {
                (image_size, image_media) = ((None, None), None);
            }
        }
    }
    r.close(ui, prose);
    let line = line_at(first.unwrap_or(read));
    r.parts[lined..].iter_mut().for_each(|part| part.line = line);
    r.parts
}

/// `job` without the white space that ends it, such as the break before an image that ends its words.
fn trim_end(job: &mut LayoutJob) {
    let length = job.text.trim_end().len();
    job.text.truncate(length);
    job.sections.retain(|section| section.byte_range.start.0 < length);
    if let Some(last) = job.sections.last_mut() {
        last.byte_range.end.0 = last.byte_range.end.0.min(length);
    }
}

/// `range` widened to at least one char, so an error between two chars is still squiggled.
fn widened(range: &Range<usize>) -> Range<usize> {
    range.start..range.end.max(range.start + 1)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Face {
    color: Color32,
    slanted: bool,
    strong: bool,
    /// Whether a line through the text strikes it out, in the text's own color.
    struck: bool,
}

impl Face {
    fn colored(color: Color32) -> Face {
        Face { color, slanted: false, strong: false, struck: false }
    }
}

/// Draws a few read-only lines of source in a card.
pub fn block(ui: &mut Ui, text: &str, lang: Option<Lang>) -> Response {
    let mut job = highlighted(ui, text, lang);
    job.wrap.max_width = ui.available_width();
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.add(Label::new(galley))
}

/// Colors `text` by `lang` as [`block`] draws the text.
///
/// It is set at the size of a card's words, as the app's other popovers are, rather than at the code's own size.
pub(crate) fn highlighted(ui: &Ui, text: &str, lang: Option<Lang>) -> LayoutJob {
    let id = ui.scope_id().with(("code block", text));
    let editor = CodeEditor { lang, ..CodeEditor::default() };
    let mut job = colored(ui, id, text, (&editor, &[]), (&[], None, None), &sides(text));
    sized(&mut job, HINT);
    job
}

/// Sets every section of `job` at `size`.
fn sized(job: &mut LayoutJob, size: f32) {
    for section in &mut job.sections {
        section.format.font_id.size = size;
    }
}

/// `text` laid out and colored by `editor` and the runs `tokens`.
///
/// The lexer runs are kept in the memory of editor `id`, and its lines are muted where `sides` marks a conflict.
///
/// The meaning of a name overrides its syntax color. Of the matches `found`, the one at `current` is drawn in the
/// current-match colors, and the name `linked` is underlined.
fn colored(
    ui: &Ui,
    id: Id,
    text: &str,
    (editor, tokens): (&CodeEditor, &[(Range<usize>, Token)]),
    (found, current, linked): (&[Range<usize>], Option<usize>, Option<&Range<usize>>),
    sides: &[Option<Side>],
) -> LayoutJob {
    let t = theme(ui);
    // A face and the ground it is drawn on, by each byte.
    let mut styles = vec![(Face::colored(t.text), Color32::TRANSPARENT); text.len()];
    let fences = fences(ui.ctx());
    let lexed: Vec<(Range<usize>, Token)> = editor.lang.map_or_else(Vec::new, |lang| {
        crate::window_memory::record::<Lexed>(ui.ctx(), id.with("lexed"));
        ui.data_mut(|d| {
            let lexed = d.get_temp_mut_or_default::<Lexed>(id.with("lexed"));
            lexed.update(lang, fences, text);
            lexed.tokens().collect()
        })
    });
    for (bytes, token) in tokens.iter().cloned().chain(lexed) {
        let style = (token_face(&t, token), Color32::TRANSPARENT);
        styles[bytes.start.min(text.len())..bytes.end.min(text.len())].fill(style);
    }
    // Each char's byte, and the text's end after the last.
    let bytes: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
    let byte = |at: usize| bytes[at.min(bytes.len() - 1)].min(text.len());
    for (range, meaning) in editor.regions.iter() {
        let Some(meant) = meant(&t, meaning) else { continue };
        for style in &mut styles[byte(range.start)..byte(range.end)] {
            // What the check resolved a name to outweighs the lexer's guess from its text, but for its weight,
            // which says the name is defined there.
            style.0 = Face { strong: style.0.strong, ..meant };
        }
    }
    // Unused code is drawn in `subtle` whatever its syntax, and deprecated code is struck out in its own color.
    for (range, meaning) in editor.regions.iter() {
        let Some((_, why)) = meaning.finding() else { continue };
        for style in &mut styles[byte(range.start)..byte(range.end)] {
            if why.unused {
                style.0.color = t.subtle;
            }
            style.0.struck |= why.deprecated;
        }
    }
    // A conflict's marker lines are muted, and the check reads them rather than the author's code.
    let mut start = 0;
    for (line, side) in text.split('\n').zip(sides) {
        if side.is_some_and(|side| side.marks()) {
            styles[start..start + line.len()].fill((Face::colored(t.muted), Color32::TRANSPARENT));
        }
        start += line.len() + 1;
    }
    for (at, range) in found.iter().enumerate() {
        let (color, background) = match current == Some(at) {
            true => (t.found_current_text, t.found_current),
            false => (t.accent, t.found()),
        };
        for style in &mut styles[byte(range.start)..byte(range.end)] {
            style.0.color = color;
            style.1 = background;
        }
    }
    let linked = linked.map_or(0..0, |range| byte(range.start)..byte(range.end));
    let format = |face: Face, underline: Stroke, background: Color32| {
        let family = if face.strong { theme::mono_semibold() } else { FontFamily::Monospace };
        TextFormat {
            font_id: FontId::new(CODE, family),
            color: face.color,
            italics: face.slanted,
            underline,
            strikethrough: match face.struck {
                true => Stroke::new(1.0, face.color),
                false => Stroke::NONE,
            },
            background,
            ..Default::default()
        }
    };
    let mut job = LayoutJob::default();
    // A job with no run lays out a row of no height, which draws an empty file's number and band above the editor.
    if text.is_empty() {
        job.append("", 0.0, format(Face::colored(t.text), Stroke::NONE, Color32::TRANSPARENT));
    }
    let mut from = 0;
    for at in 1..=text.len() {
        let differs =
            || styles[at] != styles[from] || linked.contains(&at) != linked.contains(&from);
        if at == text.len() || differs() && text.is_char_boundary(at) {
            let (face, background) = styles[from];
            let underline = match linked.contains(&from) {
                true => Stroke::new(1.0, face.color),
                false => Stroke::NONE,
            };
            job.append(&text[from..at], 0.0, format(face, underline, background));
            from = at;
        }
    }
    job
}

/// The mark under the chars of a finding's span, in the color of its severity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Mark {
    /// A wave under an error or a warning.
    Wave(Color32),
    /// A dotted line under information.
    Dotted(Color32),
    /// A few dots under the start of a hint.
    Hinted(Color32),
}

/// Picks the color of a finding of `severity`.
pub(crate) fn severity_color(t: &Theme, severity: Severity) -> Color32 {
    match severity {
        Severity::Error => t.danger,
        Severity::Warning => t.warn,
        Severity::Info => t.accent,
        Severity::Hint => t.subtle,
    }
}

/// The mark under each char of `text`.
///
/// A conflict is never marked, and the most severe finding on a char marks it. A stale finding is marked faded.
fn diagnostic_marks(
    t: &Theme,
    text: &str,
    regions: &[(Range<usize>, Meaning)],
    sides: &[Option<Side>],
) -> Vec<Option<Mark>> {
    // One past the last char, where a diagnostic at the end of the text is drawn as a character of its own.
    let mut marks: Vec<Option<(Severity, Mark)>> = vec![None; text.chars().count() + 1];
    let mut conflicted = vec![false; marks.len()];
    let mut start = 0;
    for (line, side) in text.split('\n').zip(sides) {
        let len = line.chars().count();
        if side.is_some() {
            conflicted[start..start + len].fill(true);
        }
        start += len + 1;
    }
    for (range, meaning) in regions {
        let Some((severity, why)) = meaning.finding() else { continue };
        if conflicted.get(range.start).copied().unwrap_or(false) {
            continue;
        }
        let color = severity_color(t, severity);
        let color = if why.stale { t.stale(color) } else { color };
        let mark = match severity {
            Severity::Error | Severity::Warning => Mark::Wave(color),
            Severity::Info => Mark::Dotted(color),
            Severity::Hint => Mark::Hinted(color),
        };
        let range = widened(range);
        let (from, to) = (range.start.min(marks.len()), range.end.min(marks.len()));
        for marked in &mut marks[from..to] {
            if marked.is_none_or(|(was, _)| severity <= was) {
                *marked = Some((severity, mark));
            }
        }
    }
    marks.into_iter().map(|marked| marked.map(|(_, mark)| mark)).collect()
}

/// Picks the face of a run of kind `token`.
fn token_face(t: &Theme, token: Token) -> Face {
    let slanted = matches!(token, Token::Emphasis | Token::Builtin | Token::Type);
    let strong = matches!(token, Token::Strong | Token::Defined | Token::Class);
    Face { color: t.syntax.of(token), slanted, strong, struck: false }
}

/// Formats a run of kind `token` in a program's output, over the `plain` format of the output's text.
pub(crate) fn token_format(t: &Theme, token: Token, plain: &TextFormat) -> TextFormat {
    let face = token_face(t, token);
    let family = if face.strong { theme::mono_semibold() } else { FontFamily::Monospace };
    TextFormat {
        font_id: FontId::new(plain.font_id.size, family),
        color: face.color,
        italics: face.slanted,
        ..plain.clone()
    }
}

/// Picks the face of a name meaning `meaning`, matching the lexer, or none where its syntax color applies.
fn meant(t: &Theme, meaning: &Meaning) -> Option<Face> {
    meaning.token().map(|token| token_face(t, token))
}

/// Applies `change` to the format of the bytes `range` of `job`, splitting the sections that straddle its ends.
pub(super) fn restyle(job: &mut LayoutJob, range: Range<usize>, change: impl Fn(&mut TextFormat)) {
    let mut sections = Vec::with_capacity(job.sections.len() + 2);
    for section in job.sections.drain(..) {
        let (start, end) = (section.byte_range.start.0, section.byte_range.end.0);
        let cuts = [start, range.start.clamp(start, end), range.end.clamp(start, end), end];
        for (k, bytes) in cuts.windows(2).filter(|w| w[0] < w[1]).map(|w| w[0]..w[1]).enumerate() {
            let mut part = section.clone();
            part.byte_range = egui::text::ByteIndex(bytes.start)..egui::text::ByteIndex(bytes.end);
            // Only the first of the sections cut from a section keeps the space that leads it.
            if k > 0 {
                part.leading_space = 0.0;
            }
            if range.contains(&bytes.start) {
                change(&mut part.format);
            }
            sections.push(part);
        }
    }
    job.sections = sections;
}

/// Draws `format` as red, struck-through text that a diff removes.
pub(super) fn removal(t: &Theme, format: &mut TextFormat) {
    let color = t.removed_text();
    (format.background, format.color, format.strikethrough) =
        (t.removed(), color, Stroke::new(1.0, color));
}

/// Draws `format` as text that a diff adds, in its green on its green ground.
pub(super) fn addition(t: &Theme, format: &mut TextFormat) {
    (format.background, format.color) = (t.added(), t.added_text());
}
