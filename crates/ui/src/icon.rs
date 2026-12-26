//! Glyphs from the bundled Phosphor icon font.
//!
//! Each is a private-use codepoint drawn only by that font. Name a new one here rather than at a call site. A test
//! draws every entry of `ALL` and fails on a codepoint missing from the font until `fonts/subset.py` cuts it in.

/// Declares a constant for each glyph and the list `ALL`.
macro_rules! glyphs {
    ($($vis:vis $name:ident = $codepoint:literal;)*) => {
        $($vis const $name: &str = $codepoint;)*
        #[cfg(test)]
        pub(crate) const ALL: &[(&str, &str)] = &[$((stringify!($name), $name)),*];
    };
}

glyphs! {
    pub ARROW_ARC_LEFT = "\u{e014}";
    pub ARROW_DOWN = "\u{e03e}";
    pub ARROW_UP = "\u{e08e}";
    pub ARROW_UP_RIGHT = "\u{e092}";
    pub(crate) ARROW_SQUARE_OUT = "\u{e5de}";
    pub(crate) ARROWS_IN_SIMPLE = "\u{e09e}";
    pub ARROWS_IN_LINE_VERTICAL = "\u{e532}";
    pub ARROWS_OUT_LINE_VERTICAL = "\u{e536}";
    pub(crate) ARROWS_OUT_SIMPLE = "\u{e0a6}";
    pub BRACKETS_CURLY = "\u{e860}";
    pub BRACKETS_SQUARE = "\u{e85e}";
    // Phosphor's bell-simple in its fill weight, which `fonts/subset.py` adds.
    pub BELL_SIMPLE_FILL = "\u{ef01}";
    pub BROOM = "\u{ec54}";
    pub CARET_DOWN = "\u{e136}";
    pub(crate) CARET_LEFT = "\u{e138}";
    pub(crate) CARET_RIGHT = "\u{e13a}";
    pub CERTIFICATE = "\u{e766}";
    pub CHECK = "\u{e182}";
    pub CHECK_CIRCLE = "\u{e184}";
    pub CIRCLE = "\u{e18a}";
    pub CIRCLE_NOTCH = "\u{eb44}";
    pub CIRCLE_HALF = "\u{e18c}";
    pub CIRCLE_HALF_TILT = "\u{e18e}";
    pub CLIPBOARD = "\u{e196}";
    pub CODE = "\u{e1bc}";
    pub COFFEE = "\u{e1c2}";
    pub COLUMNS = "\u{e546}";
    pub COPY = "\u{e1ca}";
    pub CUBE = "\u{e1da}";
    pub(crate) CUBE_TRANSPARENT = "\u{ec7c}";
    pub CURSOR = "\u{e1dc}";
    pub DOT_OUTLINE = "\u{ece0}";
    pub EYE = "\u{e220}";
    pub FAST_FORWARD = "\u{e6a6}";
    pub FEATHER = "\u{e9c0}";
    pub FISH_SIMPLE = "\u{e72a}";
    pub(crate) FILE = "\u{e230}";
    pub(crate) EMPTY = "\u{edbc}";
    pub FILE_TEXT = "\u{e23a}";
    pub(crate) FOLDER = "\u{e24a}";
    pub(crate) FOLDER_OPEN = "\u{e256}";
    pub(crate) FOLDERS = "\u{e260}";
    pub FUNCTION = "\u{ebe4}";
    pub(crate) FUNNEL_SIMPLE = "\u{e268}";
    pub(crate) GIT_BRANCH = "\u{e278}";
    pub GIT_DIFF = "\u{e27c}";
    pub GIT_MERGE = "\u{e280}";
    pub GLOBE = "\u{e288}";
    pub HASH = "\u{e2a2}";
    // Stands for an hourglass whose sand runs down and which flips, as `glyph::glyph` draws it. Each is Phosphor's
    // hourglass in its fill weight, which `fonts/subset.py` adds.
    pub HOURGLASS = "\u{ef02}";
    pub(crate) HOURGLASS_HIGH = "\u{ef03}";
    pub(crate) HOURGLASS_LOW = "\u{ef04}";
    pub(crate) HOURGLASS_MEDIUM = "\u{ef05}";
    pub IMAGE = "\u{e2ca}";
    pub(crate) INFO = "\u{e2ce}";
    pub KEY = "\u{e2d6}";
    pub(crate) LIGHTBULB = "\u{e2dc}";
    pub LINE_SEGMENT = "\u{e6d2}";
    pub LIST = "\u{e2f0}";
    pub LOCK_SIMPLE = "\u{e308}";
    pub(crate) LIST_NUMBERS = "\u{e2f6}";
    pub LIST_PLUS = "\u{e2f8}";
    pub MAGNIFYING_GLASS = "\u{e30c}";
    pub MAGNIFYING_GLASS_MINUS = "\u{e30e}";
    // A magnifying glass with a 1 in its lens, which `fonts/subset.py` draws on Phosphor's lens.
    pub MAGNIFYING_GLASS_ONE = "\u{ef00}";
    pub MAGNIFYING_GLASS_PLUS = "\u{e310}";
    pub NOTEBOOK = "\u{e34e}";
    pub PAINT_BRUSH = "\u{e6f0}";
    pub PAINT_BUCKET = "\u{e392}";
    pub(crate) PI = "\u{ec80}";
    pub PLAY = "\u{e3d0}";
    pub PLUS = "\u{e3d4}";
    pub(crate) PLUS_SQUARE = "\u{ed4a}";
    pub(crate) PULSE = "\u{e000}";
    pub RECTANGLE = "\u{e3f0}";
    pub RECTANGLE_DASHED = "\u{e3f2}";
    pub ROWS = "\u{e5a2}";
    pub ROWS_PLUS_BOTTOM = "\u{e59e}";
    pub ROWS_PLUS_TOP = "\u{e5a0}";
    pub SCRIBBLE_LOOP = "\u{e662}";
    pub SHAPES = "\u{ec5e}";
    pub SIDEBAR = "\u{eab6}";
    pub(crate) SQUARE = "\u{e45e}";
    pub(crate) SQUARES_FOUR = "\u{e464}";
    pub STOP = "\u{e46c}";
    pub TABLE = "\u{e476}";
    pub(crate) TAG = "\u{e478}";
    pub TERMINAL_WINDOW = "\u{eae8}";
    pub TEXT_A_UNDERLINE = "\u{ed34}";
    pub TEXT_AA = "\u{e6ee}";
    pub(crate) TEXT_T = "\u{e48a}";
    pub TRASH = "\u{e4a6}";
    pub(crate) WARNING = "\u{e4e0}";
    pub(crate) WARNING_CIRCLE = "\u{e4e2}";
    pub(crate) WARNING_OCTAGON = "\u{e4e4}";
    pub WRENCH = "\u{e5d4}";
    pub X = "\u{e4f6}";
    pub X_CIRCLE = "\u{e4f8}";
}

#[cfg(test)]
mod tests {
    use egui::{FontId, Pos2, Rect, Vec2};

    use crate::fixtures::WINDOW;
    use crate::testing::Screen;
    use crate::*;

    #[test]
    fn every_named_icon_is_drawn_by_phosphor() {
        let screen = Screen::new(WINDOW);
        screen.draw(Vec::new(), |_| {});
        let ctx = &screen.ctx;
        let size = 14.0;
        let font = FontId::new(size, crate::theme::icons());
        for (name, glyph) in crate::icon::ALL {
            let drawable = ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, glyph));
            assert!(
                drawable,
                "icon::{name} ({glyph:?}) must be in Phosphor.ttf, which `fonts/subset.py` cuts"
            );
            let c = glyph.chars().next().expect("an icon is one char");
            let width = ctx.fonts_mut(|fonts| fonts.glyph_width(&font, c));
            assert!(
                (width - size).abs() < 0.5,
                "icon::{name} ({glyph:?}) is {width} wide at size {size}, so a face other than \
             Phosphor answered for it"
            );
        }
    }

    #[test]
    fn every_named_icon_is_centered_in_its_key() {
        let screen = Screen::new(WINDOW);
        let key = Rect::from_min_size(Pos2::new(40.0, 40.0), Vec2::splat(Theme::dark().row));
        // The circle-notch draws as a ring.
        let glyphs =
            crate::icon::ALL.iter().filter(|(_, glyph)| *glyph != crate::icon::CIRCLE_NOTCH);
        for (name, glyph) in glyphs {
            let shot = screen.draw(Vec::new(), |ui| {
                crate::glyph::glyph(ui, key, glyph, crate::theme::HINT, Theme::dark().text);
            });
            // A spinning glyph turns about the centre of its ink, so its centre is turned with it.
            // The hourglass draws the level of its sand at the start of its turn.
            let level =
                if *glyph == crate::icon::HOURGLASS { crate::icon::HOURGLASS_HIGH } else { glyph };
            let text = shot.text_shape(level);
            let ink = crate::glyph::ink(&text.galley).center().to_vec2();
            let centre = text.pos + egui::emath::Rot2::from_angle(text.angle) * ink;
            let off = centre - key.center();
            assert!(off.length() <= 0.5, "icon::{name} is {off:?} off the middle of {key:?}");
        }
    }
}
