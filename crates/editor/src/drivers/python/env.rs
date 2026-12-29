//! The environments that the tools of a Python project run from.
//!
//! An environment is a folder with a `pyvenv.cfg`, which every tool that makes a virtual environment writes, or with a
//! `conda-meta` folder, which conda writes. The search looks in these places.
//!
//! - The project's folder and the folders below it, such as `.venv` and `services/api/.venv`.
//! - The folder of the uv workspace around the project, which is the nearest folder above it with a `uv.lock`.
//! - Poetry's cache, for the project that `pyproject.toml` names.
//! - The pyenv version that `.python-version` names.
//! - Conda's environments, where `environment.yml` names one or the project has no other.
//!
//! The Pythons that are installed for every project come after them.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::filetype::context::{Candidate, Context, Contexts, Launch, Other, Uses, folders_below};
use crate::system::PYTHON;
use crate::workspace::FilePath;

/// The environment of a Python file.
pub(crate) static ENVIRONMENT: Context = Context {
    noun: "environment",
    none: Some("No venv"),
    by_module: false,
    own_search: false,
    find,
    launch: Some(launch),
    bin: Some(BIN),
    installed: is_install,
    uses,
    other: Some(Other { label: "Choose venv…", candidate }),
};

/// The folder of an environment's programs.
pub(crate) const BIN: &str = if cfg!(windows) { "Scripts" } else { "bin" };

/// The folder of the programs of a project's own `.venv`.
pub(crate) const VENV_BIN: &str = if cfg!(windows) { ".venv/Scripts" } else { ".venv/bin" };

/// How deep below a project's folder an environment is looked for, as in `services/api/.venv`.
const DEPTH: usize = 3;

/// How far above a project's folder the `uv.lock` of its workspace is looked for.
const UP: usize = 4;

/// The places outside a project where tools keep environments.
struct Homes {
    /// The folder of pyenv's versions, such as `~/.pyenv/versions`.
    pyenv: PathBuf,
    /// The folder of Poetry's environments, such as `~/Library/Caches/pypoetry/virtualenvs`.
    poetry: PathBuf,
    /// The file that lists conda's environments, `~/.conda/environments.txt`.
    conda: PathBuf,
    /// The folder of the Pythons that uv installs, such as `~/.local/share/uv/python`.
    uv: PathBuf,
}

impl Homes {
    /// Finds the places from the home folder and the variables that move them.
    fn new() -> Option<Homes> {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let home = var("HOME")?;
        let pyenv = var("PYENV_ROOT").unwrap_or_else(|| home.join(".pyenv")).join("versions");
        let cache = match cfg!(target_os = "macos") {
            true => home.join("Library/Caches"),
            false => var("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")),
        };
        let poetry =
            var("POETRY_VIRTUALENVS_PATH").unwrap_or_else(|| cache.join("pypoetry/virtualenvs"));
        let data = var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        let uv = var("UV_PYTHON_INSTALL_DIR").unwrap_or_else(|| data.join("uv/python"));
        Some(Homes { pyenv, poetry, conda: home.join(".conda/environments.txt"), uv })
    }
}

fn find(folder: &Path, _: &Path) -> Contexts {
    let homes = Homes::new();
    // A test finds the same Pythons on every machine, which is none.
    let installs = match cfg!(test) {
        true => Installs::default(),
        false => {
            let path = crate::system::search_path::path();
            Installs::new(
                Path::new("/"),
                path.as_deref(),
                homes.as_ref(),
                cfg!(target_os = "macos"),
            )
        }
    };
    search(folder, homes.as_ref(), installs)
}

/// Searches the project in `folder` for environments and picks the first of these.
///
/// - The environment that pyright's `venvPath` and `venv` name.
/// - The pyenv version that `.python-version` names.
/// - The conda environment that `environment.yml` names.
/// - The project's `.venv`, and else its `venv`.
/// - The `.venv` of its uv workspace.
/// - Its only environment in Poetry's cache.
/// - The first environment found.
/// - The installed Python whose version `.python-version` names.
/// - The default of `installs`.
fn search(folder: &Path, homes: Option<&Homes>, installs: Installs) -> Contexts {
    let project = Project::read(folder);
    let mut envs = folders_below(folder, DEPTH, &is_env);
    let workspace = workspace(folder);
    envs.extend(workspace.clone());
    let poetry = homes.map(|homes| project.poetry(&homes.poetry)).unwrap_or_default();
    envs.extend(poetry.iter().cloned());
    let pyenv = homes.zip(project.pyenv.as_ref()).map(|(homes, name)| homes.pyenv.join(name));
    envs.extend(pyenv.clone());
    let conda = homes.map(|homes| conda(&homes.conda)).unwrap_or_default();
    let named_conda = project.conda.as_ref().and_then(|name| {
        conda.iter().find(|env| env.file_name().is_some_and(|file| file == name.as_str()))
    });
    if project.conda.is_some() || envs.is_empty() {
        envs.extend(conda.iter().cloned());
    }
    let mut seen = std::collections::HashSet::new();
    envs.retain(|env| seen.insert(env.clone()));
    let mut candidates: Vec<Candidate> =
        envs.iter().filter_map(|env| candidate(folder, env)).collect();
    let uv = folder.join("uv.lock").is_file().then_some("uv.lock");
    let only_poetry = (poetry.len() == 1).then(|| poetry[0].clone());
    let preferred = [
        (project.pyright.clone(), Some(project.pyright_file)),
        (pyenv, Some(".python-version")),
        (named_conda.cloned(), Some("environment.yml")),
        (Some(folder.join(".venv")), uv),
        (Some(folder.join("venv")), None),
        (workspace, Some("uv.lock")),
        (only_poetry, Some("pyproject.toml")),
    ];
    let place = |env: &Path| candidates.iter().position(|candidate| candidate.path == env);
    let implied = preferred.into_iter().find_map(|(env, by)| Some((place(&env?)?, by)));
    let first = (!candidates.is_empty()).then_some((0, None));
    let mut implied = implied.or(first);
    let default = installs.default.map(|at| installs.pythons[at].path.clone());
    let python_version =
        project.pyenv.as_deref().map(numbers).filter(|version| !version.is_empty());
    let pinned = python_version.and_then(|version| {
        let versions = |c: &Candidate| numbers(c.name.trim_start_matches("Python "));
        let has = |c: &&Candidate| versions(c).iter().zip(&version).all(|(a, b)| a == b);
        installs.pythons.iter().filter(|c| !versions(c).is_empty()).find(has)
    });
    let pinned = pinned.map(|python| python.path.clone());
    let known = |python: &Candidate| envs.contains(&python.path);
    candidates.extend(installs.pythons.into_iter().filter(|python| !known(python)));
    if implied.is_none() {
        let place = |env: PathBuf| candidates.iter().position(|c| c.path == env);
        implied = (pinned.and_then(place).map(|at| (at, Some(".python-version"))))
            .or_else(|| Some((default.and_then(place)?, None)));
    }
    let (implied, by) = implied.unzip();
    Contexts { candidates, implied, by: by.flatten().map(str::to_string) }
}

/// The Pythons that are installed for every project.
#[derive(Default)]
struct Installs {
    pythons: Vec<Candidate>,
    /// The place in `pythons` of the one that runs where a project has no environment.
    default: Option<usize>,
}

impl Installs {
    /// Lists the Pythons of the machine whose files are below `root`, without running any.
    ///
    /// - The default is the first Python on `path`, or else pyenv's global version, or else the first of the others
    ///   that the kernel can run on.
    /// - Apple's Python comes last even where `path` has it first. The `PATH` of an app opened from the Dock does.
    /// - The `PATH` picks the default where `path` finds a Python outside a `bin` folder. The shims of mise pick a
    ///   Python by the project.
    /// - Windows lists none. [`BIN`] is the folder of an environment there, and an installed Python lacks that folder.
    fn new(root: &Path, path: Option<&OsStr>, homes: Option<&Homes>, mac: bool) -> Installs {
        if cfg!(windows) {
            return Installs::default();
        }
        let system = root.join("usr");
        let pyenv = homes.and_then(|homes| homes.pyenv.parent());
        let global = pyenv.and_then(|pyenv| {
            let version = std::fs::read_to_string(pyenv.join("version")).ok()?;
            Some(pyenv.join("versions").join(version.split_whitespace().next()?))
        });
        let first = crate::system::program(PYTHON, &[], path);
        let first = first.as_deref().and_then(Path::parent);
        let shims = first.is_some_and(|bin| Some(bin) == pyenv.map(|p| p.join("shims")).as_deref());
        let unknown = first.is_some_and(|bin| !shims && !bin.ends_with(BIN));
        let first = first.filter(|_| !shims && !unknown).and_then(Path::parent);

        let brew = [root.join("opt/homebrew"), root.join("usr/local")];
        let kegs = brew.iter().flat_map(|brew| below(&brew.join("opt")));
        let kegs = kegs.map(|keg| keg.join("Frameworks/Python.framework/Versions/Current"));
        let official = below(&root.join("Library/Frameworks/Python.framework/Versions"));
        let uv = homes.map(|homes| below(&homes.uv)).unwrap_or_default();
        let versions = homes.map(|homes| below(&homes.pyenv)).unwrap_or_default();

        let place = (root, homes, mac);
        let newest = |prefixes: Vec<PathBuf>| {
            let mut installs: Vec<Install> =
                prefixes.iter().filter_map(|prefix| Install::read(prefix, place)).collect();
            installs.sort_by(|a, b| b.minor().cmp(&a.minor()).then_with(|| a.patch_order(b)));
            installs
        };
        let read = |prefix: &Path| Install::read(prefix, place);
        let mut installs: Vec<Install> = Vec::new();
        installs.extend(first.filter(|first| !mac || *first != system).and_then(read));
        installs.extend(global.as_deref().and_then(read));
        installs.extend(brew.iter().filter_map(|brew| read(brew)));
        installs.extend([official, kegs.collect(), uv, versions].into_iter().flat_map(newest));
        installs.extend(read(&system));
        let mut seen = std::collections::HashSet::new();
        installs.retain(|install| seen.insert(install.real.clone()));

        let default = installs.iter().position(|i| i.version.is_empty() || i.minor() >= oldest());
        let pythons = installs.into_iter().map(Install::candidate).collect();
        Installs { pythons, default: default.filter(|_| !unknown) }
    }
}

/// Reads the oldest version that a notebook's kernel runs on.
fn oldest() -> Vec<u32> {
    numbers(crate::features::notebook::OLDEST_PYTHON)
}

/// Splits a version such as `3.12.4` into its numbers.
fn numbers(version: &str) -> Vec<u32> {
    version.split('.').map_while(|part| part.parse().ok()).collect()
}

/// Lists the folders in `folder`.
fn below(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(|path| path.is_dir()).collect()
}

/// A Python that is installed for every project.
struct Install {
    /// The folder whose `bin` has the Python.
    prefix: PathBuf,
    /// The file that the Python links to, or the prefix of a virtual environment.
    real: PathBuf,
    /// Its version as far as its files tell, such as `3.12.4`, `3.12` or nothing.
    version: String,
    /// What installed it, such as `Homebrew`.
    source: String,
}

impl Install {
    /// Reads the Python of the folder `prefix` from the names of its files.
    ///
    /// Apple's `/usr/bin/python3` asks to install the developer tools where the tools are missing. The Python is
    /// left out then, and otherwise has the version of the tools.
    fn read(prefix: &Path, (root, homes, mac): (&Path, Option<&Homes>, bool)) -> Option<Install> {
        let python = prefix.join(BIN).join(PYTHON);
        let file = dunce::canonicalize(&python).ok().filter(|file| file.is_file())?;
        let system = prefix == root.join("usr");
        let version = match is_env(prefix) {
            true => version(prefix)?,
            false if system && mac => developer_version(root)?,
            false => named_version(prefix, &file),
        };
        let within = |folder: Option<&Path>| {
            folder.is_some_and(|folder| {
                let real = dunce::canonicalize(folder);
                prefix.starts_with(folder) || real.is_ok_and(|folder| file.starts_with(folder))
            })
        };
        let official = root.join("Library/Frameworks/Python.framework");
        let source = match () {
            _ if is_env(prefix) => crate::workspace::paths::native(prefix),
            _ if system && mac => "Xcode".into(),
            _ if system => "System".into(),
            _ if file.components().any(|part| part.as_os_str() == "Cellar") => "Homebrew".into(),
            _ if within(homes.map(|homes| &*homes.uv)) => "uv".into(),
            _ if within(homes.map(|homes| &*homes.pyenv)) => "pyenv".into(),
            _ if within(Some(&official)) => "python.org".into(),
            _ => crate::workspace::paths::native(prefix),
        };
        let real = if is_env(prefix) { prefix.to_path_buf() } else { file };
        Some(Install { prefix: prefix.to_path_buf(), real, version, source })
    }

    fn minor(&self) -> Vec<u32> {
        numbers(&self.version).into_iter().take(2).collect()
    }

    /// Orders the installs of one minor version.
    ///
    /// A folder without the patch in its name comes first, because it stays as the patch is upgraded.
    fn patch_order(&self, other: &Install) -> std::cmp::Ordering {
        let patch = |install: &Install| numbers(&install.version).get(2).copied();
        let (left, right) = (patch(self), patch(other));
        left.is_some().cmp(&right.is_some()).then(right.cmp(&left))
    }

    fn candidate(self) -> Candidate {
        let label = |version: &str| format!("Python {version}").trim_end().to_string();
        let minor: Vec<String> = self.minor().iter().map(u32::to_string).collect();
        Candidate {
            installed: is_install(&self.prefix),
            path: self.prefix,
            name: label(&self.version),
            item: label(&minor.join(".")),
            detail: self.source,
        }
    }
}

/// Reads which Python the developer tools below `root` have.
fn developer_version(root: &Path) -> Option<String> {
    let tools =
        [root.join("var/db/xcode_select_link"), root.join("Library/Developer/CommandLineTools")];
    tools.iter().find_map(|tools| {
        let current = tools.join("Library/Frameworks/Python3.framework/Versions/Current");
        let version = dunce::canonicalize(current).ok()?;
        Some(version.file_name()?.to_string_lossy().into_owned())
    })
}

/// Finds a version in the name of the folder `prefix`, or else of the file `python` that it runs.
///
/// uv names a folder as `cpython-3.12.4-macos-aarch64-none`, and pyenv as `3.12.4`.
fn named_version(prefix: &Path, python: &Path) -> String {
    let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (folder, file) = (name(prefix), name(python));
    let folder = folder.strip_prefix("cpython-").unwrap_or(&folder);
    let folder = folder.split(['-', '+']).next().unwrap_or_default();
    let versions = [folder, file.strip_prefix("python").unwrap_or_default()];
    let version = versions.into_iter().find(|v| numbers(v).len() > 1);
    version.unwrap_or_default().to_string()
}

/// Whether every project on the machine shares the Python in `env`.
fn is_install(env: &Path) -> bool {
    !is_env(env)
}

/// The names and settings in a project's files that point to its environment.
#[derive(Default)]
struct Project {
    /// The environment that pyright's settings name, and the file that names it.
    pyright: Option<PathBuf>,
    pyright_file: &'static str,
    /// The name in `.python-version`.
    pyenv: Option<String>,
    /// The name in `environment.yml`.
    conda: Option<String>,
    /// The name of a Poetry project.
    poetry: Option<String>,
}

impl Project {
    fn read(folder: &Path) -> Project {
        let text = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        let pyproject: toml::Table =
            text("pyproject.toml").and_then(|text| text.parse().ok()).unwrap_or_default();
        let table = |path: &[&str]| {
            path.iter().try_fold(&pyproject, |table, key| table.get(*key)?.as_table())
        };
        let pyright_json: Option<serde_json::Value> =
            text("pyrightconfig.json").and_then(|text| crate::system::jsonc::parse(&text).ok());
        // A `pyrightconfig.json` takes the place of the settings in `pyproject.toml`, as pyright reads them.
        let pyright_toml = table(&["tool", "pyright"]);
        let pyright_setting = |key: &str| match &pyright_json {
            Some(json) => json.get(key)?.as_str().map(str::to_string),
            None => setting(pyright_toml, key),
        };
        let pyright_file = match pyright_json {
            Some(_) => "pyrightconfig.json",
            None => "pyproject.toml",
        };
        let pyright = pyright_setting("venv").map(|venv| {
            folder.join(pyright_setting("venvPath").unwrap_or_else(|| ".".into())).join(venv)
        });
        let first_word = |text: String| {
            let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'));
            line?.split_whitespace().next().map(str::to_string)
        };
        let yaml_name = |text: String| {
            let line = text.lines().find_map(|line| line.strip_prefix("name:"))?;
            Some(line.trim().trim_matches(['"', '\'']).to_string()).filter(|n| !n.is_empty())
        };
        let poetry_name = setting(table(&["tool", "poetry"]), "name")
            .or_else(|| setting(table(&["project"]), "name"));
        let poetry_used =
            table(&["tool", "poetry"]).is_some() || folder.join("poetry.lock").is_file();
        Project {
            pyright,
            pyright_file,
            pyenv: text(".python-version").and_then(first_word),
            conda: text("environment.yml").or_else(|| text("environment.yaml")).and_then(yaml_name),
            poetry: poetry_name.filter(|_| poetry_used),
        }
    }

    /// Lists the environments of the project in Poetry's cache `poetry`.
    fn poetry(&self, poetry: &Path) -> Vec<PathBuf> {
        let Some(name) = &self.poetry else { return Vec::new() };
        let prefix: String =
            name.to_lowercase().replace([' ', '$', '`', '!', '*', '@', '"', '\\'], "_");
        let prefix = format!("{}-", prefix.chars().take(42).collect::<String>());
        let ours = |file: &str| {
            let rest = file.strip_prefix(&prefix)?;
            rest.get(8..)?.strip_prefix("-py").filter(|version| !version.is_empty()).map(|_| ())
        };
        let entries = std::fs::read_dir(poetry).into_iter().flatten().flatten();
        let mut envs: Vec<PathBuf> = entries
            .filter(|entry| entry.file_name().to_str().and_then(ours).is_some())
            .map(|entry| entry.path())
            .collect();
        envs.sort();
        envs
    }
}

/// Reads the text of `key` in `table`.
fn setting(table: Option<&toml::Table>, key: &str) -> Option<String> {
    Some(table?.get(key)?.as_str()?.to_string())
}

/// Whether `dir` is an environment.
fn is_env(dir: &Path) -> bool {
    dir.join("pyvenv.cfg").is_file() || dir.join("conda-meta").is_dir()
}

/// Walks up from `folder` to the nearest `uv.lock` and gives the `.venv` there.
fn workspace(folder: &Path) -> Option<PathBuf> {
    let root = folder.ancestors().skip(1).take(UP).find(|above| above.join("uv.lock").is_file())?;
    Some(root.join(".venv")).filter(|env| is_env(env))
}

/// Lists conda's environments from the file `list`.
fn conda(list: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|env| is_env(env))
        .collect()
}

/// Describes the environment at `env` of the project in `folder`.
///
/// The name is the path in `folder`, such as `services/api/.venv` or `../../.venv` for a workspace's. Elsewhere the
/// name is the last part of the path, such as `ml`.
fn candidate(folder: &Path, env: &Path) -> Option<Candidate> {
    let version = version(env)?;
    let file = env.file_name().unwrap_or(env.as_os_str()).to_string_lossy();
    let name = match env.strip_prefix(folder) {
        Ok(rest) => FilePath::from(rest).to_string(),
        Err(_) => {
            let up = folder.ancestors().position(|above| Some(above) == env.parent());
            format!("{}{file}", "../".repeat(up.unwrap_or(0)))
        }
    };
    let minor = version.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
    let item = if minor.is_empty() { name.clone() } else { format!("{name} ({minor})") };
    Some(Candidate {
        path: env.to_path_buf(),
        name,
        item,
        detail: version,
        installed: is_install(env),
    })
}

/// Reads the Python version of the environment `env`, such as `3.12.4`.
///
/// - A virtual environment's is in its `pyvenv.cfg`.
/// - A conda environment's is in the name of its record of Python in `conda-meta`.
/// - Any other folder with Python among its programs has the one that [`named_version`] finds, or an empty one.
///   On Windows that Python may be in the folder itself, as pyenv-win and conda keep it.
/// - A folder without Python has none.
fn version(env: &Path) -> Option<String> {
    let release = |text: &str| text.splitn(4, '.').take(3).collect::<Vec<_>>().join(".");
    if let Ok(text) = std::fs::read_to_string(env.join("pyvenv.cfg")) {
        let version = text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            matches!(key.trim(), "version" | "version_info").then(|| release(value.trim()))
        });
        return Some(version.unwrap_or_default());
    }
    if let Ok(records) = std::fs::read_dir(env.join("conda-meta")) {
        let names =
            records.flatten().map(|record| record.file_name().to_string_lossy().into_owned());
        let python = names
            .into_iter()
            .find_map(|name| Some(name.strip_prefix("python-")?.split('-').next()?.to_string()));
        return Some(
            python
                .filter(|v| v.starts_with(char::is_numeric))
                .map(|v| release(&v))
                .unwrap_or_default(),
        );
    }
    let bins = [env.join(BIN), env.to_path_buf()];
    let bins = if cfg!(windows) { &bins[..] } else { &bins[..1] };
    let python =
        ["python", PYTHON].iter().find_map(|name| crate::system::program(name, bins, None))?;
    let real = dunce::canonicalize(&python).unwrap_or(python);
    Some(named_version(env, &real))
}

/// Runs a process in `env` as the environment's own activation would.
///
/// A virtual environment is named by `VIRTUAL_ENV` and a conda one by `CONDA_PREFIX`, as each tool expects.
fn launch(env: &Path) -> Launch {
    launch_on(env, &crate::system::search_path::path().unwrap_or_default())
}

/// Runs a process in `env` where the editor's `PATH` is `path`.
///
/// An installed Python that `path` finds already needs no other, which would reorder the programs of the machine.
fn launch_on(env: &Path, path: &OsStr) -> Launch {
    let first = crate::system::program(PYTHON, &[], Some(path));
    if is_install(env) && first == Some(env.join(BIN).join(PYTHON)) {
        return Launch::default();
    }
    let path =
        std::env::join_paths(std::iter::once(env.join(BIN)).chain(std::env::split_paths(path)));
    let path = path.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
    let mut vars = vec![("PATH".to_string(), path)];
    let key = match () {
        _ if env.join("pyvenv.cfg").is_file() => Some("VIRTUAL_ENV"),
        _ if env.join("conda-meta").is_dir() => Some("CONDA_PREFIX"),
        _ => None,
    };
    vars.extend(key.map(|key| (key.to_string(), crate::workspace::paths::native(env))));
    Launch { args: Vec::new(), env: vars }
}

fn uses(uses: &Uses) -> Option<String> {
    let tools = uses.server.into_iter().chain(["pytest"]).chain(uses.formatter);
    let tools: Vec<String> = tools.map(|tool| format!("`{tool}`")).collect();
    let list = match &tools[..] {
        [] => return None,
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    Some(format!("Runs {list} from `{}`", uses.context))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    fn venv(env: &Path, version: &str) {
        std::fs::create_dir_all(env.join("lib/site-packages/pkg")).unwrap();
        std::fs::write(env.join("pyvenv.cfg"), format!("home = /x\nversion = {version}\n"))
            .unwrap();
    }

    fn names(envs: &Contexts) -> Vec<&str> {
        envs.candidates.iter().map(|c| c.name.as_str()).collect()
    }

    fn implied(envs: &Contexts) -> (&str, Option<&str>) {
        (envs.candidates[envs.implied.unwrap()].name.as_str(), envs.by.as_deref())
    }

    #[test]
    fn a_project_implies_its_dot_venv_among_every_environment_below_it() {
        let root = folder("python-below", &[("uv.lock", "")]);
        for (env, version) in
            [(".venv", "3.12.4"), ("venv-ml", "3.10.14"), ("services/api/.venv", "3.11.9")]
        {
            venv(&root.join(env), version);
        }
        let envs = search(&root, None, Installs::default());
        assert_eq!(names(&envs), [".venv", "services/api/.venv", "venv-ml"]);
        assert_eq!(envs.candidates[0].item, ".venv (3.12)");
        assert_eq!(implied(&envs), (".venv", Some("uv.lock")));
    }

    #[test]
    fn a_member_of_a_uv_workspace_implies_the_dot_venv_of_the_workspace() {
        let root = folder("python-workspace", &[("uv.lock", "")]);
        venv(&root.join(".venv"), "3.13.1");
        let member = root.join("packages/api");
        std::fs::create_dir_all(&member).unwrap();
        let envs = search(&member, None, Installs::default());
        assert_eq!(implied(&envs), ("../../.venv", Some("uv.lock")));
    }

    #[test]
    fn pyrights_venv_is_implied_over_the_dot_venv() {
        let config = "{\n  // The project's own environment.\n  \"venvPath\": \"envs\",\n  \"venv\": \"dev\"\n}";
        let root = folder("python-pyright", &[("pyrightconfig.json", config)]);
        venv(&root.join(".venv"), "3.12.4");
        venv(&root.join("envs/dev"), "3.11.2");
        assert_eq!(
            implied(&search(&root, None, Installs::default())),
            ("envs/dev", Some("pyrightconfig.json"))
        );
    }

    #[test]
    fn environments_that_tools_keep_outside_the_project_are_found_by_the_projects_files() {
        let pyproject = "[tool.poetry]\nname = \"Shop\"\n";
        let root = folder("python-homes", &[("shop/pyproject.toml", pyproject)]);
        let project = root.join("shop");
        let homes = Homes {
            pyenv: root.join("pyenv/versions"),
            poetry: root.join("poetry"),
            conda: root.join("conda/environments.txt"),
            uv: root.join("uv"),
        };
        venv(&root.join("poetry/shop-AbCd1234-py3.12"), "3.12.4");
        venv(&root.join("poetry/shopping-AbCd1234-py3.12"), "3.12.4");
        venv(&root.join("poetry/shop-AbCd123é-py3.12"), "3.12.4");
        let envs = search(&project, Some(&homes), Installs::default());
        assert_eq!(names(&envs), ["shop-AbCd1234-py3.12"]);
        assert_eq!(implied(&envs), ("shop-AbCd1234-py3.12", Some("pyproject.toml")));

        let bin = root.join("pyenv/versions/shop-dev").join(BIN);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(format!("python{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
        std::fs::write(project.join(".python-version"), "shop-dev\n").unwrap();
        assert_eq!(
            implied(&search(&project, Some(&homes), Installs::default())),
            ("shop-dev", Some(".python-version"))
        );

        let ml = root.join("conda/envs/ml");
        std::fs::create_dir_all(ml.join("conda-meta")).unwrap();
        std::fs::write(ml.join("conda-meta/python-3.11.5-h123_0.json"), "{}").unwrap();
        std::fs::write(&homes.conda, format!("{}\n", crate::workspace::paths::native(&ml)))
            .unwrap();
        std::fs::write(project.join("environment.yml"), "name: ml\ndependencies: []\n").unwrap();
        std::fs::remove_file(project.join(".python-version")).unwrap();
        let envs = search(&project, Some(&homes), Installs::default());
        assert_eq!(implied(&envs), ("ml", Some("environment.yml")));
        assert_eq!(envs.candidates[envs.implied.unwrap()].item, "ml (3.11)");
    }

    #[test]
    fn a_conda_environment_is_launched_as_conda_prefix_and_a_virtual_one_as_virtual_env() {
        let root = folder("python-launch", &[]);
        venv(&root.join(".venv"), "3.12.4");
        std::fs::create_dir_all(root.join("conda/conda-meta")).unwrap();
        let var = |env: &Path| {
            let launch = launch(env);
            launch.env.into_iter().map(|(key, _)| key).find(|key| key != "PATH")
        };
        assert_eq!(var(&root.join(".venv")).as_deref(), Some("VIRTUAL_ENV"));
        assert_eq!(var(&root.join("conda")).as_deref(), Some("CONDA_PREFIX"));
    }

    #[test]
    fn the_card_names_the_tools_that_run_from_the_environment() {
        let uses =
            Uses { module: "", context: ".venv", server: Some("ty"), formatter: Some("ruff") };
        assert_eq!(super::uses(&uses).unwrap(), "Runs `ty`, `pytest` and `ruff` from `.venv`");
    }

    /// Links `python3` of the folder `prefix` to a file `real` below `root`.
    #[cfg(unix)]
    fn python(root: &Path, prefix: &str, real: &str) {
        let (link, real) = (root.join(prefix).join("bin/python3"), root.join(real));
        for file in [&link, &real] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        }
        std::fs::write(&real, "").unwrap();
        if link != real {
            std::os::unix::fs::symlink(&real, &link).unwrap();
        }
    }

    #[cfg(unix)]
    fn homes(root: &Path) -> Homes {
        Homes {
            pyenv: root.join("home/.pyenv/versions"),
            poetry: root.join("home/poetry"),
            conda: root.join("home/conda.txt"),
            uv: root.join("home/uv/python"),
        }
    }

    /// Lists the Pythons below `root` where the folders `path` are on the `PATH`.
    #[cfg(unix)]
    fn installs(root: &Path, path: &[&str], mac: bool) -> Installs {
        let path = std::env::join_paths(path.iter().map(|dir| root.join(dir))).unwrap();
        Installs::new(root, Some(&path), Some(&homes(root)), mac)
    }

    #[cfg(unix)]
    fn rows(installs: &Installs) -> Vec<(&str, &str)> {
        installs.pythons.iter().map(|c| (c.name.as_str(), c.detail.as_str())).collect()
    }

    #[cfg(unix)]
    fn default(installs: &Installs) -> Option<&str> {
        Some(installs.pythons.get(installs.default?)?.name.as_str())
    }

    #[cfg(unix)]
    fn mac(name: &str) -> PathBuf {
        let root = folder(name, &[]);
        python(&root, "opt/homebrew", "opt/homebrew/Cellar/python@3.15/3.15.3/bin/python3.15");
        let keg = "opt/homebrew/opt/python@3.14/Frameworks/Python.framework/Versions/Current";
        python(&root, keg, "opt/homebrew/Cellar/python@3.14/3.14.8/bin/python3.14");
        python(&root, "usr", "usr/bin/python3");
        root
    }

    #[cfg(unix)]
    fn developer_tools(root: &Path) {
        let versions =
            "Library/Developer/CommandLineTools/Library/Frameworks/Python3.framework/Versions";
        std::fs::create_dir_all(root.join(versions).join("3.9")).unwrap();
        std::os::unix::fs::symlink("3.9", root.join(versions).join("Current")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_mac_app_with_the_docks_path_runs_homebrews_python_over_apples() {
        let root = mac("python-dock");
        developer_tools(&root);
        let found = installs(&root, &["usr/bin", "bin"], true);
        let names =
            [("Python 3.15", "Homebrew"), ("Python 3.14", "Homebrew"), ("Python 3.9", "Xcode")];
        assert_eq!(rows(&found), names);
        assert_eq!(default(&found), Some("Python 3.15"));
    }

    #[cfg(unix)]
    #[test]
    fn apples_python_is_left_out_until_the_developer_tools_are_installed() {
        let root = folder("python-no-tools", &[]);
        python(&root, "usr", "usr/bin/python3");
        assert_eq!(rows(&installs(&root, &["usr/bin"], true)), []);
        developer_tools(&root);
        let found = installs(&root, &["usr/bin"], true);
        assert_eq!(default(&found), Some("Python 3.9"));
    }

    #[cfg(unix)]
    #[test]
    fn the_python_first_on_the_path_is_the_default_unless_it_is_too_old() {
        let root = mac("python-path");
        python(&root, "home/tools", "home/tools/bin/python3.12");
        python(&root, "home/old", "home/old/bin/python3.7");
        assert_eq!(default(&installs(&root, &["home/tools/bin"], true)), Some("Python 3.12"));
        let old = installs(&root, &["home/old/bin"], true);
        assert_eq!(default(&old), Some("Python 3.15"));
        assert!(rows(&old).iter().any(|(name, _)| *name == "Python 3.7"));
        assert_eq!(default(&installs(&root, &["usr/bin"], false)), Some("Python"), "Linux");
    }

    #[cfg(unix)]
    #[test]
    fn a_python_on_the_path_outside_a_bin_folder_is_left_to_the_path() {
        let root = mac("python-shims");
        std::fs::create_dir_all(root.join("home/mise/shims")).unwrap();
        std::fs::write(root.join("home/mise/shims/python3"), "").unwrap();
        assert_eq!(default(&installs(&root, &["home/mise/shims"], true)), None);
    }

    #[cfg(unix)]
    #[test]
    fn pyenvs_shims_stand_for_its_global_version() {
        let root = mac("python-pyenv");
        for version in ["3.11.9", "3.13.1"] {
            let prefix = format!("home/.pyenv/versions/{version}");
            python(&root, &prefix, &format!("{prefix}/bin/python3.{}", &version[2..4]));
        }
        std::fs::create_dir_all(root.join("home/.pyenv/shims")).unwrap();
        std::fs::write(root.join("home/.pyenv/shims/python3"), "").unwrap();
        std::fs::write(root.join("home/.pyenv/version"), "3.11.9\n").unwrap();
        let found = installs(&root, &["home/.pyenv/shims"], true);
        assert_eq!(default(&found), Some("Python 3.11.9"));
        assert!(rows(&found).contains(&("Python 3.13.1", "pyenv")));
    }

    #[cfg(unix)]
    #[test]
    fn a_python_found_by_two_folders_is_listed_once_newest_first() {
        let root = folder("python-uv", &[]);
        for version in ["3.9.25", "3.12.16"] {
            let minor = version.rsplit_once('.').unwrap().0;
            let real = format!("home/uv/python/cpython-{version}-macos-aarch64-none");
            python(&root, &real, &format!("{real}/bin/python{minor}"));
            let alias = root.join(format!("home/uv/python/cpython-{minor}-macos-aarch64-none"));
            std::os::unix::fs::symlink(root.join(real), alias).unwrap();
        }
        let found = installs(&root, &[], true);
        assert_eq!(rows(&found), [("Python 3.12", "uv"), ("Python 3.9", "uv")]);
        assert_eq!(default(&found), Some("Python 3.12"));
    }

    #[cfg(unix)]
    #[test]
    fn a_project_implies_an_installed_python_only_where_it_has_no_environment() {
        let root = mac("python-implied");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let look = || search(&project, None, installs(&root, &["usr/bin"], true));
        assert_eq!(implied(&look()), ("Python 3.15", None));
        std::fs::write(project.join(".python-version"), "3.14\n").unwrap();
        assert_eq!(implied(&look()), ("Python 3.14", Some(".python-version")));
        venv(&project.join("ml"), "3.12.4");
        assert_eq!(implied(&look()), ("ml", None));
        assert_eq!(names(&look()), ["ml", "Python 3.15", "Python 3.14"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_installed_python_runs_python_and_leaves_other_tools_to_the_path() {
        let root = mac("python-tools");
        let (brew, path) = (root.join("opt/homebrew"), root.join("home/bin"));
        std::fs::create_dir_all(&path).unwrap();
        for file in [
            brew.join("bin/ruff"),
            brew.join("bin/pytest"),
            path.join("ruff"),
            path.join("python3"),
        ] {
            std::fs::write(file, "").unwrap();
        }
        let program = |name| {
            let place = (&*root, Some(&*brew));
            PathBuf::from(
                &crate::filetype::Kind::Python.resolve(place, &[name], Some(path.as_os_str()))[0],
            )
        };
        assert_eq!(program("python3"), brew.join("bin/python3"));
        assert_eq!(program("ruff"), path.join("ruff"));
        assert_eq!(program("pytest"), brew.join("bin/pytest"));
    }

    #[cfg(unix)]
    #[test]
    fn an_installed_python_that_the_path_finds_leaves_the_path_as_it_is() {
        let root = mac("python-same-path");
        let brew = root.join("opt/homebrew");
        let path = std::env::join_paths([root.join("home/bin"), brew.join("bin")]).unwrap();
        assert_eq!(launch_on(&brew, &path).env, []);
        let dock = std::env::join_paths([root.join("usr/bin")]).unwrap();
        let env = launch_on(&brew, &dock).env;
        assert_eq!(std::env::split_paths(&env[0].1).next(), Some(brew.join("bin")));
    }
}
