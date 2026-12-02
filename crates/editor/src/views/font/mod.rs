//! A font file shown as a specimen.
//!
//! A font is added once, when its tab is first shown, and removed once its tab has closed, never on a change of tabs.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontData, FontFamily};
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

use crate::media::codecs::woff;
use crate::views::{FileCtx, FileView, Opener, View};
use crate::window::{Effect, thousands};

/// The start of the name of every font that the editor adds to egui to show.
const PREFIX: &str = "font-view:";

/// The sample that a font is set in where it has a glyph for each of its chars.
const PANGRAM: &str = "The quick brown fox jumps over the lazy dog";

/// The count of a font's chars that make its sample where the font lacks some of the pangram's.
const SAMPLE_CHARS: usize = 32;

/// A count that gives each font that is read its own name in egui.
static READS: AtomicU64 = AtomicU64::new(0);

/// Whether `c` is drawn as nothing and leaves its cell in the grid empty.
///
/// These are Unicode's default ignorable code points, apart from the controls and spaces that are left out already.
fn invisible(c: char) -> bool {
    matches!(
        u32::from(c),
        0xAD | 0x34F
            | 0x61C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF0..=0xFFF8
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE0FFF
    )
}

pub struct Font {
    /// The name of its bytes in egui.
    pub name: String,
    family: FontFamily,
    /// Its family and style, such as "JetBrains Mono Regular".
    title: String,
    /// A line on its format, glyphs and axes.
    facts: String,
    sample: String,
    /// The chars that it has glyphs for, in order, without spaces or controls.
    chars: Vec<char>,
    /// Its bytes until egui takes them.
    data: Option<Vec<u8>>,
    /// The context that took its bytes.
    context: Option<Context>,
}

impl Font {
    pub fn read(path: &Path) -> Result<Font, String> {
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size > woff::MAX_UNPACKED as u64 {
            return Err(format!("larger than {} MB", woff::MAX_UNPACKED >> 20));
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Font::new(bytes)
    }

    /// Reads the font of the file `bytes`, unpacking a WOFF or WOFF2 file first.
    ///
    /// The font is read here by the same `skrifa` call that egui makes, because egui panics on an unreadable font.
    pub fn new(bytes: Vec<u8>) -> Result<Font, String> {
        let (data, packing) = match bytes.get(..4) {
            Some(b"wOFF") => (woff::woff(&bytes)?, Some("WOFF")),
            Some(b"wOF2") => (woff::woff2(&bytes)?, Some("WOFF2")),
            _ => (bytes, None),
        };
        let font = FontRef::from_index(&data, 0).map_err(|e| format!("unreadable font ({e})"))?;
        let mut facts = Vec::new();
        facts.push(match (packing, data.get(..4)) {
            (Some(packing), _) => packing.to_string(),
            (None, Some(b"OTTO")) => "OpenType".into(),
            (None, Some(b"ttcf")) => "Collection".into(),
            (None, _) => "TrueType".into(),
        });
        let metrics = font
            .metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
        facts.push(format!("{} glyphs", thousands(metrics.glyph_count as usize)));
        for axis in font.axes().iter().filter(|axis| !axis.is_hidden()) {
            let name = match &axis.tag().to_be_bytes() {
                b"wght" => "Weight".to_string(),
                b"wdth" => "Width".to_string(),
                b"opsz" => "Optical size".to_string(),
                b"ital" => "Italic".to_string(),
                b"slnt" => "Slant".to_string(),
                _ => font
                    .localized_strings(axis.name_id())
                    .english_or_first()
                    .map_or_else(|| axis.tag().to_string(), |name| name.to_string()),
            };
            let (low, high, at) = (axis.min_value(), axis.max_value(), axis.default_value());
            facts.push(format!("{name} {low}–{high}, default {at}"));
        }
        if let Ok(FileRef::Collection(fonts)) = FileRef::new(&data) {
            facts.push(format!("1 of {} fonts", fonts.len()));
        }
        facts.push(format!("{} units per em", thousands(usize::from(metrics.units_per_em))));
        let name = |ids: [StringId; 2]| {
            let strings =
                ids.into_iter().filter_map(|id| font.localized_strings(id).english_or_first());
            strings.map(|s| s.to_string()).find(|s| !s.trim().is_empty())
        };
        let family = name([StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME]);
        let style = name([StringId::TYPOGRAPHIC_SUBFAMILY_NAME, StringId::SUBFAMILY_NAME]);
        let title = [family, style].into_iter().flatten().collect::<Vec<_>>().join(" ");
        let charmap = font.charmap();
        let mut chars: Vec<char> =
            charmap.mappings().filter_map(|(c, _)| char::from_u32(c)).collect();
        chars.retain(|&c| !c.is_control() && !c.is_whitespace() && !invisible(c));
        chars.sort_unstable();
        chars.dedup();
        chars.shrink_to_fit();
        let sample = match PANGRAM.chars().all(|c| c == ' ' || charmap.map(c).is_some()) {
            true => PANGRAM.to_string(),
            false => chars.iter().take(SAMPLE_CHARS).collect(),
        };
        let name = format!("{PREFIX}{}", READS.fetch_add(1, Ordering::Relaxed));
        Ok(Font {
            family: FontFamily::Name(name.as_str().into()),
            name,
            title: if title.is_empty() { "Untitled font".into() } else { title },
            facts: facts.join(" · "),
            sample,
            chars,
            data: Some(data),
            context: None,
        })
    }

    /// Shows the font as a specimen, first handing egui the bytes.
    ///
    /// Until egui has the font, the page is blank for `delay` and then says that it is opening.
    pub fn show(&mut self, ui: &mut egui::Ui, delay: std::time::Duration) -> Option<char> {
        let ctx = ui.ctx().clone();
        if let Some(data) = self.data.take() {
            let families = vec![InsertFontFamily {
                family: self.family.clone(),
                priority: FontPriority::Highest,
            }];
            ctx.add_font(FontInsert::new(&self.name, FontData::from_owned(data), families));
            self.context = Some(ctx.clone());
            ctx.request_repaint();
        }
        // A family that egui does not know panics where text is set in it.
        if !ctx.fonts(|fonts| fonts.definitions().families.contains_key(&self.family)) {
            ui::loading(ui, "Opening…", delay);
            return None;
        }
        let specimen = ui::Specimen {
            title: &self.title,
            facts: &self.facts,
            sample: &self.sample,
            chars: &self.chars,
            family: self.family.clone(),
        };
        ui::specimen(ui, &specimen)
    }
}

/// The opener of a font file's specimen.
pub(crate) const OPENER: Opener =
    Opener { open: |file, _| Ok(Box::new(Font::read(file)?)), verb: "show" };

impl View for Font {}

/// A font file's specimen.
impl FileView for Font {
    fn show(&mut self, ui: &mut egui::Ui, ctx: FileCtx) -> Vec<Effect> {
        if let Some(c) = Font::show(self, ui, ctx.shared.limits.refresh) {
            let note = format!("`{c}`, U+{:04X}", u32::from(c));
            ctx.shared.copy(ui.ctx(), crate::system::clipboard::Content::Text(c.into()), note);
        }
        Vec::new()
    }
}

/// A font's bytes stay in egui until its view closes, and then wait for [`forget_closed`] to remove them.
impl Drop for Font {
    fn drop(&mut self) {
        if let Some(ctx) = self.context.take() {
            let name = std::mem::take(&mut self.name);
            ctx.data_mut(|data| data.get_temp_mut_or_default::<Vec<String>>(closed()).push(name));
        }
    }
}

/// Names the id in egui's data of the names of the fonts that closed and that egui still has.
fn closed() -> egui::Id {
    egui::Id::unique(PREFIX)
}

/// Removes from egui each font whose view has closed.
pub fn forget_closed(ctx: &Context) {
    let Some(names) = ctx.data_mut(|data| data.remove_temp::<Vec<String>>(closed())) else {
        return;
    };
    let mut definitions = ctx.fonts(|fonts| fonts.definitions().clone());
    let (added, waiting): (Vec<_>, Vec<_>) =
        names.into_iter().partition(|name| definitions.font_data.contains_key(name));
    for name in &added {
        definitions.font_data.remove(name);
        definitions.families.remove(&FontFamily::Name(name.as_str().into()));
    }
    if !added.is_empty() {
        ctx.set_fonts(definitions);
    }
    if !waiting.is_empty() {
        ctx.data_mut(|data| data.insert_temp(closed(), waiting));
    }
}

#[cfg(test)]
mod tests;
