//! The preview of an HTML file.
//!
//! The page loads the files next to the HTML file from the folder of its workspace.
//! An untrusted page runs no scripts and loads nothing from the web, and the editor offers to trust the file.

use std::path::{Path, PathBuf};

use egui::Ui;

use super::{Page, SETTLE, Site, address};
use crate::document::Doc;
use crate::views::{Preview, PreviewCtx, PreviewState, View};
use crate::window::Effect;
use crate::workspace::paths::on_disk;

/// The rendered page of an HTML file.
pub(crate) static PREVIEW: Preview = Preview {
    build: Some(|doc, _| Box::new(Rendered::new(doc))),
    ..crate::views::document::PREVIEW
};

/// An HTML file's page.
struct Rendered {
    /// The page is `None` until the preview is first drawn.
    page: Option<(PathBuf, Page)>,
    /// The version of the text that the page shows.
    version: i32,
    /// When the text last changed from the version that the page shows.
    changed: Option<f64>,
    /// Whether the text that the page shows has a script or loads from the web.
    reaches_out: bool,
}

impl Rendered {
    fn new(doc: &Doc) -> Rendered {
        Rendered { page: None, version: doc.version(), changed: None, reaches_out: false }
    }

    /// Serves the text of `doc` as `file`.
    fn load(&mut self, doc: &Doc, file: &Path) {
        let Some((_, page)) = &self.page else { return };
        let text = String::from(doc.text());
        self.reaches_out = reaches_out(&text);
        page.set_text(file, text);
        (self.version, self.changed) = (doc.version(), None);
    }
}

impl PreviewState for Rendered {
    fn show(&mut self, ui: &mut Ui, ctx: PreviewCtx) -> Vec<Effect> {
        let PreviewCtx { doc, shared, folder, page_keys, .. } = ctx;
        let file = file(doc.path(), &folder);
        if self.page.as_ref().is_none_or(|(shown, _)| *shown != file) {
            let site = Site::new(ui.ctx(), address(&file), folder.clone(), &[]);
            self.page = Some((file.clone(), Page::new(site)));
            self.load(doc, &file);
        } else if doc.version() != self.version {
            let now = ui.input(|i| i.time);
            let changed = *self.changed.get_or_insert(now);
            match now - changed >= SETTLE {
                true => self.load(doc, &file),
                false => ui.ctx().request_repaint_after_secs((changed + SETTLE - now) as f32),
            }
        }
        let Some((_, page)) = &mut self.page else { return Vec::new() };
        let trusted = shared.trust().trusts(doc.path());
        page.set_trusted(trusted);
        if !trusted && self.reaches_out {
            shared.offer_trust(doc.path(), &folder, "Scripts and web content are blocked");
        }
        page.show(ui, page_keys);
        Vec::new()
    }

    fn stale(self: Box<Self>, _: &Doc, _: &egui::Context) -> Option<Box<dyn PreviewState>> {
        Some(self)
    }
}

impl View for Rendered {}

/// The file that the page of the text at `path` is served as.
fn file(path: &str, folder: &Path) -> PathBuf {
    match on_disk(path) {
        true => folder.join(path),
        false => folder.join(".untitled.html"),
    }
}

/// Whether the HTML `text` has a script or loads something from the web.
pub(crate) fn reaches_out(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let marks = ["<script", "src=\"http", "src='http", "src=http", "url(http", "@import"];
    // A `<link>` loads what its address names, unlike an `<a>`, which only leads there.
    let links = lower.split("<link").skip(1).map(|tag| tag.split('>').next().unwrap_or_default());
    marks.iter().any(|mark| lower.contains(mark))
        || links.into_iter().any(|tag| tag.contains("http"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_or_a_remote_asset_reaches_out() {
        assert!(reaches_out("<SCRIPT>alert(1)</SCRIPT>"));
        assert!(reaches_out(r#"<img src="https://example.com/a.png">"#));
        assert!(reaches_out("<style>@import 'a.css';</style>"));
        assert!(reaches_out(r#"<link rel="stylesheet" href="https://cdn.example.com/a.css">"#));
    }

    #[test]
    fn a_page_of_local_files_does_not_reach_out() {
        assert!(!reaches_out(r#"<link rel="stylesheet" href="style.css"><img src="a.png">"#));
        assert!(!reaches_out(r#"<a href="https://example.com">a link</a>"#));
    }

    #[test]
    fn an_untitled_text_is_served_in_its_folder() {
        let folder = Path::new("/work");
        assert_eq!(file("\0Untitled", folder), PathBuf::from("/work/.untitled.html"));
        assert_eq!(file("/work/a.html", folder), PathBuf::from("/work/a.html"));
    }
}
