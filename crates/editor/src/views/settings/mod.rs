//! The tables that edit the files of the settings.
//!
//! An edit changes only the keys that it is about, so a person's comments stay, and is one step of the text's history.

use serde_json::{Map, Value};

use crate::document::Text;
use crate::document::doc::DiskChange;
use crate::system::jsonc;
use crate::views::PreviewCtx;

pub(crate) mod preferences;
pub(crate) mod shortcuts;
pub(crate) mod theme;

/// Reads the object that `text` writes.
fn object(text: &str) -> Option<Map<String, Value>> {
    if text.trim().is_empty() { Some(Map::new()) } else { jsonc::parse(text).ok() }
}

/// Changes the object that the text of `ctx` writes by `change`.
fn edit(ctx: &mut PreviewCtx, change: impl FnOnce(&mut Map<String, Value>)) {
    let text = ctx.doc.text().to_string();
    let Some(old) = object(&text) else { return };
    let mut new = old.clone();
    change(&mut new);
    let edited = jsonc::patch(&text, &old.into(), &new.into());
    if let Some(DiskChange { bytes, inserted }) = DiskChange::between(&text, &edited) {
        Text { doc: &mut *ctx.doc, view: &mut ctx.views.text }.splice(bytes, &inserted);
    }
}

/// Orders the changed rows of `count` first, and returns the order and the number of changed rows.
fn changed_first(count: usize, changed: impl Fn(usize) -> bool) -> (Vec<usize>, usize) {
    let (mut order, others): (Vec<usize>, Vec<usize>) = (0..count).partition(|&row| changed(row));
    let lead = order.len();
    order.extend(others);
    (order, lead)
}

fn unreadable(ui: &mut egui::Ui) {
    let why = "Fix the errors in the code to see the table";
    ui.centered_and_justified(|ui| ui::hint(ui, why));
}
