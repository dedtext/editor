//! The marks that follow the text.
//!
//! A [`Doc`](crate::document::Doc) keeps every field of [`Layers`]. Every splice moves all of them, whether or not
//! a feature reads its layer before the next splice. A feature owns what its layer means.

use ropey::Rope;
use ui::code::Meaning;

use crate::document::{Doc, Position, Splice, TextView};
use crate::filetype::Kind;
use crate::system::Revision;

/// The text after a change and the view that took the step.
pub(crate) struct Context<'a> {
    pub(crate) text: &'a Rope,
    pub(crate) kind: Option<Kind>,
    pub(crate) path: &'a str,
    /// The view whose step changed the text.
    pub(crate) view: Option<&'a mut TextView>,
}

/// The reason that a layer is reset rather than moved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reset {
    /// The whole text changed, so nothing read from the old text describes the new one.
    Text,
    /// The kind of the text changed, so what its old language server said no longer applies.
    Kind,
    /// The path changed, or the text was read again, so what depends on the file's name and folder is found again.
    Path,
}

/// The marks of one feature on a text.
pub(crate) trait Layer: Send {
    /// Moves the marks through `splice`.
    fn moved(&mut self, splice: &Splice, context: &mut Context<'_>);

    /// Drops or finds again the marks that `reset` makes stale.
    fn reset(&mut self, reset: Reset, context: &mut Context<'_>);
}

/// The layers of one text.
#[derive(Default)]
pub(crate) struct Layers {
    tokens: Tokens,
    diagnostics: Diagnostics,
    pub(crate) served: ServedAnswer,
    pub(crate) runnables: crate::features::runner::Runnables,
    pub(crate) cells: crate::features::notebook::Cells,
    /// Counts each change of any layer.
    revision: Revision,
}

impl Layers {
    pub(crate) fn revision(&self) -> Revision {
        self.revision
    }

    /// The layers to replace one of, counting a change of what they draw.
    fn changed(&mut self) -> &mut Layers {
        self.revision.bump();
        self
    }

    /// Every layer, to move or reset them all.
    fn each(&mut self) -> [&mut dyn Layer; 5] {
        [
            &mut self.tokens,
            &mut self.diagnostics,
            &mut self.served,
            &mut self.runnables,
            &mut self.cells,
        ]
    }

    /// Moves every layer through `splice`.
    pub(crate) fn moved(&mut self, splice: &Splice, context: &mut Context<'_>) {
        self.each().into_iter().for_each(|layer| layer.moved(splice, context));
        self.revision.bump();
    }

    /// Resets every layer for `reset`.
    pub(crate) fn reset(&mut self, reset: Reset, context: &mut Context<'_>) {
        self.each().into_iter().for_each(|layer| layer.reset(reset, context));
        self.revision.bump();
    }
}

/// The chars of marks on a text with what each means.
///
/// A range whose chars a splice removes goes, and every change of the whole text or of its kind drops them all.
pub(crate) struct Spans<T>(Vec<(std::ops::Range<usize>, T)>);

impl<T> Default for Spans<T> {
    fn default() -> Spans<T> {
        Spans(Vec::new())
    }
}

/// The semantic tokens that a text's language server gave.
type Tokens = Spans<Semantic>;

/// The diagnostics of every writer in a text.
#[derive(Default)]
struct Diagnostics(Spans<Meaning>);

impl Layer for Diagnostics {
    fn moved(&mut self, splice: &Splice, context: &mut Context<'_>) {
        self.0.moved(splice, context);
        for (_, meaning) in &mut self.0.0 {
            meaning.finding_mut().into_iter().for_each(|why| why.stale = true);
        }
    }

    fn reset(&mut self, reset: Reset, context: &mut Context<'_>) {
        self.0.reset(reset, context);
    }
}

impl<T: Send + 'static> Layer for Spans<T> {
    fn moved(&mut self, splice: &Splice, context: &mut Context<'_>) {
        splice.moved(context.text, &mut self.0);
    }

    fn reset(&mut self, reset: Reset, _: &mut Context<'_>) {
        if reset != Reset::Path {
            self.0.clear();
        }
    }
}

/// A runnable that a language server reports in a file.
pub struct ServerRunnable {
    /// The start of the item's name.
    pub start: Position,
    /// The end of the whole item.
    pub end: Position,
    pub(crate) target: crate::features::runner::Target,
}

/// The latest answer of a text's language server to what runs in the text.
///
/// The flag says whether its positions count columns in UTF-16 units. The positions stay in that version, and the
/// runner moves them through the edits since as it takes the answer.
#[derive(Default)]
pub(crate) struct ServedAnswer(pub(crate) Option<(i32, bool, Vec<ServerRunnable>)>);

impl Layer for ServedAnswer {
    fn moved(&mut self, _: &Splice, _: &mut Context<'_>) {}

    fn reset(&mut self, _: Reset, _: &mut Context<'_>) {}
}

/// The tokens and diagnostics of a text.
impl Doc {
    /// Lists the chars of the server's semantic tokens by start.
    pub(crate) fn tokens(&self) -> &[(std::ops::Range<usize>, Semantic)] {
        &self.layers().tokens.0
    }

    /// Lists the chars of the diagnostics of every writer by start.
    pub(crate) fn diagnostics(&self) -> &[(std::ops::Range<usize>, Meaning)] {
        &self.layers().diagnostics.0.0
    }

    /// Stores `tokens` as the server's semantic tokens.
    pub(crate) fn set_tokens(&mut self, tokens: Vec<(std::ops::Range<usize>, Semantic)>) {
        self.layers_mut().changed().tokens = Spans(tokens);
    }

    /// Stores `items` as what its server says runs in `version`.
    pub(crate) fn set_served(&mut self, version: i32, items: Vec<ServerRunnable>, utf16: bool) {
        self.layers_mut().changed().served = ServedAnswer(Some((version, utf16, items)));
    }

    /// Stores `found` as the diagnostics of every writer.
    pub(crate) fn set_diagnostics(&mut self, found: Vec<(std::ops::Range<usize>, Meaning)>) {
        self.layers_mut().changed().diagnostics = Diagnostics(Spans(found));
    }
}

/// The meaning that a semantic token gives its name.
#[derive(Debug, Clone, PartialEq)]
pub struct Semantic {
    /// It is `None` where the editor does not color its type.
    pub meaning: Option<Meaning>,
    /// Whether the token is where its name is declared or defined.
    pub defines: bool,
    /// Whether its name comes from a library outside the project.
    pub foreign: bool,
}
