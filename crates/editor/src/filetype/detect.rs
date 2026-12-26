//! The detection of a file's kind, by the name, folder or extension of the file, or else by the start of the text.

use lex::{Host, Template};

use super::sniff::{cl, header, pl, shader, statement, suggested, v};
use super::{EXTENSIONS, Kind, SHARED, overlay, template_host};
use crate::workspace::paths::{below, extension, name, untitled};

impl Kind {
    /// Detects the kind of the file at `path` by its path or shebang.
    ///
    /// `start` is the start of the file's text, at most [`crate::filetype::sniff::START`] bytes, after any BOM.
    /// It tells apart the languages that share an extension, after a shebang, through [`crate::filetype::sniff`]:
    ///
    /// A text that no name, folder or shebang decides, such as a buffer's, is detected by [`Kind::by_statement`].
    /// A backup has the kind of the file that [`original`] names where that kind is text, and otherwise shows its bytes.
    pub fn detect(path: &str, start: &str) -> Option<Kind> {
        let start = start.strip_prefix('\u{feff}').unwrap_or(start);
        let line = start.lines().next().unwrap_or_default();
        if untitled(path).is_some() {
            return Kind::by_shebang(line).or_else(|| Kind::by_statement(start));
        }
        let (full_path, path) = (path, original(path));
        let name = name(path);
        if let Some(kind) = overlay::claim(name) {
            return Some(kind);
        }
        let rows = || Kind::ALL.iter().copied();
        // The rows' names and tests of the path come first, in the order of the table, so that an nginx `.conf` file
        // is told before any `.conf` file is INI.
        let by_path = rows().find(|kind| {
            let language = kind.filetype();
            language.filenames.contains(&name)
                || language.path.is_some_and(|test| test(path, start))
        });
        if let Some(kind) = by_path.or_else(|| Kind::by_template(path, start)) {
            return Some(kind);
        }
        let by_extension = match extension(path).as_deref() {
            Some(shared) if SHARED.contains(&shared) => {
                Kind::by_shebang(line).or_else(|| match shared {
                    "h" => Some(header(start)),
                    "pl" => Some(pl(start)),
                    "v" => v(start),
                    "cl" => Some(cl(start)),
                    _ => shader(start),
                })
            }
            Some(extension) => EXTENSIONS
                .iter()
                .find(|(_, extensions)| extensions.contains(&extension))
                .map(|(kind, _)| *kind)
                .filter(|kind| kind.filetype().opener.is_none() || full_path == path),
            None => None,
        };
        let fallback = |kind: &Kind| kind.filetype().fallback.is_some_and(|test| test(path, start));
        let shebang = || Kind::by_shebang(line);
        // A `.txt` file says that it is plain text, where another name says nothing of its text.
        let plain = line.starts_with("#!") || extension(path).is_some_and(|e| e == "txt");
        let by_statement = || Kind::by_statement(start).filter(|_| !plain);
        by_extension.or_else(shebang).or_else(|| rows().find(fallback)).or_else(by_statement)
    }

    /// Detects the kind of the text that starts with `start`.
    fn by_statement(start: &str) -> Option<Kind> {
        Kind::ALL.iter().copied().find_map(|kind| {
            let (first, comment) =
                (kind.filetype().first?, kind.rules().comment.map(str::trim_end));
            let claims = |line: &str| first.claims(line, kind);
            claims(statement(start, comment, |line| claims(line).is_some())?)
        })
    }

    /// The kind that a shebang line runs.
    fn by_shebang(line: &str) -> Option<Kind> {
        let mut words = line.strip_prefix("#!")?.split_whitespace();
        let mut program = words.next()?.rsplit('/').next()?;
        if program == "env" {
            let word = words.find(|word| !word.starts_with('-') && !word.contains('='))?;
            program = word.rsplit('/').next()?;
        }
        Kind::by_program(program)
    }

    /// The kind whose row names the program `name` among its shebangs.
    ///
    /// A version after the name is ignored, so `python3.12` is Python and `perl5.36` is Perl.
    pub fn by_program(name: &str) -> Option<Kind> {
        let program = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let builtin =
            || Kind::ALL.iter().copied().find(|kind| kind.filetype().shebangs.contains(&program));
        overlay::claim_program(program).or_else(builtin)
    }

    /// A template by its extension, or a template of a Helm chart.
    ///
    /// A template's host is the kind of its name without the template's extension, so `page.html.j2` is Jinja over
    /// HTML. A name without a host leaves it over HTML, or over plain text for an extension that its row lists as
    /// plain, such as `.j2`.
    ///
    /// The YAML files in a Helm chart's `templates` folder are Go's templates, so a YAML file there is one where `start`
    /// contains `{{`. Its `NOTES.txt` is a template of plain text.
    fn by_template(path: &str, start: &str) -> Option<Kind> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let in_templates = folder.rsplit('/').next() == Some("templates");
        if in_templates && name == "NOTES.txt" {
            return Some(Kind::Template(Template::Go, Host::Text));
        }
        let (stem, extension) = name.rsplit_once('.')?;
        let extension = extension.to_ascii_lowercase();
        let yaml = in_templates && matches!(extension.as_str(), "yaml" | "yml");
        if yaml && suggested(start, |_| start.contains("{{")) {
            return Some(Kind::Template(Template::Go, Host::Yaml));
        }
        let template = Kind::TEMPLATES.iter().copied().find(|&template| {
            Kind::Template(template, Host::Text).filetype().extensions.contains(&extension.as_str())
        })?;
        let inner = if folder.is_empty() { stem.to_string() } else { format!("{folder}/{stem}") };
        let host = Kind::detect(&inner, "").map_or(template_host(template, &extension), Kind::host);
        Some(Kind::Template(template, host))
    }
}

/// Whether `path` names a Caddyfile, such as `Caddyfile`, `Caddyfile.dev` or `site.caddyfile`, in any case.
pub(super) fn caddyfile(path: &str) -> bool {
    let name = name(path).to_ascii_lowercase();
    name == "caddyfile" || name.starts_with("caddyfile.") || name.ends_with(".caddyfile")
}

/// Whether `path` names an nginx configuration.
pub(super) fn nginx(path: &str, start: &str) -> bool {
    let mut parts = path.rsplit('/');
    let name = parts.next().unwrap_or(path).to_ascii_lowercase();
    let folder = parts.next();
    if name == "nginx.conf" || name.ends_with(".nginx") {
        return true;
    }
    let nginx = name.ends_with(".conf")
        || matches!(
            name.as_str(),
            "mime.types" | "fastcgi_params" | "scgi_params" | "uwsgi_params"
        )
        || matches!(folder, Some("sites-available" | "sites-enabled"));
    below(path, "nginx") && nginx && suggested(start, directive)
}

/// Whether `line` reads as a directive of nginx.
fn directive(line: &str) -> bool {
    let line = line.split_once(" #").map_or(line, |(directive, _)| directive).trim_end();
    line.ends_with([';', '{', '}'])
}

/// Whether `name` is a Dockerfile's, such as `Containerfile`, `Dockerfile.dev` or `prod.dockerfile`.
pub(super) fn dockerfile(name: &str) -> bool {
    let mut parts = name.split('.').map(str::to_ascii_lowercase);
    parts.any(|part| part == "dockerfile" || part == "containerfile")
}

/// Whether the file at `path` is a pip requirements file.
///
/// Its name is checked first, being a `.txt` or `.in` file that names requirements or constraints, or one in a
/// `requirements` folder. Its first statement must then read as a requirement, since its name only suggests the kind.
pub(super) fn requirements(path: &str, start: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = name.to_ascii_lowercase();
    let Some((stem, "txt" | "in")) = name.rsplit_once('.') else {
        return false;
    };
    let pip_name = stem.contains("requirements")
        || stem.contains("constraints")
        || folder.rsplit('/').next() == Some("requirements");
    pip_name && suggested(start, |line| !line.starts_with('#') && lex::pip::is_requirement(line))
}

/// Whether the file at `path` is an INI file or written like one.
///
/// It is detected by one of these:
///
///   - an extension of INI, such as `.ini`, `.cfg` or `.conf`;
///   - an extension of a systemd unit, such as `.service` or `.timer`, or of a desktop entry;
///   - the name of a tool's config file, such as `.editorconfig`, `.gitconfig` or `.flake8`;
///   - `config` in a `.git` folder.
pub(super) fn ini(path: &str, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    let by_extension = matches!(
        extension,
        Some(
            "ini"
                | "cfg"
                | "conf"
                | "properties"
                | "desktop"
                | "service"
                | "socket"
                | "timer"
                | "target"
                | "mount"
                | "automount"
                | "path"
                | "slice"
                | "scope"
                | "swap"
                | "network"
                | "netdev"
                | "link"
                | "nspawn"
        )
    );
    let by_name = matches!(
        name.as_str(),
        ".editorconfig"
            | ".gitconfig"
            | ".gitmodules"
            | ".flake8"
            | ".pylintrc"
            | "pylintrc"
            | ".coveragerc"
            | ".npmrc"
            | ".pypirc"
    );
    by_extension || by_name || path.ends_with(".git/config")
}

/// Strips a backup suffix from `path` to name the original file.
///
/// The suffixes are these, of which only the last is stripped:
///
///   - `.bak`, `.backup` or `.orig`, in any case;
///   - `.bak` with a number, as in `.bak2` or `.bak.2`;
///   - a trailing `~`.
pub(super) fn original(path: &str) -> &str {
    if let Some(stem) = path.strip_suffix('~') {
        return stem;
    }
    let Some((stem, last)) = path.rsplit_once('.') else { return path };
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let bak = |text: &str| text.eq_ignore_ascii_case("bak");
    let numbered = |text: &str| text.get(..3).is_some_and(bak) && number(&text[3..]);
    match stem.rsplit_once('.') {
        Some((before, previous)) if number(last) && bak(previous) => before,
        _ if ["bak", "backup", "orig"].iter().any(|s| last.eq_ignore_ascii_case(s)) => stem,
        _ if numbered(last) => stem,
        _ => path,
    }
}

/// Whether an `import` on `line` names a quoted module.
pub(super) fn quoted(line: &str) -> bool {
    line.contains(['\'', '"', '{', '*'])
}

pub(super) fn python(line: &str) -> bool {
    (line.starts_with("from ") && line.contains(" import "))
        || (line.starts_with("import ") && !quoted(line))
        || ((line.starts_with("def ") || line.starts_with("class ")) && line.ends_with(':'))
}

/// Java ends its package and imports with a semicolon.
pub(super) fn java(line: &str) -> bool {
    (line.starts_with("package ") || (line.starts_with("import ") && !quoted(line)))
        && line.ends_with(';')
}

/// These modules are Apple's.
pub(super) fn swift(line: &str) -> bool {
    let modules = ["Foundation", "SwiftUI", "UIKit", "AppKit", "XCTest", "Testing"];
    modules.iter().any(|module| line.strip_prefix("import ") == Some(*module))
}

pub(super) fn terraform(line: &str) -> bool {
    let blocks = ["resource \"", "provider \"", "variable \"", "module \""];
    line == "terraform {" || blocks.iter().any(|block| line.starts_with(block))
}
