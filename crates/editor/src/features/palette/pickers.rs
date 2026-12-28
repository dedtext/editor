//! The pickers of the palette.

use std::path::{Path, PathBuf};

use egui::Ui;
use serde_json::{Value, json};
use ui::input::{Choice, Mark, Swatch, Tally};

use super::{Palette, Picker};
use crate::document::Doc;
use crate::filetype::{Formatter, Formatting, Kind, Server, overlay};
use crate::system::preferences::{self, DECORATIONS, LANGUAGES, SYSTEM_THEME, THEMES};
use crate::system::state::TintChoice as TintPick;
use crate::system::work::{self, Work};
use crate::window::{Command, Effect, ServerChoice, SettingsFile, Tabs, Tool, Window, theme_label};
use crate::workspace::FilePath;
use crate::workspace::{files, paths};

/// The words after a server or a formatter whose program is not found.
const NOT_INSTALLED: &str = "not installed";

/// A preview of the highlighted option.
#[derive(PartialEq)]
pub(super) enum Preview {
    Theme,
    /// The choice of Change Workspace Color under the selection.
    Tint(Option<TintPick>),
    /// The path of the file whose coloring Change Language Mode previews.
    Language(FilePath),
    /// The list of the looks of a decoration.
    Decorations(Picker),
}

/// A decoration whose looks Change Decorations… lists.
pub(super) trait Decoration: Copy + PartialEq + 'static {
    /// The name of its list before the query of its looks.
    const NAME: &'static str;
    const PICKER: Picker;
    const ALL: &'static [Self];

    fn name(self) -> &'static str;

    /// Reads its look in `decorations`.
    fn from_decorations(decorations: ui::Decorations) -> Self;

    /// Sets its look in `decorations`.
    fn into(self, decorations: ui::Decorations) -> ui::Decorations;
}

impl Decoration for ui::Typehints {
    const NAME: &'static str = "Typehints";
    const PICKER: Picker = Picker::Typehints;
    const ALL: &'static [Self] = &ui::Typehints::ALL;

    fn name(self) -> &'static str {
        ui::Typehints::name(self)
    }

    fn from_decorations(decorations: ui::Decorations) -> Self {
        decorations.typehints
    }

    fn into(self, decorations: ui::Decorations) -> ui::Decorations {
        ui::Decorations { typehints: self, ..decorations }
    }
}

impl Decoration for ui::Structure {
    const NAME: &'static str = "Structure Marks";
    const PICKER: Picker = Picker::StructureMarks;
    const ALL: &'static [Self] = &ui::Structure::ALL;

    fn name(self) -> &'static str {
        ui::Structure::name(self)
    }

    fn from_decorations(decorations: ui::Decorations) -> Self {
        decorations.structure
    }

    fn into(self, decorations: ui::Decorations) -> ui::Decorations {
        ui::Decorations { structure: self, ..decorations }
    }
}

impl Preview {
    pub(super) fn picker(&self) -> Picker {
        match self {
            Preview::Theme => Picker::Theme,
            Preview::Tint(_) => Picker::Tint,
            Preview::Language(_) => Picker::Language,
            Preview::Decorations(picker) => *picker,
        }
    }

    /// Shows the window as it was when the picker opened.
    pub(super) fn end(&self, ctx: &egui::Context, window: &mut Window) {
        match self {
            Preview::Theme => {
                let settings = &mut window.shared.settings;
                let chosen = settings.chosen_theme().to_string();
                settings.show_theme(ctx, &chosen);
            }
            Preview::Language(path) => {
                window.tabs.doc_mut(path).map_or((), |doc| doc.preview(None))
            }
            // The window reads the preview from the palette, which no longer has it.
            Preview::Tint(_) => ctx.request_repaint(),
            Preview::Decorations(_) => {
                ui::install_decorations(ctx, window.shared.settings.decorations());
                ctx.request_repaint();
            }
        }
    }
}

/// A search off the frame for the login shell and the shells that are installed.
#[derive(Default)]
pub(super) struct ShellSearch {
    work: Option<Work<(PathBuf, Vec<String>)>>,
    found: Option<(PathBuf, Vec<String>)>,
}

impl ShellSearch {
    /// Finds the login shell and the installed shells.
    fn list(&mut self, ctx: &egui::Context) -> Option<&(PathBuf, Vec<String>)> {
        if self.found.is_none() && self.work.is_none() {
            self.work = Some(Work::start(ctx, None, |job| {
                let shells = crate::system::shells::installed();
                _ = job.send((crate::features::terminal::login_shell(), shells));
                Ok(())
            }));
        } else if let Some(found) = work::poll(&mut self.work).0.pop() {
            (self.found, self.work) = (Some(found), None);
        }
        self.found.as_ref()
    }
}

/// A list of options for [`Palette::pick`].
#[derive(Clone, Copy)]
struct List<'a, T> {
    placeholder: &'a str,
    /// The name of the list above this one.
    parent: Option<&'a str>,
    options: &'a [(T, &'a str)],
    current: Option<T>,
    /// The text at the right of an option.
    trailing: &'a dyn Fn(T) -> &'a str,
    /// Whether an option has a file that a pick with the primary modifier (⌘ or Ctrl) edits.
    edits: &'a dyn Fn(T) -> bool,
    /// The label of the row that adds a name that does not match any option.
    new: Option<fn(&str) -> String>,
    /// The color that leads an option's name.
    swatch: &'a dyn Fn(T) -> Option<Swatch>,
}

enum Pick<T> {
    Option(T),
    Edit(T),
    New(String),
}

impl Palette {
    /// Draws the palette as `list`, which the query filters, and gives what was picked and the option highlighted.
    fn pick<T: Copy + PartialEq>(
        &mut self,
        ui: &mut Ui,
        list: &List<T>,
    ) -> (Option<Pick<T>>, Option<T>) {
        let &List { placeholder, parent, options, current, trailing, edits, new, swatch } = list;
        let (first, rest): (Vec<_>, Vec<_>) =
            options.iter().partition(|&&(value, _)| current == Some(value));
        // The options in the order of their rows, since a pick returns the index of a row.
        let offered = std::cell::RefCell::new(Vec::new());
        let choose = |query: &str| -> (Vec<Choice>, Option<Tally>) {
            let filter = files::Filter::new(query);
            let found: Vec<_> =
                first.iter().chain(&rest).filter(|(_, name)| filter.matches(name)).collect();
            let choice = |&&(value, name): &&(T, &str)| Choice {
                name: name.into(),
                keys: trailing(value).into(),
                edits: edits(value),
                mark: Some(if current == Some(value) { Mark::Check } else { Mark::Blank }),
                matched: filter.positions(name),
                divided: current == Some(value) && found.len() > 1,
                swatch: swatch(value),
                ..Default::default()
            };
            let mut choices: Vec<Choice> = found.iter().map(choice).collect();
            if let Some(new) = new.filter(|_| choices.is_empty() && !query.trim().is_empty()) {
                choices.push(Choice { name: new(query.trim()), spans: true, ..Default::default() });
            }
            *offered.borrow_mut() = found;
            (choices, None)
        };
        let response = match parent {
            Some(parent) => {
                let box_ = (&mut self.open, &mut self.query);
                ui::input::palette_under(ui, box_, parent, placeholder, choose)
            }
            None => {
                let placeholder = (placeholder, &[][..]);
                ui::input::palette(ui, &mut self.open, &mut self.query, placeholder, choose)
            }
        };
        if response.back {
            (self.picker, self.query) = (self.picker.and_then(Picker::parent), String::new());
        }
        let value = |k: usize| offered.borrow().get(k).map(|&&(value, _)| value);
        let picked = response.picked.map(|k| match value(k) {
            Some(value) if response.modified && edits(value) => Pick::Edit(value),
            Some(value) => Pick::Option(value),
            None => Pick::New(self.query.trim().to_string()),
        });
        (picked, response.highlighted.and_then(value))
    }

    /// Draws the palette of Change Language Mode.
    pub(super) fn show_languages(&mut self, ui: &mut Ui, tabs: &mut Tabs) -> Option<Effect> {
        let path = tabs.active_path().cloned().unwrap_or_default();
        self.preview = Some(Preview::Language(path.clone()));
        let current = tabs.doc(&path).map(Doc::kind);
        let kinds = [None].into_iter().chain(Kind::text().into_iter().map(Some));
        let kinds: Vec<_> =
            kinds.map(|kind| (kind, kind.map_or("Plain Text", Kind::name))).collect();
        let (picked, highlighted) = self.pick(
            ui,
            &List {
                placeholder: "Select a language",
                parent: None,
                options: &kinds,
                current,
                trailing: &|_| "",
                edits: &|kind| kind.is_some_and(|kind| !matches!(kind, Kind::Template(..))),
                new: Some(|name| format!("New Language `{name}`")),
                swatch: &|_| None,
            },
        );
        let doc = tabs.doc_mut(&path)?;
        doc.preview(highlighted);
        self.preview.take_if(|_| picked.is_some());
        let file = |stem: &str| format!("{LANGUAGES}/{stem}.json");
        match picked? {
            Pick::Option(kind) => doc.choose(kind),
            Pick::Edit(kind) => {
                return Some(Effect::EditSettings(SettingsFile::in_other_pane(&file(
                    &kind?.stem(),
                ))));
            }
            Pick::New(name) => {
                let file = file(&preferences::stem(&name));
                return Some(Effect::EditSettings(SettingsFile::starting_as(
                    &file,
                    &new_language(&name, &path),
                )));
            }
        }
        None
    }

    /// Draws the palette of Change Theme.
    ///
    /// A new theme extends the theme in use, and an edited one is kept so that the window shows its edits.
    pub(super) fn show_themes(
        &mut self,
        ui: &mut Ui,
        settings: &mut crate::window::Settings,
    ) -> Option<Effect> {
        self.preview = Some(Preview::Theme);
        let names = settings.themes();
        let labels: Vec<String> = names.iter().map(|name| theme_label(name)).collect();
        let options: Vec<(usize, &str)> = labels.iter().map(String::as_str).enumerate().collect();
        let current = names.iter().position(|name| name == settings.chosen_theme());
        let (picked, highlighted) = self.pick(
            ui,
            &List {
                placeholder: "Select a theme",
                parent: None,
                options: &options,
                current,
                trailing: &|_| "",
                edits: &|at| names[at] != SYSTEM_THEME,
                new: Some(|name| format!("New Theme `{name}`")),
                swatch: &|_| None,
            },
        );
        let file = |stem: &str| format!("{THEMES}/{stem}.json");
        let shown = match picked {
            Some(Pick::New(name)) => {
                let stem = preferences::stem(&name);
                let colors = json!({"extends": settings.theme_in_use(ui.ctx()), "colors": {}});
                settings.try_theme(&stem);
                return Some(Effect::EditSettings(SettingsFile::starting_as(
                    &file(&stem),
                    &colors,
                )));
            }
            Some(Pick::Option(at) | Pick::Edit(at)) => {
                settings.keep_theme(&names[at]);
                Some(at)
            }
            None => highlighted.or(current),
        };
        if let Some(theme) = shown {
            settings.show_theme(ui.ctx(), &names[theme]);
        }
        match picked? {
            Pick::Edit(at) => {
                Some(Effect::EditSettings(SettingsFile::in_other_pane(&file(&names[at]))))
            }
            _ => None,
        }
    }

    /// Draws the palette of Change Decorations….
    pub(super) fn show_decorations(
        &mut self,
        ui: &mut Ui,
        settings: &crate::window::Settings,
    ) -> Option<Effect> {
        let saved = settings.decorations();
        let (picked, _) = self.pick(
            ui,
            &List {
                placeholder: "Select what to decorate",
                parent: None,
                options: &[
                    (Picker::Typehints, "Change Typehints"),
                    (Picker::StructureMarks, "Change Structure Marks"),
                ],
                current: None,
                trailing: &|picker| match picker {
                    Picker::StructureMarks => saved.structure.name(),
                    _ => saved.typehints.name(),
                },
                edits: &|_| false,
                new: None,
                swatch: &|_| None,
            },
        );
        if let Some(Pick::Option(picker)) = picked {
            self.start("", Some(picker));
        }
        None
    }

    /// Draws the palette of the looks of the decoration `D` and previews the highlighted one.
    pub(super) fn show_looks<D: Decoration>(
        &mut self,
        ui: &mut Ui,
        settings: &mut crate::window::Settings,
    ) -> Option<Effect> {
        self.preview = Some(Preview::Decorations(D::PICKER));
        let saved = settings.decorations();
        let options: Vec<(D, &str)> = D::ALL.iter().map(|&look| (look, look.name())).collect();
        let (picked, highlighted) = self.pick(
            ui,
            &List {
                placeholder: "Select a decoration style",
                parent: Some(D::NAME),
                options: &options,
                current: Some(D::from_decorations(saved)),
                trailing: &|_| "",
                edits: &|_| true,
                new: None,
                swatch: &|_| None,
            },
        );
        let decorations = match picked {
            Some(Pick::Option(look) | Pick::Edit(look)) => {
                self.preview = None;
                let chosen = look.into(saved);
                settings.keep_decorations(chosen);
                chosen
            }
            _ => highlighted.unwrap_or(D::from_decorations(saved)).into(saved),
        };
        if ui::decorations(ui.ctx()) != decorations {
            ui::install_decorations(ui.ctx(), decorations);
            ui.ctx().request_repaint();
        }
        match picked? {
            Pick::Edit(_) => Some(Effect::EditSettings(SettingsFile::in_other_pane(DECORATIONS))),
            _ => None,
        }
    }

    /// Draws the palette of Change Workspace Color… for the workspace whose choice is `current`.
    pub(super) fn show_tints(&mut self, ui: &mut Ui, current: Option<TintPick>) -> Option<Effect> {
        let Some(current) = current else {
            self.open = false;
            return None;
        };
        let picks = [TintPick::Automatic, TintPick::Plain].into_iter();
        let picks: Vec<TintPick> = picks.chain(ui::Hue::TINTS.map(TintPick::Hue)).collect();
        let labels: Vec<String> = (picks.iter())
            .map(|pick| match pick {
                TintPick::Automatic => "Automatic".into(),
                TintPick::Plain => "None".into(),
                TintPick::Hue(hue) => format!("{hue:?}"),
            })
            .collect();
        let options: Vec<(TintPick, &str)> =
            picks.iter().copied().zip(labels.iter().map(String::as_str)).collect();
        let swatch = |pick| match pick {
            TintPick::Automatic => Some(Swatch::Automatic),
            TintPick::Plain => Some(Swatch::None),
            TintPick::Hue(hue) => Some(Swatch::Hue(hue)),
        };
        let (picked, highlighted) = self.pick(
            ui,
            &List {
                placeholder: "Select a color",
                parent: None,
                options: &options,
                current: Some(current),
                trailing: &|_| "",
                edits: &|_| false,
                new: None,
                swatch: &swatch,
            },
        );
        let shown = match picked {
            Some(Pick::Option(pick) | Pick::Edit(pick)) => {
                self.tint_picked = Some(pick);
                None
            }
            _ => highlighted,
        };
        if self.preview != Some(Preview::Tint(shown)) {
            ui.ctx().request_repaint();
        }
        self.preview = Some(Preview::Tint(shown));
        None
    }

    /// Draws the palette of Change Language Server….
    pub(super) fn show_servers(&mut self, ui: &mut Ui, window: &mut Window) -> Option<Effect> {
        let path = window.tabs.active_path().cloned().unwrap_or_default();
        let Some(kind) = window.tabs.doc(&path).and_then(Doc::kind) else {
            self.open = false;
            return None;
        };
        // The index after the last server stands for no server.
        let servers = kind.servers();
        let names = servers.iter().map(|server| server.name).chain(["None"]);
        let choices: Vec<_> = names.enumerate().collect();
        let commands: Vec<_> = servers.iter().map(|server| server.command.first()).collect();
        let missing = self.missing(ui.ctx(), (kind, &window.folder_of(&path)), &commands);
        let scope = window.scope(&path);
        let current = match window.shared.settings.choice(&scope) {
            ServerChoice::Known(server) => servers.iter().position(|s| s.name == server.name),
            ServerChoice::Off => Some(servers.len()),
        };
        let missing = |at: usize| missing.get(at) == Some(&true);
        // A builtin server that is missing has to be installed, so an edit of its command would not help.
        let edits = |at: usize| {
            let builtin = |server: &Server| overlay::is_builtin_server(server.name);
            servers.get(at).is_some_and(|server| !(missing(at) && builtin(server)))
        };
        let (picked, _) = self.pick(
            ui,
            &List {
                placeholder: "Select a language server",
                parent: None,
                options: &choices,
                current,
                trailing: &|at| if missing(at) { NOT_INSTALLED } else { "" },
                edits: &edits,
                new: Some(|name| format!("New Language Server `{name}`…")),
                swatch: &|_| None,
            },
        );
        match picked? {
            Pick::Option(at) => {
                let server = servers.get(at).cloned();
                let choice = server.map_or(ServerChoice::Off, ServerChoice::Known);
                window.shared.settings.choose(&scope, choice);
                None
            }
            Pick::Edit(at) => {
                Some(Effect::Configure(Tool::Server(Some(servers.get(at)?.clone())), String::new()))
            }
            Pick::New(typed) => Some(Effect::Configure(Tool::Server(None), typed)),
        }
    }

    /// Draws the palette of the contexts of the file shown.
    ///
    /// Its rows are those of the card of the context, without the one that is gone and with Reset where it applies.
    pub(super) fn show_contexts(&mut self, ui: &mut Ui, window: &mut Window) -> Option<Effect> {
        let path = window.tabs.active_path().cloned().unwrap_or_default();
        let Some(card) = crate::features::context::item_card(window, &path) else {
            self.open = false;
            return None;
        };
        let options = card.options();
        let choices: Vec<_> = options.iter().map(|&(at, name, ..)| (at, name)).collect();
        let current = options.iter().find(|(.., current)| *current).map(|&(at, ..)| at);
        let detail = |at| options.iter().find(|o| o.0 == at).map_or("", |o| o.2);
        let (picked, _) = self.pick(
            ui,
            &List {
                placeholder: &card.placeholder,
                parent: None,
                options: &choices,
                current,
                trailing: &detail,
                edits: &|_| false,
                new: None,
                swatch: &|_| None,
            },
        );
        if let Some(Pick::Option(at)) = picked {
            _ = crate::features::context::choose(window, &path, &card, at);
        }
        None
    }

    /// Draws the palette of the formatters of the kind of the file shown, and picks one for the file's folder.
    pub(super) fn show_formatters(&mut self, ui: &mut Ui, window: &mut Window) -> Option<Effect> {
        let path = window.tabs.active_path().cloned().unwrap_or_default();
        let Some(kind) = window.tabs.doc(&path).and_then(Doc::kind) else {
            self.open = false;
            return None;
        };
        let formatters = kind.formatters();
        let choices: Vec<_> = formatters.iter().map(|f| f.name).enumerate().collect();
        let command = |formatter: &'_ Formatter| match &formatter.formatting {
            Formatting::Command(command) => command.first().map(str::to_string),
            _ => None,
        };
        let commands: Vec<_> = formatters.iter().map(command).collect();
        let commands: Vec<_> = commands.iter().map(Option::as_deref).collect();
        let missing = self.missing(ui.ctx(), (kind, &window.folder_of(&path)), &commands);
        let scope = window.scope(&path);
        let current = window.shared.settings.formatter(&scope);
        let current =
            current.and_then(|picked| formatters.iter().position(|f| f.name == picked.name));
        let (picked, _) = self.pick(
            ui,
            &List {
                placeholder: "Select a formatter",
                parent: None,
                options: &choices,
                current,
                trailing: &|at| if missing.get(at) == Some(&true) { NOT_INSTALLED } else { "" },
                edits: &|at| commands.get(at).is_some_and(Option::is_some),
                new: Some(|name| format!("New Formatter `{name}`…")),
                swatch: &|_| None,
            },
        );
        match picked? {
            Pick::Option(at) => {
                window.shared.settings.choose_formatter(&scope, formatters.get(at)?);
                None
            }
            Pick::Edit(at) => {
                let formatter = Tool::Formatter(Some(formatters.get(at)?.clone()));
                Some(Effect::Configure(formatter, String::new()))
            }
            Pick::New(typed) => Some(Effect::Configure(Tool::Formatter(None), typed)),
        }
    }

    /// Draws the palette of Change Shell…, and restarts the terminal shown in the shell that is picked.
    pub(super) fn show_shells(
        &mut self,
        ui: &mut Ui,
        window: &mut Window,
        running: Option<&Path>,
    ) -> Option<Effect> {
        let Some((login, system_shells)) = self.shells.list(ui.ctx()).cloned() else {
            ui.ctx().request_repaint();
            return None;
        };
        let chosen = window.shared.settings.shell().map(str::to_string);
        // The row at 0 stands for the login shell, and a chosen shell that the search did not find comes last.
        let mut paths: Vec<&str> = system_shells.iter().map(String::as_str).collect();
        if let Some(shell) = chosen.as_deref().filter(|shell| !paths.contains(shell)) {
            paths.push(shell);
        }
        let names: Vec<&str> = std::iter::once("Login Shell")
            .chain(paths.iter().map(|path| path.rsplit(['/', '\\']).next().unwrap_or(path)))
            .collect();
        let options: Vec<(usize, &str)> = names.iter().copied().enumerate().collect();
        let login_path = FilePath::from(login.as_path());
        let trailing = |at: usize| match at {
            0 => &*login_path,
            at => paths.get(at - 1).copied().unwrap_or_default(),
        };
        let current = match chosen.as_deref() {
            None => Some(0),
            Some(shell) => paths.iter().position(|path| *path == shell).map(|at| at + 1),
        };
        let (picked, _) = self.pick(
            ui,
            &List {
                placeholder: "Select a shell",
                parent: None,
                options: &options,
                current,
                trailing: &trailing,
                edits: &|_| false,
                new: Some(|name| format!("New Shell `{name}`…")),
                swatch: &|_| None,
            },
        );
        let at = match picked? {
            Pick::Option(at) | Pick::Edit(at) => at,
            Pick::New(typed) => return Some(Effect::Configure(Tool::Shell, typed)),
        };
        let shell = at.checked_sub(1).and_then(|at| paths.get(at)).map(|path| path.to_string());
        let starts = shell.as_ref().map_or_else(|| login.clone(), PathBuf::from);
        window.shared.settings.choose_shell(shell);
        // The terminal shown restarts only where its shell differs, which asks first while a command runs.
        (running.is_some_and(|running| running != starts))
            .then_some(Effect::Command(Command::RestartTerminal))
    }

    /// Checks which of `programs` are missing from the tools of `query` once the search ends.
    fn missing(
        &mut self,
        ctx: &egui::Context,
        query: (Kind, &Path),
        programs: &[Option<&str>],
    ) -> Vec<bool> {
        let names = programs.iter().map(|program| program.unwrap_or_default().to_string());
        let query = (Some(query.0), query.1);
        let files = self.programs.files(ctx, query, names.collect()).unwrap_or_default();
        files
            .iter()
            .zip(programs)
            .map(|(file, program)| file.is_none() && program.is_some())
            .collect()
    }
}

/// Writes a language called `name` that claims the files like the one at `path`.
fn new_language(name: &str, path: &str) -> Value {
    let mut language = json!({
        "name": name,
        "lexer": {"comment": "#", "keywords": []},
    });
    if paths::untitled(path).is_none() {
        match paths::name(path).rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => {
                language["extensions"] = json!([extension]);
            }
            _ => language["filenames"] = json!([paths::name(path)]),
        }
    }
    language
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_language_claims_the_extension_of_the_file_shown_or_else_its_name() {
        let claims = |path: &str| {
            let language = new_language("Just", path);
            (language["extensions"].clone(), language["filenames"].clone())
        };
        assert_eq!(claims("/a/build.just"), (json!(["just"]), Value::Null));
        assert_eq!(claims("/a/Justfile"), (Value::Null, json!(["Justfile"])));
        assert_eq!(claims("/a/.justrc"), (Value::Null, json!([".justrc"])));
    }
}
