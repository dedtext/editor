//! The container engine on `PATH`.

use std::ffi::OsStr;
use std::path::Path;

use crate::system::installed;

/// The engines that are looked for on `PATH`, in the order that one is chosen where several are installed.
const ENGINES: [&str; 3] = ["docker", "podman", "nerdctl"];

/// The names that Compose looks for in a folder, in the order that it takes the first that exists.
const DEFAULTS: [&str; 4] =
    ["compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml"];

/// Why a container's key cannot run.
pub(crate) fn no_engine() -> String {
    format!("No container engine is installed, such as `{}`", ENGINES.join("`, `"))
}
/// A container engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Engine(pub(crate) &'static str);

impl Engine {
    /// The engine to use among those in the folders of `path`.
    ///
    /// `DOCKER_HOST` picks docker and `CONTAINER_HOST` picks podman where that one is installed, as `hosts` says of
    /// each. Otherwise the first of [`ENGINES`] that is installed is used.
    pub(crate) fn find(path: Option<&OsStr>, hosts: (bool, bool)) -> Option<Engine> {
        let preferred = match hosts {
            (true, _) => "docker",
            (_, true) => "podman",
            _ => "",
        };
        let found = installed(&ENGINES, path);
        found.iter().find(|&&name| name == preferred).or(found.first()).map(|&name| Engine(name))
    }

    /// Detects the engine of this process's `PATH`, `DOCKER_HOST` and `CONTAINER_HOST`.
    pub(crate) fn here() -> Option<Engine> {
        let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Engine::find(
            crate::system::search_path::path().as_deref(),
            (set("DOCKER_HOST"), set("CONTAINER_HOST")),
        )
    }

    /// The arguments that start a Compose command for the file `name` in the folder `dir`.
    pub(crate) fn compose(self, dir: &Path, name: &str) -> Vec<String> {
        let mut args = vec!["compose".to_string()];
        args.extend(files(dir, name));
        args
    }

    /// Whether `engine events` takes the filters that the watch of a project passes.
    pub(crate) fn filters_events(self) -> bool {
        self.0 != "nerdctl"
    }
}
/// The `-f` arguments that pick the Compose file `name` in the folder `dir`.
///
/// None are given where Compose would take the file by itself, because a `-f` stops it from merging the folder's
/// override file. That is the case for the first of [`DEFAULTS`] in the folder and for an override file of it.
fn files(dir: &Path, name: &str) -> Vec<String> {
    let first = DEFAULTS.iter().find(|default| dir.join(default).is_file());
    let overrides = |base: &str| {
        let (stem, extension) = base.rsplit_once('.').unwrap_or((base, ""));
        format!("{stem}.override.{extension}")
    };
    let found = first.is_some_and(|&base| name == base || name == overrides(base));
    if found { Vec::new() } else { vec!["-f".to_string(), name.to_string()] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    #[test]
    fn the_engine_is_the_first_installed_unless_a_host_variable_names_another() {
        let path = |names: &[&str]| crate::testing::programs("engines", names).into_os_string();
        let engine = |names: &[&str], hosts| Engine::find(Some(&path(names)), hosts).map(|e| e.0);
        assert_eq!(engine(&[], (false, false)), None);
        assert_eq!(engine(&["nerdctl", "podman"], (false, false)), Some("podman"));
        assert_eq!(engine(&["docker", "podman"], (false, false)), Some("docker"));
        assert_eq!(engine(&["docker", "podman"], (false, true)), Some("podman"));
        assert_eq!(engine(&["podman"], (true, false)), Some("podman"));
        assert_eq!(Engine::find(None, (false, false)), None);
    }

    #[test]
    fn a_compose_file_is_passed_by_f_only_where_compose_would_not_take_it_by_itself() {
        let names = ["compose.yaml", "docker-compose.yml", "compose.prod.yaml"];
        let dir = folder("files", &names.map(|name| (name, "services: {}\n")));
        let f = |name: &str| vec!["-f".to_string(), name.to_string()];
        assert_eq!(files(&dir, "compose.yaml"), Vec::<String>::new());
        assert_eq!(files(&dir, "compose.override.yaml"), Vec::<String>::new());
        assert_eq!(files(&dir, "docker-compose.yml"), f("docker-compose.yml"));
        assert_eq!(files(&dir, "compose.prod.yaml"), f("compose.prod.yaml"));
    }
}
