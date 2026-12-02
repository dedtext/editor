//! The document that a Markdown file reads as, laid out for reading with its images and math.

use egui::Ui;

use crate::filetype::Kind;
use crate::media::images::DocumentImages;
use crate::views::{Aim, Preview, PreviewCtx, PreviewState, Spot, View};
use crate::window::{Command, Effect};

/// The document of a Markdown file.
pub(crate) static PREVIEW: Preview = Preview {
    command: Command::ShowDocument,
    glyph: ui::icon::FILE_TEXT,
    name: "Preview",
    offers: |_| true,
    opens: |_| false,
    build: Some(|doc, _| Box::new(ui::code::Document::page(&String::from(doc.text())))),
};

/// A Markdown file's document as parsed and laid out once it is shown.
impl PreviewState for ui::code::Document {
    fn show(&mut self, ui: &mut Ui, ctx: PreviewCtx) -> Vec<Effect> {
        let PreviewCtx { doc, views, shared, folder, .. } = ctx;
        // The part that holds a line to scroll to is laid out first, so that the line lands where it is drawn.
        if let Some(Aim { spot: Spot::Line(line), .. }) = views.scroll.target {
            self.measure(ui, line);
        }
        let area = ui::scrolled(ui).id_salt(("document", views.text.id));
        let scrolled = views.scroll.apply(area, |line| self.height_of(line));
        let path = doc.path();
        let mut untrusted = false;
        let output = scrolled.auto_shrink(false).show(ui, |ui| {
            ui::inset_column(ui, |ui| {
                let trusted = shared.trust().trusts(path);
                let mut images = shared.images.of(&mut views.images, path, trusted, shared.limits);
                let target =
                    self.show_with(ui, 0.0, &mut |ctx, request| answer(&mut images, ctx, request));
                untrusted = images.take_untrusted();
                target
            })
        });
        views.scroll.note(ui.ctx(), &output, |y| self.line_at(y));
        if untrusted {
            shared.offer_trust(path, &folder, "Images from the web are hidden");
        }
        output.inner.map(Effect::OpenLink).into_iter().collect()
    }
}

impl View for ui::code::Document {}

/// What `images` has of what a document asks for.
pub(crate) fn answer(
    images: &mut DocumentImages<'_>,
    ctx: &egui::Context,
    request: ui::code::Request<'_>,
) -> ui::code::ImageState {
    match request {
        ui::code::Request::Media(source, _) => images.clip(ctx, source),
        ui::code::Request::Image(source) if crate::media::clips::kind(source).is_some() => {
            images.clip(ctx, source)
        }
        ui::code::Request::Image(source) => images.image(ctx, source),
        ui::code::Request::Fence(fence) => Kind::svg_for(fence.lang)
            .map_or(ui::code::ImageState::Unshown, |to_svg| images.fence(ctx, to_svg, fence)),
    }
}
