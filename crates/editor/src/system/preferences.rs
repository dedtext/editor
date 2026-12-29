//! The choices that a person makes.
//!
//!   - `preferences.json` has the look of every window, the trust given to files and the folders of tools.
//!   - `keyboard.json` has the keys of commands.
//!   - `decorations.json` has the choices of how the editor draws, apart from its colors.
//!   - `themes/`, `servers/`, `formatters/` and `languages/` have one file for each row, named by its [`stem`].
//!
//! A file whose stem names a builtin row changes the fields that it sets, and any other file adds a row.

pub mod keys;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::state::{Saved, locked, update};
use super::{jsonc, search_path};
use crate::workspace::FilePath;

pub const PREFERENCES: &str = "preferences.json";
pub const KEYBOARD: &str = "keyboard.json";
pub const DECORATIONS: &str = "decorations.json";
pub const THEMES: &str = "themes";
pub const SERVERS: &str = "servers";
pub const FORMATTERS: &str = "formatters";
pub const LANGUAGES: &str = "languages";

/// The files and folders of the settings.
const NAMES: [&str; 7] =
    [PREFERENCES, KEYBOARD, DECORATIONS, THEMES, SERVERS, FORMATTERS, LANGUAGES];

/// The choice of the theme `dark` or `light` by the system's look.
pub const SYSTEM_THEME: &str = "system";

/// The choice of no server.
pub const NO_SERVER: &str = "none";

/// Converts the name of a row to the stem of its file, such as `ruff-format` for `ruff format`.
pub fn stem(name: &str) -> String {
    name.to_lowercase().replace(' ', "-")
}

/// Splits the path of a settings file into the settings folder and the rest.
///
/// The folder is [`super::storage::settings`], or one called `ded` or `ded/settings`, such as among dotfiles.
fn split(path: &str) -> Option<(&str, &str)> {
    let (folder, name) = path.strip_suffix(".json").and(path.rsplit_once('/'))?;
    let root = match folder.rsplit_once('/') {
        _ if [PREFERENCES, KEYBOARD, DECORATIONS].contains(&name) => folder,
        Some((root, table)) if [THEMES, SERVERS, FORMATTERS, LANGUAGES].contains(&table) => root,
        _ => return None,
    };
    let outer = root.strip_suffix("/settings").unwrap_or(root);
    let is_settings =
        outer.rsplit('/').next() == Some("ded") || Path::new(root) == super::storage::settings();
    is_settings.then(|| (root, &path[root.len() + 1..]))
}

/// Shortens `path` to the path below [`super::storage::settings`].
pub fn file_at(path: &str) -> Option<&str> {
    let (root, file) = split(path)?;
    (Path::new(root) == super::storage::settings()).then_some(file)
}

/// Parses a path in the folder `table`, such as [`THEMES`], into its stem.
pub fn stem_in<'a>(path: &'a str, table: &str) -> Option<&'a str> {
    split(path)?.1.strip_prefix(table)?.strip_prefix('/')?.strip_suffix(".json")
}

/// Whether the file at `path` is the settings' file `name`, such as [`KEYBOARD`].
pub fn is_file(path: &str, name: &str) -> bool {
    split(path).is_some_and(|(_, file)| file == name)
}

/// The preferences that the tables were last built from, for the linters and the completers of their files.
static PUBLISHED: RwLock<Option<Arc<Preferences>>> = RwLock::new(None);

pub fn publish(preferences: &Arc<Preferences>) {
    *PUBLISHED.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(preferences));
}

/// Reads the preferences of the last publish.
pub fn published() -> Arc<Preferences> {
    PUBLISHED.read().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preferences {
    pub view: View,
    pub trust: Trusted,
    pub terminal: Terminal,
    pub tools: Tools,
    pub suppress: Suppress,
    /// The keys of each command.
    pub keyboard: BTreeMap<String, Keys>,
    pub decorations: ui::Decorations,
    pub themes: BTreeMap<String, ui::ThemeFile>,
    pub servers: BTreeMap<String, ServerFile>,
    pub formatters: BTreeMap<String, FormatterFile>,
    pub languages: Languages,
    /// The text of each file by its path in the settings, for the linter of the file.
    pub texts: BTreeMap<String, String>,
    pub problems: Vec<Problem>,
}

/// A problem of one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file by its path in the settings, such as `themes/nord.json`.
    pub file: String,
    /// The line and column from 0 that it is at.
    pub at: (usize, usize),
    pub why: String,
}

/// The unsaved text of a settings file.
#[derive(Clone, Debug, PartialEq)]
pub enum Draft {
    Theme(ui::ThemeFile),
    Language(Box<LanguageFile>),
}

impl Draft {
    /// Reads `text` as the settings file `file`.
    ///
    /// The shortcuts have no draft and take effect once saved. Half of a chord would otherwise take
    /// the key of Save from the person who types the chord.
    pub fn read(file: &str, text: &str) -> Option<Draft> {
        Some(match file.split_once('/')?.0 {
            THEMES => Draft::Theme(jsonc::parse(text).ok()?),
            LANGUAGES => Draft::Language(jsonc::parse(text).ok()?),
            _ => return None,
        })
    }
}

/// The content of `preferences.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Main {
    view: View,
    trust: Trusted,
    terminal: Terminal,
    tools: Tools,
    suppress: Suppress,
}

/// The choices of how every window looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    pub whitespace: bool,
    pub typehints: bool,
    pub wrap: bool,
    /// Whether the hex view marks the fields of a file's structure.
    pub hex_structure: bool,
    /// Whether the sidebar lists every open tab rather than only the terminals.
    pub sidebar_tabs: bool,
    /// The stem of a theme, or [`SYSTEM_THEME`].
    pub theme: String,
}

impl Default for View {
    fn default() -> View {
        let theme = SYSTEM_THEME.into();
        View {
            whitespace: false,
            typehints: true,
            wrap: false,
            hex_structure: true,
            sidebar_tabs: false,
            theme,
        }
    }
}

/// The choices for the programs that the editor runs, such as language servers and formatters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tools {
    /// The folders that are searched besides the inherited `PATH`, in order.
    ///
    /// [`search_path::BUILTIN`] stands for the builtin entries and [`search_path::INHERITED`] for the `PATH`.
    pub path: Vec<String>,
}

impl Default for Tools {
    fn default() -> Tools {
        Tools { path: search_path::builtin().map(String::from).collect() }
    }
}

/// The questions and the surprises that a person told the editor to stop.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Suppress {
    /// Whether the mascot and its Hallowtide icon stay away.
    pub mascot: bool,
    /// Whether a save that encodes an image again goes ahead without asking.
    pub save_lossy: bool,
    /// Whether a file that fetches from the web stays blocked without an offer to trust it.
    pub trust_web: bool,
}

/// The choices for a terminal tab.
///
/// A change applies to the next terminal, except `option_as_meta`, which applies at once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terminal {
    /// The path of the shell, or else the login shell.
    pub shell: Option<String>,
    /// The lines of the main screen that scroll back.
    pub scrollback: usize,
    pub option_as_meta: OptionAsMeta,
    /// Whether the shell loads the script that marks each prompt and its folder.
    pub shell_integration: bool,
    pub user_agent: UserAgent,
}

impl Default for Terminal {
    fn default() -> Terminal {
        Terminal {
            shell: None,
            scrollback: 10_000,
            option_as_meta: OptionAsMeta::default(),
            shell_integration: true,
            user_agent: UserAgent::default(),
        }
    }
}

/// The name of the terminal in `TERM_PROGRAM`.
///
/// Apps match the name exactly to pick how to notify, so each name is one whose notifications the screen reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserAgent {
    #[default]
    Ghostty,
    Kitty,
    Ded,
}

impl UserAgent {
    pub fn name(self) -> &'static str {
        match self {
            UserAgent::Ghostty => "ghostty",
            UserAgent::Kitty => "kitty",
            UserAgent::Ded => "ded",
        }
    }
}

/// Which ⌥ sends `Esc` before its key in place of typing its character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "MetaKeys", into = "MetaKeys")]
pub enum OptionAsMeta {
    #[default]
    Neither,
    Left,
    Right,
    Both,
}

impl OptionAsMeta {
    /// Whether the ⌥ on the `left` or right side sends `Esc`.
    pub fn sends(self, left: bool) -> bool {
        match self {
            OptionAsMeta::Neither => false,
            OptionAsMeta::Both => true,
            OptionAsMeta::Left => left,
            OptionAsMeta::Right => !left,
        }
    }
}

/// The form of [`OptionAsMeta`] in `preferences.json`. The value is `false`, `true`, `"left"` or `"right"`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum MetaKeys {
    Both(bool),
    Side(String),
}

impl From<MetaKeys> for OptionAsMeta {
    fn from(keys: MetaKeys) -> OptionAsMeta {
        match keys {
            MetaKeys::Both(true) => OptionAsMeta::Both,
            MetaKeys::Side(side) if side == "left" => OptionAsMeta::Left,
            MetaKeys::Side(side) if side == "right" => OptionAsMeta::Right,
            _ => OptionAsMeta::Neither,
        }
    }
}

impl From<OptionAsMeta> for MetaKeys {
    fn from(meta: OptionAsMeta) -> MetaKeys {
        match meta {
            OptionAsMeta::Neither => MetaKeys::Both(false),
            OptionAsMeta::Both => MetaKeys::Both(true),
            OptionAsMeta::Left => MetaKeys::Side("left".into()),
            OptionAsMeta::Right => MetaKeys::Side("right".into()),
        }
    }
}

/// The keys of a command.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Keys {
    One(String),
    Many(Vec<String>),
}

impl Keys {
    pub fn each(&self) -> &[String] {
        match self {
            Keys::One(key) => std::slice::from_ref(key),
            Keys::Many(keys) => keys,
        }
    }
}

/// A file of `servers/`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerFile {
    /// The command that starts the server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<Install>,
    /// The options that the server starts with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialization: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Install {
    Command(String),
    Guide(String),
}

/// A file of `formatters/`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FormatterFile {
    /// A command that reads stdin and writes stdout.
    pub command: Vec<String>,
}

/// The files of `languages/` by their stems.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Languages(pub BTreeMap<String, LanguageFile>);

/// A file of `languages/`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageFile {
    /// The name of a new kind, or else its stem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The extensions of this kind.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    /// The whole names of files of this kind, such as `Justfile`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub filenames: Vec<String>,
    /// The programs of the shebangs of this kind, such as `nix-shell`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shebangs: Vec<String>,
    /// The lexer that replaces the builtin lexer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lexer: Option<LexerFile>,
    /// The identifier of the language in the Language Server Protocol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_id: Option<String>,
    /// The stems of the servers on offer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub servers: Option<Vec<String>>,
    /// The stems of the formatters on offer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formatters: Option<Vec<String>>,
    /// The choices for every folder without choices of its own.
    #[serde(flatten)]
    pub choices: Language,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<PathBuf, Language>,
}

/// A lexer defined as data, which [`lex::custom::Scheme`] runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LexerFile {
    /// The opener of a line comment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// The opener and the closer of a block comment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<[String; 2]>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub nests: bool,
    /// The quotes that open a string, `"` and `'` by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quotes: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub builtins: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
}

impl LexerFile {
    /// The fields that list words.
    pub const LISTS: [(&str, lex::Token); 3] = [
        ("keywords", lex::Token::Keyword),
        ("builtins", lex::Token::Builtin),
        ("types", lex::Token::Type),
    ];

    /// Each list of words with the token of its words.
    pub fn lists(&self) -> [(lex::Token, &[String]); 3] {
        [
            (lex::Token::Keyword, &self.keywords),
            (lex::Token::Builtin, &self.builtins),
            (lex::Token::Type, &self.types),
        ]
    }
}

impl LanguageFile {
    /// Copies the definition of the kind without the choices.
    pub fn definition(&self) -> LanguageFile {
        LanguageFile { choices: Language::default(), folders: BTreeMap::new(), ..self.clone() }
    }

    /// Sets `choices` for `folder`, and for every folder without its own.
    ///
    /// A context names a folder that serves only `folder`, so it never becomes the choice of other folders.
    fn choose(&mut self, folder: Option<&PathBuf>, choices: &Language) {
        if let Some(folder) = folder {
            let folder_choices = self.folders.entry(folder.clone()).or_default();
            *folder_choices = choices.clone().or(std::mem::take(folder_choices));
        }
        let shared = Language { context: None, ..choices.clone() };
        self.choices = shared.or(std::mem::take(&mut self.choices));
    }
}

/// The choices for one kind of file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Language {
    /// The server by its name, or [`NO_SERVER`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_on_save: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formatter: Option<String>,
    /// The indent where neither the text nor its `.editorconfig` has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent: Option<IndentChoice>,
    /// The folder that the tools of the folder's files run from, such as the root module that plans a child module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<PathBuf>,
}

impl Language {
    /// Fills each choice that it lacks from `other`.
    fn or(self, other: Language) -> Language {
        Language {
            server: self.server.or(other.server),
            format_on_save: self.format_on_save.or(other.format_on_save),
            formatter: self.formatter.or(other.formatter),
            indent: self.indent.or(other.indent),
            context: self.context.or(other.context),
        }
    }
}

/// The form of a [`lex::lines::Indent`] in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndentChoice {
    Tabs,
    Spaces(usize),
}

impl From<lex::lines::Indent> for IndentChoice {
    fn from(indent: lex::lines::Indent) -> IndentChoice {
        match indent {
            lex::lines::Indent::Tabs => IndentChoice::Tabs,
            lex::lines::Indent::Spaces(width) => IndentChoice::Spaces(width),
        }
    }
}

impl From<IndentChoice> for lex::lines::Indent {
    fn from(indent: IndentChoice) -> lex::lines::Indent {
        match indent {
            IndentChoice::Tabs => lex::lines::Indent::Tabs,
            IndentChoice::Spaces(width) => lex::lines::Indent::Spaces(width),
        }
    }
}

impl Languages {
    /// Reads one of the choices for `kind`.
    pub fn choice<T>(
        &self,
        (kind, folder): (&str, Option<&Path>),
        implied: Option<&Language>,
        read: impl Fn(&Language) -> Option<T>,
    ) -> Option<T> {
        let file = self.0.get(kind);
        let folder_choices = file.zip(folder).and_then(|(file, folder)| file.folders.get(folder));
        let last = || file.and_then(|file| read(&file.choices));
        folder_choices.and_then(&read).or_else(|| implied.and_then(&read)).or_else(last)
    }
}

/// The files and folders trusted to fetch from the web.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trusted {
    pub files: Vec<String>,
    pub folders: Vec<PathBuf>,
}

impl Trusted {
    /// Whether the file at `path` is trusted, itself or by a folder that contains the file.
    pub fn trusts(&self, path: &str) -> bool {
        self.trusted_by(path).is_some()
    }

    /// Finds the grant that trusts the file at `path`: the file itself, or else the innermost folder trusted.
    pub fn trusted_by(&self, path: &str) -> Option<Grant> {
        if self.files.iter().any(|file| file == path) {
            return Some(Grant::File);
        }
        let folders = self.folders.iter().filter(|f| Path::new(path).starts_with(f));
        folders.max_by_key(|f| f.as_os_str().len()).map(|f| Grant::Folder(f.clone()))
    }
}

/// The grant that lets a file fetch from the web.
#[derive(Clone, Debug, PartialEq)]
pub enum Grant {
    File,
    Folder(PathBuf),
}

/// A change to the [`Preferences`].
#[derive(Clone, Debug, PartialEq)]
pub enum Preference {
    Whitespace(bool),
    Typehints(bool),
    Wrap(bool),
    HexStructure(bool),
    SidebarTabs(bool),
    Theme(String),
    /// Sets the path of the shell of a new terminal, or the login shell where it is none.
    Shell(Option<String>),
    /// Sets the command of the server whose file has the stem `name`, or removes it where the builtin one serves.
    Server {
        name: String,
        command: Option<Vec<String>>,
    },
    /// Lists the servers on offer for the kind whose file has the stem `kind`.
    Servers {
        kind: String,
        servers: Vec<String>,
    },
    /// Sets the command of the formatter whose file has the stem `name`, or removes it where the builtin one formats.
    Formatter {
        name: String,
        command: Option<Vec<String>>,
    },
    /// Lists the formatters on offer for the kind whose file has the stem `kind`.
    Formatters {
        kind: String,
        formatters: Vec<String>,
    },
    /// Sets the `choices` that are not none, for the kind whose file has the stem `kind`.
    Language {
        kind: String,
        folder: Option<PathBuf>,
        choices: Language,
    },
    /// Forgets the context picked in `folder` for the kind whose file has the stem `kind`.
    ForgetContext {
        kind: String,
        folder: PathBuf,
    },
    /// Moves the choices for the folder `from` to `to`, for the kind whose file has the stem `kind`.
    MoveFolder {
        kind: String,
        from: PathBuf,
        to: PathBuf,
    },
    TrustFile(String),
    TrustFolder(PathBuf),
    ForgetFile(String),
    ForgetFolder(PathBuf),
    /// Stops the offer to trust, as "Don't ask" does.
    SuppressTrustWeb,
    /// Stops the question before a save that encodes an image again.
    SuppressSaveLossy,
    /// Sets the whole of `decorations.json`.
    Decorations(ui::Decorations),
}

impl Preference {
    /// Applies a change of `preferences.json`.
    fn apply_main(&self, main: Sections) {
        let Sections { view, trust, terminal, suppress } = main;
        match self {
            Preference::Whitespace(on) => view.whitespace = *on,
            Preference::Typehints(on) => view.typehints = *on,
            Preference::Wrap(on) => view.wrap = *on,
            Preference::HexStructure(on) => view.hex_structure = *on,
            Preference::SidebarTabs(on) => view.sidebar_tabs = *on,
            Preference::Shell(shell) => terminal.shell.clone_from(shell),
            Preference::Theme(theme) => view.theme.clone_from(theme),
            Preference::TrustFile(file) => add(&mut trust.files, file),
            Preference::TrustFolder(folder) => add(&mut trust.folders, folder),
            Preference::ForgetFile(file) => trust.files.retain(|f| f != file),
            Preference::ForgetFolder(folder) => trust.folders.retain(|f| f != folder),
            Preference::SuppressTrustWeb => suppress.trust_web = true,
            Preference::SuppressSaveLossy => suppress.save_lossy = true,
            _ => {}
        }
    }

    /// Finds which file in [`LANGUAGES`] changes.
    fn language(&self) -> Option<&str> {
        match self {
            Preference::Language { kind, .. }
            | Preference::Servers { kind, .. }
            | Preference::Formatters { kind, .. }
            | Preference::ForgetContext { kind, .. }
            | Preference::MoveFolder { kind, .. } => Some(kind),
            _ => None,
        }
    }

    fn apply_language(&self, file: &mut LanguageFile) {
        match self {
            Preference::Language { folder, choices, .. } => file.choose(folder.as_ref(), choices),
            Preference::Servers { servers, .. } => file.servers = Some(servers.clone()),
            Preference::Formatters { formatters, .. } => file.formatters = Some(formatters.clone()),
            Preference::ForgetContext { folder, .. } => {
                file.folders.get_mut(folder).into_iter().for_each(|choices| choices.context = None);
            }
            Preference::MoveFolder { from, to, .. } => {
                if let Some(choices) = file.folders.remove(from) {
                    file.folders.insert(to.clone(), choices);
                }
            }
            _ => {}
        }
    }

    fn decorations(&self) -> Option<&ui::Decorations> {
        if let Preference::Decorations(decorations) = self { Some(decorations) } else { None }
    }

    /// Finds which file in [`SERVERS`] changes, by its stem, and the new command.
    fn server(&self) -> Option<(&str, &Option<Vec<String>>)> {
        if let Preference::Server { name, command } = self { Some((name, command)) } else { None }
    }

    /// Finds which file in [`FORMATTERS`] changes, by its stem, and the new command.
    fn formatter(&self) -> Option<(&str, &Option<Vec<String>>)> {
        if let Preference::Formatter { name, command } = self {
            Some((name, command))
        } else {
            None
        }
    }
}

/// The sections of `preferences.json` that a change can write.
struct Sections<'a> {
    view: &'a mut View,
    trust: &'a mut Trusted,
    terminal: &'a mut Terminal,
    suppress: &'a mut Suppress,
}

fn add<T: Clone + PartialEq>(list: &mut Vec<T>, item: &T) {
    if !list.contains(item) {
        list.push(item.clone());
    }
}

impl Saved for Preferences {
    type Change = Preference;

    fn apply(&mut self, change: &Preference) {
        if let Some(kind) = change.language() {
            change.apply_language(self.languages.0.entry(kind.into()).or_default());
        } else if let Some((name, command)) = change.server() {
            self.servers.entry(name.into()).or_default().command.clone_from(command);
        } else if let Some((name, command)) = change.formatter() {
            self.formatters.entry(name.into()).or_default().command =
                command.clone().unwrap_or_default();
        } else if let Some(decorations) = change.decorations() {
            self.decorations = *decorations;
        } else {
            change.apply_main(Sections {
                view: &mut self.view,
                trust: &mut self.trust,
                terminal: &mut self.terminal,
                suppress: &mut self.suppress,
            });
        }
    }

    fn read(root: &Path) -> Preferences {
        gather(root);
        let mut files = Files { root, texts: BTreeMap::new(), problems: Vec::new() };
        let main: Main = files.one(PREFERENCES).unwrap_or_default();
        Preferences {
            view: main.view,
            trust: main.trust,
            terminal: main.terminal,
            tools: main.tools,
            suppress: main.suppress,
            keyboard: files.one(KEYBOARD).unwrap_or_default(),
            decorations: files.one(DECORATIONS).unwrap_or_default(),
            themes: files.folder(THEMES),
            servers: files.folder(SERVERS),
            formatters: files.folder(FORMATTERS),
            languages: Languages(files.folder(LANGUAGES)),
            texts: files.texts,
            problems: files.problems,
        }
    }

    fn write(root: &Path, changes: &[Preference]) -> Result<Preferences, String> {
        gather(root);
        locked(&root.join(PREFERENCES), || {
            let is_main = |p: &&Preference| {
                p.language().is_none()
                    && p.server().is_none()
                    && p.formatter().is_none()
                    && p.decorations().is_none()
            };
            let main: Vec<_> = changes.iter().filter(is_main).collect();
            if !main.is_empty() {
                update(&root.join(PREFERENCES), |m: &mut Main| {
                    for change in &main {
                        change.apply_main(Sections {
                            view: &mut m.view,
                            trust: &mut m.trust,
                            terminal: &mut m.terminal,
                            suppress: &mut m.suppress,
                        });
                    }
                })?;
            }
            for change in changes {
                if let Some(kind) = change.language() {
                    update(&path(root, LANGUAGES, kind), |file| change.apply_language(file))?;
                } else if let Some((name, command)) = change.server() {
                    update(&path(root, SERVERS, name), |file: &mut ServerFile| {
                        file.command.clone_from(command);
                    })?;
                } else if let Some((name, command)) = change.formatter() {
                    update(&path(root, FORMATTERS, name), |file: &mut FormatterFile| {
                        file.command = command.clone().unwrap_or_default();
                    })?;
                } else if let Some(&decorations) = change.decorations() {
                    update(&root.join(DECORATIONS), |file: &mut ui::Decorations| {
                        *file = decorations;
                    })?;
                }
            }
            Ok(())
        })?;
        Ok(Preferences::read(root))
    }
}

impl Preferences {
    /// Lists the paths to watch below `root`.
    pub fn files(&self, root: &Path) -> Vec<FilePath> {
        let files = self.texts.keys().map(String::as_str).filter(|file| !NAMES.contains(file));
        NAMES.into_iter().chain(files).map(|file| FilePath::from(root.join(file))).collect()
    }

    pub fn with_drafts(mut self, drafts: &BTreeMap<String, Draft>) -> Preferences {
        for (file, draft) in drafts {
            let Some((_, name)) = file.trim_end_matches(".json").split_once('/') else { continue };
            let stem = name.to_lowercase();
            match draft.clone() {
                Draft::Theme(theme) => _ = self.themes.insert(stem, theme),
                Draft::Language(language) => _ = self.languages.0.insert(stem, *language),
            }
        }
        self
    }
}

/// Reads `suppress.mascot` from the file in `root`, for the icon of a window that opens before the preferences.
pub fn mascot_suppressed(root: &Path) -> bool {
    let text = std::fs::read_to_string(root.join(PREFERENCES)).unwrap_or_default();
    jsonc::parse::<Main>(&text).is_ok_and(|main| main.suppress.mascot)
}

/// Moves the settings of an older version into `root` from the folder around it.
fn gather(root: &Path) {
    let Some(data) = root.parent().filter(|_| root.ends_with("settings") && !root.exists()) else {
        return;
    };
    let old: Vec<_> = NAMES.iter().filter(|name| data.join(name).exists()).collect();
    if !old.is_empty() && std::fs::create_dir_all(root).is_ok() {
        for name in old {
            _ = std::fs::rename(data.join(name), root.join(name));
        }
    }
}

fn path(root: &Path, folder: &str, stem: &str) -> PathBuf {
    root.join(folder).join(format!("{stem}.json"))
}

struct Files<'a> {
    root: &'a Path,
    texts: BTreeMap<String, String>,
    problems: Vec<Problem>,
}

impl Files<'_> {
    fn one<T: DeserializeOwned>(&mut self, name: &str) -> Option<T> {
        let mut report = |at, why: String| {
            self.problems.push(Problem { file: name.into(), at, why });
        };
        let text = match std::fs::read_to_string(self.root.join(name)) {
            Ok(text) => text,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => return None,
            Err(why) => {
                report((0, 0), why.to_string());
                self.texts.insert(name.into(), String::new());
                return None;
            }
        };
        let read = jsonc::parse(&text);
        self.texts.insert(name.into(), text);
        read.map_err(|why| {
            let at = (why.line().saturating_sub(1), why.column().saturating_sub(1));
            report(at, jsonc::headline(&why));
        })
        .ok()
    }

    /// Reads the files of the folder `name` by their stems in lowercase.
    fn folder<T: DeserializeOwned>(&mut self, name: &str) -> BTreeMap<String, T> {
        let entries = match std::fs::read_dir(self.root.join(name)) {
            Ok(entries) => entries,
            Err(why) => {
                if why.kind() != std::io::ErrorKind::NotFound {
                    let why = why.to_string();
                    self.problems.push(Problem { file: name.into(), at: (0, 0), why });
                }
                return BTreeMap::new();
            }
        };
        // A read of a pipe would never end.
        let files = entries.flatten().filter(|entry| entry.path().is_file());
        let mut files: Vec<_> = files.map(|entry| entry.file_name()).collect();
        files.sort();
        let stems = files.iter().filter_map(|file| file.to_str()?.strip_suffix(".json"));
        let read =
            |stem: &str| Some((stem.to_lowercase(), self.one(&format!("{name}/{stem}.json"))?));
        stems.filter_map(read).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> Option<PathBuf> {
        Some(PathBuf::from(name))
    }

    fn pick(folder: Option<PathBuf>, server: &str) -> Preference {
        let choices = Language { server: Some(server.into()), ..Language::default() };
        Preference::Language { kind: "python".into(), folder, choices }
    }

    fn server(preferences: &Preferences, folder: Option<&Path>) -> Option<String> {
        preferences.languages.choice(("python", folder), None, |l| l.server.clone())
    }

    #[test]
    fn user_agent_is_ghostty_unless_a_choice_of_its_setting_names_another() {
        let read = |text: &str| jsonc::parse::<Terminal>(text).map(|t| t.user_agent.name());
        assert_eq!(read("{}").unwrap(), "ghostty");
        assert!(read(r#"{"user_agent": "iTerm.app"}"#).is_err());
        let setting = keys::find(keys::Section::Terminal, "user_agent").unwrap();
        for (_, value) in setting.kind.choices() {
            let name = read(&format!(r#"{{"user_agent": {value}}}"#)).unwrap();
            assert_eq!(serde_json::Value::from(name), value);
        }
    }

    #[test]
    fn option_as_meta_reads_a_side_or_a_switch() {
        let read = |text: &str| jsonc::parse::<Terminal>(text).unwrap().option_as_meta;
        assert_eq!(read(r#"{"option_as_meta": "left"}"#), OptionAsMeta::Left);
        assert_eq!(read(r#"{"option_as_meta": true}"#), OptionAsMeta::Both);
        assert_eq!(read(r#"{"option_as_meta": false}"#), OptionAsMeta::Neither);
        assert_eq!(read("{}"), OptionAsMeta::Neither);
        assert!(OptionAsMeta::Right.sends(false) && !OptionAsMeta::Right.sends(true));
    }

    #[test]
    fn a_renamed_folder_keeps_its_own_server() {
        let mut preferences = Preferences::default();
        preferences.apply(&pick(folder("/a"), "ty"));
        preferences.apply(&pick(folder("/b"), "pyright"));
        let [from, to] = ["/a", "/c"].map(PathBuf::from);
        preferences.apply(&Preference::MoveFolder { kind: "python".into(), from, to });
        assert_eq!(server(&preferences, Some(Path::new("/c"))).as_deref(), Some("ty"));
        assert_eq!(server(&preferences, Some(Path::new("/a"))).as_deref(), Some("pyright"));
    }

    #[test]
    fn a_folder_keeps_its_own_server_and_one_without_follows_the_last_pick() {
        let mut preferences = Preferences::default();
        let pick = |server: &str, at: &str| pick(folder(at), server);
        let server = |p: &Preferences, at: &str| server(p, folder(at).as_deref());
        preferences.apply(&pick("pyright", "/api"));
        preferences.apply(&pick(NO_SERVER, "/scripts"));
        assert_eq!(server(&preferences, "/api").as_deref(), Some("pyright"));
        assert_eq!(server(&preferences, "/new").as_deref(), Some(NO_SERVER));
    }

    #[test]
    fn a_pick_for_a_kind_goes_to_its_language_file_and_keeps_its_comments() {
        let text = "{\n  // mine\n  \"extensions\": [\"pyw\"],\n}\n";
        let root = crate::testing::folder("preferences-pick", &[("languages/python.json", text)]);
        let state =
            Preferences::write(&root, &[pick(None, "ty"), Preference::Whitespace(true)]).unwrap();
        assert_eq!(server(&state, None).as_deref(), Some("ty"));
        assert_eq!(state.languages.0["python"].extensions, ["pyw"]);
        assert!(state.view.whitespace && state.problems.is_empty(), "{:?}", state.problems);
        let text = std::fs::read_to_string(root.join("languages/python.json")).unwrap();
        assert!(text.contains("// mine") && text.contains("\"server\": \"ty\""), "{text}");
    }

    #[test]
    fn a_change_of_decorations_writes_its_file_and_keeps_the_comments() {
        let text = "{\n  // mine\n  \"typehints\": \"raised\"\n}\n";
        let root = crate::testing::folder("decorations-written", &[(DECORATIONS, text)]);
        let sunken = ui::Decorations { typehints: ui::Typehints::Sunken, ..Default::default() };
        let state = Preferences::write(&root, &[Preference::Decorations(sunken)]).unwrap();
        assert_eq!(state.decorations, sunken);
        let text = std::fs::read_to_string(root.join(DECORATIONS)).unwrap();
        assert!(text.contains("// mine") && text.contains("\"sunken\""), "{text}");
        assert!(!root.join(PREFERENCES).exists());
    }

    #[test]
    fn decorations_reads_the_look_of_typehints_and_reports_one_it_does_not_know() {
        let text = "{ \"typehints\": \"raised\" } // mine";
        let root = crate::testing::folder("decorations", &[(DECORATIONS, text)]);
        let state = Preferences::read(&root);
        assert_eq!(state.decorations.typehints, ui::Typehints::Raised);
        assert!(state.problems.is_empty(), "{:?}", state.problems);
        std::fs::write(root.join(DECORATIONS), r#"{"typehints": "loud"}"#).unwrap();
        let state = Preferences::read(&root);
        assert_eq!(state.decorations, ui::Decorations::default());
        assert_eq!(state.problems.len(), 1, "{:?}", state.problems);
        assert_eq!(state.problems[0].file, DECORATIONS);
    }

    #[test]
    fn the_settings_move_once_into_a_folder_of_their_own() {
        let files = [
            ("themes/nord.json", "{}"),
            (PREFERENCES, r#"{"view": {"theme": "nord"}}"#),
            ("history.json", "{}"),
        ];
        let data = crate::testing::folder("preferences-gather", &files);
        let settings = data.join("settings");
        let state = Preferences::read(&settings);
        assert_eq!((state.view.theme.as_str(), state.themes.len()), ("nord", 1));
        assert!(settings.join(THEMES).join("nord.json").is_file() && !data.join(THEMES).exists());
        assert!(data.join("history.json").is_file(), "the other files of the data folder stay");
        std::fs::write(data.join(KEYBOARD), "{}").unwrap();
        Preferences::read(&settings);
        assert!(data.join(KEYBOARD).is_file(), "nothing moves a second time");
    }

    #[test]
    fn a_path_is_told_to_be_of_the_settings_by_its_folders() {
        assert_eq!(stem_in("/a/ded/settings/themes/nord.json", THEMES), Some("nord"));
        assert_eq!(stem_in("/dotfiles/ded/themes/nord.json", THEMES), Some("nord"));
        assert_eq!(stem_in("/dotfiles/ded/servers/ty.json", THEMES), None);
        assert_eq!(stem_in("/site/settings/themes/nord.json", THEMES), None);
        assert_eq!(stem_in("/dotfiles/ded/themes/nord.toml", THEMES), None);
        assert_eq!(
            stem_in(
                &FilePath::from(&*super::super::storage::settings().join("themes/nord.json")),
                THEMES
            ),
            Some("nord")
        );
        assert!(is_file("/a/ded/settings/keyboard.json", KEYBOARD));
        assert!(!is_file("/a/keyboard.json", KEYBOARD));
        assert!(is_file("/a/ded/preferences.json", PREFERENCES));
        assert!(!is_file("/a/preferences.json", PREFERENCES));
        assert!(
            is_file("/a/ded/decorations.json", DECORATIONS)
                && !is_file("/a/ded/decorations.json", KEYBOARD)
        );
    }

    #[test]
    fn a_draft_takes_the_place_of_its_file_and_one_of_the_keyboard_waits_for_a_save() {
        let draft = Draft::read("themes/nord.json", r#"{"mode": "light"}"#).unwrap();
        let drafts = BTreeMap::from([("themes/nord.json".to_string(), draft)]);
        let drafted = Preferences::default().with_drafts(&drafts);
        assert_eq!(drafted.themes["nord"].mode, Some(ui::Mode::Light));
        assert_eq!(Draft::read("themes/nord.json", "{"), None);
        assert_eq!(Draft::read(KEYBOARD, "{}"), None);
        let settings = FilePath::from(&*super::super::storage::settings());
        assert_eq!(file_at(&format!("{settings}/themes/nord.json")), Some("themes/nord.json"));
        assert_eq!(file_at("/dotfiles/ded/themes/nord.json"), None);
    }

    #[test]
    fn a_new_server_goes_to_its_file_and_joins_the_servers_of_its_language() {
        let root = crate::testing::folder("preferences-server", &[]).join("new");
        let changes = [
            Preference::Server { name: "pylsp".into(), command: Some(vec!["pylsp".into()]) },
            Preference::Servers {
                kind: "python".into(),
                servers: vec!["ty".into(), "pylsp".into()],
            },
            pick(None, "pylsp"),
        ];
        let state = Preferences::write(&root, &changes).unwrap();
        let mut applied = Preferences::default();
        changes.iter().for_each(|change| applied.apply(change));
        assert_eq!((&applied.servers, &applied.languages), (&state.servers, &state.languages));
        let text = std::fs::read_to_string(root.join("servers/pylsp.json")).unwrap();
        assert!(text.contains("\"command\"") && !text.contains("null"), "{text}");
    }

    #[test]
    fn a_file_that_does_not_read_is_a_problem_and_the_other_files_still_count() {
        let files = [
            (KEYBOARD, "{ \"save\": [\"cmd+s\"], // mine\n }"),
            ("servers/nil.json", "{ \"comand\": [] }"),
        ];
        let root = crate::testing::folder("preferences-problem", &files);
        let state = Preferences::read(&root);
        assert_eq!(state.keyboard["save"], Keys::Many(vec!["cmd+s".into()]));
        assert_eq!(state.problems.len(), 1);
        assert_eq!(state.problems[0].file, "servers/nil.json");
        assert!(state.files(&root).contains(&FilePath::from(root.join("servers/nil.json"))));
    }
}
