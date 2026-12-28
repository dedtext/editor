use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use lex::Token;

use crate::Typehints;
use oklab::mix_oklab;

use egui::epaint::text::VariationCoords;
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak,
    Shadow, Stroke, Style, TextStyle, Ui, Vec2,
};

pub(crate) mod oklab;

/// Every color and size that the atoms draw with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub(crate) dark: bool,
    /// The ground every pane sits on.
    pub bg: Color32,
    /// Popovers, toasts and modals, the only raised things.
    pub(crate) surface: Color32,
    /// Inputs, chips and wells.
    pub sunken: Color32,
    /// Hairlines and separators.
    pub(crate) line: Color32,
    /// The chosen segment of a segmented control, lighter than the track that it sits in.
    pub(crate) thumb: Color32,
    pub(crate) text: Color32,
    /// Hints, units and secondary text.
    pub(crate) muted: Color32,
    /// Incidental metadata, such as run time.
    pub subtle: Color32,
    /// Selection and focus.
    pub accent: Color32,
    /// The shown tab and the line where a drop lands, in the hue of a [`tint`] or else in the accent.
    pub mark: Color32,
    /// Errors and destructive actions.
    pub danger: Color32,
    /// A test or check that passed.
    pub(crate) success: Color32,
    /// A missing value rather than a wrong one, such as a blank field.
    pub(crate) warn: Color32,
    /// The current find match's ground.
    pub(crate) found_current: Color32,
    /// The current find match's text.
    pub(crate) found_current_text: Color32,
    /// The dots of a selection that resize it.
    pub(crate) handle: Color32,
    /// The light ring around a selection's dot.
    pub(crate) handle_ring: Color32,

    /// The opacity of the marks of a finding that describes an older version of the text.
    pub(crate) stale: f32,
    /// The opacity of the black shadow under a segmented control's thumb.
    pub(crate) thumb_shade: u8,

    pub(crate) radius: u8,
    /// A step rounder than [`Theme::radius`].
    pub(crate) card_radius: u8,
    /// The step that every spacing is a multiple of.
    pub gap: f32,
    pub row: f32,
    pub(crate) syntax: Syntax,
    pub(crate) hues: Hues,
    /// The colors of each hue of [`Hue::TINTS`], in its order.
    tints: [[Tinted; 2]; 7],
}

/// A color that tells one kind of file from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hue {
    /// A rusty orange red.
    Rust,
    /// A crimson that leans to pink.
    Ruby,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    /// The grey of a file's glyph, for a file such as plain text that has no language to color it by.
    Text,
}

impl Hue {
    /// The hues that tell windows apart, in the order that folders take them.
    ///
    /// Rust is left out because it reads as an error, and so is the grey of plain text.
    pub const TINTS: [Hue; 7] =
        [Hue::Blue, Hue::Green, Hue::Ruby, Hue::Purple, Hue::Yellow, Hue::Teal, Hue::Orange];
}

/// The strength of the window's hue in one part of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Share {
    /// The head of the sidebar.
    Full,
    /// The bands around the page, such as the status line and the band of tabs.
    Half,
}

impl Share {
    /// Measures the part of the hue that a tinted color mixes in.
    fn part(self, dark: bool) -> f32 {
        match self {
            Share::Full if dark => 0.14,
            Share::Full => 0.175,
            Share::Half => 0.07,
        }
    }
}

/// The grounds of one hue at one [`Share`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tinted {
    bg: Color32,
    sunken: Color32,
    /// The hue itself.
    mark: Color32,
}

/// The color of each [`Hue`] in one theme, in the order of the hues.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hues([Color32; 9]);

impl Hues {
    pub(crate) fn of(&self, hue: Hue) -> Color32 {
        self.0[hue as usize]
    }
}

/// The colors of code.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Syntax {
    /// The ground of code.
    pub(crate) ground: Color32,
    /// Each token's color, in the order of [`Token::ALL`].
    tokens: [Color32; Token::ALL.len()],
}

impl Syntax {
    pub(crate) fn of(&self, token: Token) -> Color32 {
        self.tokens[token as usize]
    }
}

/// The colors of a hint's pill, from [`Theme::hint`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HintInk {
    pub(crate) fill: Color32,
    pub(crate) words: Color32,
    punct: Color32,
    /// The colors of code for a hint's names.
    syntax: Option<Syntax>,
    /// The share of the fill in the color of a name.
    fade: f32,
}

impl HintInk {
    /// Whether a hint's names take the colors of the file's language.
    pub(crate) fn colors_names(&self) -> bool {
        self.syntax.is_some()
    }

    /// Picks the color of a hint's char `c` that the file's language colors as `token`.
    pub(crate) fn of(&self, c: char, token: Option<Token>) -> Color32 {
        if c.is_ascii_punctuation() && c != '_' {
            return self.punct;
        }
        match self.syntax.zip(token) {
            Some((syntax, token)) => syntax.of(token).lerp_to_gamma(self.fill, self.fade),
            None => self.words,
        }
    }
}

/// The colors of a diagram on the panel of a block of code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Diagram {
    pub ground: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// The fill and the border of a node.
    pub node: Color32,
    pub border: Color32,
    pub edge: Color32,
    /// The fill and the border of a group of nodes, such as a subgraph.
    pub group: Color32,
    pub group_border: Color32,
    /// The fill and the border of a note.
    pub note: Color32,
    pub note_border: Color32,
    /// The colors of a chart's series in turn, such as a pie's slices.
    pub series: [Color32; 8],
}

/// Every color that a theme file may set and what it colors.
pub const COLORS: &[(&str, &str)] = &[
    ("bg", "The ground of every pane"),
    ("surface", "Popovers, toasts and modals"),
    ("sunken", "Inputs, chips and wells"),
    ("line", "Hairlines and separators"),
    ("thumb", "The chosen side of a switch"),
    ("text", "Text"),
    ("muted", "Hints and secondary text"),
    ("subtle", "Incidental text, such as a run time"),
    ("accent", "Selection and focus"),
    ("danger", "Errors and destructive actions"),
    ("success", "A test or check that passed"),
    ("warn", "Warnings"),
    ("found-current", "The ground of the current match"),
    ("found-current-text", "The text of the current match"),
    ("handle", "The dots that resize a selection"),
    ("handle-ring", "The ring around a selection’s dots"),
    ("syntax-ground", "The ground of code"),
    ("syntax-keyword", "Keywords and constants"),
    ("syntax-string", "Strings"),
    ("syntax-docstring", "Documentation strings"),
    ("syntax-number", "Numbers, dates and times"),
    ("syntax-comment", "Comments and punctuation"),
    ("syntax-emphasis", "Markdown emphasis"),
    ("syntax-strong", "Markdown strong emphasis"),
    ("syntax-faint", "Text fainter than a comment"),
    ("syntax-operator", "Operators"),
    ("syntax-defined", "Names where they are defined"),
    ("syntax-key", "Keys of data and config files"),
    ("syntax-class", "Classes"),
    ("syntax-function", "Functions"),
    ("syntax-builtin", "Builtin names"),
    ("syntax-type", "Types"),
    ("syntax-decorator", "Decorators"),
    ("syntax-module", "Modules"),
    ("hue-rust", "Rust files"),
    ("hue-ruby", "Files tagged in crimson"),
    ("hue-orange", "Files tagged in orange"),
    ("hue-yellow", "Files tagged in yellow"),
    ("hue-green", "Files tagged in green"),
    ("hue-teal", "Files tagged in teal"),
    ("hue-blue", "Files tagged in blue"),
    ("hue-purple", "Files tagged in purple"),
];

/// Picks the name in [`COLORS`] that a theme draws `token` by.
///
/// The tokens that only logs have borrow a color of the theme, so that a theme does not need log colors.
pub fn token_color(token: Token) -> Cow<'static, str> {
    match token {
        Token::Error => "danger".into(),
        Token::Warning => "warn".into(),
        Token::Address => "syntax-type".into(),
        _ => format!("syntax-{}", token.name()).into(),
    }
}

/// The builtin theme files by name.
const BUILTIN: [(&str, &str); 2] = [
    ("dark", include_str!("../../themes/dark.json")),
    ("light", include_str!("../../themes/light.json")),
];

/// The builtin dark and light themes.
static THEMES: std::sync::OnceLock<[Theme; 2]> = std::sync::OnceLock::new();

/// The dark and light themes of [`install_themes`].
static INSTALLED: std::sync::RwLock<Option<[Theme; 2]>> = std::sync::RwLock::new(None);

/// A theme file, builtin or a person's.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeFile {
    /// The theme that it changes, or else the builtin theme of its mode.
    pub extends: Option<String>,
    /// The mode, or else that of the theme that it extends.
    pub mode: Option<Mode>,
    /// Each color by name, such as `"accent": "#8ea8ff"`.
    pub colors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Dark,
    Light,
}

/// The colors of a [`Theme`] by the names of [`COLORS`].
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    mode: Mode,
    colors: BTreeMap<String, Color32>,
}

impl Palette {
    /// Returns the color `name`, or egui's placeholder for an unknown name.
    pub fn color(&self, name: &str) -> Color32 {
        self.colors.get(name).copied().unwrap_or(Color32::PLACEHOLDER)
    }
}

/// The longest chain of themes that extend one another, to stop a cycle.
const EXTENDS_DEPTH: usize = 8;

fn builtin() -> BTreeMap<String, Palette> {
    let read = |text: &str| {
        let file: ThemeFile = serde_json::from_str(text).unwrap_or_default();
        let colors = file.colors.iter().filter_map(|(k, v)| Some((k.clone(), hex(v)?)));
        Palette { mode: file.mode.unwrap_or(Mode::Dark), colors: colors.collect() }
    };
    BUILTIN.iter().map(|(name, text)| (name.to_string(), read(text))).collect()
}

/// Parses `#rrggbb` or `#rrggbbaa`.
pub fn hex(text: &str) -> Option<Color32> {
    let digits = text.strip_prefix('#').filter(|d| matches!(d.len(), 6 | 8))?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    let [r, g, b, a] = match digits.len() {
        6 => (value << 8 | 0xff).to_be_bytes(),
        _ => value.to_be_bytes(),
    };
    Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

/// Writes `color` as `#rrggbb`, or as `#rrggbbaa` where it is see-through.
pub fn hex_text(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let alpha = if a == 0xff { String::new() } else { format!("{a:02x}") };
    format!("#{r:02x}{g:02x}{b:02x}{alpha}")
}

/// Resolves the colors of every theme by name, builtin or from `files`.
///
/// A color that does not read keeps its color of the theme below, and so does a theme that extends no other.
pub fn resolve(files: &BTreeMap<String, ThemeFile>) -> BTreeMap<String, Palette> {
    let mut resolved = builtin();
    // The builtin themes come first, because the others extend them.
    let (builtin_names, others): (Vec<_>, Vec<_>) =
        files.keys().partition(|name| BUILTIN.iter().any(|(builtin, _)| builtin == name));
    for name in builtin_names.into_iter().chain(others) {
        colors(name, files, &mut resolved, 0);
    }
    resolved
}

/// Resolves the colors that `file` inherits.
pub fn inherited(file: &ThemeFile, name: &str, themes: &BTreeMap<String, ThemeFile>) -> Palette {
    let mut files = themes.clone();
    files.insert(name.into(), ThemeFile { colors: BTreeMap::new(), ..file.clone() });
    let mut resolved = resolve(&files);
    resolved.remove(name).unwrap_or(Palette { mode: Mode::Dark, colors: BTreeMap::new() })
}

/// Resolves the theme `name` and the themes that it extends into `resolved`.
fn colors(
    name: &str,
    files: &BTreeMap<String, ThemeFile>,
    resolved: &mut BTreeMap<String, Palette>,
    depth: usize,
) -> Option<Palette> {
    let builtin = BUILTIN.iter().any(|(theme, _)| *theme == name);
    let Some(file) = files.get(name) else { return resolved.get(name).cloned() };
    // A builtin theme is changed only at the top level, and any other theme once.
    if (builtin && depth > 0) || (!builtin && resolved.contains_key(name)) {
        return resolved.get(name).cloned();
    }
    let base = match &file.extends {
        _ if builtin => resolved.get(name).cloned(),
        Some(extends) if depth < EXTENDS_DEPTH && extends != name => {
            colors(extends, files, resolved, depth + 1)
        }
        _ => None,
    };
    let fallback = if file.mode == Some(Mode::Light) { "light" } else { "dark" };
    let mut theme = base.or_else(|| resolved.get(fallback).cloned())?;
    theme.mode = file.mode.unwrap_or(theme.mode);
    for (token, value) in &file.colors {
        if let (Some(color), Some(value)) = (theme.colors.get_mut(token), hex(value)) {
            *color = value;
        }
    }
    resolved.insert(name.to_string(), theme.clone());
    Some(theme)
}

/// Replaces the dark and light themes of every atom and of egui's own widgets.
pub fn install_themes(ctx: &Context, dark: Theme, light: Theme) {
    if let Ok(mut installed) = INSTALLED.write() {
        *installed = Some([dark, light]);
    }
    ctx.style_mut_of(egui::Theme::Dark, |style| apply(style, dark));
    ctx.style_mut_of(egui::Theme::Light, |style| apply(style, light));
}

impl Theme {
    /// The installed dark theme or else the builtin one.
    pub fn dark() -> Theme {
        Theme::installed(0)
    }

    /// The installed light theme or else the builtin one.
    pub fn light() -> Theme {
        Theme::installed(1)
    }

    /// The theme that `visuals` draw in, the dark one or the light one.
    ///
    /// Inside a [`tint`], the ground, the sunken color and the mark are the tinted ones.
    pub fn from_visuals(visuals: &egui::Visuals) -> Theme {
        let t = if visuals.dark_mode { Theme::dark() } else { Theme::light() };
        if visuals.panel_fill == t.bg {
            return t;
        }
        match t.tints.iter().flatten().find(|tinted| tinted.bg == visuals.panel_fill) {
            Some(tinted) => t.with(*tinted),
            None => t,
        }
    }

    /// The theme with `hue` mixed by `share` into its grounds, or itself for a hue that is not a tint.
    pub fn tinted(&self, hue: Hue, share: Share) -> Theme {
        match Hue::TINTS.iter().position(|h| *h == hue) {
            Some(at) => self.with(self.tints[at][share as usize]),
            None => *self,
        }
    }

    /// Grounds the theme in `tinted`, and keeps the ground of code plain, so that a shown tab stays one with its code.
    fn with(&self, tinted: Tinted) -> Theme {
        Theme { bg: tinted.bg, sunken: tinted.sunken, mark: tinted.mark, ..*self }
    }

    /// Measures the side of a glyph's cell in a row, such as a tree row's glyph or a status line item.
    pub(crate) fn cell(&self) -> f32 {
        (self.row * 0.75).round()
    }

    /// Picks the ground of every other row of a table or a tree of values.
    pub(crate) fn stripe(&self) -> Color32 {
        self.line.gamma_multiply(0.25)
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    fn installed(mode: usize) -> Theme {
        let installed = INSTALLED.read().ok().and_then(|installed| *installed);
        installed.map_or_else(|| Theme::builtin()[mode], |pair| pair[mode])
    }

    fn builtin() -> [Theme; 2] {
        *THEMES.get_or_init(|| {
            let themes = builtin();
            let build = |name: &str| themes.get(name).map_or_else(Theme::placeholder, Theme::build);
            [build("dark"), build("light")]
        })
    }

    /// Builds a theme of egui's placeholder color.
    fn placeholder() -> Theme {
        Theme::build(&Palette { mode: Mode::Dark, colors: BTreeMap::new() })
    }

    pub fn build(colors: &Palette) -> Theme {
        let c = |name: &str| colors.color(name);
        let mode = usize::from(colors.mode == Mode::Light);
        let mut theme = Theme {
            dark: colors.mode == Mode::Dark,
            bg: c("bg"),
            surface: c("surface"),
            sunken: c("sunken"),
            line: c("line"),
            thumb: c("thumb"),
            text: c("text"),
            muted: c("muted"),
            subtle: c("subtle"),
            accent: c("accent"),
            mark: c("accent"),
            danger: c("danger"),
            success: c("success"),
            warn: c("warn"),
            found_current: c("found-current"),
            found_current_text: c("found-current-text"),
            handle: c("handle"),
            handle_ring: c("handle-ring"),
            // The light ground washes out a faded mark sooner, so it fades less there.
            stale: [0.55, 0.65][mode],
            thumb_shade: [77, 24][mode],
            radius: 4,
            card_radius: 7,
            gap: 6.0,
            row: 22.0,
            syntax: Syntax {
                ground: c("syntax-ground"),
                tokens: Token::ALL.map(|token| c(&token_color(token))),
            },
            hues: Hues([
                c("hue-rust"),
                c("hue-ruby"),
                c("hue-orange"),
                c("hue-yellow"),
                c("hue-green"),
                c("hue-teal"),
                c("hue-blue"),
                c("hue-purple"),
                // Plain text's hue is the file glyph's own grey.
                c("muted"),
            ]),
            tints: [[Tinted {
                bg: Color32::TRANSPARENT,
                sunken: Color32::TRANSPARENT,
                mark: Color32::TRANSPARENT,
            }; 2]; 7],
        };
        theme.tints = Hue::TINTS.map(|hue| {
            let hue = theme.hues.of(hue);
            [Share::Full, Share::Half].map(|share| {
                let mix = |base| mix_oklab(base, hue, share.part(theme.dark));
                Tinted { bg: mix(theme.bg), sunken: mix(theme.sunken), mark: hue }
            })
        });
        theme
    }

    /// Picks the colors of a diagram.
    pub fn diagram(&self) -> Diagram {
        let ground = self.panel();
        let [rust, ruby, orange, yellow, green, teal, blue, purple, _] = self.hues.0;
        Diagram {
            ground,
            text: self.text,
            muted: self.muted,
            node: ground.lerp_to_gamma(self.accent, 0.12),
            border: ground.lerp_to_gamma(self.accent, 0.7),
            edge: self.muted,
            group: ground.lerp_to_gamma(self.text, 0.04),
            group_border: self.line,
            note: ground.lerp_to_gamma(self.warn, 0.16),
            note_border: ground.lerp_to_gamma(self.warn, 0.7),
            series: [blue, orange, green, purple, teal, ruby, yellow, rust],
        }
    }

    /// Measures the width of every control.
    pub(crate) fn control_width(&self) -> f32 {
        (self.row * 8.0).round()
    }

    /// Measures the width of a toast.
    pub(crate) fn card_width(&self) -> f32 {
        (self.row * 4.5).round() + self.gap + self.control_width() + self.gap * 4.0 + 2.0
    }

    /// Shallower than a control row.
    pub fn heading(&self) -> f32 {
        (self.row * 0.8).round()
    }

    /// The cell leading a group's title.
    pub(crate) fn group_caret(&self) -> f32 {
        (self.row * 0.7).round()
    }

    /// The height shared by a page heading and a tab band.
    pub fn page_header(&self) -> f32 {
        (self.row * 1.5).round()
    }

    /// The page moved a little toward the text.
    pub(crate) fn raised(&self) -> Color32 {
        self.bg.lerp_to_gamma(self.text, 0.10)
    }

    /// One step further off the page than [`Theme::raised`].
    pub(crate) fn raised_hover(&self) -> Color32 {
        self.bg.lerp_to_gamma(self.text, 0.17)
    }

    /// Deepens `hue` for the band of a workspace's row under the pointer, and deepens `hue` further where `chosen`.
    pub fn hue_band(&self, hue: Hue, chosen: bool) -> Color32 {
        let part = if chosen { 0.26 } else { 0.18 };
        mix_oklab(self.bg, self.hues.of(hue), part)
    }

    /// `color` faded as the mark of a stale finding.
    pub(crate) fn stale(&self, color: Color32) -> Color32 {
        color.gamma_multiply(self.stale)
    }

    /// Tinted with the accent.
    pub(crate) fn found(&self) -> Color32 {
        self.accent.gamma_multiply(0.18)
    }

    /// A neutral band above the code ground.
    pub(crate) fn selected_code(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.text, 0.22)
    }

    /// Picks the colors of a hint's pill in the look `typehints`.
    pub(crate) fn hint(&self, typehints: Typehints) -> HintInk {
        if typehints == Typehints::Sunken {
            let quiet = self.subtle;
            return HintInk {
                fill: self.sunken,
                words: quiet,
                punct: quiet,
                syntax: None,
                fade: 0.0,
            };
        }
        let fill = self.syntax.ground.lerp_to_gamma(self.text, 0.055);
        let words = self.subtle.lerp_to_gamma(self.muted, 0.85);
        let punct = words.lerp_to_gamma(fill, 0.45);
        let syntax = (typehints == Typehints::Colorful).then_some(self.syntax);
        // The light ground washes out a faded color sooner, so it fades less there.
        let fade = if self.dark { 0.3 } else { 0.12 };
        HintInk { fill, words, punct, syntax, fade }
    }

    /// The outline and the words of a hint on a selection of color `shade`.
    pub(crate) fn selected_hint(&self, shade: Color32) -> (Color32, Color32) {
        let outline = shade.lerp_to_gamma(self.text, 0.25);
        (outline, self.subtle.lerp_to_gamma(self.muted, 0.5))
    }

    /// The band behind a line of a conflict's `side`.
    pub(crate) fn conflict(&self, side: lex::lines::Side) -> Option<Color32> {
        use lex::lines::Side;
        let toward = match side {
            Side::Ours | Side::OursMarker => self.success,
            Side::Theirs | Side::TheirsMarker => self.accent,
            Side::Middle => return None,
        };
        Some(self.syntax.ground.lerp_to_gamma(toward, if side.marks() { 0.20 } else { 0.08 }))
    }

    /// Picks purple for a rebase or a merge that git is in the middle of, and for the conflicts that it leaves.
    pub(crate) fn conflicted(&self) -> Color32 {
        self.hues.of(Hue::Purple)
    }

    /// Washes `danger` into the code ground for text that a diff removes.
    pub(crate) fn removed(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.danger, 0.28)
    }

    /// Colors text that a diff removes by moving `danger` toward the text.
    pub(crate) fn removed_text(&self) -> Color32 {
        self.danger.lerp_to_gamma(self.text, 0.35)
    }

    /// Washes `success` into the code ground for text that a diff adds.
    pub(crate) fn added(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.success, 0.28)
    }

    /// Colors text that a diff adds by moving `success` toward the text.
    pub(crate) fn added_text(&self) -> Color32 {
        self.success.lerp_to_gamma(self.text, 0.35)
    }

    /// Mixes `color` into the code ground for the mark of a change in the gutter.
    pub(crate) fn change_mark(&self, color: Color32) -> Color32 {
        self.syntax.ground.lerp_to_gamma(color, 0.48)
    }

    /// Washes `danger` into the code ground behind the lines that a change replaced.
    pub(crate) fn old_line(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.danger, 0.20)
    }

    /// Washes `success` into the code ground behind the lines of a change while its old lines show.
    pub(crate) fn new_line(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.success, 0.20)
    }

    /// `success` softened into the code ground.
    pub(crate) fn passed(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.success, 0.35)
    }

    /// Marks a space or a tab in code so that it stays faint on any ground.
    pub(crate) fn blank(&self) -> Color32 {
        self.text.gamma_multiply(0.2)
    }

    /// The faintest step off the code ground.
    pub(crate) fn current_line(&self) -> Color32 {
        self.syntax.ground.lerp_to_gamma(self.text, 0.05)
    }

    /// A panel on the page, such as a block of code in a document.
    pub(crate) fn panel(&self) -> Color32 {
        self.bg.lerp_to_gamma(self.text, 0.05)
    }

    /// The hairline at the right of the sidebar's tinted head.
    pub fn head_rule(&self, hue: Hue) -> Color32 {
        match self.dark {
            true => self.line,
            false => mix_oklab(self.line, self.hues.of(hue), 0.25),
        }
    }

    /// Washes `face` over whatever lies under it, for a button that carries a color without a fill.
    pub(crate) fn tint(&self, face: Color32) -> Color32 {
        face.gamma_multiply(0.16)
    }

    /// A stronger [`Theme::tint`] under the pointer.
    pub(crate) fn tint_hover(&self, face: Color32) -> Color32 {
        face.gamma_multiply(0.26)
    }

    /// The faintest step toward the text, laid under what a click types in while the pointer is on it.
    pub(crate) fn hover_wash(&self) -> Color32 {
        self.text.gamma_multiply(0.05)
    }

    /// The theme's color for the `color` that a program's output asks for.
    ///
    /// The colors map to tokens as follows:
    ///
    /// - red, green and yellow are `danger`, `success` and `warn`;
    /// - blue, magenta and cyan are the blue, purple and teal hues;
    /// - the four grays step from the ground's end to the text's end, as described at [`Theme::grays`].
    ///
    /// Another bright color is its plain one moved 35% toward white on a dark theme and toward black on a light one.
    /// A color given by its red, green and blue is drawn as it is.
    pub fn ansi(&self, color: lex::ansi::Color) -> Color32 {
        let index = match color {
            lex::ansi::Color::Rgb(r, g, b) => return Color32::from_rgb(r, g, b),
            lex::ansi::Color::Ansi(index) => index,
        };
        let [black, bright_black, white, bright_white] = self.grays();
        let plain = match index % 8 {
            0 if index == 0 => return black,
            0 => return bright_black,
            7 if index == 7 => return white,
            7 => return bright_white,
            1 => self.danger,
            2 => self.success,
            3 => self.warn,
            4 => self.hues.of(Hue::Blue),
            5 => self.hues.of(Hue::Purple),
            _ => self.hues.of(Hue::Teal),
        };
        match index < 8 {
            true => plain,
            false => plain.lerp_to_gamma(self.contrast_end(), 0.35),
        }
    }

    /// The theme's ground for the `color` that a program's output asks for.
    ///
    /// Black is the sunken ground.
    pub(crate) fn ansi_ground(&self, color: lex::ansi::Color) -> Color32 {
        match color {
            lex::ansi::Color::Ansi(0) => self.sunken,
            color => self.ansi(color),
        }
    }

    /// White on a dark theme and black on a light one.
    fn contrast_end(&self) -> Color32 {
        if self.dark { Color32::WHITE } else { Color32::BLACK }
    }

    /// Black, bright black, white and bright white.
    ///
    /// On a dark theme they are `subtle`, `muted`, `text`, and `text` moved toward white. On a light theme they are
    /// `text`, `muted`, `subtle`, and the lightest gray toward the ground that keeps 3:1 against both grounds.
    fn grays(&self) -> [Color32; 4] {
        if self.dark {
            let bright_white = self.text.lerp_to_gamma(self.contrast_end(), 0.35);
            return [self.subtle, self.muted, self.text, bright_white];
        }
        let readable = |c: Color32| contrast(c, self.bg).min(contrast(c, self.sunken)) >= 3.0;
        // The share of the way from the text to the ground, halved toward the last share that reads.
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..16 {
            let middle = (low + high) / 2.0;
            match readable(self.text.lerp_to_gamma(self.bg, middle)) {
                true => low = middle,
                false => high = middle,
            }
        }
        [self.text, self.muted, self.subtle, self.text.lerp_to_gamma(self.bg, low)]
    }

    /// The page ground mostly opaque.
    pub(crate) fn scrim(&self) -> Color32 {
        self.bg.gamma_multiply(0.7)
    }
}

/// Measures the contrast of `a` against `b` as WCAG defines it.
pub(crate) fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |c: Color32| {
        let linear = egui::Rgba::from(c);
        0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Text sizes in points from a closed scale.
pub(crate) const TAG: f32 = 6.0;
pub(crate) const SMALL: f32 = 11.0;
pub(crate) const HINT: f32 = 12.0;
pub(crate) const BODY: f32 = 13.0;
/// The size of code and of a terminal's grid.
pub(crate) const CODE: f32 = 12.0;
/// The size of the number of a line or a row in a gutter.
pub(crate) const GUTTER: f32 = 10.0;
/// The size of the glyph of a key that has no label.
pub(crate) const KEY_GLYPH: f32 = 14.0;
/// A document's own heading, nearer a section's than a page's title.
pub(crate) const SUBTITLE: f32 = 15.0;
pub(crate) const TITLE: f32 = 16.0;
/// A paper's em.
pub(crate) const PAPER: f32 = 15.0;

/// Header letter spacing in small capitals.
pub(crate) const TRACKING: f32 = 0.4;

/// The semibold proportional face.
pub(crate) fn semibold() -> FontFamily {
    FontFamily::Name(Arc::from("semibold"))
}

pub(crate) fn mono_semibold() -> FontFamily {
    FontFamily::Name(Arc::from("mono-semibold"))
}

/// Returns the mono face for a terminal and a program's output, in which a symbol such as ✳ has no color.
pub(crate) fn terminal() -> FontFamily {
    FontFamily::Name(Arc::from("terminal"))
}

/// The [`terminal`] face at weight 600, for the bold of a program's output.
pub(crate) fn terminal_semibold() -> FontFamily {
    FontFamily::Name(Arc::from("terminal-semibold"))
}

/// The [`terminal`] face at weight 700, for a terminal's bold.
pub(crate) fn terminal_bold() -> FontFamily {
    FontFamily::Name(Arc::from("terminal-bold"))
}

/// Returns the proportional face for a terminal's title, in which a symbol looks as it does in [`terminal`].
pub(crate) fn terminal_title() -> FontFamily {
    FontFamily::Name(Arc::from("terminal-title"))
}

/// Returns the serif face for a [`crate::paper::Paper`].
pub(crate) fn serif() -> FontFamily {
    FontFamily::Name(Arc::from("serif"))
}

const MONO: &[u8] = include_bytes!("../../fonts/JetBrainsMono.ttf");

/// Sets a paper in the TrueType or OpenType face of `font`.
///
/// The face is expected to carry the italic and bold of the Mathematical Alphanumeric Symbols, as STIX Two Math does.
pub fn install_serif(ctx: &Context, font: &'static [u8]) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let paper = InsertFontFamily { family: serif(), priority: FontPriority::Highest };
    // The face draws the symbols that the faces of text lack.
    let text = [
        FontFamily::Proportional,
        FontFamily::Monospace,
        semibold(),
        mono_semibold(),
        terminal(),
        terminal_semibold(),
        terminal_bold(),
        terminal_title(),
    ];
    let symbols = text.map(|family| InsertFontFamily { family, priority: FontPriority::Lowest });
    let families = [paper].into_iter().chain(symbols).collect();
    ctx.add_font(FontInsert::new("Serif", FontData::from_static(font), families));
    // JetBrains Mono then draws the rest of its symbols in prose, such as box drawing.
    let prose = [FontFamily::Proportional, semibold()];
    let prose = prose.map(|family| InsertFontFamily { family, priority: FontPriority::Lowest });
    ctx.add_font(FontInsert::new("JetBrainsMono", FontData::from_static(MONO), prose.into()));
}

/// The cursor over a button or a key.
///
/// It is the arrow on macOS and the pointing hand elsewhere. A link shows the pointing hand everywhere.
pub(crate) fn key_cursor() -> egui::CursorIcon {
    match cfg!(target_os = "macos") {
        true => egui::CursorIcon::Default,
        false => egui::CursorIcon::PointingHand,
    }
}

/// The Phosphor face for [`crate::icon`], separate because Inter uses the same private-use range.
///
/// Draw only single glyphs in it, because Phosphor maps `a`-`z` to zero-width ligature parts.
pub(crate) fn icons() -> FontFamily {
    FontFamily::Name(Arc::from("icons"))
}

/// Removes the hairline from every widget state on `ui`.
///
/// A selectable widget paints a frame only when selected or hovered, so a hairline would shift rows under the pointer.
pub(crate) fn flatten(ui: &mut Ui) {
    let widgets = &mut ui.visuals_mut().widgets;
    for state in
        [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open]
    {
        state.bg_stroke = Stroke::NONE;
    }
}

/// Installs the fonts and both themes once at startup.
pub fn install(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.style_mut_of(egui::Theme::Dark, |style| apply(style, Theme::dark()));
    ctx.style_mut_of(egui::Theme::Light, |style| apply(style, Theme::light()));
    ctx.add_plugin(Caret { input: egui::ViewportIdMap::default(), blinks: true });
}

/// How long a caret blinks once its window opens and after each key press, click or text.
pub const CARET_BLINK_FOR: Duration = Duration::from_secs(12);

/// Stops the blink of every caret after [`CARET_BLINK_FOR`] without input.
///
/// It sets egui's visuals before each frame begins, so that a field and the code view read the change in that frame.
///
/// The visuals are the context's, so they are set again before each viewport's pass from that viewport's own input.
struct Caret {
    /// The time in seconds of egui's clock of the last input to each viewport.
    input: egui::ViewportIdMap<f64>,
    /// Whether the visuals blink the caret.
    blinks: bool,
}

impl egui::Plugin for Caret {
    fn debug_name(&self) -> &'static str {
        "caret"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        // egui steps its clock by the predicted frame where the platform gives no time.
        let now = input.time.unwrap_or_else(|| ctx.input(|i| i.time + f64::from(i.predicted_dt)));
        let typed = input.events.iter().any(|event| match event {
            egui::Event::Key { pressed, .. } | egui::Event::PointerButton { pressed, .. } => {
                *pressed
            }
            egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Ime(_) => true,
            _ => false,
        });
        // The caret of a new window blinks from its first frame as it does after input.
        let last = self.input.entry(input.viewport_id).or_insert(now);
        if typed {
            *last = now;
        }
        let blinks = now - *last < CARET_BLINK_FOR.as_secs_f64();
        if blinks != self.blinks {
            self.blinks = blinks;
            ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = blinks);
        }
    }
}

/// Inter at default and semibold, JetBrains Mono at default, semibold and bold, then Phosphor.
///
/// Every face ends in the symbols of Noto Sans Symbols 2 that have no emoji form, such as ✢. A terminal's faces and the
/// icons then end in its symbols that are text by default and have an emoji form, such as ✳, as a terminal app draws
/// them. The system's color emoji draw the rest, such as a file's ✳️.
fn fonts() -> FontDefinitions {
    const INTER: &[u8] = include_bytes!("../../fonts/Inter.ttf");
    const ICONS: &[u8] = include_bytes!("../../fonts/Phosphor.ttf");
    const SYMBOLS: &[u8] = include_bytes!("../../fonts/NotoSansSymbols2.ttf");
    const TEXT_SYMBOLS: &[u8] = include_bytes!("../../fonts/NotoSansSymbols2-Text.ttf");
    let weight =
        |w: f32| FontTweak { coords: VariationCoords::new([(b"wght", w)]), ..Default::default() };
    let mut defs = FontDefinitions::empty();
    defs.font_data.insert("Inter".to_owned(), Arc::new(FontData::from_static(INTER)));
    defs.font_data.insert(
        "Inter-Semibold".to_owned(),
        Arc::new(FontData::from_static(INTER).tweak(weight(600.0))),
    );
    defs.font_data.insert("JetBrainsMono".to_owned(), Arc::new(FontData::from_static(MONO)));
    defs.font_data.insert(
        "JetBrainsMono-Semibold".to_owned(),
        Arc::new(FontData::from_static(MONO).tweak(weight(600.0))),
    );
    defs.font_data.insert(
        "JetBrainsMono-Bold".to_owned(),
        Arc::new(FontData::from_static(MONO).tweak(weight(700.0))),
    );
    defs.font_data.insert("Phosphor".to_owned(), Arc::new(FontData::from_static(ICONS)));
    defs.font_data.insert("Symbols".to_owned(), Arc::new(FontData::from_static(SYMBOLS)));
    defs.font_data.insert("Symbols-Text".to_owned(), Arc::new(FontData::from_static(TEXT_SYMBOLS)));

    let faces = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    let prose_faces = ["Inter", "Phosphor", "Symbols"];
    let mono_faces = ["JetBrainsMono", "Inter", "Phosphor", "Symbols"];
    let mono_semibold_faces =
        ["JetBrainsMono-Semibold", "JetBrainsMono", "Inter", "Phosphor", "Symbols"];
    let mono_bold_faces = ["JetBrainsMono-Bold", "JetBrainsMono", "Inter", "Phosphor", "Symbols"];
    let terminal_faces = |names: &[&str]| faces(&[names, &["Symbols-Text"]].concat());
    defs.families.insert(FontFamily::Proportional, faces(&prose_faces));
    defs.families.insert(semibold(), faces(&["Inter-Semibold", "Inter", "Phosphor", "Symbols"]));
    defs.families.insert(serif(), faces(&prose_faces));
    defs.families.insert(icons(), faces(&["Phosphor", "Inter", "Symbols", "Symbols-Text"]));
    defs.families.insert(FontFamily::Monospace, faces(&mono_faces));
    defs.families.insert(mono_semibold(), faces(&mono_semibold_faces));
    defs.families.insert(terminal(), terminal_faces(&mono_faces));
    defs.families.insert(terminal_semibold(), terminal_faces(&mono_semibold_faces));
    defs.families.insert(terminal_bold(), terminal_faces(&mono_bold_faces));
    defs.families.insert(terminal_title(), terminal_faces(&prose_faces));
    defs
}

pub fn theme(ui: &Ui) -> Theme {
    Theme::from_visuals(ui.visuals())
}

/// Mixes `hue` into the ground and the sunken color of what draws in `ui` from now on, and marks in `hue`.
///
/// A window tints itself so that it stands apart from the others.
/// The caller paints the ground, which [`theme`] then gives as `bg`.
pub fn tint(ui: &mut Ui, hue: Hue, share: Share) {
    let t = theme(ui).tinted(hue, share);
    let v = ui.visuals_mut();
    (v.panel_fill, v.extreme_bg_color, v.faint_bg_color, v.code.bg_color) =
        (t.bg, t.sunken, t.sunken, t.sunken);
}

fn apply(style: &mut Style, t: Theme) {
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(SMALL)),
        (TextStyle::Body, FontId::proportional(BODY)),
        (TextStyle::Button, FontId::proportional(BODY)),
        (TextStyle::Heading, FontId::new(TITLE, semibold())),
        (TextStyle::Monospace, FontId::new(CODE, FontFamily::Monospace)),
    ]
    .into();

    let radius = CornerRadius::same(t.radius);
    let v = &mut style.visuals;
    v.panel_fill = t.bg;
    v.window_fill = t.surface;
    v.window_stroke = Stroke::new(1.0, t.line);
    v.extreme_bg_color = t.sunken;
    v.faint_bg_color = t.sunken;
    v.code.bg_color = t.sunken;
    v.error_fg_color = t.danger;
    v.warn_fg_color = t.warn;
    v.hyperlink_color = t.accent;
    // Set on macOS too, where it is the arrow, so that a key over text does not show the text's cursor.
    v.interact_cursor = Some(key_cursor());
    // An override also flattens the weak color a placeholder is drawn in, so a blank field
    // would look filled.
    v.override_text_color = None;
    v.weak_text_color = Some(t.muted);
    v.window_corner_radius = CornerRadius::same(t.card_radius);
    v.menu_corner_radius = CornerRadius::same(t.card_radius);
    // Every popup casts a small shadow centered under its frame and a little lower.
    let shade = if v.dark_mode { 77 } else { 25 };
    v.popup_shadow =
        Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(shade) };
    // A selected tab or row is a tint of the accent under accent text, not a filled block.
    v.selection.bg_fill = t.found();
    v.selection.stroke = Stroke::new(1.0, t.accent);

    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
        w.bg_stroke = Stroke::new(1.0, t.line);
        w.fg_stroke = Stroke::new(1.0, t.text);
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_fill = t.surface;
    v.widgets.noninteractive.weak_bg_fill = t.surface;
    v.widgets.inactive.bg_fill = t.sunken;
    v.widgets.hovered.bg_fill = t.surface;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, t.accent);
    // `weak_bg_fill` is the button face, which a `TextEdit` never reads. Raising it separates a
    // key from a field; the controls egui builds out of a button put the well back themselves.
    v.widgets.inactive.weak_bg_fill = t.raised();
    v.widgets.hovered.weak_bg_fill = t.raised_hover();
    v.widgets.active.bg_fill = t.accent.gamma_multiply(0.35);
    v.widgets.active.weak_bg_fill = t.accent.gamma_multiply(0.35);
    v.widgets.active.bg_stroke = Stroke::new(1.0, t.accent);
    v.widgets.open.bg_fill = t.sunken;
    v.widgets.open.weak_bg_fill = t.sunken;

    style.spacing.item_spacing = Vec2::new(t.gap, t.gap * 0.5);
    style.spacing.button_padding = Vec2::new(t.gap * 1.33, t.gap * 0.5);
    // Every control is exactly this wide.
    style.spacing.interact_size = Vec2::new(t.control_width(), t.row);
    style.spacing.text_edit_width = t.control_width();
    style.spacing.scroll = scrolling();
}

/// Styles every scroll bar.
///
/// The handle is a quiet line at the pane's edge that widens and brightens only under the pointer, so that every bar
/// rests the same wherever the pointer is. The bar has no ground.
fn scrolling() -> egui::style::ScrollStyle {
    egui::style::ScrollStyle {
        floating: true,
        bar_width: 8.0,
        floating_width: 4.0,
        floating_allocated_width: 0.0,
        bar_outer_margin: 2.0,
        foreground_color: true,
        dormant_handle_opacity: 0.2,
        active_handle_opacity: 0.2,
        interact_handle_opacity: 0.5,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        ..egui::style::ScrollStyle::solid()
    }
}

#[cfg(test)]
mod tests;
