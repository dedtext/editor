//! The card that explains the span under the pointer.

use std::ops::Range;

use egui::{Id, Rect, Response, Ui};

use super::view::overlapping;
use super::{CodeEditor, Explanation, HoverDoc, Severity, severity_color, widened};
use crate::Theme;
use crate::card::{Card, Place};
use crate::theme::theme;

/// The text a popover is drawn for, while the pointer moves from the text into the popover.
#[derive(Clone, Copy)]
struct Target {
    /// The place in the text where the pointer pointed.
    at: usize,
    /// The popover that the text draws.
    id: Id,
    /// The text's box.
    under: Rect,
}

/// A finding at a char.
struct Finding<'a> {
    severity: Severity,
    start: usize,
    why: &'a Explanation,
    /// The chars that the finding marks.
    marked: Range<usize>,
}

/// The content of a char's card.
#[derive(Default)]
struct Hover<'a> {
    /// The findings at the char by severity and then by start.
    findings: Vec<Finding<'a>>,
    documented: Option<(&'a HoverDoc, Range<usize>)>,
    /// The word whose hover the server has not answered yet.
    waiting: Option<Range<usize>>,
}

impl<'a> Hover<'a> {
    /// Reads the hover of the char `at`, without its findings where a chip `on_chip` under the pointer says them.
    fn new(editor: &'a CodeEditor, at: usize, on_chip: bool) -> Hover<'a> {
        let findings = overlapping(&editor.regions, at..at).filter_map(|(range, meaning)| {
            let (severity, why) = meaning.finding()?;
            let marked = widened(range);
            let finding = Finding { severity, start: range.start, why, marked };
            finding.marked.contains(&at).then_some(finding)
        });
        let mut findings: Vec<_> = findings.filter(|_| !on_chip).collect();
        findings.sort_by_key(|finding| (finding.severity, finding.start));
        let name = editor.name_before(at).map(|k| &editor.names[k]);
        let name = name.filter(|name| name.range.contains(&at));
        let documented = name.and_then(|name| Some((name.doc.as_deref()?, name.range.clone())));
        let waiting = editor.hovering.clone().filter(|word| word.contains(&at));
        Hover { findings, documented, waiting }
    }

    /// The chars that the card lies under.
    ///
    /// The worst finding comes before the name that the card describes.
    fn span(&self) -> Option<Range<usize>> {
        let marked = self.findings.first().map(|finding| &finding.marked);
        let name = self.documented.as_ref().map(|(_, range)| range);
        marked.or(name).or(self.waiting.as_ref()).cloned()
    }

    fn card(&self, t: &Theme, editor: &CodeEditor) -> Card<'_> {
        let doc = self.documented.as_ref().map(|(doc, _)| *doc);
        let findings = self.findings.iter();
        Card {
            findings: findings.map(|f| (severity_color(t, f.severity), f.why)).collect(),
            head: doc.map(|d| (d.header.as_str(), d.lang)),
            note: doc.map(|d| d.note.as_str()),
            sample: doc.and_then(|d| Some((d.sample.as_deref()?, d.faded))),
            body: doc.map(|d| d.doc.as_str()),
            loading: doc.is_none() && self.waiting.is_some(),
            foot: doc.map_or(&[], |d| &d.foot),
            placeholder: None,
            lang: editor.lang,
        }
    }
}

/// Shows the card of the char `hovered`, and returns the link clicked in it and the box of the span to tint.
///
/// `text` is the response of the text and `under` gives the box of a range of its chars. The card is set right of
/// `chips`, and does not say the findings of a span while the pointer is `on_chip`.
pub(super) fn show(
    ui: &Ui,
    text: &Response,
    editor: &CodeEditor,
    hovered: Option<usize>,
    (chips, on_chip): (&[Rect], bool),
    under: impl Fn(&Range<usize>) -> Option<Rect>,
) -> (Option<Place>, Option<Rect>) {
    let (target, carded) = (text.id.with("target"), text.id.with("card"));
    let reaching = ui.data(|d| d.get_temp::<Target>(target));
    let reaching =
        reaching.filter(|reaching| crate::popover::reaches(ui.ctx(), reaching.id, reaching.under));
    let under_pointer = reaching.map_or(hovered, |reaching| Some(reaching.at));
    // The card that a key opened stays on its span wherever the pointer is.
    let at = editor.described.as_ref().map(|span| span.start).or(under_pointer);
    let hover = at.map(|at| Hover::new(editor, at, on_chip)).unwrap_or_default();
    let card = hover.card(&theme(ui), editor);
    let span = hover.span().and_then(|range| under(&range));
    let Some((at, span)) = at.zip(span).filter(|_| !card.is_empty()) else {
        ui.data_mut(|d| d.remove::<Target>(target));
        return (None, None);
    };
    ui.data_mut(|d| d.insert_temp(target, Target { at, id: carded, under: span }));
    let by_key = editor.described.is_some();
    let shown = crate::popover::card(ui.ctx(), carded, text, (span, chips), &card, by_key);
    let described = shown.is_some() && hover.documented.is_some();
    let tinted = editor.hovered.as_ref().filter(|_| described).and_then(under);
    (shown.flatten(), tinted)
}

impl CodeEditor {
    /// Finds the last name that starts at or before the char `at`.
    ///
    /// Names never overlap, so no other name may be at the char.
    pub(super) fn name_before(&self, at: usize) -> Option<usize> {
        self.names.partition_point(|name| name.range.start <= at).checked_sub(1)
    }
}
