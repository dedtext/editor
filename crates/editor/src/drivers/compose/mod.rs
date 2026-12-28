//! Dockerfiles and Compose files.

use ui::RunState;

use crate::drivers::yaml::{self, Entry, entries};
use crate::features::runner::{Invocation, Ran, Results, Runnable, Scan, Target, Tool, same_file};
use crate::system::engine::{Engine, no_engine};

/// A Dockerfile's image, or the stage of it by that name.
pub(crate) static BUILD: Tool = Tool {
    block_label: |stage| format!("Build {stage}"),
    reader: Some(read),
    grace: GRACE,
    marks: Some(failed_stage),
    ..Tool::new("Build", |call| {
        let engine = Engine::here().ok_or_else(no_engine)?;
        let target = call.name.iter().flat_map(|stage| ["--target".to_string(), stage.to_string()]);
        let mut args = vec!["build".to_string()];
        args.extend(target.chain(["-f".to_string(), call.file_name.clone(), ".".to_string()]));
        // BuildKit prints each step and its errors as lines only with plain progress, and the builder before it does
        // not take the flag that asks for it.
        Ok(Invocation::new(engine.0, args, call.dir.clone()).with("BUILDKIT_PROGRESS", "plain"))
    })
};

/// A Compose file's services, or the service by that name with those that it depends on.
pub(crate) static UP: Tool = Tool {
    block_label: |service| format!("Up {service}"),
    grace: GRACE,
    ..Tool::new("Up", |call| {
        let engine = Engine::here().ok_or_else(no_engine)?;
        let mut args = engine.compose(&call.dir, &call.file_name);
        args.extend(["up".to_string(), "--build".to_string()]);
        args.extend(call.name.map(String::from));
        Ok(Invocation::new(engine.0, args, call.dir.clone()))
    })
};

/// The multiple of the usual grace that an engine's command is given to stop.
///
/// An engine stops each container by `SIGTERM`, and by `SIGKILL` only after 10 seconds.
const GRACE: u32 = 5;

/// Finds a failed step among the lines of the stage of `runnable`.
fn failed_stage(ran: &Ran, runnable: &Runnable) -> Option<(RunState, String)> {
    let lines = runnable.line..=runnable.end;
    let failures = ran.failures().iter().filter(|_| ran.target.name.is_none());
    let failure =
        failures.into_iter().find(|f| same_file(&f.file, &ran.path) && lines.contains(&f.line))?;
    Some((RunState::Failed, failure.message.clone()))
}
/// Lists the named stages of a Dockerfile.
///
/// A stage is built by its name, so a stage without one has no key. The whole image is the file's unit, which its tab
/// bar builds. A heredoc's lines, such as those of `RUN <<EOF`, are skipped.
pub(crate) fn stage_keys(&Scan { lines, .. }: &Scan) -> Vec<Runnable> {
    let (mut stages, mut heredoc): (Vec<(usize, Option<String>)>, Option<String>) =
        (Vec::new(), None);
    for (line, text) in lines.iter().enumerate() {
        if let Some(end) = &heredoc {
            if text.trim() == end {
                heredoc = None;
            }
            continue;
        }
        heredoc = text.split_once("<<").and_then(|(_, rest)| {
            let word = rest.trim_start_matches('-').split_whitespace().next()?;
            let word = word.trim_matches(['"', '\'']);
            word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_').then(|| word.to_string())
        });
        let mut words = text.split_whitespace();
        if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("FROM")) {
            continue;
        }
        let words: Vec<&str> = words.filter(|w| !w.starts_with("--")).collect();
        let name = match words[..] {
            [_, r#as, name, ..] if r#as.eq_ignore_ascii_case("AS") => Some(name.to_string()),
            _ => None,
        };
        stages.push((line, name));
    }
    let ends: Vec<usize> =
        stages.iter().skip(1).map(|&(line, _)| line).chain([lines.len()]).collect();
    let mut found = Vec::new();
    for ((line, name), next) in stages.into_iter().zip(ends) {
        let Some(name) = name else { continue };
        let target = Target::block(&BUILD, name);
        let body = lines[line..next]
            .iter()
            .rposition(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
        found.push(Runnable { line, end: line + body.unwrap_or(0), target });
    }
    found
}

/// Each service under the top-level `services:` of a Compose file.
pub(crate) fn service_keys(&Scan { lines, .. }: &Scan) -> Vec<Runnable> {
    let services = services(lines).into_iter();
    services
        .map(|Entry { line, end, key, .. }| Runnable { line, end, target: Target::block(&UP, key) })
        .collect()
}

/// Lists the services that a Compose file defines.
fn services<'t>(lines: &[&'t str]) -> Vec<Entry<'t>> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
    let services = yaml::top_level(lines, "services").into_iter().flat_map(|at| entries(lines, at));
    services.filter(|service| !service.key.is_empty() && service.key.chars().all(plain)).collect()
}

/// Whether a file called `name` is a Compose file, such as `compose.yaml`, `docker-compose.yml` or `compose.prod.yaml`.
pub(crate) fn compose(name: &str) -> bool {
    let yaml = name.ends_with(".yaml") || name.ends_with(".yml");
    yaml && (name.starts_with("compose.") || name.starts_with("docker-compose."))
}
pub(crate) mod refer;

/// Reads a line of a build.
pub(crate) fn read(results: &mut Results, line: &str) {
    if let Some(message) = line.strip_prefix("ERROR: ") {
        let message = message.strip_prefix("failed to build: ").unwrap_or(message);
        let message = message.strip_prefix("failed to solve: ").unwrap_or(message);
        let empty = results.failures.iter_mut().filter(|f| f.message.is_empty());
        return empty.for_each(|f| f.message = message.to_string());
    }
    let Some((file, at)) = line.trim_end().rsplit_once(':') else { return };
    let Ok(at) = at.parse::<usize>() else { return };
    let name = crate::workspace::paths::name(file).to_ascii_lowercase();
    let dockerfile = name.split('.').any(|part| part == "dockerfile" || part == "containerfile");
    if dockerfile && !file.contains(char::is_whitespace) {
        results.failed(None, (file, at.saturating_sub(1)), "");
    }
}
#[cfg(test)]
mod tests;
