//! The preview of a TeX document as a [`ui::paper::Paper`].

use egui::Ui;

use super::reader::{Graphics, graphics_folders, lined};
use crate::document::Doc;
use crate::views::{Aim, Preview, PreviewCtx, PreviewState, Spot, View};
use crate::window::Effect;

/// The paper of a TeX file.
pub(crate) static PREVIEW: Preview =
    Preview { build: Some(|_, _| Box::<TexPaper>::default()), ..crate::views::document::PREVIEW };

/// A TeX file's paper as read once it is shown.
#[derive(Default)]
struct TexPaper {
    paper: Option<(ui::paper::Paper, Vec<String>)>,
    /// The files that its graphics were found as.
    graphics: Graphics,
}

impl View for TexPaper {}

/// A change of the text reads the paper again and keeps the files that its graphics were found as.
impl PreviewState for TexPaper {
    fn stale(self: Box<Self>, _: &Doc, _: &egui::Context) -> Option<Box<dyn PreviewState>> {
        Some(Box::new(TexPaper { paper: None, graphics: self.graphics }))
    }

    fn touched(&mut self) {
        self.graphics.touched();
    }

    /// Draws the paper with its math and the images of its graphics.
    fn show(&mut self, ui: &mut Ui, ctx: PreviewCtx) -> Vec<Effect> {
        let PreviewCtx { doc, views, shared, .. } = ctx;
        let (paper, folders) = self.paper.get_or_insert_with(|| {
            let text = String::from(doc.text());
            let (blocks, lines) = lined(&text);
            (ui::paper::Paper::new(blocks).with_lines(lines, &text), graphics_folders(&text))
        });
        // The block that holds a line to scroll to is laid out first, so that the line lands where it is drawn.
        if let Some(Aim { spot: Spot::Line(line), .. }) = views.scroll.target {
            paper.measure(ui, line, &mut crate::media::math::figure);
        }
        let area = ui::scrolled(ui).id_salt(("document", views.text.id));
        let scrolled = views.scroll.apply(area, |line| paper.height_of(line));
        let path = doc.path();
        let output = scrolled.auto_shrink(false).show(ui, |ui| {
            ui::inset_column(ui, |ui| {
                let trusted = shared.trust().trusts(path);
                let mut images = shared.images.of(&mut views.images, path, trusted, shared.limits);
                paper.show(ui, &mut crate::media::math::figure, &mut |ctx, name| {
                    let found = self.graphics.find(path, folders, name);
                    found.map_or(ui::code::ImageState::Unshown, |found| images.image(ctx, found))
                });
            })
        });
        views.scroll.note(ui.ctx(), &output, |y| paper.line_at(y));
        Vec::new()
    }
}
