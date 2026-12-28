//! What the services of an open Compose file are doing.
//!
//! This module only adds to a file that works without it. Where no engine is on `PATH`, or the engine's daemon does
//! not answer, it does not show or say anything. It asks the engine again only when something could have changed:
//!
//!   - the file is first drawn, or saved;
//!   - the window comes to the front;
//!   - the engine reports an event of one of the project's containers, or a run of the file ends.
use std::collections::{BTreeMap, HashMap};
use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, Instant};

use ui::RunState;
use ui::code::{CodeEditor, LineKey};

use crate::document::{Doc, DocId};
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::system::engine::Engine;
use crate::system::work::{self, Outcome, Stdin, Work};
use crate::system::{Revision, Seen};
use crate::window::{Extension, Window};
use crate::workspace::FilePath;
use crate::workspace::paths;

/// The least time between two asks for the state of one file's services, however many events arrive.
const SETTLE: Duration = Duration::from_secs(1);

/// Picks the Compose project name for the file `text` in the folder `dir`.
///
/// Compose takes `COMPOSE_PROJECT_NAME` first, as `variable` gives it, then a top-level `name:`, then the folder's name.
/// It keeps only lowercase letters, digits, `-` and `_`. A name that interpolates a variable is not read.
pub(crate) fn project(text: &str, dir: &Path, variable: Option<String>) -> String {
    let top = text.lines().find_map(|line| {
        let value = line.strip_prefix("name:")?.split(" #").next()?.trim();
        let value = value.trim_matches(['"', '\'']);
        (!value.is_empty() && !value.contains('$')).then(|| value.to_string())
    });
    let folder = || dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = variable.filter(|n| !n.is_empty()).or(top).unwrap_or_else(folder);
    let allowed = |c: &char| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || *c == '_';
    name.to_ascii_lowercase().chars().filter(allowed).collect()
}

/// The state of a service's containers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Service {
    /// Such as `running`, `exited` or `created`.
    pub(crate) state: String,
    /// The state that the service's health check reports, such as `healthy`.
    pub(crate) health: String,
    pub(crate) exit_code: i64,
    /// Each published port, such as `localhost:8080 → 80`.
    pub(crate) ports: Vec<String>,
}

impl Service {
    /// Chooses the state that the service's key shows.
    ///
    /// A service that exited by a signal and a container whose health check is starting are ready.
    pub(crate) fn run_state(&self) -> RunState {
        match self.state.as_str() {
            "running" if self.health == "unhealthy" => RunState::Failed,
            "running" if self.health == "starting" => RunState::Ready,
            "running" => RunState::Passed,
            "restarting" | "dead" => RunState::Failed,
            "exited" if ![0, 130, 137, 143].contains(&self.exit_code) => RunState::Failed,
            _ => RunState::Ready,
        }
    }

    /// Its state in words, such as `Running · healthy · localhost:8080 → 80` or `Exited (1)`.
    pub(crate) fn note(&self) -> String {
        let mut state = capitalized(&self.state);
        if self.state == "exited" {
            state = format!("{state} ({})", self.exit_code);
        }
        let parts =
            [state].into_iter().chain((!self.health.is_empty()).then(|| self.health.clone()));
        parts.chain(self.ports.iter().cloned()).collect::<Vec<_>>().join(" · ")
    }

    /// Ranks how far along a container in `state` is.
    fn rank(state: &str) -> u8 {
        match state {
            "running" => 4,
            "restarting" => 3,
            "paused" => 2,
            "created" => 1,
            _ => 0,
        }
    }
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Reads the services that `compose ps --format json` printed.
///
/// Docker's Compose prints an array or one object a line, depending on its version. A Podman listing names each
/// service in the labels, and says its health only in the status, such as `Up 3 minutes (healthy)`.
pub(crate) fn services(printed: &str) -> Option<BTreeMap<String, Service>> {
    let printed = printed.trim();
    let containers: Vec<serde_json::Value> = match printed.starts_with('[') {
        true => serde_json::from_str(printed).ok()?,
        false => printed.lines().map(serde_json::from_str).collect::<Result<_, _>>().ok()?,
    };
    let mut found: BTreeMap<String, Service> = BTreeMap::new();
    for container in &containers {
        let text = |key: &str| container.get(key).and_then(|v| v.as_str()).unwrap_or_default();
        let label = container.get("Labels").and_then(|l| match l {
            serde_json::Value::Object(labels) => {
                labels.get("com.docker.compose.service")?.as_str().map(String::from)
            }
            serde_json::Value::String(labels) => labels
                .split(',')
                .find_map(|pair| pair.strip_prefix("com.docker.compose.service="))
                .map(String::from),
            _ => None,
        });
        let name = Some(text("Service").to_string()).filter(|s| !s.is_empty()).or(label);
        let Some(name) = name else { continue };
        let status = text("Status");
        let health = match text("Health") {
            "" if status.contains("(unhealthy)") => "unhealthy",
            "" if status.contains("(healthy)") => "healthy",
            "" if status.contains("(health: starting)") => "starting",
            health => health,
        };
        let service = Service {
            state: text("State").to_ascii_lowercase(),
            health: health.to_string(),
            exit_code: container.get("ExitCode").and_then(serde_json::Value::as_i64).unwrap_or(0),
            ports: ports(container),
        };
        let further = |was: &Service| Service::rank(&service.state) > Service::rank(&was.state);
        if found.get(&name).is_none_or(further) {
            found.insert(name, service);
        }
    }
    Some(found)
}

/// Lists the published ports of `container` as Docker's Compose lists them.
fn ports(container: &serde_json::Value) -> Vec<String> {
    let publishers = container.get("Publishers").and_then(|p| p.as_array());
    let mut ports: Vec<String> = (publishers.into_iter().flatten())
        .filter_map(|p| {
            let published = p.get("PublishedPort")?.as_u64().filter(|&port| port > 0)?;
            let target = p.get("TargetPort")?.as_u64()?;
            Some(format!("localhost:{published} → {target}"))
        })
        .collect();
    // Docker lists a port once for IPv4 and once for IPv6.
    ports.dedup();
    ports
}

/// The watch of one Compose file's services.
#[derive(Default)]
pub(crate) struct Watch {
    /// The path of the file that it watches the project of.
    path: FilePath,
    engine: Option<Engine>,
    /// The services from the last ask that was answered.
    pub(crate) services: Option<BTreeMap<String, Service>>,
    services_query: Option<Work<String>>,
    /// The engine's events of the project's containers.
    events: Option<Work<()>>,
    /// Whether the services may have changed since the last ask.
    stale: bool,
    queried_at: Option<Instant>,
    /// Whether the file was dirty and a run of it was going, in the last frame.
    was: (bool, bool),
}

/// The watches of the open Compose files, and whether the window was in front in the last frame.
#[derive(Default)]
pub(crate) struct Containers {
    watches: HashMap<DocId, Watch>,
    front: bool,
    /// The engine that a new watch uses in place of the one on `PATH`.
    pub(crate) engine: Option<Option<Engine>>,
    /// The revision of the tabs that the watches were last reconciled with.
    reconciled: Seen<Revision>,
}

impl Containers {
    /// Lists the services of the Compose file `doc`.
    pub(crate) fn services(&self, doc: DocId) -> Option<&BTreeMap<String, Service>> {
        self.watches.get(&doc)?.services.as_ref()
    }

    /// Stops watching `doc`.
    pub(crate) fn forget(&mut self, doc: DocId) {
        self.watches.remove(&doc);
    }

    /// Watches the Compose file `doc` in the folder `root`.
    ///
    /// Only a Compose file on disk is watched, so a buffer is not.
    /// `running` says whether a run of the file is going.
    pub(crate) fn watch(
        &mut self,
        ctx: &egui::Context,
        root: &Path,
        doc: &Doc,
        running: bool,
        deadline: Duration,
    ) {
        if doc.kind() != Some(Kind::Compose) || !paths::on_disk(doc.path()) {
            return self.forget(doc.id());
        }
        let engine = self.engine;
        let fresh = || Watch {
            path: doc.path().clone(),

            engine: engine.unwrap_or_else(Engine::here),
            stale: true,
            was: (doc.dirty(), running),
            ..Watch::default()
        };
        let watch = self.watches.entry(doc.id()).or_insert_with(fresh);
        // A file that moved may belong to another project, which a new watch asks about.
        if watch.path != doc.path() {
            *watch = fresh();
        }
        let Some(engine) = watch.engine else { return };
        // A save, and the end of a run of the file, are changes that the engine may have no event for.
        if (watch.was.0 && !doc.dirty()) || (watch.was.1 && !running) {
            watch.stale = true;
        }
        watch.was = (doc.dirty(), running);
        watch.stale |= !work::poll(&mut watch.events).0.is_empty();
        let full = root.join(doc.path());
        let dir = full.parent().unwrap_or(root).to_path_buf();
        let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if watch.services_query.is_some() {
            // The answer may come a frame before the outcome, so it is read as soon as it comes.
            let (printed, outcome) = work::poll(&mut watch.services_query);
            if let Some(printed) = printed.last() {
                watch.services = services(printed);
            }
            match outcome {
                Some(Outcome::Done) => {}
                Some(_) => watch.services = None,
                None => return,
            }
            // The engine answered, so its events are worth reading, and a daemon that is down is not queried again.
            if watch.services.is_some() && watch.events.is_none() && engine.filters_events() {
                let preferred = std::env::var("COMPOSE_PROJECT_NAME").ok();
                let project = project(&String::from(doc.text()), &dir, preferred);
                watch.events = Some(events(ctx, engine, &dir, &project));
            }
        }
        if !watch.stale {
            return;
        }
        let since = watch.queried_at.map_or(SETTLE, |at| at.elapsed());
        if since < SETTLE {
            return ctx.request_repaint_after(SETTLE - since);
        }
        let mut args = engine.compose(&dir, &name);
        args.extend(["ps", "--all", "--format", "json"].map(String::from));
        (watch.stale, watch.queried_at) = (false, Some(Instant::now()));
        watch.services_query = Some(Work::start(ctx, Some(deadline), move |job| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let mut process = job.spawn(work::command(engine.0, &args, &dir), Stdin::Closed)?;
            let mut printed = String::new();
            process.stdout()?.read_to_string(&mut printed).map_err(|e| e.to_string())?;
            process.wait()?;
            job.send(printed);
            Ok(())
        }));
    }
}

impl Extension for Containers {
    /// Stops watching the files that the window no longer has open.
    fn reconcile(&mut self, window: &mut Window) {
        let tabs = &window.tabs;
        if self.reconciled.changed(tabs.revision()) {
            self.watches.retain(|doc, _| tabs.documents.get(*doc).is_some());
        }
        let front = window.ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if front && !self.front {
            self.watches.values_mut().for_each(|w| w.stale = true);
        }
        self.front = front;
    }

    /// Marks the key of each service of `doc` with the service's latest state.
    ///
    /// That state is newer than how a run of the key ended, and is never faded.
    fn gutter(
        &mut self,
        _: &mut egui::Ui,
        (_, doc, _): (ViewId, &Doc, usize),
        editor: &mut CodeEditor,
    ) {
        let Some(services) = self.services(doc.id()) else { return };
        for runnable in doc.runnables().map_or(&[][..], |(_, found)| found.as_slice()) {
            let name = runnable.target.name.as_ref();
            let Some(service) = name.and_then(|name| services.get(name)) else { continue };
            let resting =
                |key: &&mut LineKey| key.line == runnable.line && key.glyph == ui::icon::PLAY;
            for key in editor.keys.iter_mut().filter(resting) {
                (key.state, key.note, key.faded) = (service.run_state(), service.note(), false);
                let bands =
                    editor.bands.iter_mut().filter(|band| band.lines.start == runnable.line);
                bands.for_each(|band| band.faded = false);
            }
        }
    }
}

/// Starts reading the engine's events of the containers of the Compose project `project`, run in `dir`.
fn events(ctx: &egui::Context, engine: Engine, dir: &Path, project: &str) -> Work<()> {
    let label = format!("label=com.docker.compose.project={project}");
    let args = ["events", "--filter", "type=container", "--filter", &label].map(String::from);
    let dir = dir.to_path_buf();
    Work::start(ctx, None, move |job| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut process = job.spawn(work::command(engine.0, &args, &dir), Stdin::Closed)?;
        work::lines(process.stdout()?, |_| job.send(()))?;
        process.wait()
    })
}
#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use ui::testing::Screenshot;

    use super::*;
    use crate::testing::opened_in;
    #[cfg(unix)]
    use crate::testing::{draw_until, frames, opened, until, window};
    #[cfg(unix)]
    use crate::window::Root;

    #[test]
    fn the_project_is_named_by_the_variable_then_the_file_then_the_folder() {
        let dir = Path::new("/work/My App");
        assert_eq!(project("services: {}\n", dir, None), "myapp");
        assert_eq!(project("name: \"Shop_1\" # the store\n", dir, None), "shop_1");
        assert_eq!(project("name: ${NAME}\n", dir, None), "myapp");
        assert_eq!(project("  name: nested\n", dir, None), "myapp");
        assert_eq!(project("name: shop\n", dir, Some("ci-7".into())), "ci-7");
    }

    #[test]
    fn docker_compose_lists_services_as_an_array_or_one_object_a_line() {
        let array = r#"[{"Service":"web","State":"running","Health":"healthy","ExitCode":0,"Publishers":[{"URL":"0.0.0.0","TargetPort":80,"PublishedPort":8080,"Protocol":"tcp"},{"URL":"::","TargetPort":80,"PublishedPort":8080,"Protocol":"tcp"},{"URL":"","TargetPort":443,"PublishedPort":0,"Protocol":"tcp"}]},{"Service":"db","State":"exited","Health":"","ExitCode":1,"Publishers":null}]"#;
        let found = services(array).unwrap();
        assert_eq!(found["web"].note(), "Running · healthy · localhost:8080 → 80");
        assert_eq!(found["web"].run_state(), RunState::Passed);
        assert_eq!(found["db"].note(), "Exited (1)");
        assert_eq!(found["db"].run_state(), RunState::Failed);
        let lines = "{\"Service\":\"web\",\"State\":\"exited\",\"ExitCode\":0}\n{\"Service\":\"web\",\"State\":\"running\",\"ExitCode\":0}\n";
        assert_eq!(services(lines).unwrap()["web"].state, "running");
        assert_eq!(services("").unwrap(), BTreeMap::new());
        assert_eq!(services("Cannot connect to the Docker daemon"), None);
    }

    #[test]
    fn podman_names_a_service_by_its_label_and_its_health_by_its_status() {
        let printed = r#"[{"Names":["shop_web_1"],"State":"running","Status":"Up 3 minutes (unhealthy)","Labels":{"com.docker.compose.service":"web"}},{"State":"running","Labels":"com.docker.compose.service=db,other=x"}]"#;
        let found = services(printed).unwrap();
        assert_eq!(found["web"].health, "unhealthy");
        assert_eq!(found["web"].run_state(), RunState::Failed);
        assert_eq!(found["db"].run_state(), RunState::Passed);
    }

    #[test]
    fn a_service_stopped_by_a_signal_or_still_starting_shows_no_failure() {
        let service = |state: &str, health: &str, exit_code| Service {
            state: state.into(),
            health: health.into(),
            exit_code,
            ports: Vec::new(),
        };
        for exit_code in [0, 130, 137, 143] {
            assert_eq!(service("exited", "", exit_code).run_state(), RunState::Ready);
        }
        assert_eq!(service("running", "starting", 0).run_state(), RunState::Ready);
        assert_eq!(service("restarting", "", 1).run_state(), RunState::Failed);
        assert_eq!(service("created", "", 0).note(), "Created");
    }

    /// A stand-in container engine that lists the services in `ps.json`.
    ///
    /// Its `events` prints a line each time that a file named `event` appears next to the script, then removes that file.
    #[cfg(unix)]
    const ENGINE: &str = "#!/bin/sh\ndir=$(dirname \"$0\")\ncase \"$*\" in\n*' ps '*) cat \"$dir/ps.json\" ;;\nevents*) while kill -0 $PPID; do if [ -e \"$dir/event\" ]; then rm \"$dir/event\"; echo container start; fi; sleep 0.05; done ;;\nesac\n";

    #[cfg(unix)]
    #[test]
    fn a_compose_files_service_keys_show_what_the_engine_says_of_them_and_follow_its_events() {
        let text = "services:\n  web:\n    image: nginx\n  db:\n    image: postgres\n  cache:\n    image: redis\n";
        let ps = r#"[{"Service":"web","State":"running","Health":"","ExitCode":0,"Publishers":[{"TargetPort":80,"PublishedPort":8080}]},{"Service":"db","State":"exited","ExitCode":2}]"#;
        let (screen, mut app) = window(
            "compose",
            &[("compose.yaml", text), ("bin/docker", ENGINE), ("bin/ps.json", ps)],
        );
        let engine = app.root().join("bin/docker");
        std::fs::set_permissions(&engine, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let program: &'static str =
            Box::leak(crate::workspace::paths::native(&engine).into_boxed_str());
        app.extensions.containers.engine = Some(Some(Engine(program)));
        opened(&screen, &mut app, "compose.yaml");
        let marked = |shot: &Screenshot, glyph: &str, line: &str| {
            let row = shot.find(line).rect.y_range();
            shot.texts.iter().any(|p| p.text == glyph && row.contains(p.rect.center().y))
        };
        draw_until(&screen, &mut app, |shot| marked(shot, ui::icon::X_CIRCLE, "  db:"));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(marked(&shot, ui::icon::CHECK_CIRCLE, "  web:"), "{shot:?}");
        assert!(
            !marked(&shot, ui::icon::X_CIRCLE, "services:"),
            "the project's Up is in the tab bar"
        );
        assert!(shot.has("Up"), "{shot:?}");
        assert!(
            marked(&shot, ui::icon::PLAY, "  cache:"),
            "a service with no container has no mark"
        );
        let services = app
            .extensions
            .containers
            .services(app.tabs.documents.id(&app.at("compose.yaml")).unwrap())
            .unwrap();
        assert_eq!(services["web"].note(), "Running · localhost:8080 → 80");
        let stopped = r#"[{"Service":"web","State":"exited","ExitCode":0},{"Service":"db","State":"exited","ExitCode":0}]"#;
        std::fs::write(app.root().join("bin/ps.json"), stopped).unwrap();
        std::fs::write(app.root().join("bin/event"), "").unwrap();
        draw_until(&screen, &mut app, |shot| !marked(shot, ui::icon::CHECK_CIRCLE, "  web:"));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(!marked(&shot, ui::icon::X_CIRCLE, "  db:"), "{shot:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_renamed_compose_file_keeps_one_watch_until_it_closes() {
        let text = "services:\n  db:\n    image: postgres\n";
        let ps = r#"[{"Service":"db","State":"exited","ExitCode":2}]"#;
        let files = [("a/compose.yaml", text), ("bin/docker", ENGINE), ("bin/ps.json", ps)];
        let (screen, mut app) = window("compose-rename", &files);
        let engine = app.root().join("bin/docker");
        std::fs::set_permissions(&engine, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let program: &'static str =
            Box::leak(crate::workspace::paths::native(&engine).into_boxed_str());
        app.extensions.containers.engine = Some(Some(Engine(program)));
        opened(&screen, &mut app, "a/compose.yaml");
        let watched =
            |app: &mut Root| app.extensions.containers.watches.values().any(|w| w.events.is_some());
        until(&screen, &mut app, watched);
        let (old, new) = (app.at("a"), app.at("b"));
        std::fs::rename(&old, &new).unwrap();
        app.renamed(&screen.ctx, &old, &new);
        until(&screen, &mut app, watched);
        let paths: Vec<_> =
            app.extensions.containers.watches.values().map(|w| w.path.clone()).collect();
        assert_eq!(paths, [app.at("b/compose.yaml")]);
        app.window.close_tab(app.view("b/compose.yaml"));
        frames(&screen, &mut app, vec![Vec::new()]);
        assert!(app.extensions.containers.watches.is_empty());
    }

    #[test]
    fn a_compose_file_shows_no_marks_where_no_engine_is_installed() {
        let text = "services:\n  web:\n    image: nginx\n";
        let (screen, mut app) =
            opened_in("compose-none", &[("compose.yaml", text)], "compose.yaml");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert_eq!(shot.count(ui::icon::PLAY), 2, "Up in the tab bar and Up web, unmarked");
        assert!(
            app.extensions
                .containers
                .services(app.tabs.documents.id(&app.at("compose.yaml")).unwrap())
                .is_none()
        );
    }
}
