//! The views of a file that is not a text.
//!
//! Each view is a module of its own that implements [`FileView`] and gives an [`Opener`], which the row of its file
//! type names. The window draws a view and runs its commands only through the trait.

use std::any::Any;
use std::path::Path;

use egui::Ui;

use crate::document::doc::{self, Stamp};
use crate::filetype::Kind;
use crate::focus::{PendingFocus, Selection, ViewId};
use crate::system::work::Work;
use crate::views::View;
use crate::window::{
    Command, Effect, FileRead, OpenCtx, Shared, TabContent, Window, binary, read_view,
};
use crate::workspace::{folders, paths};

/// A view of a file read whole, or why the file could not be read.
pub(crate) type FileOpen = Result<Box<dyn FileView>, String>;

/// The reader that opens a file that is not text into its view.
pub(crate) struct Opener {
    /// Reads the file into its view, or says why it cannot.
    pub(crate) open: fn(&Path, &OpenCtx) -> FileOpen,
    /// The verb of the notice of a file that it cannot open.
    pub(crate) verb: &'static str,
}

/// Reads the file at `path` into the view that the row of `kind` names.
///
/// A file that is not text and whose row does not name a view shows its bytes, as does a HEIC photo that this platform
/// cannot decode. It is none where the file shows as text.
pub(crate) fn read(path: &str, kind: Option<Kind>, ctx: &OpenCtx) -> Option<FileOpen> {
    let bytes = || {
        (kind.is_none() && crate::media::raster::is_heic(path))
            || crate::document::doc::binary(Path::new(path))
    };
    let opener = kind.and_then(|kind| kind.filetype().opener);
    let opener = opener.or_else(|| bytes().then_some(crate::filetype::BYTES))?;
    Some(open(opener, Path::new(path), ctx))
}

/// Opens `file` with `opener`, naming the file by the label of `ctx` where it cannot.
pub(crate) fn open(opener: &Opener, file: &Path, ctx: &OpenCtx) -> FileOpen {
    let label = ctx.label;
    (opener.open)(file, ctx).map_err(|why| format!("Could not {} `{label}`: {why}", opener.verb))
}

impl Window {
    /// Whether `command` switches what the tab of `view` shows of its file.
    ///
    /// Show as Hex applies only to a file whose type names a view of its own. Neither applies while the tab has
    /// unsaved edits, which a switch would lose.
    pub(crate) fn switches_bytes(&self, command: Command, view: ViewId) -> bool {
        let Some(tab) = self.tabs.tab_by_id(view) else { return false };
        if !tab.rereads() || !paths::on_disk(tab.path()) {
            return false;
        }
        if command == Command::HideHex {
            return tab.bytes;
        }
        let hex = tab.content.view().is_some_and(crate::views::hex::is_hex);
        let has_opener =
            Kind::detect(tab.path(), "").is_some_and(|kind| kind.filetype().opener.is_some());
        has_opener && !hex
    }

    /// Reads the file of `view` again off the frame, into the hex view for Show as Hex and else into the view of its type.
    pub(crate) fn switch_bytes(&mut self, ctx: &egui::Context, command: Command, view: ViewId) {
        let bytes = command == Command::ShowHex;
        let Some(tab) = self.tabs.tab_mut(view) else { return };
        let (path, kind) = (tab.path().clone(), Kind::detect(tab.path(), ""));
        let label = folders::label(&self.folders, &path);
        let (max_side, later) = (ctx.input(|i| i.max_texture_side), ctx.clone());
        let read = Work::start(ctx, Some(self.shared.limits.background), move |job| {
            let stamp = doc::stamp(path.as_ref());
            let open_ctx = OpenCtx { label: &label, max_side, ctx: &later };
            let file = Path::new(&path);
            let content = match bytes {
                true => binary(file, &open_ctx),
                false => {
                    read_view(&path, kind, &open_ctx).unwrap_or_else(|| binary(file, &open_ctx))
                }
            };
            let content = content.unwrap_or_else(TabContent::Unreadable);
            job.send((FileRead::View(content), stamp));
            Ok(())
        });
        tab.bytes = bytes;
        tab.content = TabContent::Loading(read, ctx.input(|i| i.time));
    }
}

/// The window's state for drawing a view.
pub(crate) struct FileCtx<'a> {
    pub(crate) path: &'a str,
    pub(crate) id: ViewId,
    /// The view that takes keyboard focus once it is drawn.
    pub(crate) focus: &'a mut PendingFocus,
    /// Whether Undo and Redo take back the view's own edits on this frame.
    pub(crate) undo: bool,
    /// Whether the view's page has the keys on this frame.
    pub(crate) page_keys: bool,
    pub(crate) shared: &'a mut Shared,
}

/// The state of the edits of a view that edits its file.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct EditState {
    /// Whether it has edits that its file does not.
    pub(crate) unsaved: bool,
    /// Whether its edits are being written to its file.
    pub(crate) saving: bool,
}

/// A view of a file that is not a text.
///
/// Only `show` is needed. Each other method has a default that suits a view that only shows its file.
pub(crate) trait FileView: View + Any + Send {
    /// Draws the view on the page and returns the effects that the window carries out.
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect>;

    /// Picks the tag of its file in the tab band.
    fn tag(&self, path: &str) -> Option<ui::tree::Tag> {
        Kind::tag_for(path, Kind::detect(path, ""))
    }

    /// Names the file's format for the status line, such as "PNG".
    fn format(&self) -> Option<&str> {
        None
    }

    /// Borrows the selection of the view.
    fn selection(&mut self) -> Option<Box<dyn Selection + '_>> {
        None
    }

    /// Returns whether the view's edits are unsaved or being saved, and none where the view does not edit its own file.
    fn changes(&self) -> Option<EditState> {
        None
    }

    /// Keeps the place that `old` had before the file was read again.
    fn keep(&mut self, _old: &dyn FileView) {}

    /// Receives what the view's work off the frame ended with and returns the stamp of a save.
    fn settle(
        &mut self,
        _ctx: &egui::Context,
        _shared: &mut Shared,
    ) -> Option<Result<Stamp, String>> {
        None
    }
}

/// Draws the separator between two parts of the status line.
pub(crate) fn dot(ui: &mut Ui) {
    ui::hint(ui, "·");
}

/// Draws why a read of the file failed, after `what`, where one did, and that the view never changes the file.
pub(crate) fn readonly_status(ui: &mut Ui, what: &str, failed: Option<&str>) {
    if let Some(why) = failed {
        dot(ui);
        ui::danger(ui, &format!("{what}: {why}"));
    }
    dot(ui);
    ui::hint(ui, "Readonly");
}

/// The view `view` as a `T`.
pub(crate) fn downcast<T: FileView>(view: &dyn FileView) -> Option<&T> {
    (view as &dyn Any).downcast_ref()
}
