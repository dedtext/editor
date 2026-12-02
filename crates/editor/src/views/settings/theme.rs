//! A theme as a table of every color.

use egui::Ui;
use serde_json::{Map, Value};
use ui::table::{self, Editable};
use ui::{COLORS, Mode, Palette, ThemeFile};

use super::{changed_first, edit, object, unreadable};
use crate::document::Doc;
use crate::system::preferences::{self, THEMES};
use crate::system::{Revision, Seen};
use crate::views::{Preview, PreviewCtx, PreviewState, View};
use crate::window::{Effect, theme_label};

pub(crate) static PREVIEW: Preview = Preview {
    opens: |_| true,
    build: Some(|_, _| Box::new(ThemeTable::default())),
    ..crate::views::table::CSV
};

#[derive(Default)]
struct ThemeTable {
    /// The version of the text and the revision of the settings that `theme` was read from.
    read_from: Seen<(i32, Revision)>,
    theme: Option<Theme>,
    /// The order of the rows and the number of changed ones at the top.
    ///
    /// Both are fixed when the table opens, so that a row does not move as it is edited.
    order: Option<(Vec<usize>, usize)>,
    query: String,
    /// The color of the word last clicked in a code view.
    lit: Option<String>,
}

struct Theme {
    file: ThemeFile,
    base: Palette,
    base_label: String,
}

impl Theme {
    fn read(path: &str, text: &str) -> Option<Theme> {
        let file: ThemeFile = serde_json::from_value(Value::Object(object(text)?)).ok()?;
        let name = preferences::stem_in(path, THEMES)?.to_lowercase();
        let base = ui::inherited(&file, &name, &preferences::published().themes);
        let mode = if file.mode == Some(Mode::Light) { "light" } else { "dark" };
        let builtin = matches!(name.as_str(), "dark" | "light");
        let extends = if builtin { Some(&name) } else { file.extends.as_ref() };
        let base_label = theme_label(extends.map_or(mode, String::as_str));
        Some(Theme { file, base, base_label })
    }

    fn file_color(&self, color: &str) -> Option<&str> {
        self.file.colors.get(color).map(String::as_str)
    }

    /// Writes the theme's own value of `color`, or else the inherited one.
    fn value(&self, color: &str) -> String {
        let inherited = || ui::hex_text(self.base.color(color));
        self.file_color(color).map_or_else(inherited, str::to_string)
    }
}

/// Sets the color `name` to `value`, or removes it so that the theme inherits the color.
fn write(file: &mut Map<String, Value>, name: &str, value: Option<String>) {
    let colors = file.entry("colors").or_insert_with(|| Map::new().into());
    let Some(colors) = colors.as_object_mut() else { return };
    match value {
        Some(value) => _ = colors.insert(name.into(), value.into()),
        None => _ = colors.remove(name),
    }
}

impl PreviewState for ThemeTable {
    fn show(&mut self, ui: &mut Ui, mut ctx: PreviewCtx) -> Vec<Effect> {
        if self.read_from.changed((ctx.doc.version(), ctx.shared.settings.revision())) {
            self.theme = Theme::read(ctx.path, &ctx.doc.text().to_string());
        }
        let Some(theme) = &self.theme else {
            unreadable(ui);
            return Vec::new();
        };
        let is_set = |row: usize| theme.file_color(COLORS[row].0).is_some();
        let order = self.order.get_or_insert_with(|| changed_first(COLORS.len(), is_set));
        let clicked = ctx.shared.clicked_token.take();
        if let Some(token) = clicked {
            self.lit = Some(ui::token_color(token).into_owned());
            self.query.clear();
        }
        table::filter(ui, &mut self.query, "Filter colors");
        let query = self.query.trim().to_lowercase();
        let matches = |name: &&str| ui::matches(&query, &format!("{name} {}", theme.value(name)));
        let names: Vec<&str> = order.0.iter().map(|&row| COLORS[row].0).filter(matches).collect();
        let lit = names.iter().position(|name| self.lit.as_deref() == Some(name));
        let table = Editable {
            heads: &[("Color", 0.42), ("Value", 0.33), (&theme.base_label, 0.25)],
            rows: names.len(),
            lead: if query.is_empty() { order.1 } else { 0 },
            lit,
            aim: lit.filter(|_| clicked.is_some()),
        };
        let mut change = None;
        table::editable(ui, &table, |ui, row| {
            let name = names[row.index];
            let (is_set, inherited) = (theme.file_color(name).is_some(), theme.base.color(name));
            row.text(ui, 0, name, false);
            row.cell(ui, 1, |ui| {
                let value = theme.value(name);
                let color = ui::parse_hex(&value).unwrap_or(inherited);
                let picked = table::swatch(ui, color).map(ui::hex_text);
                let typed = table::typed(ui, &value, is_set).map(|text| text.trim().to_lowercase());
                let typed = typed.filter(|text| ui::parse_hex(text).is_some());
                if let Some(value) = picked.or(typed) {
                    change = Some((name, Some(value)));
                }
            });
            if is_set {
                let hex = ui::hex_text(inherited);
                let reset = row.cell(ui, 2, |ui| table::muted_link(ui, &hex, Some(inherited)));
                if reset.clicked() {
                    change = Some((name, None));
                }
            }
        });
        if let Some((name, value)) = change {
            edit(&mut ctx, |file| write(file, name, value));
        }
        Vec::new()
    }

    fn stale(self: Box<Self>, _: &Doc, _: &egui::Context) -> Option<Box<dyn PreviewState>> {
        Some(self)
    }
}

impl View for ThemeTable {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_shows_the_values_that_it_inherits_under_its_own() {
        let path = "/ded/settings/themes/nord.json";
        let text = r##"{"mode": "light", "colors": {"accent": "#112233"}}"##;
        let theme = Theme::read(path, text).unwrap();
        assert_eq!((theme.base_label.as_str(), theme.value("accent")), ("Light", "#112233".into()));
        assert_eq!(theme.value("bg"), ui::hex_text(theme.base.color("bg")));
        assert!(Theme::read(path, "{").is_none());
        let mut file = object(text).unwrap();
        write(&mut file, "accent", None);
        write(&mut file, "bg", Some("#000000".into()));
        assert_eq!(Value::Object(file)["colors"].to_string(), r##"{"bg":"#000000"}"##);
    }
}
