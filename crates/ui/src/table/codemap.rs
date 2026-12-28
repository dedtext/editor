//! The codemap of a table whose rows fall into slices, such as those of an array of three dimensions.

use egui::{Area, Color32, Order, Rect, Ui, pos2};

use super::{Grid, Sample};
use crate::button::TallyKind;
use crate::card::{Card, WIDEST};
use crate::code::Explanation;
use crate::codemap;
use crate::theme::{Hue, Theme, theme};

/// One or more neighboring slices of a table's rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    /// The first row of the slice.
    pub row: usize,
    /// How far the slice lies above the others. The shade runs from -1 to 1.
    pub shade: f32,
    pub mark: Option<TallyKind>,
}

impl Band {
    fn color(&self, t: &Theme) -> Color32 {
        let side = if self.shade < 0.0 { t.hues.of(Hue::Orange) } else { t.accent };
        t.bg.lerp_to_gamma(side, 0.1 + 0.8 * self.shade.abs().min(1.0))
    }
}

/// The contents of the card of a [`Band`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BandCard {
    pub finding: Option<(TallyKind, String)>,
    /// The expression that gives the slice, such as `Zc[130]`.
    pub head: String,
    /// The muted text after the head, such as the slice's shape.
    pub note: String,
    pub sample: Sample,
}

/// Draws the codemap of `bands` down the right edge of `page`, over the table that `grid` was drawn with.
///
/// A press or a drag scrolls the table to the slice under the pointer. The pointer over a slice shows its `card`.
pub fn codemap(
    ui: &mut Ui,
    page: Rect,
    bands: &[Band],
    grid: &mut Grid,
    card: impl FnOnce(usize) -> Option<BandCard>,
) {
    let t = theme(ui);
    let strip = codemap::strip(ui, page);
    let id = ui.scope_id().with("codemap");
    let (response, pressed) = codemap::press(ui, id, strip);
    // The tick of a slice may cover the slices after it, so the pointer over a tick is over its slice.
    let band_at = |share: f32| {
        let at = share * bands.len() as f32;
        let reach = codemap::TICK / strip.height().max(1.0) * bands.len() as f32;
        let last = (at as usize).min(bands.len() - 1);
        let first = (at - reach).ceil().max(0.0) as usize;
        (first..=last).rev().find(|&band| bands[band].mark.is_some()).unwrap_or(last)
    };
    let painter = ui.painter_at(strip);
    painter.rect_filled(strip, egui::CornerRadius::ZERO, t.bg);
    if bands.is_empty() {
        return;
    }
    if let Some(share) = pressed {
        grid.scroll_to(bands[band_at(share)].row as f32);
        ui.ctx().request_repaint();
    }
    codemap::bands(&painter, strip, bands.len(), |b| bands[b].color(&t));
    for (b, band) in bands.iter().enumerate() {
        if let Some(kind) = band.mark {
            codemap::tick(&painter, strip, b as f32 / bands.len() as f32, kind.glyph(&t).1);
        }
    }
    let rows = grid.size.0.max(1) as f32;
    if rows > grid.fit {
        codemap::handle(ui, strip, (grid.top / rows, (grid.top + grid.fit) / rows));
    }
    let pointer =
        response.hover_pos().or(response.interact_pointer_pos().filter(|_| pressed.is_some()));
    let Some(pointer) = pointer.filter(|_| !egui::Popup::is_any_open(ui.ctx())) else { return };
    let Some(shown) = card(band_at(codemap::share(strip, pointer.y))) else { return };
    let why = shown.finding.map(|(kind, words)| {
        (kind.glyph(&t).1, Explanation { headline: words, ..Explanation::default() })
    });
    let card = Card {
        findings: why.iter().map(|(color, why)| (*color, why)).collect(),
        head: Some((&shown.head, Some(lex::Lang::Python))),
        note: Some(&shown.note),
        sample: Some((&shown.sample, false)),
        ..Card::default()
    };
    // The card stands clear of the handle, with its first line level with the pointer.
    let at = pos2(strip.left() - t.gap * 3.0, pointer.y - t.row * 0.75);
    Area::new(id.with("card"))
        .order(Order::Tooltip)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(at)
        .fade_in(false)
        .constrain_to(page.shrink(t.gap))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            // An area is as large as it was the frame before, so a card that grows is given its room again.
            ui.set_max_size(egui::vec2(WIDEST, page.height()));
            crate::card::show(ui, id.with("shown"), &card);
        });
}
