//! Goes to a place in the file on screen.

use ropey::Rope;
use ui::input::Choice;

use crate::document::{Doc, doc};
use crate::views::{Place, Unit, goto};
use crate::window::{Tab, Window, quantity, thousands};

/// The places of the file on screen that are read before the palette borrows the app.
pub(crate) struct Places {
    pub(crate) unit: Unit,
    /// The place of the caret, counted from 0.
    pub(crate) caret: u64,
    pub(crate) count: u64,
    /// The text whose lines are the places.
    text: Option<Rope>,
}

impl Window {
    /// Whether the tab of `view` shows lines, rows or bytes to go to.
    pub(crate) fn has_places(&self, view: crate::focus::ViewId) -> bool {
        let Some(tab) = self.tabs.tab_by_id(view) else { return false };
        let doc = self.tabs.doc_of(tab);
        lines(tab, doc).is_some()
            || tab.active_view(doc).is_some_and(|view| view.places().is_some())
    }

    /// Measures the places of the active tab.
    pub(crate) fn places(&self) -> Option<Places> {
        let tab = self.tabs.active_tab()?;
        let doc = self.tabs.doc_of(tab);
        if let Some(doc) = lines(tab, doc) {
            let caret = doc::line(doc.text(), tab.views.text.selection.1) as u64;
            let (count, text) = (doc.text().len_lines() as u64, Some(doc.text().clone()));
            return Some(Places { unit: Unit::Line, caret, count, text });
        }
        let (unit, caret, count) = tab.active_view(doc)?.places()?;
        Some(Places { unit, caret, count, text: None })
    }

    /// Goes to `place` in the tab on screen.
    pub(crate) fn go(&mut self, ctx: &egui::Context, place: Place) {
        let Some(view) = self.tabs.active_tab().map(Tab::id) else { return };
        let Some((tab, doc)) = self.tabs.tab_doc_mut(view) else { return };
        if let Some(doc) = lines(tab, doc.as_deref()) {
            let at = doc::position(doc.text(), char_at(doc.text(), place), false);
            self.revealing.request(Some(tab.id()), at..at, true);
        } else if let Some(view) = tab.active_view_mut(doc.as_deref()) {
            view.go(place);
        }
        ctx.request_repaint();
    }
}

/// Picks the text `doc` of `tab` where the tab shows its lines.
fn lines<'a>(tab: &Tab, doc: Option<&'a Doc>) -> Option<&'a Doc> {
    doc.filter(|doc| tab.shows(Some(doc)).is_none_or(|preview| preview.build.is_none()))
}

/// The char that `place` names in `text`.
fn char_at(text: &Rope, place: Place) -> usize {
    let line = (place.at as usize).min(text.len_lines().saturating_sub(1));
    let start = text.line_to_char(line);
    let chars = text.line(line).chars();
    let width = chars.take_while(|c| *c != '\n' && *c != '\r').count();
    start + (place.column.unwrap_or(0) as usize).min(width)
}

/// The palette's choices for the `query` after `:`.
///
/// The place that the query names comes first, and the forms of a query follow it, muted, since they only teach.
pub(crate) fn choices(query: &str, places: Option<&Places>) -> Vec<Choice> {
    let Some(places) = places else {
        let note = "The file shown has no lines to go to";
        return vec![Choice { name: note.into(), muted: true, ..Default::default() }];
    };
    let resolved = goto::resolve(query, places.unit, places.caret, places.count);
    let first = match resolved {
        Some(place) => Some(Choice { code: true, ..reached(places, place) }),
        None if query.trim().is_empty() => None,
        None => {
            Some(Choice { name: places.unit.invalid().into(), muted: true, ..Default::default() })
        }
    };
    let forms = places.unit.forms().iter().map(|(example, what)| Choice {
        name: (*example).into(),
        detail: (*what).into(),
        muted: true,
        code: true,
        ..Default::default()
    });
    first.into_iter().chain(forms).collect()
}

/// Turns `place` into a choice among `places`.
fn reached(places: &Places, place: Place) -> Choice {
    let (name, detail) = match places.unit {
        Unit::Line => {
            let name = match place.column {
                Some(column) => format!("{}:{}", place.at + 1, column + 1),
                None => format!("{}", place.at + 1),
            };
            let line = places.text.as_ref().map(|text| text.line(place.at as usize).to_string());
            (name, line.unwrap_or_default().trim().to_string())
        }
        Unit::Row => {
            (format!("{}", place.at + 1), format!("of {}", quantity(places.count as usize, "row")))
        }
        Unit::Byte => {
            let share = (place.at as f64 / places.count.max(1) as f64 * 100.0).floor();
            let detail = format!("{} · {share}% through the file", thousands(place.at as usize));
            (format!("0x{:X}", place.at), detail)
        }
    };
    let (first, last) = match places.unit {
        Unit::Line => ("the first line", "the last line"),
        Unit::Row => ("the first row", "the last row"),
        Unit::Byte => ("the first byte", "the last byte"),
    };
    let detail = match place.clamped {
        false => detail,
        true if place.at == 0 => format!("before the start, so {first}"),
        true => format!("past the end, so {last}"),
    };
    Choice { name, detail, ..Default::default() }
}
