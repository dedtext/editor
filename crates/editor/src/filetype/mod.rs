//! The table of file types.

pub(crate) mod complete;
pub(crate) mod context;
pub(crate) mod credential;
pub(crate) mod markers;
pub(crate) mod overlay;
pub(crate) mod programs;
pub(crate) mod sniff;

mod detect;

pub(crate) use markers::Marker;
pub(crate) use sniff::{SHARED, shared_extension};

use std::ffi::OsStr;
use std::ops::{Deref, Range};
use std::path::Path;
use std::sync::Arc;

use lex::{Fences, Host, Lang, Template, lines::Rules};
use ui::Hue;
use ui::code::{CodeEditor, Styles};
use ui::tree::{Mark, Tag};

use crate::document::diagnostics::Diagnostic;
use crate::drivers::brew::{BUNDLE, brewfile, runnables};
use crate::drivers::compose::{BUILD, UP, compose, service_keys, stage_keys};
use crate::drivers::terraform::{ROOT_MARKERS, unit};
use crate::drivers::tex::{any_installed, equations, output_math};
use crate::drivers::{apparmor, c, ded, go, java, just, make, python, rust, script, task};
use crate::features::lsp::dialect::{Dialect, Plain};
use crate::features::runner::{Runnable, Scan, Target};
use crate::media::Equation;
use crate::media::images::ToSvg;
use crate::media::raster::{DECODED_HEIC, RASTER};
use crate::system::preferences::{
    self, DECORATIONS, KEYBOARD, LANGUAGES, PREFERENCES, SERVERS, THEMES, is_file, stem_in,
};
use crate::views::{Opener, Preview};
use crate::workspace::FilePath;
use crate::workspace::paths::{below, extension, name};
use crate::workspace::project::ProjectRoot;
pub use complete::Completer;
use credential::{Credential, dotenv, ssh_private_key};

/// Everything that the editor knows about one kind of file.
#[derive(Clone)]
pub struct FileType {
    /// The name that Change Language Mode and the status line show.
    pub name: &'static str,
    /// The tag that is set on the corner of the glyph of its files.
    pub tag: Option<Tag>,
    /// The tag of its files of one extension in place of `tag`.
    pub extension_tag: Option<(&'static str, Tag)>,
    /// The rule that names a new file of it.
    pub file: FileName,
    /// The extensions in lowercase that decide this kind alone.
    pub extensions: &'static [&'static str],
    /// The names in lowercase that a Markdown fence may call it by, such as `py3`, besides the row's stem and extensions.
    pub fences: &'static [&'static str],
    /// The whole names of its files, such as `Makefile`.
    pub filenames: &'static [&'static str],
    /// A test of a file's path and text that wins over any extension.
    pub path: Option<fn(&str, &str) -> bool>,
    /// A test of a file's path and text that applies only when nothing else matches.
    pub fallback: Option<fn(&str, &str) -> bool>,
    /// The programs of a shebang that run it without a version.
    pub shebangs: &'static [&'static str],
    /// The test of the first statement that marks a text as this kind where no name does.
    pub first: Option<First>,
    /// The lexer that colors its text.
    pub lang: Option<Lang>,
    /// Its rules for whole lines.
    pub rules: Rules,
    /// Whether its text is prose.
    pub prose: bool,
    /// The language servers that it knows with its default first.
    pub servers: &'static [&'static ServerSpec],
    /// The identifier of its language that the Language Server Protocol names.
    pub language_id: Option<&'static str>,
    /// The formatters that a save may run with the default first.
    pub formatters: &'static [&'static FormatterSpec],
    /// The view of its text besides its code, such as a CSV's table.
    pub preview: Option<&'static Preview>,
    /// How its text becomes SVG, for a text that describes a vector image.
    pub svg: Option<ToSvg>,
    /// Its opener, or `None` for text files.
    pub opener: Option<&'static Opener>,
    /// The host of a template unless a name in `hosts` gives another.
    pub host: Host,
    /// The extensions and fences of a template that put it over a host other than `host`, such as `helm` over YAML.
    pub hosts: &'static [(&'static str, Host)],
    /// The function that finds what the keys in the gutter of a file of it run.
    pub runnables: Option<fn(&Scan) -> Vec<Runnable>>,
    /// The action of the whole unit of a file at a path, apart from the gutter's keys.
    pub unit: Option<fn(&str) -> Option<Target>>,
    /// The hook that finds the folder of a file's project, for [`crate::workspace::project::root`].
    pub project: Option<ProjectRoot>,
    /// The folders below a project's root where it keeps its own programs.
    pub bins: &'static [&'static str],
    /// The files of a project that imply one of its servers or formatters by name.
    pub markers: &'static [(&'static str, Marker)],
    /// The context that its tools run in, such as a Python environment.
    pub context: Option<&'static context::Context>,
    /// The function that finds the spans of a file's lines that lead somewhere without a server.
    pub leads: Option<LeadFinder>,
    /// The function that finds the headings that a link such as `#name` goes to.
    pub headings: Option<HeadingFinder>,
    /// The function that finds the display equations of its text.
    pub math: Option<fn(&str) -> Vec<Equation>>,
    /// The function that reads the one formula of an output in it, such as a notebook's `text/latex`.
    pub output_math: Option<fn(&str) -> Option<String>>,
    /// The codec of its files of one extension.
    pub codec: Option<&'static Codec>,
    /// The function that rewrites the docs that its server sends as CommonMark, such as a docstring in reStructuredText.
    pub docs: Option<fn(&str) -> String>,
    /// The editor's own linter of its text, for faults that no language server of the kind reports.
    pub lint: Option<Linter>,
    /// The editor's own completions of its text.
    pub complete: Option<&'static Completer>,
    /// The reader of the fields of its files' structure for the hex view and a Structure tab.
    pub fields: Option<FieldReader>,
}

/// A function that reads the fields of the file at a path, or none where the file is not of its format.
///
/// The reader runs off the frame and reads only the bytes that the fields need.
pub type FieldReader = fn(&std::path::Path) -> Option<dissect::Field>;

/// A function that finds the faults of a file's lines.
///
/// A linter runs on the frame for a small text, so it reads only the lines and never the disk.
pub type Linter = fn(&str, &[&str]) -> Vec<Diagnostic>;

/// The reader, writer and server of a file whose bytes are not the text that is edited.
pub struct Codec {
    /// The extension in lowercase of the files that it reads.
    pub extension: &'static str,
    /// Reads the text of a file from its contents.
    pub decode: fn(&str) -> Result<String, String>,
    /// Writes the text as the file, over the contents that the file had and with the outputs of its cells.
    pub encode: fn(&str, &str, Option<&Outputs>) -> String,
    /// Gives the text that a language server is served.
    pub server_text: fn(&str) -> String,
}

/// The outputs of a file's cells as JSON.
pub struct Outputs {
    /// The JSON of each cell at its place among every cell.
    pub cells: Vec<Option<serde_json::Value>>,
    /// The file's own metadata of its outputs.
    pub metadata: Option<serde_json::Value>,
}

/// A function that finds the spans of a file's lines that lead somewhere.
///
/// It takes the lines, the folder of the workspace, and the file's path in that folder.
pub type LeadFinder = fn(&[&str], &Path, &str) -> Vec<(Range<usize>, Leads)>;

/// A function that lists the zero-based line of each heading by the name that a link gives it.
pub type HeadingFinder = fn(&str) -> Vec<(String, usize)>;

/// The place that a span of a file leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leads {
    /// A line of the same file.
    Line(usize),
    /// A file by its path from the folder of the workspace.
    File(FilePath),
    /// The target of a link, as [`crate::window::Effect::OpenLink`] takes it, or a web address.
    Link(String),
}

/// A builtin row of a table, or a row of a person's file.
#[derive(Debug)]
pub enum Spec<T: ?Sized + 'static> {
    Builtin(&'static T),
    Custom(Arc<T>),
}

impl<T: ?Sized> Clone for Spec<T> {
    fn clone(&self) -> Spec<T> {
        match self {
            Spec::Builtin(spec) => Spec::Builtin(spec),
            Spec::Custom(spec) => Spec::Custom(Arc::clone(spec)),
        }
    }
}

impl<T: ?Sized> Deref for Spec<T> {
    type Target = T;

    fn deref(&self) -> &T {
        match self {
            Spec::Builtin(spec) => spec,
            Spec::Custom(spec) => spec,
        }
    }
}

pub type Server = Spec<ServerSpec>;
pub type Formatter = Spec<FormatterSpec>;

/// The program and arguments of a command, builtin or from a person's file.
#[derive(Debug, Clone)]
pub enum Argv {
    Builtin(&'static [&'static str]),
    Custom(Arc<[String]>),
}

impl Argv {
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        let (builtin, custom): (&[&str], &[String]) = match self {
            Argv::Builtin(argv) => (argv, &[]),
            Argv::Custom(argv) => (&[], argv),
        };
        builtin.iter().copied().chain(custom.iter().map(String::as_str))
    }

    pub fn first(&self) -> Option<&str> {
        self.iter().next()
    }

    pub fn to_vec(&self) -> Vec<&str> {
        self.iter().collect()
    }
}

impl PartialEq for Argv {
    fn eq(&self, other: &Argv) -> bool {
        self.iter().eq(other.iter())
    }
}

/// A language server that several languages may share.
#[derive(Clone)]
pub struct ServerSpec {
    pub name: &'static str,
    /// The command that starts it.
    pub command: Argv,
    /// The command that installs its program, or the guide where no one command does.
    pub install: Install,
    /// The options of a person's file over those of the dialect.
    pub options: Option<Arc<serde_json::Value>>,
    /// The refinements of the server's messages and start.
    pub dialect: &'static dyn Dialect,
}

impl ServerSpec {
    /// Builds a server that `command` starts and `install` installs.
    pub const fn new(
        name: &'static str,
        command: &'static [&'static str],
        install: Install,
        dialect: &'static dyn Dialect,
    ) -> ServerSpec {
        ServerSpec { name, command: Argv::Builtin(command), install, options: None, dialect }
    }

    /// Merges the options of a person's file over the builtin ones.
    pub fn initialization_options(&self) -> Option<serde_json::Value> {
        let builtin = self.dialect.initialization();
        match (builtin, self.options.as_deref()) {
            (Some(mut builtin), Some(custom)) => {
                merge(&mut builtin, custom);
                Some(builtin)
            }
            (builtin, custom) => builtin.or_else(|| custom.cloned()),
        }
    }

    /// Looks up each section that the `params` of a `workspace/configuration` ask for.
    pub fn configured(&self, params: &serde_json::Value) -> serde_json::Value {
        let configuration = self.dialect.configuration().unwrap_or_default();
        let items = params["items"].as_array().into_iter().flatten();
        let answers = items.map(|item| match item["section"].as_str() {
            Some(section) => configuration[section].clone(),
            None => serde_json::Value::Null,
        });
        answers.collect()
    }

    /// Whether a running server of `other` can go on as this one.
    pub fn same(&self, other: &ServerSpec) -> bool {
        (self.name, &self.command, self.install, &self.options)
            == (other.name, &other.command, other.install, &other.options)
    }
}

/// Merges objects key by key, and replaces any other value.
fn merge(into: &mut serde_json::Value, custom: &serde_json::Value) {
    match (into, custom) {
        (serde_json::Value::Object(into), serde_json::Value::Object(custom)) => {
            for (key, value) in custom {
                merge(into.entry(key.clone()).or_insert(serde_json::Value::Null), value);
            }
        }
        (into, custom) => *into = custom.clone(),
    }
}

/// The installation of a language server's program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// A command of words split at spaces.
    Command(&'static str),
    /// The address of a guide to follow by hand.
    Guide(&'static str),
}

impl Install {
    /// The command or the address.
    pub fn text(self) -> &'static str {
        match self {
            Install::Command(text) | Install::Guide(text) => text,
        }
    }
}

/// A test of the first statement of a text that its name leaves open.
#[derive(Clone, Copy)]
pub enum First {
    /// One of these starts, in their case.
    Starts(&'static [&'static str]),
    /// One of these starts in lowercase.
    Lower(&'static [&'static str]),
    Test(fn(&str) -> bool),
    /// A guess of a kind by the line.
    Sniff(fn(&str) -> Option<Kind>),
}

impl First {
    /// The kind that the statement `line` gives a text by this test of the row of `kind`.
    fn claims(self, line: &str, kind: Kind) -> Option<Kind> {
        let starts = |prefixes: &[&str], case: fn(&str, &str) -> bool| {
            prefixes
                .iter()
                .any(|prefix| line.get(..prefix.len()).is_some_and(|start| case(start, prefix)))
        };
        match self {
            First::Starts(prefixes) => starts(prefixes, |a, b| a == b).then_some(kind),
            First::Lower(prefixes) => starts(prefixes, str::eq_ignore_ascii_case).then_some(kind),
            First::Test(test) => test(line).then_some(kind),
            First::Sniff(sniff) => sniff(line),
        }
    }
}

/// The rule that names a new file of a kind.
#[derive(Clone, Copy)]
pub enum FileName {
    /// A stem and the first of the kind's extensions.
    First,
    /// A stem and this extension.
    Extension(&'static str),
    /// This whole name without a stem.
    Whole(&'static str),
}

// Each builder sets one field, so that a row of `filetypes!` names only what differs from plain text.
#[rustfmt::skip]
impl FileType {
    pub const fn new(name: &'static str) -> FileType {
        FileType {
            name,
            tag: None,
            extension_tag: None,
            file: FileName::First,
            extensions: &[],
            fences: &[],
            filenames: &[],
            path: None,
            fallback: None,
            shebangs: &[],
            first: None,
            lang: None,
            rules: Rules::DEFAULT,
            prose: false,
            servers: &[],
            language_id: None,
            formatters: &[],
            preview: None,
            svg: None,
            opener: None,
            host: Host::Text,
            hosts: &[],
            runnables: None,
            unit: None,
            project: None,
            bins: &[],
            markers: &[],
            context: None,
            leads: None,
            headings: None,
            math: None,
            output_math: None,
            codec: None,
            docs: None,
            lint: None,
            complete: None,
            fields: None,
        }
    }

    const fn tag(self, mark: Mark, hue: Hue) -> FileType { FileType { tag: Some(Tag { mark, hue }), ..self } }
    const fn text(self, mark: &'static str, hue: Hue) -> FileType { self.tag(Mark::Text(mark), hue) }
    const fn glyph(self, glyph: &'static str, hue: Hue) -> FileType { self.tag(Mark::Glyph(glyph), hue) }
    const fn extension_tag(self, extension: &'static str, mark: Mark, hue: Hue) -> FileType { FileType { extension_tag: Some((extension, Tag { mark, hue })), ..self } }
    const fn symbol(self, symbol: &'static str, hue: Hue) -> FileType { self.tag(Mark::Symbol(symbol), hue) }
    const fn ext(self, extensions: &'static [&'static str]) -> FileType { FileType { extensions, ..self } }
    const fn fences(self, fences: &'static [&'static str]) -> FileType { FileType { fences, ..self } }
    const fn file_ext(self, extension: &'static str) -> FileType { FileType { file: FileName::Extension(extension), ..self } }
    const fn file(self, name: &'static str) -> FileType { FileType { file: FileName::Whole(name), ..self } }
    const fn filenames(self, filenames: &'static [&'static str]) -> FileType { FileType { filenames, ..self } }
    const fn path(self, path: fn(&str, &str) -> bool) -> FileType { FileType { path: Some(path), ..self } }
    const fn fallback(self, test: fn(&str, &str) -> bool) -> FileType { FileType { fallback: Some(test), ..self } }
    const fn shebang(self, shebangs: &'static [&'static str]) -> FileType { FileType { shebangs, ..self } }
    const fn starts(self, starts: &'static [&'static str]) -> FileType { FileType { first: Some(First::Starts(starts)), ..self } }
    const fn lower(self, starts: &'static [&'static str]) -> FileType { FileType { first: Some(First::Lower(starts)), ..self } }
    const fn first(self, test: fn(&str) -> bool) -> FileType { FileType { first: Some(First::Test(test)), ..self } }
    const fn sniff(self, sniff: fn(&str) -> Option<Kind>) -> FileType { FileType { first: Some(First::Sniff(sniff)), ..self } }
    const fn over(self, host: Host) -> FileType { FileType { host, ..self } }
    const fn hosts(self, hosts: &'static [(&'static str, Host)]) -> FileType { FileType { hosts, ..self } }
    const fn lex(self, lang: Lang) -> FileType { FileType { lang: Some(lang), ..self } }
    const fn rules(self, rules: Rules) -> FileType { FileType { rules, ..self } }
    const fn prose(self) -> FileType { FileType { prose: true, ..self } }
    const fn servers(self, servers: &'static [&'static ServerSpec], id: &'static str) -> FileType {
        FileType { servers, language_id: Some(id), ..self }
    }
    const fn fmt(self, formatters: &'static [&'static FormatterSpec]) -> FileType { FileType { formatters, ..self } }
    const fn preview(self, preview: &'static Preview) -> FileType { FileType { preview: Some(preview), ..self } }
    const fn web_preview(self) -> FileType { FileType { preview: crate::views::HTML, ..self } }
    const fn svg(self, svg: ToSvg) -> FileType { FileType { svg: Some(svg), ..self } }
    const fn opener(self, opener: &'static Opener) -> FileType { FileType { opener: Some(opener), ..self } }
    const fn runnables(self, scan: fn(&Scan) -> Vec<Runnable>) -> FileType { FileType { runnables: Some(scan), ..self } }
    const fn unit(self, unit: fn(&str) -> Option<Target>) -> FileType { FileType { unit: Some(unit), ..self } }
    const fn project(self, project: ProjectRoot) -> FileType { FileType { project: Some(project), ..self } }
    const fn bins(self, bins: &'static [&'static str]) -> FileType { FileType { bins, ..self } }
    const fn context(self, context: &'static context::Context) -> FileType { FileType { context: Some(context), ..self } }
    const fn markers(self, markers: &'static [(&'static str, Marker)]) -> FileType { FileType { markers, ..self } }
    const fn leads(self, leads: LeadFinder) -> FileType { FileType { leads: Some(leads), ..self } }
    const fn headings(self, find: HeadingFinder) -> FileType { FileType { headings: Some(find), ..self } }
    const fn math(self, find: fn(&str) -> Vec<Equation>, output: fn(&str) -> Option<String>) -> FileType {
        FileType { math: Some(find), output_math: Some(output), ..self }
    }
    const fn codec(self, codec: &'static Codec) -> FileType { FileType { codec: Some(codec), ..self } }
    const fn docs(self, docs: fn(&str) -> String) -> FileType { FileType { docs: Some(docs), ..self } }
    const fn lint(self, lint: Linter) -> FileType { FileType { lint: Some(lint), ..self } }
    const fn complete(self, complete: &'static Completer) -> FileType { FileType { complete: Some(complete), ..self } }
    const fn fields(self, fields: FieldReader) -> FileType { FileType { fields: Some(fields), ..self } }
    /// Builds a row of JavaScript or TypeScript.
    const fn script(name: &'static str, id: &'static str) -> FileType {
        FileType::new(name)
            .lex(Lang::JavaScript)
            .rules(Rules { width: 2, ..C_STYLE })
            .servers(script::SERVERS, id)
            .fmt(script::FORMATTERS)
            .project(script::project)
            .bins(&["node_modules/.bin"])
            .markers(script::MARKERS)
    }
    /// Builds a row for a file of the editor's settings.
    const fn settings(name: &'static str, is_one: fn(&str, &str) -> bool) -> FileType {
        FileType::new(name)
            .text(BRACES, Hue::Purple)
            .file_ext("json")
            .lex(Lang::Json)
            .rules(Rules { width: 2, ..Rules::commented("// ", Some('{')) })
            .path(is_one)
    }
}

/// Names a file with the stem `stem` of a template in `template` over `host`.
///
/// The host's extension comes before the template's where the template's extension by itself would give another host,
/// as in `page.yaml.j2`.
fn template_name(template: Template, host: Host, stem: &str) -> String {
    let extensions = Kind::Template(template, host).filetype().extensions;
    let over_host = extensions.iter().find(|extension| template_host(template, extension) == host);
    let extension = over_host.unwrap_or(&extensions[0]);
    let bare = format!("{stem}.{extension}");
    match Kind::from_host(host) {
        Some(kind) if Kind::detect(&bare, "") != Some(Kind::Template(template, host)) => {
            format!("{}.{extension}", kind.file_name(stem))
        }
        _ => bare,
    }
}

/// Picks the host of a template in `template` whose extension or fence is `name`.
fn template_host(template: Template, name: &str) -> Host {
    let language = Kind::Template(template, Host::Text).filetype();
    let host_row =
        language.hosts.iter().find(|(host_name, _)| host_name.eq_ignore_ascii_case(name));
    host_row.map_or(language.host, |&(_, host)| host)
}

/// The table of file types.
///
/// The templates come first, each as `Template::Name = ...`. The table writes the enum [`Kind`], the list of its kinds
/// and [`Kind::filetype`], which reads a kind's row.
macro_rules! filetypes {
    (
        $(Template::$template:ident = $template_type:expr,)*
        $($(#[$doc:meta])* Kind::$kind:ident = $filetype:expr),* $(,)?
    ) => {
        /// The kind of a file.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Kind {
            $($(#[$doc])* $kind,)*
            /// A template that colors its tags over the text of its host.
            Template(Template, Host),
            /// A kind that a file of `languages/` adds.
            Custom(&'static str),
        }

        impl Kind {
            /// Every kind but the templates, in the order of the table.
            pub const ALL: &[Kind] = &[$(Kind::$kind),*];
            /// Every template, in the order of the table.
            pub const TEMPLATES: &[Template] = &[$(Template::$template),*];

            /// Selects the builtin row without a person's changes.
            pub const fn filetype(self) -> &'static FileType {
                match self {
                    $(Kind::$kind => const { &$filetype },)*
                    $(Kind::Template(Template::$template, _) => const { &$template_type },)*
                    Kind::Template(..) | Kind::Custom(_) => const { &FileType::new("Plain Text") },
                }
            }
        }

        /// The kinds of the extensions that decide a kind alone.
        ///
        /// [`Kind::detect`] reads a file's name and folder first, and then the extensions that are not here:
        ///
        /// - those that several languages share, as [`crate::filetype::SHARED`] lists them;
        /// - `.scm` in a `queries` folder, which is a tree-sitter query rather than Scheme;
        /// - any extension that ends in `ignore`, such as `.gitignore`.
        pub(crate) const EXTENSIONS: &[(Kind, &[&str])] = &[$((Kind::$kind, Kind::$kind.filetype().extensions)),*];
    };
}

/// The number of kinds in Change Language Mode.
const TEXT_COUNT: usize = {
    let mut count = Kind::TEMPLATES.len();
    let mut i = 0;
    while i < Kind::ALL.len() {
        count += Kind::ALL[i].filetype().opener.is_none() as usize;
        i += 1;
    }
    count
};

impl Kind {
    /// Picks the host of a template whose text is of this kind, or plain text where `lex` does not color the kind.
    fn host(self) -> Host {
        match self {
            Kind::Template(_, host) => host,
            _ => self.filetype().lang.map_or(Host::Text, Host::from),
        }
    }

    /// Names the kind that a template over `host` writes.
    fn from_host(host: Host) -> Option<Kind> {
        let kind = match host {
            Host::Html => Kind::Html,
            Host::Yaml => Kind::Yaml,
            Host::Json => Kind::Json,
            Host::Toml => Kind::Toml,
            Host::Ini => Kind::Ini,
            Host::Shell => Kind::Shell,
            Host::Css => Kind::Css,
            Host::JavaScript => Kind::JavaScript,
            Host::Python => Kind::Python,
            Host::Ruby => Kind::Ruby,
            Host::Sql => Kind::Sql,
            Host::Nginx => Kind::Nginx,
            Host::Hcl => Kind::Hcl,
            _ => return None,
        };
        Some(kind)
    }

    /// The tag on the corner of the glyph of this kind.
    ///
    /// A template without a tag of its own writes `{}` in the hue of its host, or in plain text's grey.
    pub fn tag(self) -> Option<Tag> {
        match (self, self.filetype().tag) {
            (Kind::Template(_, host), None) => {
                let hue =
                    Kind::from_host(host).and_then(Kind::tag).map_or(Hue::Text, |tag| tag.hue);
                Some(Tag { mark: Mark::Text("{}"), hue })
            }
            (_, tag) => tag,
        }
    }

    /// The name that Change Language Mode and the status line show.
    pub fn name(self) -> &'static str {
        overlay::row(self, |row| row.name).unwrap_or(self.filetype().name)
    }

    /// Names this kind's file in `languages/`.
    pub fn stem(self) -> String {
        match self {
            Kind::Custom(stem) => stem.to_string(),
            _ => crate::system::preferences::stem(self.filetype().name),
        }
    }

    /// Names a file of this kind with the stem `stem`, which a Makefile, a Dockerfile or a CMake file does not use.
    pub fn file_name(self, stem: &str) -> String {
        match (self, self.filetype()) {
            (Kind::Template(template, host), _) => template_name(template, host, stem),
            (_, FileType { file: FileName::Whole(name), .. }) => name.to_string(),
            (_, FileType { file: FileName::Extension(extension), .. }) => {
                format!("{stem}.{extension}")
            }
            (_, _) => format!("{stem}.{}", self.extension()),
        }
    }

    /// Picks the first extension of its files, `txt` where it has none.
    fn extension(self) -> String {
        match self {
            Kind::Custom(_) => overlay::extension(self).unwrap_or_else(|| "txt".into()),
            _ => self.filetype().extensions.first().unwrap_or(&"txt").to_string(),
        }
    }

    /// The kind that a Markdown fence names by `tag`.
    ///
    /// A row's stem and names for fences come before every extension. A template's names put it over the host that
    /// its row gives the name, so `j2` is over plain text and `jinja` over HTML.
    pub(crate) fn from_fence(tag: &str) -> Option<Kind> {
        let is_tag = |name: &&str| name.eq_ignore_ascii_case(tag);
        let calls = |kind: Kind| {
            let language = kind.filetype();
            is_tag(&preferences::stem(language.name).as_str()) || language.fences.iter().any(is_tag)
        };
        let rows = || Kind::ALL.iter().copied();
        let over = |template: Template| {
            let language = Kind::Template(template, Host::Text).filetype();
            let names =
                language.extensions.iter().chain(language.hosts.iter().map(|(name, _)| name));
            let called = calls(Kind::Template(template, Host::Text)) || names.clone().any(is_tag);
            called.then(|| Kind::Template(template, template_host(template, tag)))
        };
        overlay::fence(tag)
            .or_else(|| rows().find(|&kind| calls(kind)))
            .or_else(|| rows().find(|kind| kind.filetype().extensions.iter().any(is_tag)))
            .or_else(|| Kind::TEMPLATES.iter().copied().find_map(over))
    }

    /// Rewrites the docs `text` that a server of this kind sends as CommonMark.
    pub fn docs(self, text: &str) -> String {
        self.filetype().docs.map_or_else(|| text.to_string(), |docs| docs(text))
    }

    /// How a text that `lang` colors becomes SVG.
    pub fn svg_for(lang: Lang) -> Option<ToSvg> {
        Kind::ALL.iter().find(|kind| kind.filetype().lang == Some(lang))?.filetype().svg
    }

    /// The lexer that colors its text.
    pub fn lang(self) -> Option<Lang> {
        match self {
            Kind::Template(template, host) => Some(Lang::Template(template, host)),
            _ => self.own_lexer().map_or(self.filetype().lang, |lexer| lexer.lang),
        }
    }

    /// Its rules for whole lines.
    ///
    /// The indent is the one that the language's own formatter or style guide uses, such as gofmt's tabs. The file's
    /// own indent and `.editorconfig` override this one through [`Doc::rules`]. A template has the rules of its host,
    /// and a template over plain text indents by two spaces.
    pub fn rules(self) -> Rules {
        match self {
            Kind::Template(_, host) => {
                Kind::from_host(host).map_or(Rules { width: 2, ..Rules::DEFAULT }, Kind::rules)
            }
            _ => {
                let rules = self.filetype().rules;
                let comment = self.own_lexer().map_or(rules.comment, |lexer| lexer.comment);
                Rules { comment, ..rules }
            }
        }
    }

    /// Where its text is CSS.
    fn styles(self) -> Styles {
        match self.host() {
            Host::Html => Styles::Embedded,
            Host::Css => Styles::Sheet,
            _ => Styles::None,
        }
    }

    /// Whether the first line of its text names the columns.
    pub fn header(self) -> bool {
        matches!(self.filetype().lang, Some(Lang::Csv | Lang::Tsv))
    }

    /// The words that a program in it prints for its constants.
    pub fn constants(self) -> &'static [&'static str] {
        self.filetype().lang.map_or(&[], Lang::constants)
    }

    /// Sets up a code editor for this kind.
    pub fn code_editor(self) -> CodeEditor {
        self.over(CodeEditor::default())
    }

    /// `editor` with the lexer, rules, style sheets and header of this kind, such as a notebook cell's.
    pub fn over(self, editor: CodeEditor) -> CodeEditor {
        let (lang, rules, styles) = (self.lang(), self.rules(), self.styles());
        CodeEditor { lang, rules, styles, header: self.header(), ..editor }
    }

    /// Finds the lexer that a language file defines.
    fn own_lexer(self) -> Option<overlay::RowLexer> {
        overlay::row(self, |row| row.lexer).flatten()
    }

    /// The language servers that it knows with its default first.
    pub fn servers(self) -> Vec<Server> {
        let custom = overlay::row(self, |row| row.servers.clone());
        custom
            .unwrap_or_else(|| self.filetype().servers.iter().map(|&s| Spec::Builtin(s)).collect())
    }

    /// Names its default language server and the command that starts the server.
    #[cfg(test)]
    pub fn command(self) -> Option<(&'static str, &'static [&'static str])> {
        let server = self.filetype().servers.first()?;
        let Argv::Builtin(command) = server.command else { panic!("a builtin command") };
        Some((server.name, command))
    }

    /// Looks up the Language Server Protocol's identifier for this kind at `path`.
    ///
    /// The server reads it before the extension of an open file, so a `.jsx` file at `path` is named `javascriptreact`,
    /// though its kind is JavaScript, and a `.tfvars` file `terraform-vars`.
    pub fn language_id(self, path: &str) -> Option<&'static str> {
        let id = overlay::row(self, |row| row.language_id).flatten();
        let id = id.or(self.filetype().language_id)?;
        let jsx = extension(path).is_some_and(|extension| extension == "jsx");
        let id = match self {
            Kind::JavaScript if jsx => "javascriptreact",
            Kind::Terraform if path.ends_with(".tfvars") => "terraform-vars",
            _ => id,
        };
        Some(id)
    }

    /// Builds the arguments and environment that a process of this kind gets from `context`.
    pub fn launch(self, context: Option<&Path>) -> context::Launch {
        let launch = context.zip(self.filetype().context.and_then(|c| c.launch));
        launch.map(|(context, launch)| launch(context)).unwrap_or_default()
    }

    /// Lists the folders that are searched for a program before the `PATH`.
    ///
    /// They are the context's own folder of programs, and then the row's `bins` below `root`.
    pub fn bins(self, (root, context): (&Path, Option<&Path>)) -> Vec<std::path::PathBuf> {
        let row = self.filetype();
        let context_bin = context.zip(row.context.and_then(|context| context.bin));
        let context_bin = context_bin.map(|(context, bin)| context.join(bin));
        context_bin.into_iter().chain(row.bins.iter().map(|bin| root.join(bin))).collect()
    }

    /// Finds the file that runs `program`.
    fn file_of(
        self,
        root: &Path,
        program: &str,
        path: Option<&OsStr>,
    ) -> Option<std::path::PathBuf> {
        let bins = self.bins((root, None));
        let file = |name| crate::system::program(name, &bins, path);
        file(program).or_else(|| python::UVX.contains(&program).then(|| file("uvx")).flatten())
    }

    /// Lists the formatters that a save of this kind may run, Automatic first.
    pub fn formatters(self) -> Vec<Formatter> {
        let custom = overlay::row(self, |row| row.formatters.clone());
        custom.unwrap_or_else(|| {
            self.filetype().formatters.iter().map(|&f| Spec::Builtin(f)).collect()
        })
    }

    /// Picks the formatter that Automatic runs where the server does not format.
    ///
    /// It is the first command listed before the language server's own formatting. A command listed after the server
    /// runs only where the project declares that command or a person picks it, as prettier does for JavaScript.
    pub fn fallback_formatter(self) -> Option<Formatter> {
        let before = |f: &Formatter| !matches!(f.formatting, Formatting::Server);
        let command = |f: &Formatter| matches!(f.formatting, Formatting::Command(_));
        self.formatters().into_iter().take_while(before).find(command)
    }

    /// Whether a language server or a formatter is known for this kind.
    pub fn has_tools(self) -> bool {
        self.formats() || !self.servers().is_empty()
    }

    /// Whether a save of this kind formats the file at all.
    pub fn formats(self) -> bool {
        let custom = overlay::row(self, |row| !row.formatters.is_empty());
        custom.unwrap_or(!self.filetype().formatters.is_empty())
    }

    /// Resolves the command by which `formatter` formats the file at `path`.
    pub fn format_command(
        self,
        formatter: &FormatterSpec,
        place: (&Path, Option<&Path>),
        path: &str,
    ) -> Option<Vec<String>> {
        let Formatting::Command(command) = &formatter.formatting else { return None };
        let file = match Kind::codec(path) {
            Some(codec) => {
                let stem = &path[..path.len() - codec.extension.len() - 1];
                format!("{stem}.{}", self.extension())
            }
            None => path.to_string(),
        };
        let command: Vec<String> = command.iter().map(|word| word.replace(FILE, &file)).collect();
        let command: Vec<&str> = command.iter().map(String::as_str).collect();
        Some(self.resolve(place, &command, crate::system::search_path::path().as_deref()))
    }

    /// Locates the program `name` from the [`Kind::bins`] of `place` or else the `PATH`, and else falls back to `name`.
    pub fn program(self, place: (&Path, Option<&Path>), name: &str) -> String {
        self.resolve(place, &[name], crate::system::search_path::path().as_deref()).remove(0)
    }

    /// Resolves the program of `command` from the folders of programs.
    ///
    /// The programs of an installed context come after the `PATH`, except for Python.
    /// A program in neither runs by `uvx` where `uvx` fetches it, and else is left for the OS to report as missing.
    pub fn resolve(
        self,
        place: (&Path, Option<&Path>),
        command: &[&str],
        path: Option<&OsStr>,
    ) -> Vec<String> {
        let (&program, args) = command.split_first().unwrap_or((&"", &[]));
        let context = self.filetype().context.zip(place.1);
        let installed = context.is_some_and(|(kind, context)| (kind.installed)(context));
        let find = |place, path| crate::system::program(program, &self.bins(place), path);
        let found = match installed && program != crate::system::PYTHON {
            true => find((place.0, None), path).or_else(|| find(place, None)),
            false => find(place, path),
        };
        let uvx = (python::UVX.contains(&program) && found.is_none()).then(|| "uvx".to_string());
        let program =
            found.map_or(program.to_string(), |file| crate::workspace::paths::native(&file));
        uvx.into_iter().chain([program]).chain(args.iter().map(|arg| arg.to_string())).collect()
    }

    /// Picks the tag of the file at `path` of the kind `kind`.
    ///
    /// A `.lock` file without a kind is a process's lock unless [`PLAIN_LOCKFILES`] lists it.
    pub fn tag_for(path: &str, kind: Option<Kind>) -> Option<Tag> {
        let name = name(path);
        let extension = name.rsplit_once('.').map(|(_, extension)| extension);

        let extension_tag = kind.and_then(|kind| kind.filetype().extension_tag);
        if let Some((_, tag)) = extension_tag.filter(|(tagged, _)| extension == Some(*tagged)) {
            return Some(tag);
        }
        // A credential is told by its name before its kind.
        if let Some(credential) = Credential::from_path(path) {
            return Some(credential.tag());
        }
        if let Some(kind) = kind {
            return kind.tag();
        }
        if extension == Some("lock") && !PLAIN_LOCKFILES.contains(&name) {
            return Some(Tag { mark: Mark::Glyph(ui::icon::LOCK_SIMPLE), hue: Hue::Text });
        }
        extension
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
            .then_some(Tag { mark: Mark::Text("txt"), hue: Hue::Text })
    }

    /// Picks the codec of the file at `path`.
    pub fn codec(path: &str) -> Option<&'static Codec> {
        let extension = extension(path)?;
        Kind::ALL.iter().filter_map(|kind| kind.filetype().codec).find(|c| c.extension == extension)
    }

    /// Lists the kinds in Change Language Mode.
    pub fn text() -> Vec<Kind> {
        let mut kinds = Kind::TEXT.to_vec();
        kinds.extend(overlay::added());
        kinds.sort_by_cached_key(|kind| kind.name().to_ascii_lowercase());
        kinds
    }

    /// The builtin text kinds in Change Language Mode.
    pub const TEXT: [Kind; TEXT_COUNT] = {
        let mut kinds = [Kind::Python; TEXT_COUNT];
        let (mut i, mut count) = (0, 0);
        while i < Kind::ALL.len() + Kind::TEMPLATES.len() {
            let kind = match i.checked_sub(Kind::ALL.len()) {
                // A template is offered over the host of its row.
                Some(at) => {
                    let template = Kind::TEMPLATES[at];
                    Kind::Template(template, Kind::Template(template, Host::Html).filetype().host)
                }
                None => Kind::ALL[i],
            };
            i += 1;
            if kind.filetype().opener.is_some() {
                continue;
            }
            // Each kind is inserted into the sorted kinds before it, after the last one whose name is not later.
            let mut at = count;
            while at > 0 && before(kind.filetype().name, kinds[at - 1].filetype().name) {
                kinds[at] = kinds[at - 1];
                at -= 1;
            }
            kinds[at] = kind;
            count += 1;
        }
        kinds
    };
}

/// Whether the name `a` sorts before `b` in either case.
const fn before(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && i < b.len() {
        let (x, y) = (a[i].to_ascii_lowercase(), b[i].to_ascii_lowercase());
        if x != y {
            return x < y;
        }
        i += 1;
    }
    a.len() < b.len()
}

/// The lockfiles of package managers that keep a format of their own.
const PLAIN_LOCKFILES: &[&str] = &["Gemfile.lock", "yarn.lock", "mix.lock"];

const BRACES: &str = "{}";

/// The rules of a language whose line comments start with `#`.
const HASH_COMMENTS: Rules = Rules::commented("# ", None);

/// The rules of a language of C's style.
const C_STYLE: Rules = Rules::commented("// ", Some('{'));

/// Returns rules for assembly.
const fn assembly(comment: &'static str) -> Rules {
    Rules { comment: Some(comment), soft_tabs: false, block: None, width: 8, tabs: true }
}

use Install::{Command, Guide};

const ZLS_SERVERS: &[&ServerSpec] = &[&ZLS];
const CLOJURE_LSP_SERVERS: &[&ServerSpec] = &[&CLOJURE_LSP];
const DAFNY_SERVERS: &[&ServerSpec] = &[&DAFNY];
const RUBY_LSP_SERVERS: &[&ServerSpec] = &[&RUBY_LSP];
const LUA_SERVERS: &[&ServerSpec] = &[&LUA_LANGUAGE_SERVER];

static ZLS: ServerSpec =
    ServerSpec::new("zls", &["zls"], Guide("https://zigtools.org/zls/install/"), &Plain);
static CLOJURE_LSP: ServerSpec = ServerSpec::new(
    "clojure-lsp",
    &["clojure-lsp"],
    Guide("https://clojure-lsp.io/installation/"),
    &Plain,
);
static RUBY_LSP: ServerSpec =
    ServerSpec::new("ruby-lsp", &["ruby-lsp"], Command("gem install ruby-lsp"), &Plain);
static LUA_LANGUAGE_SERVER: ServerSpec = ServerSpec::new(
    "lua-language-server",
    &["lua-language-server"],
    Guide("https://luals.github.io/#install"),
    &Plain,
);
static DAFNY: ServerSpec = ServerSpec::new(
    "dafny",
    &["dafny", "server"],
    Command("dotnet tool install --global Dafny"),
    &Plain,
);

/// A way to format a file on save.
#[derive(Debug, Clone)]
pub struct FormatterSpec {
    /// The name that the card and the picker give it, such as `ruff format`.
    pub name: &'static str,
    pub formatting: Formatting,
}

/// The work that a [`FormatterSpec`] does when a file is saved.
#[derive(Debug, Clone)]
pub enum Formatting {
    /// The language server where it formats, and else the first of the kind's commands.
    Automatic,
    /// Only the language server.
    Server,
    /// A command from stdin to stdout.
    Command(Argv),
    /// A formatter that leaves the file as it is.
    Off,
}

/// The path of the file in a formatter's command.
pub const FILE: &str = "${file}";

impl PartialEq for FormatterSpec {
    /// Two formatters are the same when they share a name.
    fn eq(&self, other: &FormatterSpec) -> bool {
        self.name == other.name
    }
}

/// The first formatter choice of every kind.
pub static AUTOMATIC: FormatterSpec =
    FormatterSpec { name: "Automatic", formatting: Formatting::Automatic };

/// The first choice of a kind that formats only where its project declares a formatter, such as SwiftFormat.
pub static NONE: FormatterSpec = FormatterSpec { name: "None", formatting: Formatting::Off };

/// The formatting of the file's language server.
pub static LANGUAGE_SERVER: FormatterSpec =
    FormatterSpec { name: "Language server", formatting: Formatting::Server };

impl FormatterSpec {
    /// Builds a formatter that runs `command` from stdin to stdout.
    pub const fn command(name: &'static str, command: &'static [&'static str]) -> FormatterSpec {
        FormatterSpec { name, formatting: Formatting::Command(Argv::Builtin(command)) }
    }
}

static ZIG_FMT: FormatterSpec = FormatterSpec::command("zig fmt", &["zig", "fmt", "--stdin"]);

/// The formatters of Zig, Automatic first.
const ZIG_FORMATTERS: &[&FormatterSpec] = &[&AUTOMATIC, &ZIG_FMT, &LANGUAGE_SERVER];

static STYLUA: FormatterSpec =
    FormatterSpec::command("stylua", &["stylua", "--stdin-filepath", FILE, "-"]);

/// The formatters of Lua, Automatic first.
const LUA_FORMATTERS: &[&FormatterSpec] = &[&AUTOMATIC, &STYLUA, &LANGUAGE_SERVER];

use Hue::{Blue, Green, Orange, Purple, Ruby as Red, Rust as Rusty, Teal, Yellow};

use ui::icon::{
    CIRCLE_HALF_TILT as SHADER, COFFEE, CUBE, FEATHER, FISH_SIMPLE, IMAGE, PLAY, TEXT_AA, WRENCH,
};

// Detection tries the rows in the order of the table, so a row comes before any row whose test it must win over, as
// nginx's comes before INI's and Java's before Go's.
//
// A section comes before another where one of its rows must win, as the shaders come before C for Metal's
// `#include` and the proof languages come before Python for Lean's `import`.
//
// The mark of a config format says its shape and the hue says the format:
//
// - `{}` marks a format of brace blocks, such as JSON, HCL or nginx's;
// - a wrench marks a flat format of keys and values, such as TOML or INI;
// - `yml` marks YAML.
//
// The languages of one family share a hue, as the shading languages do and the assemblers do. A text mark is never an
// extension of another kind.
filetypes!(
    //
    // === Templates ===
    // A template's tag is typically `{}` or `<>`, matching the hue of the language that uses it most.
    //
    Template::Handlebars =
        FileType::new("Handlebars").over(Host::Html).ext(&["hbs", "handlebars", "mustache"]),
    Template::Jinja = FileType::new("Jinja")
        .over(Host::Html)
        .ext(&["jinja", "jinja2", "j2"])
        .hosts(&[("j2", Host::Text)])
        .fences(&["django", "htmldjango"]),
    Template::Twig = FileType::new("Twig").over(Host::Html).ext(&["twig"]),
    Template::Nunjucks = FileType::new("Nunjucks").over(Host::Html).ext(&["njk"]),
    Template::Liquid = FileType::new("Liquid").over(Host::Html).ext(&["liquid"]),
    Template::Go = FileType::new("Go Template")
        .ext(&["tmpl", "gotmpl", "tpl", "gohtml"])
        .over(Host::Text)
        .fences(&["gotemplate", "go-text-template"])
        .hosts(&[("gohtml", Host::Html), ("go-html-template", Host::Html), ("helm", Host::Yaml)]),
    Template::Erb = FileType::new("ERB")
        .over(Host::Html)
        .text("<>", Red)
        .ext(&["erb", "rhtml"])
        .fences(&["html+erb"]),
    Template::Ejs = FileType::new("EJS").over(Host::Html).text("<>", Yellow).ext(&["ejs"]),
    //
    // === Config files ===
    //
    Kind::Caddyfile = FileType::new("Caddyfile")
        .text(BRACES, Teal)
        .file("Caddyfile")
        .lex(Lang::Caddy)
        .fences(&["caddy"])
        .rules(Rules::commented("# ", Some('{')))
        .path(|path, _| detect::caddyfile(path)),
    Kind::Nginx = FileType::new("nginx")
        .text(BRACES, Green)
        .file("nginx.conf")
        .lex(Lang::Nginx)
        .rules(Rules::commented("# ", Some('{')))
        .path(detect::nginx),
    Kind::AppArmor = FileType::new("AppArmor")
        .text(BRACES, Red)
        .ext(&["apparmor"])
        .lex(Lang::AppArmor)
        .rules(Rules::commented("# ", Some('{')))
        .path(|path, _| apparmor::policy(path))
        .first(apparmor::opens)
        .fallback(apparmor::fallback),
    Kind::Toml = FileType::new("TOML")
        .glyph(WRENCH, Orange)
        .ext(&["toml"])
        .lex(Lang::Toml)
        .rules(HASH_COMMENTS)
        .filenames(&["Cargo.lock", "uv.lock", "poetry.lock", "pdm.lock"])
        .complete(&crate::drivers::toml::COMPLETER),
    Kind::Ignore = FileType::new("Ignore")
        .file(".gitignore")
        .lex(Lang::Ignore)
        .fences(&["gitignore", "git-ignore"])
        .rules(HASH_COMMENTS)
        .filenames(&["CACHEDIR.TAG"])
        .path(|path, _| extension(path).is_some_and(|extension| extension.ends_with("ignore"))),
    Kind::GitAttributes = FileType::new("Git Attributes")
        .file(".gitattributes")
        .lex(Lang::GitAttributes)
        .fences(&["gitattributes"])
        .rules(HASH_COMMENTS)
        .filenames(&[".gitattributes"])
        .path(|path, _| path.ends_with(".git/info/attributes")),
    Kind::GitCommit = FileType::new("Git Commit Message")
        .prose()
        .file("COMMIT_EDITMSG")
        .lex(Lang::GitCommit)
        .fences(&["gitcommit", "git-commit"])
        .rules(HASH_COMMENTS)
        .filenames(&[
            "COMMIT_EDITMSG",
            "MERGE_MSG",
            "TAG_EDITMSG",
            "SQUASH_MSG",
            "EDIT_DESCRIPTION"
        ]),
    Kind::GitRebase = FileType::new("Git Rebase Todo")
        .file("git-rebase-todo")
        .lex(Lang::GitRebase)
        .fences(&["gitrebase", "git-rebase"])
        .rules(HASH_COMMENTS)
        .filenames(&["git-rebase-todo"]),
    Kind::DedPlay = FileType::new("Ded: Play")
        .glyph(PLAY, Purple)
        .file_ext("play.ded")
        .lex(Lang::DedPlay)
        .rules(HASH_COMMENTS)
        .lint(ded::play::lint)
        .complete(&Completer { name_chars: "-./", strings: true, offer: ded::play::complete })
        .path(|path, _| name(path).to_ascii_lowercase().ends_with(".play.ded")),
    Kind::Theme = FileType::settings("Ded: Theme", |path, _| stem_in(path, THEMES).is_some())
        .preview(&crate::views::settings::theme::PREVIEW)
        .lint(ded::theme::lint)
        .complete(&Completer { name_chars: "-", strings: true, offer: ded::theme::complete }),
    Kind::Shortcuts = FileType::settings("Ded: Shortcuts", |path, _| is_file(path, KEYBOARD))
        .file(KEYBOARD)
        .preview(&crate::views::settings::shortcuts::PREVIEW)
        .lint(ded::shortcuts::lint)
        .complete(&Completer { name_chars: "-", strings: true, offer: ded::shortcuts::complete }),
    Kind::Preferences =
        FileType::settings("Ded: Preferences", |path, _| is_file(path, PREFERENCES))
            .file(PREFERENCES)
            .preview(&crate::views::settings::preferences::PREVIEW)
            .lint(ded::preferences::lint)
            .complete(&Completer {
                name_chars: "-",
                strings: true,
                offer: ded::preferences::complete
            }),
    Kind::Decorations =
        FileType::settings("Ded: Decorations", |path, _| is_file(path, DECORATIONS))
            .file(DECORATIONS),
    Kind::Language = FileType::settings("Ded: Language", |path, _| stem_in(path, LANGUAGES)
        .is_some())
    .lint(ded::language::lint)
    .complete(&Completer { name_chars: "-", strings: true, offer: ded::language::complete }),
    Kind::LanguageServer = FileType::settings("Ded: Server", |path, _| stem_in(path, SERVERS)
        .is_some())
    .lint(ded::server::lint),
    Kind::Compose = FileType::new("Compose")
        .glyph(CUBE, Red)
        .file("compose.yaml")
        .lex(Lang::Yaml)
        .rules(Rules { width: 2, ..Rules::commented("# ", Some(':')) })
        .path(|path, _| compose(name(path)))
        .runnables(service_keys)
        .unit(|_| Some(Target::whole(&UP)))
        .leads(crate::drivers::compose::refer::compose)
        .complete(&crate::drivers::yaml::complete::COMPLETER),
    Kind::Pem = FileType::new("PEM")
        .ext(&["pem", "crt", "cer", "cert", "csr", "crl", "key", "p8", "pk8", "p7b", "p7c"])
        .lex(Lang::Pem)
        .path(|path, _| ssh_private_key(name(path)))
        .starts(&["-----BEGIN "]),
    Kind::Ini = FileType::new("INI")
        .glyph(WRENCH, Blue)
        .file_ext("ini")
        .lex(Lang::Ini)
        .fences(&[
            "dosini", "cfg", "conf", "systemd", "desktop", "editorconfig", "gitconfig",
            "properties"
        ])
        .rules(HASH_COMMENTS)
        .path(|path, _| detect::ini(path, name(path))),
    Kind::Json = FileType::new("JSON")
        .text(BRACES, Yellow)
        .ext(&["json", "jsonc", "json5", "tfstate"])
        .lex(Lang::Json)
        .rules(Rules { width: 2, ..Rules::uncommented(Some('{')) })
        .filenames(&[
            "flake.lock",
            "composer.lock",
            "Pipfile.lock",
            "deno.lock",
            "bun.lock",
            "Package.resolved"
        ])
        .first(|line| line == "{" || line.starts_with("{\""))
        .preview(&crate::views::table::jsonl::JSON_LINES)
        .complete(&crate::drivers::json::COMPLETER),
    Kind::JsonLines = FileType::new("JSON Lines")
        .text(BRACES, Yellow)
        .ext(&["jsonl", "ndjson"])
        .lex(Lang::Json)
        .rules(Rules { width: 2, ..Rules::uncommented(None) })
        .preview(&crate::views::table::jsonl::JSON_LINES)
        .complete(&crate::drivers::json::COMPLETER),
    Kind::Yaml = FileType::new("YAML")
        .text("yml", Red)
        .ext(&["yaml", "yml"])
        .lex(Lang::Yaml)
        .rules(Rules { width: 2, ..Rules::commented("# ", Some(':')) })
        .filenames(&["pubspec.lock", "Podfile.lock"])
        .starts(&["%YAML"])
        .complete(&crate::drivers::yaml::complete::COMPLETER),
    Kind::Terraform = FileType::new("Terraform")
        .text(BRACES, Purple)
        .ext(&["tf", "tfvars"])
        .lex(Lang::Hcl)
        .rules(Rules { width: 2, ..Rules::commented("# ", Some('{')) })
        .servers(crate::drivers::terraform::SERVERS, "terraform")
        .first(detect::terraform)
        .runnables(|scan| crate::drivers::terraform::runnables(scan.path, scan.lines))
        .unit(unit)
        .context(&crate::drivers::terraform::ROOT_MODULE)
        .project(|a| a.nearest(&ROOT_MARKERS)),
    Kind::Hcl = FileType::new("HCL")
        .text(BRACES, Purple)
        .ext(&["hcl"])
        .lex(Lang::Hcl)
        .rules(Rules { width: 2, ..Rules::commented("# ", Some('{')) }),
    Kind::TerraformTemplate = FileType::new("Terraform Template")
        .text(BRACES, Purple)
        .ext(&["tftpl"])
        .lex(Lang::HclTemplate)
        .rules(Rules { width: 2, ..Rules::DEFAULT }),
    //
    // === Build files ===
    //
    Kind::Make = FileType::new("Makefile")
        .glyph(PLAY, Green)
        .file("Makefile")
        .ext(&["mk"])
        .extension_tag("mk", Mark::Glyph(WRENCH), Green)
        .rules(Rules { soft_tabs: false, tabs: true, ..HASH_COMMENTS })
        .lex(Lang::Make)
        .filenames(&["Makefile", "makefile", "GNUmakefile"])
        .runnables(make::runnables),
    Kind::Just = FileType::new("Justfile")
        .glyph(PLAY, Green)
        .file("justfile")
        .ext(&["just"])
        .extension_tag("just", Mark::Glyph(WRENCH), Green)
        .lex(Lang::Just)
        .rules(HASH_COMMENTS)
        .path(|path, _| just::justfile(name(path)))
        .shebang(&["just"])
        .runnables(just::runnables),
    Kind::Task = FileType::new("Taskfile")
        .glyph(PLAY, Green)
        .file("Taskfile.yml")
        .lex(Lang::Template(Template::Go, Host::Yaml))
        .rules(Rules { width: 2, ..Rules::commented("# ", Some(':')) })
        .path(|path, _| task::taskfile(name(path)))
        .runnables(task::runnables),
    Kind::CMake = FileType::new("CMake")
        .glyph(PLAY, Green)
        .file("CMakeLists.txt")
        .ext(&["cmake"])
        .rules(HASH_COMMENTS)
        .lex(Lang::CMake)
        .filenames(&["CMakeLists.txt"])
        .lower(&["cmake_minimum_required("]),
    Kind::Brewfile = FileType::new("Brewfile")
        .text("rb", Red)
        .file("Brewfile")
        .lex(Lang::Ruby)
        .rules(Rules { width: 2, ..HASH_COMMENTS })
        .path(|path, _| brewfile(path))
        .runnables(|scan| runnables(scan.lines))
        .unit(|_| Some(Target::whole(&BUNDLE))),
    Kind::Pip = FileType::new("pip requirements")
        .text("pip", Blue)
        .file("requirements.txt")
        .lex(Lang::Pip)
        .fences(&["requirements"])
        .rules(HASH_COMMENTS)
        .path(detect::requirements),
    Kind::Dockerfile = FileType::new("Dockerfile")
        .glyph(CUBE, Blue)
        .file("Dockerfile")
        .rules(HASH_COMMENTS)
        .lex(Lang::Dockerfile)
        .starts(&["FROM "])
        .fallback(|path, _| detect::dockerfile(name(path)))
        .runnables(stage_keys)
        .unit(|_| Some(Target::whole(&BUILD)))
        .leads(crate::drivers::compose::refer::dockerfile),
    //
    // === Markup languages ===
    //
    Kind::Html = FileType::new("HTML")
        .text("<>", Orange)
        .ext(&["html", "htm"])
        .lex(Lang::Html)
        .fences(&["xhtml"])
        .rules(Rules { width: 2, ..Rules::DEFAULT })
        .lower(&["<!doctype html", "<html"])
        .web_preview()
        .complete(&crate::drivers::web::html::HTML),
    Kind::Xml = FileType::new("XML")
        .text("<>", Orange)
        .ext(&["xml", "xsd", "xsl", "xslt", "plist", "csproj"])
        .lex(Lang::Html)
        .rules(Rules { width: 2, ..Rules::DEFAULT })
        .lower(&["<?xml"])
        .complete(&crate::drivers::web::html::XML),
    Kind::Svg = FileType::new("SVG")
        .glyph(IMAGE, Teal)
        .ext(&["svg"])
        .lex(Lang::Html)
        .rules(Rules { width: 2, ..Rules::DEFAULT })
        .preview(&crate::views::image::vector::PREVIEW)
        .complete(&crate::drivers::web::html::XML),
    Kind::Vue = FileType::new("Vue")
        .symbol("V", Green)
        .ext(&["vue"])
        .lex(Lang::Vue)
        .rules(Rules { width: 2, ..Rules::DEFAULT }),
    Kind::Svelte = FileType::new("Svelte")
        .text("<>", Rusty)
        .ext(&["svelte"])
        .lex(Lang::Svelte)
        .rules(Rules { width: 2, ..Rules::DEFAULT }),
    Kind::Css = FileType::new("CSS")
        .text("css", Purple)
        .ext(&["css"])
        .lex(Lang::Css)
        .rules(Rules { width: 2, ..Rules::uncommented(Some('{')) })
        .complete(&crate::drivers::web::css::COMPLETER),
    Kind::Scss = FileType::new("SCSS")
        .text("css", Purple)
        .ext(&["scss"])
        .lex(Lang::Scss)
        .rules(Rules { width: 2, ..C_STYLE }),
    Kind::Less = FileType::new("Less")
        .text("css", Purple)
        .ext(&["less"])
        .lex(Lang::Less)
        .rules(Rules { width: 2, ..C_STYLE }),
    Kind::Markdown = FileType::new("Markdown")
        .prose()
        .text("md", Purple)
        .ext(&["md"])
        .lex(Lang::Markdown)
        .leads(crate::drivers::markdown::links)
        .headings(ui::code::headings)
        .preview(&crate::drivers::markdown::PREVIEW),
    Kind::Rst = FileType::new("reStructuredText")
        .prose()
        .text("rst", Blue)
        .ext(&["rst", "rest"])
        .lex(Lang::Rst)
        .rules(Rules::commented(".. ", None))
        .fences(&["rst", "rest"])
        .preview(&crate::drivers::rst::PREVIEW),
    Kind::Tex = FileType::new("TeX")
        .prose()
        .text("tex", Teal)
        .ext(&["tex", "ltx", "latex", "sty", "cls", "dtx"])
        .lex(Lang::Tex)
        .rules(Rules::commented("% ", None))
        .servers(crate::drivers::tex::SERVERS, "latex")
        .starts(&["\\documentclass"])
        .project(|a| a
            .nearest(&[".texlabroot", "texlabroot", "Tectonic.toml", ".latexmkrc", "latexmkrc"]))
        .runnables(|scan| crate::drivers::tex::runnables(scan.lines, any_installed()))
        .math(equations, output_math)
        .preview(&crate::drivers::tex::paper::PREVIEW),
    Kind::Mermaid = FileType::new("Mermaid")
        .glyph(FISH_SIMPLE, Red)
        .ext(&["mmd", "mermaid"])
        .lex(Lang::Mermaid)
        .rules(Rules::commented("%% ", None))
        .svg(crate::drivers::mermaid::svg)
        .preview(&crate::views::image::vector::PREVIEW)
        .starts(&[
            "sequenceDiagram",
            "classDiagram",
            "stateDiagram",
            "erDiagram",
            "gitGraph",
            "flowchart "
        ]),
    //
    // === Shaders ===
    //
    Kind::Metal = FileType::new("Metal")
        .glyph(SHADER, Teal)
        .ext(&["metal"])
        .lex(Lang::Metal)
        .fences(&["msl"])
        .rules(C_STYLE)
        .starts(&["#include <metal_stdlib>"]),
    Kind::Glsl = FileType::new("GLSL").glyph(SHADER, Teal).lex(Lang::Glsl).rules(C_STYLE).ext(&[
        "glsl", "vert", "frag", "geom", "comp", "tesc", "tese", "vsh", "fsh", "rgen", "rint",
        "rahit", "rchit", "rmiss", "rcall",
    ]),
    Kind::Hlsl = FileType::new("HLSL")
        .glyph(SHADER, Teal)
        .ext(&["hlsl", "hlsli", "fx", "fxh", "usf", "ush", "shader", "cginc"])
        .lex(Lang::Hlsl)
        .rules(C_STYLE),
    Kind::Wgsl =
        FileType::new("WGSL").glyph(SHADER, Teal).ext(&["wgsl"]).lex(Lang::Wgsl).rules(C_STYLE),
    //
    // === Proof languages ===
    //
    Kind::Lean = FileType::new("Lean")
        .symbol("∀", Blue)
        .ext(&["lean"])
        .lex(Lang::Lean)
        .fences(&["lean4"])
        .rules(Rules { width: 2, ..Rules::commented("-- ", None) })
        .servers(crate::drivers::lean::SERVERS, "lean4")
        .starts(&["import Mathlib", "import Lean", "import Std", "import Batteries", "/-!"])
        .project(|a| a.nearest(&["lakefile.lean", "lakefile.toml"])),
    Kind::Dafny = FileType::new("Dafny")
        .text("dfy", Green)
        .ext(&["dfy"])
        .lex(Lang::Dafny)
        .rules(Rules { width: 2, ..C_STYLE })
        .servers(DAFNY_SERVERS, "dafny")
        .project(|a| a.nearest(&["dfyconfig.toml"])),
    Kind::Coq = FileType::new("Coq")
        .text("coq", Orange)
        .file_ext("v")
        .lex(Lang::Coq)
        .fences(&["rocq"])
        .rules(Rules { width: 2, ..Rules::uncommented(None) }),
    //
    // === Programming languages ===
    //
    Kind::C = FileType::new("C")
        .text("c", Blue)
        .ext(&["c"])
        .lex(Lang::C)
        .fences(&["h"])
        .rules(C_STYLE)
        .servers(c::SERVERS, "c")
        .context(&c::BUILD)
        .project(c::project)
        .sniff(crate::filetype::sniff::first_line),
    Kind::Cpp = FileType::new("C++")
        .text("c++", Purple)
        .ext(&["cpp", "cc", "cxx", "c++", "hh", "hpp", "hxx", "h++"])
        .lex(Lang::C)
        .rules(C_STYLE)
        .servers(c::SERVERS, "cpp")
        .context(&c::BUILD)
        .project(c::project)
        .path(|path, _| path.ends_with(".C")),
    Kind::ObjC = FileType::new("Objective-C")
        .text("m", Blue)
        .ext(&["m", "mm"])
        .lex(Lang::ObjC)
        .fences(&["objc", "objectivec", "objc++", "objective-c++"])
        .rules(C_STYLE)
        .servers(c::SERVERS, "objective-c")
        .context(&c::BUILD)
        .project(c::project),
    Kind::Rust = FileType::new("Rust")
        .text("rs", Rusty)
        .ext(&["rs"])
        .lex(Lang::Rust)
        .rules(C_STYLE)
        .servers(rust::SERVERS, "rust")
        .fmt(rust::FORMATTERS)
        .starts(&["fn ", "pub fn ", "pub mod ", "use std::", "#![", "//!"])
        .runnables(rust::runnables)
        .project(rust::project),
    Kind::Java = FileType::new("Java")
        .glyph(COFFEE, Orange)
        .ext(&["java"])
        .lex(Lang::Java)
        .rules(C_STYLE)
        .servers(java::SERVERS, "java")
        .first(detect::java)
        .project(java::project),
    Kind::Go = FileType::new("Go")
        .text("go", Teal)
        .ext(&["go"])
        .lex(Lang::Go)
        .fences(&["golang"])
        .rules(Rules { tabs: true, ..C_STYLE })
        .servers(go::SERVERS, "go")
        .fmt(go::FORMATTERS)
        .starts(&["package "])
        .runnables(go::runnables)
        .project(|a| a.nearest(&["go.work"]).or_else(|| a.nearest(&["go.mod"]))),
    Kind::CSharp = FileType::new("C#")
        .text("c#", Purple)
        .ext(&["cs", "csx"])
        .lex(Lang::CSharp)
        .fences(&["csharp"])
        .rules(C_STYLE)
        .servers(crate::drivers::csharp::SERVERS, "csharp")
        .fmt(crate::drivers::csharp::FORMATTERS)
        .markers(crate::drivers::csharp::MARKERS)
        .context(&crate::drivers::csharp::SOLUTION)
        .starts(&["using System"])
        .project(|a| a
            .nearest_by_extension(&["sln", "slnx"])
            .or_else(|| a.nearest_by_extension(&["csproj"]))),
    Kind::Swift = FileType::new("Swift")
        .glyph(FEATHER, Orange)
        .ext(&["swift"])
        .lex(Lang::Swift)
        .rules(C_STYLE)
        .servers(crate::drivers::swift::SERVERS, "swift")
        .fmt(crate::drivers::swift::FORMATTERS)
        .markers(crate::drivers::swift::MARKERS)
        .first(detect::swift)
        .shebang(&["swift"])
        .project(|a| a.nearest(&["Package.swift"]).or_else(|| a.nearest(&["buildServer.json"]))),
    Kind::Zig = FileType::new("Zig")
        .text("zig", Yellow)
        .ext(&["zig", "zon"])
        .lex(Lang::Zig)
        .rules(C_STYLE)
        .servers(ZLS_SERVERS, "zig")
        .fmt(ZIG_FORMATTERS)
        .project(|a| a.nearest(&["build.zig"])),
    Kind::Python = FileType::new("Python")
        .text("py", Blue)
        .ext(&["py", "pyi", "ipynb"])
        .lex(Lang::Python)
        .fences(&["python3", "py3"])
        .rules(Rules::commented("# ", Some(':')))
        .servers(python::SERVERS, "python")
        .docs(crate::drivers::rst::docstring)
        .fmt(python::FORMATTERS)
        .codec(&crate::drivers::ipynb::CODEC)
        .bins(&[python::env::VENV_BIN])
        .markers(python::MARKERS)
        .context(&python::env::ENVIRONMENT)
        .preview(&crate::features::notebook::cells::PREVIEW)
        .leads(crate::features::notebook::cells::links)
        .headings(crate::features::notebook::cells::headings)
        .first(detect::python)
        .shebang(&["python", "pypy", "uv"])
        .runnables(python::runnables)
        .project(python::project),
    Kind::Ruby = FileType::new("Ruby")
        .text("rb", Red)
        .ext(&["rb", "rake", "gemspec", "ru"])
        .lex(Lang::Ruby)
        .rules(Rules { width: 2, ..HASH_COMMENTS })
        .servers(RUBY_LSP_SERVERS, "ruby")
        .filenames(&["Gemfile", "Rakefile", "Guardfile"])
        .shebang(&["ruby"])
        .project(|a| a.nearest(&["Gemfile"])),
    Kind::Lua = FileType::new("Lua")
        .text("lua", Blue)
        .ext(&["lua", "rockspec"])
        .lex(Lang::Lua)
        .rules(Rules::commented("-- ", None))
        .servers(LUA_SERVERS, "lua")
        .fmt(LUA_FORMATTERS)
        .filenames(&[".luacheckrc", ".busted"])
        .shebang(&["lua", "luajit"])
        .project(|a| {
            let project =
                a.nearest(&[".luarc.json", ".luarc.jsonc", "stylua.toml", ".stylua.toml"]);
            project.or_else(|| a.nearest_by_extension(&["rockspec"]))
        }),
    Kind::Shell = FileType::new("Shell Script")
        .text("sh", Green)
        .ext(&["sh", "bash", "zsh", "bashrc", "zshrc", "profile"])
        .lex(Lang::Shell)
        .fences(&["shell", "ksh", "dash"])
        .rules(HASH_COMMENTS)
        .path(|path, _| dotenv(name(path)))
        .shebang(&["sh", "bash", "zsh", "dash", "ksh", "ash", "mksh"])
        .complete(&crate::drivers::shell::COMPLETER),
    Kind::Perl = FileType::new("Perl")
        .text("pl", Teal)
        .file_ext("pl")
        .ext(&["pm"])
        .lex(Lang::Perl)
        .fences(&["pl"])
        .rules(Rules::commented("# ", Some('{')))
        .shebang(&["perl"]),
    Kind::JavaScript = FileType::script("JavaScript", "javascript")
        .text("js", Yellow)
        .ext(&["js", "mjs", "cjs", "jsx"])
        .first(|line| line.starts_with("import ") && detect::quoted(line))
        .shebang(&["node", "nodejs", "deno", "bun"]),
    Kind::TypeScript = FileType::script("TypeScript", "typescript")
        .text("ts", Blue)
        .ext(&["ts", "mts", "cts"])
        .lex(Lang::TypeScript),
    Kind::Tsx =
        FileType::script("TypeScript JSX", "typescriptreact").text("tsx", Teal).ext(&["tsx"]),
    Kind::Sql = FileType::new("SQL")
        .text("sql", Blue)
        .ext(&["sql"])
        .lex(Lang::Sql)
        .fences(&["postgres", "postgresql", "mysql", "sqlite"])
        .rules(Rules::commented("-- ", None))
        .starts(&["SELECT ", "CREATE ", "INSERT INTO "]),
    //
    // === Functional languages ===
    //
    Kind::Haskell = FileType::new("Haskell")
        .symbol("λ", Purple)
        .ext(&["hs", "hs-boot", "hsig"])
        .lex(Lang::Haskell)
        .rules(Rules { width: 2, ..Rules::commented("-- ", None) })
        .servers(crate::drivers::haskell::SERVERS, "haskell")
        .starts(&["{-# LANGUAGE ", "module Main where"])
        .shebang(&["runhaskell", "runghc", "stack", "cabal"])
        .project(|a| {
            let project = a.nearest(&["cabal.project", "stack.yaml", "hie.yaml"]);
            project
                .or_else(|| a.nearest_by_extension(&["cabal"]))
                .or_else(|| a.nearest(&["package.yaml"]))
        }),
    // Elm is colored by Haskell's lexer, because the two share their comments, strings, operators and most keywords.
    Kind::Elm = FileType::new("Elm")
        .text("elm", Blue)
        .ext(&["elm"])
        .lex(Lang::Haskell)
        .rules(Rules { width: 4, ..Rules::commented("-- ", None) })
        .servers(crate::drivers::elm::SERVERS, "elm")
        .project(|a| a.nearest(&["elm.json"])),
    Kind::Racket = FileType::new("Racket")
        .symbol("λ", Red)
        .ext(&["rkt", "rktl", "rktd"])
        .lex(Lang::Racket)
        .rules(Rules { width: 2, ..Rules::commented(";; ", None) })
        .servers(crate::drivers::racket::SERVERS, "racket")
        .starts(&["#lang "])
        .shebang(&["racket"]),
    Kind::Clojure = FileType::new("Clojure")
        .text("clj", Green)
        .ext(&["clj", "cljs", "cljc", "edn", "bb"])
        .lex(Lang::Clojure)
        .rules(Rules { width: 2, ..Rules::commented(";; ", None) })
        .servers(CLOJURE_LSP_SERVERS, "clojure")
        .starts(&["(ns "])
        .shebang(&["bb", "clojure", "clj", "nbb"])
        .project(|a| a.nearest(&[
            "deps.edn",
            "project.clj",
            "shadow-cljs.edn",
            "bb.edn",
            "build.boot"
        ])),
    Kind::CommonLisp = FileType::new("Common Lisp")
        .symbol("λ", Teal)
        .ext(&["lisp", "lsp", "asd"])
        .lex(Lang::CommonLisp)
        .fences(&["commonlisp", "cl", "elisp", "emacs-lisp"])
        .rules(Rules { width: 2, ..Rules::commented(";; ", None) })
        .starts(&["(defpackage ", "(in-package "])
        .shebang(&["sbcl", "clisp", "ecl", "ccl"]),
    Kind::Scheme = FileType::new("Scheme")
        .text("scm", Purple)
        .ext(&["scm", "ss", "sld", "sls"])
        .lex(Lang::Scheme)
        .fences(&["guile"])
        .rules(Rules { width: 2, ..Rules::commented(";; ", None) })
        .starts(&["(define-library "])
        .shebang(&[
            "guile", "csi", "chez", "scheme", "petite", "gsi", "gosh", "chibi-scheme", "mit-scheme"
        ]),
    Kind::Prolog = FileType::new("Prolog")
        .text("?\u{2013}", Rusty)
        .ext(&["prolog", "yap"])
        .lex(Lang::Prolog)
        .rules(Rules::commented("% ", None))
        .shebang(&["swipl"]),
    //
    // === Hardware and assembly ===
    //
    Kind::Vhdl = FileType::new("VHDL")
        .text("vhd", Purple)
        .ext(&["vhd", "vhdl"])
        .lex(Lang::Vhdl)
        .rules(Rules { width: 2, ..Rules::commented("-- ", None) })
        .lower(&["library ieee;"]),
    Kind::Verilog = FileType::new("Verilog")
        .text("v", Green)
        .file_ext("v")
        .ext(&["vh"])
        .lex(Lang::Verilog)
        .rules(Rules { width: 2, ..Rules::commented("// ", None) }),
    Kind::SystemVerilog = FileType::new("SystemVerilog")
        .text("sv", Teal)
        .ext(&["sv", "svh"])
        .lex(Lang::Verilog)
        .rules(Rules { width: 2, ..Rules::commented("// ", None) }),
    Kind::Gas = FileType::new("GNU Assembly")
        .text("as", Orange)
        .ext(&["s"])
        .lex(Lang::Gas)
        .fences(&["gas", "att", "armasm", "riscv"])
        .rules(assembly("# "))
        .starts(&[".globl", ".global ", ".text", ".section ", ".intel_syntax", ".arch "]),
    Kind::Nasm = FileType::new("NASM Assembly")
        .text("asm", Orange)
        .ext(&["asm", "nasm"])
        .lex(Lang::Nasm)
        .fences(&["assembly", "masm", "x86asm"])
        .rules(assembly("; "))
        .lower(&["bits 16", "bits 32", "bits 64", "section .", "global _start", "default rel"]),
    Kind::Wat = FileType::new("WebAssembly Text")
        .text("wat", Purple)
        .ext(&["wat", "wast"])
        .lex(Lang::Wat)
        .fences(&["wasm"])
        .rules(Rules { width: 2, ..Rules::commented(";; ", None) })
        .starts(&["(module"]),
    //
    // === Data ===
    //
    Kind::Diff = FileType::new("Diff")
        .tag(Mark::Diff, Green)
        .ext(&["diff", "patch"])
        .lex(Lang::Diff)
        .starts(&["diff --git "]),
    Kind::Log = FileType::new("Log").text("log", Orange).ext(&["log"]).lex(Lang::Log),
    Kind::TreeSitter = FileType::new("Tree-sitter Query")
        .text("tsq", Green)
        .file_ext("scm")
        .rules(Rules { width: 2, ..Rules::commented("; ", None) })
        .lex(Lang::Query)
        .path(|path, _| extension(path).as_deref() == Some("scm") && below(path, "queries")),
    Kind::Csv = FileType::new("CSV")
        .text("csv", Green)
        .ext(&["csv"])
        .lex(Lang::Csv)
        .preview(&crate::views::table::CSV),
    Kind::Tsv = FileType::new("TSV")
        .text("tsv", Green)
        .ext(&["tsv"])
        .lex(Lang::Tsv)
        .preview(&crate::views::table::TSV),
    Kind::Parquet =
        FileType::new("Parquet").ext(&["parquet"]).opener(&crate::views::table::PARQUET),
    //
    // === Binary files ===
    //
    Kind::Image = FileType::new("Image")
        .glyph(IMAGE, Teal)
        .ext(&RASTER)
        .opener(&crate::views::image::file::OPENER)
        .fields(dissect::image),
    Kind::Heic = FileType::new("HEIC")
        .glyph(IMAGE, Teal)
        .ext(DECODED_HEIC)
        .opener(&crate::views::image::file::OPENER),
    Kind::Font = FileType::new("Font")
        .glyph(TEXT_AA, Purple)
        .ext(&["ttf", "otf", "ttc", "otc", "woff", "woff2", "eot", "pfb", "pfa"])
        .opener(&crate::views::font::OPENER),
    Kind::Zip = FileType::new("Zip archive")
        .text("zip", Yellow)
        .ext(&[
            "zip", "jar", "war", "ear", "apk", "aar", "ipa", "whl", "nupkg", "vsix", "xpi", "epub",
            "docx", "xlsx", "pptx", "odt", "ods", "odp"
        ])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::Tar = FileType::new("tar archive")
        .text("tar", Yellow)
        .ext(&["tar"])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::Gzip = FileType::new("gzip")
        .text("gz", Yellow)
        .ext(&["gz", "tgz"])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::SevenZip = FileType::new("7z archive")
        .text("7z", Yellow)
        .ext(&["7z"])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::Xz = FileType::new("XZ")
        .text("xz", Yellow)
        .ext(&["xz", "txz"])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::Zstd = FileType::new("Zstandard")
        .text("zst", Yellow)
        .ext(&["zst", "tzst"])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::Bzip2 = FileType::new("bzip2")
        .text("bz2", Yellow)
        .ext(&["bz2", "tbz2"])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::archive),
    Kind::Executable = FileType::new("Executable")
        .text("bin", Orange)
        .ext(&[
            "exe", "dll", "sys", "efi", "scr", "so", "dylib", "bundle", "o", "ko", "elf", "axf",
            "wasm"
        ])
        .opener(&crate::views::hex::OPENER)
        .fields(dissect::executable),
    Kind::Pdf = FileType::new("PDF").text("pdf", Red).ext(&["pdf"]).opener(crate::views::PDF),
    Kind::Audio = FileType::new("Audio")
        .text("aud", Purple)
        .ext(&[
            "mp3", "wav", "flac", "ogg", "oga", "opus", "m4a", "m4b", "aac", "aif", "aiff", "caf",
            "weba"
        ])
        .opener(crate::views::MEDIA)
        .fields(dissect::media),
    Kind::Video = FileType::new("Video")
        .glyph(PLAY, Blue)
        .ext(&["mp4", "m4v", "mov", "webm", "ogv", "mkv"])
        .opener(crate::views::MEDIA)
        .fields(dissect::media),
);
/// The languages that a Markdown fence names.
pub const FENCES: Fences = Fences(|tag| Kind::from_fence(tag).and_then(Kind::lang));

/// The view of a file that is not text and whose row does not name a view.
pub(crate) const BYTES: &Opener = &crate::views::hex::OPENER;

#[cfg(test)]
mod tests;
