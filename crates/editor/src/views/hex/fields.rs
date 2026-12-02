//! A Structure tab that lists the fields of a file's structure next to its bytes in the other pane.
//!
//! The tab and the bytes share a [`Link`]. A click on a field selects its bytes, and the field that the bytes' cursor
//! is in is selected in the tree, as a Preview tab follows its text.

use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dissect::Field;
use egui::Ui;

use crate::views::View;
use crate::views::file::{FileCtx, FileView, downcast};
use crate::window::Effect;

/// The state that a file's bytes share with its Structure tab.
#[derive(Debug, Default)]
pub(crate) struct Link {
    /// The file's fields, or none while they are being read or where the file has none.
    pub(crate) fields: Option<Arc<Field>>,
    /// Whether the fields are still being read.
    pub(crate) reading: bool,
    /// The bytes selected.
    pub(crate) selection: Range<u64>,
    /// The byte of the cursor.
    pub(crate) head: u64,
    /// The bytes of the field that the tab picked.
    ///
    /// The bytes select them on their next frame.
    pub(crate) picked: Option<Range<u64>>,
    /// The path of a field that the tab shows open and that is still to be read.
    pub(crate) unread: Option<Vec<usize>>,
}

/// A [`Link`] between frames and between the two panes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Linked(Arc<Mutex<Link>>);

impl Linked {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Link> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `self` and `other` link the same bytes.
    pub(crate) fn same(&self, other: &Linked) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The view of a Structure tab.
pub(crate) struct FieldsView {
    pub(crate) link: Linked,
    tree: ui::hex::tree::Tree,
    /// The path of the field last picked in the tree. Its parent may have the same bytes.
    picked: Option<Vec<usize>>,
}

impl FieldsView {
    pub(crate) fn new(link: Linked) -> FieldsView {
        FieldsView { link, tree: ui::hex::tree::Tree::default(), picked: None }
    }
}

/// Whether `view` is a Structure tab's.
pub(crate) fn is_fields(view: &dyn FileView) -> bool {
    downcast::<FieldsView>(view).is_some()
}

impl View for FieldsView {}

impl FileView for FieldsView {
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect> {
        let (fields, selection, head, reading, waiting) = {
            let link = self.link.lock();
            let waiting = link.picked.is_some();
            (link.fields.clone(), link.selection.clone(), link.head, link.reading, waiting)
        };
        let Some(root) = fields else {
            let hint = if reading { "Reading the fields…" } else { "The file has no fields." };
            ui.centered_and_justified(|ui| ui::hint(ui, hint));
            return Vec::new();
        };
        // The picked field stays selected until the selection of the bytes moves off it.
        self.picked = self.picked.take().filter(|path| waiting || root.at(path).range == selection);
        let focus = self.picked.clone().unwrap_or_else(|| root.focus(&selection, head));
        let refresh = ctx.shared.limits.refresh;
        let answer =
            ui::hex::tree::tree(ui, &root, &focus, head, &mut self.tree, refresh, ctx.page_keys);
        let mut link = self.link.lock();
        if let Some(path) = answer.picked {
            link.picked = Some(root.at(&path).range.clone());
            self.picked = Some(path);
            ui.ctx().request_repaint();
        }
        if answer.unread.is_some() && link.unread != answer.unread {
            link.unread = answer.unread;
            ui.ctx().request_repaint();
        }
        Vec::new()
    }
}
