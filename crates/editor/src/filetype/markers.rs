//! The tools that a project's own files imply.

use std::collections::HashMap;
use std::path::Path;

use super::{Kind, Server};
use crate::system::preferences::Language;

/// A file in a project's folder that implies a tool.
#[derive(Debug, Clone, Copy)]
pub enum Marker {
    /// A file of this name.
    File(&'static str),
    /// A TOML file that has the key at this dotted path, such as `tool.ty`, however the file writes it.
    Table(&'static str, &'static str),
    /// A TOML file that passes the test.
    Toml(&'static str, fn(&toml::Table) -> bool),
    /// A JSON file with comments that passes the test, such as a `biome.json` that does not turn its formatter off.
    Json(&'static str, fn(&serde_json::Value) -> bool),
    /// A JSON file that has the key at this dotted path, such as `devDependencies.prettier` in `package.json`.
    Key(&'static str, &'static str),
}

impl Marker {
    /// Whether the folder of `files` has the file of this marker.
    fn found_in(self, files: &mut Files) -> bool {
        match self {
            Marker::File(name) => files.folder.join(name).is_file(),
            Marker::Table(file, path) => files.toml(file).is_some_and(|toml| has(toml, path)),
            Marker::Toml(file, test) => files.toml(file).is_some_and(test),
            Marker::Json(file, test) => {
                let text = std::fs::read_to_string(files.folder.join(file)).unwrap_or_default();
                crate::system::jsonc::parse::<serde_json::Value>(&text)
                    .is_ok_and(|json| test(&json))
            }
            Marker::Key(file, path) => {
                let text = std::fs::read_to_string(files.folder.join(file)).unwrap_or_default();
                let json = serde_json::from_str::<serde_json::Value>(&text).ok();
                path.split('.')
                    .try_fold(json.as_ref(), |json, key| Some(json?.get(key)))
                    .flatten()
                    .is_some()
            }
        }
    }
}

/// Whether `toml` has the key at the dotted `path`, such as `tool.ruff.format`.
pub fn has(toml: &toml::Table, path: &str) -> bool {
    let mut keys = path.split('.');
    let first = keys.next().and_then(|key| toml.get(key));
    keys.try_fold(first, |value, key| Some(value?.get(key))).flatten().is_some()
}

/// The TOML files of one folder that are already parsed, so that each is read once.
struct Files<'a> {
    folder: &'a Path,
    tomls: HashMap<&'static str, Option<toml::Table>>,
}

impl Files<'_> {
    /// Parses the file `name` as TOML.
    fn toml(&mut self, name: &'static str) -> Option<&toml::Table> {
        let parse = || std::fs::read_to_string(self.folder.join(name)).ok()?.parse().ok();
        self.tomls.entry(name).or_insert_with(parse).as_ref()
    }
}

impl Kind {
    /// Reads the server and formatter that the project in `folder` implies.
    ///
    /// - A marker in the folder implies its tool, the first of the row's list where several are found.
    /// - Without a marker, a server's program in one of the row's `bins`, such as `.venv/bin`, implies the server.
    pub fn implied(self, folder: &Path) -> Language {
        let row = self.filetype();
        let mut files = Files { folder, tomls: HashMap::new() };
        let mut marked = |names: &[&'static str]| {
            let mut markers = row.markers.iter().filter(|(tool, _)| names.contains(tool));
            markers.find(|(_, marker)| marker.found_in(&mut files)).map(|&(tool, _)| tool)
        };
        let (servers, formatters) = (self.servers(), self.formatters());
        let server = marked(&servers.iter().map(|s| s.name).collect::<Vec<_>>());
        let formatter = marked(&formatters.iter().map(|f| f.name).collect::<Vec<_>>());
        let installed = |server: &&Server| {
            let program = server.command.first().unwrap_or_default();
            let bins = self.bins((folder, None));
            !program.is_empty() && crate::system::program(program, &bins, None).is_some()
        };
        let server = server.or_else(|| servers.iter().find(installed).map(|s| s.name));
        let (server, formatter) = (server.map(String::from), formatter.map(String::from));
        Language { server, formatter, ..Language::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    #[test]
    fn the_tables_of_pyproject_imply_its_server_and_formatter() {
        let toml = "[project]\nname = \"a\"\n\n[tool.pyright.analysis]\nx = 1\n\n[tool.black]\n";
        let root = folder("markers-pyproject", &[("pyproject.toml", toml)]);
        let implied = Kind::Python.implied(&root);
        assert_eq!(
            (implied.server.as_deref(), implied.formatter.as_deref()),
            (Some("pyright"), Some("black"))
        );
    }

    #[test]
    fn a_server_in_the_projects_venv_is_implied_where_no_marker_names_one() {
        let pyrefly = format!(
            "{}/pyrefly{}",
            crate::drivers::python::env::VENV_BIN,
            std::env::consts::EXE_SUFFIX
        );
        let root = folder("markers-venv", &[(&pyrefly, ""), ("ruff.toml", "")]);
        let implied = Kind::Python.implied(&root);
        assert_eq!(
            (implied.server.as_deref(), implied.formatter.as_deref()),
            (Some("pyrefly"), Some("ruff format"))
        );
    }

    #[test]
    fn a_key_of_package_json_implies_prettier_and_biome_json_implies_biome() {
        let root =
            folder("markers-prettier", &[("package.json", r#"{"prettier": {"semi": false}}"#)]);
        assert_eq!(Kind::TypeScript.implied(&root).formatter.as_deref(), Some("prettier"));
        std::fs::write(root.join("package.json"), r#"{"name": "prettier"}"#).unwrap();
        assert_eq!(Kind::TypeScript.implied(&root).formatter, None);
        let dev = r#"{"devDependencies": {"prettier": "3.5.0"}}"#;
        std::fs::write(root.join("package.json"), dev).unwrap();
        assert_eq!(Kind::TypeScript.implied(&root).formatter.as_deref(), Some("prettier"));
        let lints_only = "{\n  // Prettier formats.\n  \"formatter\": { \"enabled\": false }\n}";
        std::fs::write(root.join("biome.json"), lints_only).unwrap();
        assert_eq!(Kind::TypeScript.implied(&root).formatter.as_deref(), Some("prettier"));
        std::fs::write(root.join("biome.json"), "{}").unwrap();
        assert_eq!(Kind::TypeScript.implied(&root).formatter.as_deref(), Some("biome"));
    }

    #[test]
    fn black_formats_where_ruff_only_lints_and_ruff_where_it_has_format_settings() {
        let lints = "[tool.ruff.lint]\nselect = [\"E\"]\n\n[tool.black]\nline-length = 100\n";
        let root = folder("markers-ruff-black", &[("pyproject.toml", lints)]);
        assert_eq!(Kind::Python.implied(&root).formatter.as_deref(), Some("black"));
        let formats = format!("{lints}\n[tool]\nruff.format.quote-style = \"single\"\n");
        std::fs::write(root.join("pyproject.toml"), formats).unwrap();
        assert_eq!(Kind::Python.implied(&root).formatter.as_deref(), Some("ruff format"));
        std::fs::write(root.join("pyproject.toml"), "[tool]\nruff = { line-length = 100 }\n")
            .unwrap();
        assert_eq!(Kind::Python.implied(&root).formatter.as_deref(), Some("ruff format"));
    }

    #[test]
    fn a_folder_without_markers_implies_nothing() {
        let root = folder("markers-bare", &[("pyproject.toml", "[tool.ruffle]\n[tool.pyright\n")]);
        assert_eq!(Kind::Python.implied(&root), Language::default());
    }

    #[test]
    fn swiftformat_and_csharpier_are_implied_by_their_own_files() {
        let root = folder("markers-swift", &[(".swiftformat", "--indent 4\n")]);
        assert_eq!(Kind::Swift.implied(&root).formatter.as_deref(), Some("swiftformat"));
        std::fs::remove_file(root.join(".swiftformat")).unwrap();
        std::fs::write(root.join(".swift-format"), "{}").unwrap();
        assert_eq!(Kind::Swift.implied(&root).formatter.as_deref(), Some("Language server"));
        let tools = r#"{"version": 1, "tools": {"csharpier": {"version": "1.0.0"}}}"#;
        let root = folder("markers-csharpier", &[(".config/dotnet-tools.json", tools)]);
        assert_eq!(Kind::CSharp.implied(&root).formatter.as_deref(), Some("csharpier"));
    }

    #[test]
    fn automatic_falls_back_only_to_a_command_listed_before_the_server() {
        assert_eq!(Kind::Go.fallback_formatter().map(|f| f.name), Some("gofmt"));
        assert_eq!(Kind::TypeScript.fallback_formatter().map(|f| f.name), None);
    }
}
