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

use std::path::{Path, PathBuf};

use crate::filetype::context::{Candidate, Context, Found, Launch, Other, Uses, folders_below};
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
    uses,
    other: Some(Other { label: "Other folder…", candidate }),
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
        Some(Homes { pyenv, poetry, conda: home.join(".conda/environments.txt") })
    }
}

fn find(folder: &Path, _: &Path) -> Found {
    search(folder, Homes::new().as_ref())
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
fn search(folder: &Path, homes: Option<&Homes>) -> Found {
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
    let candidates: Vec<Candidate> = envs.iter().filter_map(|env| candidate(folder, env)).collect();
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
    let (implied, by) = implied.or(first).unzip();
    Found { candidates, implied, by: by.flatten().map(str::to_string) }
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
    Some(Candidate { path: env.to_path_buf(), name, item, detail: version })
}

/// Reads the Python version of the environment `env`, such as `3.12.4`.
///
/// - A virtual environment's is in its `pyvenv.cfg`.
/// - A conda environment's is in the name of its record of Python in `conda-meta`.
/// - Any other folder with Python among its programs has an empty one, as a version that pyenv installed does.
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
    crate::system::program("python", bins, None).map(|_| String::new())
}

/// Runs a process in `env` as the environment's own activation would.
///
/// A virtual environment is named by `VIRTUAL_ENV` and a conda one by `CONDA_PREFIX`, as each tool expects.
fn launch(env: &Path) -> Launch {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(env.join(BIN)).chain(std::env::split_paths(&path)));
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

    fn names(found: &Found) -> Vec<&str> {
        found.candidates.iter().map(|c| c.name.as_str()).collect()
    }

    fn implied(found: &Found) -> (&str, Option<&str>) {
        (found.candidates[found.implied.unwrap()].name.as_str(), found.by.as_deref())
    }

    #[test]
    fn a_project_implies_its_dot_venv_among_every_environment_below_it() {
        let root = folder("python-below", &[("uv.lock", "")]);
        for (env, version) in
            [(".venv", "3.12.4"), ("venv-ml", "3.10.14"), ("services/api/.venv", "3.11.9")]
        {
            venv(&root.join(env), version);
        }
        let found = search(&root, None);
        assert_eq!(names(&found), [".venv", "services/api/.venv", "venv-ml"]);
        assert_eq!(found.candidates[0].item, ".venv (3.12)");
        assert_eq!(implied(&found), (".venv", Some("uv.lock")));
    }

    #[test]
    fn a_member_of_a_uv_workspace_implies_the_dot_venv_of_the_workspace() {
        let root = folder("python-workspace", &[("uv.lock", "")]);
        venv(&root.join(".venv"), "3.13.1");
        let member = root.join("packages/api");
        std::fs::create_dir_all(&member).unwrap();
        let found = search(&member, None);
        assert_eq!(implied(&found), ("../../.venv", Some("uv.lock")));
    }

    #[test]
    fn pyrights_venv_is_implied_over_the_dot_venv() {
        let config = "{\n  // The project's own environment.\n  \"venvPath\": \"envs\",\n  \"venv\": \"dev\"\n}";
        let root = folder("python-pyright", &[("pyrightconfig.json", config)]);
        venv(&root.join(".venv"), "3.12.4");
        venv(&root.join("envs/dev"), "3.11.2");
        assert_eq!(implied(&search(&root, None)), ("envs/dev", Some("pyrightconfig.json")));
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
        };
        venv(&root.join("poetry/shop-AbCd1234-py3.12"), "3.12.4");
        venv(&root.join("poetry/shopping-AbCd1234-py3.12"), "3.12.4");
        venv(&root.join("poetry/shop-AbCd123é-py3.12"), "3.12.4");
        let found = search(&project, Some(&homes));
        assert_eq!(names(&found), ["shop-AbCd1234-py3.12"]);
        assert_eq!(implied(&found), ("shop-AbCd1234-py3.12", Some("pyproject.toml")));

        let bin = root.join("pyenv/versions/shop-dev").join(BIN);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(format!("python{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
        std::fs::write(project.join(".python-version"), "shop-dev\n").unwrap();
        assert_eq!(implied(&search(&project, Some(&homes))), ("shop-dev", Some(".python-version")));

        let ml = root.join("conda/envs/ml");
        std::fs::create_dir_all(ml.join("conda-meta")).unwrap();
        std::fs::write(ml.join("conda-meta/python-3.11.5-h123_0.json"), "{}").unwrap();
        std::fs::write(&homes.conda, format!("{}\n", crate::workspace::paths::native(&ml)))
            .unwrap();
        std::fs::write(project.join("environment.yml"), "name: ml\ndependencies: []\n").unwrap();
        std::fs::remove_file(project.join(".python-version")).unwrap();
        let found = search(&project, Some(&homes));
        assert_eq!(implied(&found), ("ml", Some("environment.yml")));
        assert_eq!(found.candidates[found.implied.unwrap()].item, "ml (3.11)");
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
}
