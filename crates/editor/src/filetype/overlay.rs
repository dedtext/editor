//! The table of file types with a person's files applied.
//!
//! A row that does not read is left out, which the linters of the files in [`crate::drivers::ded`] report.
//!
//! A publish drops the table before it. The short strings that [`Kind`], [`Install`] and `Rules` need as `&'static` are
//! interned, so they grow with the distinct strings that a person writes and not with the publishes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use lex::Lang;
use lex::custom::{Marks, Scheme};

use super::{
    AUTOMATIC, Argv, Formatter, FormatterSpec, Formatting, Host, Install, Kind, LANGUAGE_SERVER,
    Server, ServerSpec, Spec,
};
use crate::system::Revision;
use crate::system::preferences::{
    self, FormatterFile, LanguageFile, LexerFile, Preferences, ServerFile, stem,
};

pub struct Overlay {
    input: Input,
    /// The row of every kind but the templates.
    rows: HashMap<Kind, Row>,
    /// The kinds that the files add, by stem.
    added: Vec<Kind>,
    /// The file names, extensions and shebangs of the files.
    filenames: Vec<(String, Kind)>,
    extensions: Vec<(String, Kind)>,
    shebangs: Vec<(String, Kind)>,
    servers: BTreeMap<String, Server>,
    formatters: BTreeMap<String, Formatter>,
    /// Counts the tables published up to this one.
    revision: Revision,
}

pub(super) struct Row {
    pub(super) name: &'static str,
    pub(super) servers: Vec<Server>,
    pub(super) formatters: Vec<Formatter>,
    pub(super) lexer: Option<RowLexer>,
    pub(super) language_id: Option<&'static str>,
}

/// The lexer of a language file, in place of the builtin lexer and comment mark.
#[derive(Clone, Copy)]
pub(super) struct RowLexer {
    /// None past the number of schemes that [`lex::custom::set_schemes`] takes.
    pub(super) lang: Option<Lang>,
    pub(super) comment: Option<&'static str>,
}

/// The files that define the table, without the choices of the languages.
#[derive(PartialEq)]
struct Input {
    servers: BTreeMap<String, ServerFile>,
    formatters: BTreeMap<String, FormatterFile>,
    languages: BTreeMap<String, LanguageFile>,
}

static PUBLISHED: RwLock<Option<Overlay>> = RwLock::new(None);

/// Counts the tables published so far. A window that sees the count change restyles its documents.
pub fn revision() -> Revision {
    read(|overlay| Some(overlay.revision)).unwrap_or_default()
}

fn read<R>(read: impl FnOnce(&Overlay) -> Option<R>) -> Option<R> {
    PUBLISHED.read().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(read)
}

/// Reads the row of `kind`.
pub(super) fn row<R>(kind: Kind, read_row: impl FnOnce(&Row) -> R) -> Option<R> {
    read(|overlay| overlay.rows.get(&kind).map(read_row))
}

/// Lists the kinds that the files add.
pub(super) fn added() -> Vec<Kind> {
    read(|overlay| Some(overlay.added.clone())).unwrap_or_default()
}

/// Finds the added kind whose stem or extension is `tag`, for a Markdown fence.
pub(super) fn fence(tag: &str) -> Option<Kind> {
    let is_stem =
        |kind: &Kind| matches!(kind, Kind::Custom(stem) if stem.eq_ignore_ascii_case(tag));
    read(|overlay| {
        let by_stem = overlay.added.iter().copied().find(is_stem);
        let added = |kind: &Kind| matches!(kind, Kind::Custom(_));
        by_stem.or_else(|| by_extension(overlay, tag).filter(added))
    })
}

/// Finds the kind that a language file gives a file named `name`.
pub(super) fn claim(name: &str) -> Option<Kind> {
    read(|overlay| {
        let by_name =
            overlay.filenames.iter().find(|(filename, _)| filename == name).map(|(_, kind)| *kind);
        by_name.or_else(|| by_extension(overlay, name.rsplit_once('.')?.1))
    })
}

fn by_extension(overlay: &Overlay, extension: &str) -> Option<Kind> {
    let mut extensions = overlay.extensions.iter();
    extensions.find(|(claimed, _)| claimed.eq_ignore_ascii_case(extension)).map(|(_, kind)| *kind)
}

/// Finds the kind that a language file gives the `program` of a shebang.
pub(super) fn claim_program(program: &str) -> Option<Kind> {
    read(|overlay| {
        overlay.shebangs.iter().find(|(shebang, _)| shebang == program).map(|(_, kind)| *kind)
    })
}

/// Picks the first extension that a language file gives `kind`.
pub(super) fn extension(kind: Kind) -> Option<String> {
    read(|overlay| {
        overlay
            .extensions
            .iter()
            .find(|(_, claimant)| *claimant == kind)
            .map(|(extension, _)| extension.clone())
    })
}

pub fn server(name: &str) -> Option<Server> {
    read(|overlay| Some(overlay.servers.get(&stem(name)).cloned()))
        .unwrap_or_else(|| builtin_servers().remove(&stem(name)))
}

pub fn is_builtin_server(name: &str) -> bool {
    builtin_servers().contains_key(&stem(name))
}

/// Finds the command that the builtin table gives the server `name`.
pub fn builtin_command(name: &str) -> Option<Vec<String>> {
    let server = builtin_servers().remove(&stem(name))?;
    Some(server.command.iter().map(str::to_string).collect())
}

/// Finds the command that the builtin table gives the formatter `name`.
pub fn builtin_formatter_command(name: &str) -> Option<Vec<String>> {
    let formatter = builtin_formatters().remove(&stem(name))?;
    let Formatting::Command(argv) = &formatter.formatting else { return None };
    Some(argv.to_vec().into_iter().map(str::to_string).collect())
}

pub fn server_names() -> Vec<String> {
    read(|overlay| Some(overlay.servers.keys().cloned().collect()))
        .unwrap_or_else(|| builtin_servers().into_keys().collect())
}

pub fn formatter_names() -> Vec<String> {
    read(|overlay| Some(overlay.formatters.keys().cloned().collect()))
        .unwrap_or_else(|| builtin_formatters().into_keys().collect())
}

pub fn served_by(name: &str) -> Vec<Kind> {
    let kinds = Kind::ALL.iter().copied().chain(added());
    kinds.filter(|kind| kind.servers().iter().any(|server| server.name == name)).collect()
}

/// Lists the kinds that offer the formatter `name`.
pub fn formatted_by(name: &str) -> Vec<Kind> {
    let kinds = Kind::ALL.iter().copied().chain(added());
    kinds.filter(|kind| kind.formatters().iter().any(|formatter| formatter.name == name)).collect()
}

/// Lists the templates' stems.
pub fn template_stems() -> BTreeSet<String> {
    Kind::TEMPLATES.iter().map(|&t| Kind::Template(t, Host::Text).stem()).collect()
}

/// Publishes the table of `preferences`, and returns whether the table changed.
pub fn publish(preferences: &Preferences) -> bool {
    let languages = preferences.languages.0.iter();
    let input = Input {
        servers: preferences.servers.clone(),
        formatters: preferences.formatters.clone(),
        languages: languages.map(|(stem, file)| (stem.clone(), file.definition())).collect(),
    };
    if read(|overlay| (overlay.input == input).then_some(())).is_some() {
        return false;
    }
    let mut published = PUBLISHED.write().unwrap_or_else(PoisonError::into_inner);
    let mut overlay = build(input);
    overlay.revision = published.as_ref().map_or_else(Revision::default, |before| before.revision);
    overlay.revision.bump();
    *published = Some(overlay);
    true
}

/// Leaks one `&'static` copy of each distinct `text`.
fn intern(text: &str) -> &'static str {
    static INTERNED: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut interned = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&leaked) = interned.get(text) {
        return leaked;
    }
    let leaked: &'static str = Box::leak(text.into());
    interned.insert(leaked);
    leaked
}

fn builtin_servers() -> BTreeMap<String, Server> {
    let servers = Kind::ALL.iter().flat_map(|kind| kind.filetype().servers.iter().copied());
    servers.map(|server| (stem(server.name), Spec::Builtin(server))).collect()
}

fn builtin_formatters() -> BTreeMap<String, Formatter> {
    let formatters = Kind::ALL.iter().flat_map(|kind| kind.filetype().formatters.iter().copied());
    let formatters = formatters.chain([&AUTOMATIC, &LANGUAGE_SERVER]);
    formatters.map(|formatter| (stem(formatter.name), Spec::Builtin(formatter))).collect()
}

fn build(input: Input) -> Overlay {
    let (servers, formatters) = (servers(&input.servers), formatters(&input.formatters));
    let (mut lexers, templates) = (lexers(&input.languages), template_stems());
    let builtin: BTreeSet<String> = Kind::ALL.iter().map(|kind| kind.stem()).collect();
    let is_added = |stem: &&String| !builtin.contains(*stem) && !templates.contains(*stem);
    let added = input.languages.keys().filter(is_added).map(|stem| Kind::Custom(intern(stem)));
    let added: Vec<Kind> = added.collect();

    let (mut rows, empty) = (HashMap::new(), LanguageFile::default());
    let (mut filenames, mut extensions, mut shebangs) = (Vec::new(), Vec::new(), Vec::new());
    for &kind in Kind::ALL.iter().chain(&added) {
        let (stem, base) = (kind.stem(), kind.filetype());
        let file = input.languages.get(&stem).unwrap_or(&empty);
        filenames.extend(file.filenames.iter().map(|name| (name.clone(), kind)));
        extensions.extend(file.extensions.iter().map(|e| (e.trim_start_matches('.').into(), kind)));
        shebangs.extend(file.shebangs.iter().map(|program| (program.clone(), kind)));
        let server_names = file.servers.clone();
        let server_names =
            server_names.unwrap_or_else(|| base.servers.iter().map(|s| s.name.into()).collect());
        let formatter_names = file.formatters.clone();
        let formatter_names = formatter_names
            .unwrap_or_else(|| base.formatters.iter().map(|f| f.name.into()).collect());
        let name = match kind {
            Kind::Custom(stem) => file.name.as_deref().map_or(stem, intern),
            _ => base.name,
        };
        let row = Row {
            name,
            servers: lookup(&server_names, &servers),
            formatters: lookup(&formatter_names, &formatters),
            lexer: lexers.remove(&stem),
            language_id: file.language_id.as_deref().map(intern).or(base.language_id),
        };
        rows.insert(kind, row);
    }
    let revision = Revision::default();
    Overlay { input, rows, added, filenames, extensions, shebangs, servers, formatters, revision }
}

/// Applies `files` to the builtin servers, by stem.
fn servers(files: &BTreeMap<String, ServerFile>) -> BTreeMap<String, Server> {
    let mut servers = builtin_servers();
    for (stem, file) in files {
        let base = match servers.get(stem) {
            Some(builtin) => ServerSpec::clone(builtin),
            None if file.command.as_ref().is_some_and(|argv| !argv.is_empty()) => ServerSpec::new(
                intern(stem),
                &[],
                Install::Guide(""),
                &crate::features::lsp::dialect::Plain,
            ),
            None => continue,
        };
        let install = file.install.as_ref().map(|install| match install {
            preferences::Install::Command(command) => Install::Command(intern(command)),
            preferences::Install::Guide(guide) => Install::Guide(intern(guide)),
        });
        let spec = ServerSpec {
            command: file.command.clone().map_or(base.command, |argv| Argv::Custom(argv.into())),
            install: install.unwrap_or(base.install),
            options: file.initialization.clone().map(Arc::new),
            ..base
        };
        servers.insert(stem.clone(), Spec::Custom(Arc::new(spec)));
    }
    servers
}

/// Applies `files` to the builtin formatters, by stem.
fn formatters(files: &BTreeMap<String, FormatterFile>) -> BTreeMap<String, Formatter> {
    let mut formatters = builtin_formatters();
    for (stem, file) in files.iter().filter(|(_, file)| !file.command.is_empty()) {
        let name = formatters.get(stem).map_or_else(|| intern(stem), |builtin| builtin.name);
        let formatting = Formatting::Command(Argv::Custom(file.command.clone().into()));
        formatters.insert(stem.clone(), Spec::Custom(Arc::new(FormatterSpec { name, formatting })));
    }
    formatters
}

/// Publishes the lexers of `files`, by stem.
fn lexers(files: &BTreeMap<String, LanguageFile>) -> BTreeMap<String, RowLexer> {
    let (mut lexers, mut schemes) = (Vec::new(), Vec::new());
    for (stem, file) in files {
        let Some(lexer) = &file.lexer else { continue };
        let Ok(scheme) = scheme(lexer) else { continue };
        schemes.push(scheme);
        let comment = lexer.comment.as_ref().map(|mark| intern(&format!("{mark} ")));
        lexers.push((stem.clone(), comment));
    }
    let langs = lex::custom::set_schemes(schemes);
    let lexers = lexers.into_iter().zip(langs);
    lexers.map(|((stem, comment), lang)| (stem, RowLexer { lang, comment })).collect()
}

/// Builds a scheme from `lexer`.
pub fn scheme(lexer: &LexerFile) -> Result<Scheme, String> {
    let lists = lexer.lists().into_iter();
    let words = lists.flat_map(|(token, list)| list.iter().map(move |word| (word.clone(), token)));
    let marks = Marks {
        line: lexer.comment.as_deref().unwrap_or_default(),
        block: lexer.block.as_ref().map_or(["", ""], |block| block.each_ref().map(String::as_str)),
        nests: lexer.nests,
        quotes: lexer.quotes.as_deref().unwrap_or("\"'"),
    };
    Scheme::new(marks, words)
}

fn lookup<T>(names: &[String], table: &BTreeMap<String, Spec<T>>) -> Vec<Spec<T>> {
    names.iter().filter_map(|name| table.get(&stem(name)).cloned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::preferences::Languages;

    fn json<T: serde::de::DeserializeOwned>(text: &str) -> T {
        crate::system::jsonc::parse(text).unwrap()
    }

    fn preferences() -> Preferences {
        Preferences {
            servers: BTreeMap::from([
                (
                    "nil".into(),
                    json(
                        r#"{"command": ["nil"], "install": {"command": "nix profile install nil"}}"#,
                    ),
                ),
                ("pyright".into(), json(r#"{"initialization": {"python": {"venv": ".venv"}}}"#)),
                ("broken".into(), json("{}")),
            ]),
            formatters: BTreeMap::from([("nixfmt".into(), json(r#"{"command": ["nixfmt"]}"#))]),
            languages: Languages(BTreeMap::from([
                (
                    "nix".into(),
                    json(
                        r##"{"name": "Nix", "extensions": ["nix"], "servers": ["nil"],
                        "formatters": ["nixfmt", "unknown"],
                        "lexer": {"comment": "#", "keywords": ["let", "in"]}}"##,
                    ),
                ),
                (
                    "python".into(),
                    json(
                        r#"{"servers": ["pyright", "ty"], "extensions": ["pyw"], "server": "ty"}"#,
                    ),
                ),
            ])),
            ..Preferences::default()
        }
    }

    fn names<T>(list: &[Spec<T>], name: impl Fn(&T) -> &str) -> Vec<String> {
        list.iter().map(|spec| name(spec).to_string()).collect()
    }

    #[test]
    fn a_file_adds_a_kind_with_its_servers_formatters_and_lexer_and_changes_a_builtin_one() {
        let overlay = build(Input {
            servers: preferences().servers,
            formatters: preferences().formatters,
            languages: preferences().languages.0,
        });
        let nix = &overlay.rows[&Kind::Custom("nix")];
        assert_eq!(nix.name, "Nix");
        assert_eq!(names(&nix.servers, |s| s.name), ["nil"]);
        assert_eq!(names(&nix.formatters, |f| f.name), ["nixfmt"]);
        let lexer = nix.lexer.unwrap();
        assert_eq!(lexer.comment, Some("# "));
        let lang = lexer.lang.unwrap();
        assert_eq!(lex::line(lang, Default::default(), "let x # y").0.len(), 2);
        let python = &overlay.rows[&Kind::Python];
        assert_eq!(names(&python.servers, |s| s.name), ["pyright", "ty"]);
        let pyright = python.servers[0].initialization_options().unwrap();
        assert_eq!(pyright["python"]["venv"], ".venv");
        assert!(overlay.extensions.contains(&("pyw".into(), Kind::Python)));
        assert!(!overlay.servers.contains_key("broken"), "a new server needs its command");
    }

    #[test]
    fn a_published_table_claims_its_files_and_a_publish_of_the_same_files_builds_nothing() {
        let preferences = preferences();
        let mut open = crate::document::Doc::new("/a/shell.nix", ropey::Rope::from("let"), None);
        assert_eq!(open.kind(), None);
        publish(&preferences);
        open.restyle();
        assert_eq!(
            open.kind(),
            Some(Kind::Custom("nix")),
            "an open file takes the kind that a file adds"
        );
        let first = Kind::Custom("nix").lang();
        assert_eq!(Kind::detect("/a/default.nix", ""), Some(Kind::Custom("nix")));
        assert_eq!(Kind::detect("/a/tool.pyw", ""), Some(Kind::Python));
        assert_eq!(Kind::Custom("nix").name(), "Nix");
        assert_eq!(Kind::Custom("nix").stem(), "nix");
        assert_eq!(Kind::Custom("nix").file_name("shell"), "shell.nix");
        assert_eq!(Kind::Custom("nix").rules().comment, Some("# "));
        assert_eq!(Kind::from_fence("NIX"), Some(Kind::Custom("nix")));
        assert!(Kind::text().contains(&Kind::Custom("nix")));
        let mut picked = preferences.clone();
        picked.languages.0.get_mut("python").unwrap().choices.server = Some("pyright".into());
        assert!(!publish(&picked), "a pick does not change the table");
        assert_eq!(Kind::Custom("nix").lang(), first);
        let pyright = server("pyright").unwrap();
        assert!(pyright.command.iter().eq(["pyright-langserver", "--stdio"]));
    }

    #[test]
    fn a_lexer_on_a_builtin_kind_takes_the_place_of_its_lexer() {
        let mut preferences = preferences();
        preferences
            .languages
            .0
            .insert("go".into(), json(r#"{"lexer": {"comment": "//", "keywords": ["func"]}}"#));
        publish(&preferences);
        assert!(matches!(Kind::Go.lang(), Some(Lang::Custom(_))));
        assert_eq!(Kind::Go.rules().comment, Some("// "));
        preferences.languages.0.remove("go");
        publish(&preferences);
        assert_eq!(Kind::Go.lang(), Some(Lang::Go));
    }

    #[test]
    fn an_unchanged_publish_keeps_the_table_and_a_changed_one_drops_the_old_rows() {
        let mut preferences = preferences();
        publish(&preferences);
        let nil = server("nil").unwrap();
        let same = |a: &Server, b: &Server| std::ptr::eq(&**a, &**b);
        assert!(same(&server("nil").unwrap(), &nil), "the same files keep the same rows");
        preferences.servers.insert("nil".into(), json(r#"{"command": ["nil", "--stdio"]}"#));
        publish(&preferences);
        assert!(!same(&server("nil").unwrap(), &nil));
        let Spec::Custom(old) = nil else { panic!("an added server is owned") };
        assert_eq!(Arc::strong_count(&old), 1, "the table before let its server go");
    }
}
