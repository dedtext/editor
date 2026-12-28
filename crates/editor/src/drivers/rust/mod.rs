//! Rust's tests and `main`.

pub(crate) mod hints;
pub(crate) mod lsp;

use std::path::{Path, PathBuf};

use serde_json::Value;
use ui::RunState;

use crate::document::marks::ServerRunnable;
use crate::features::lsp::position;
use crate::features::runner::{
    Invocation, Results, Runnable, Scan, ServerCommand, Target, Tool, braced_end, braces, colored,
    located,
};
use crate::filetype::{AUTOMATIC, FormatterSpec, LANGUAGE_SERVER};
use crate::workspace::project::Ancestors;

/// The tests of a Rust file by their paths within it, such as `tests::adds`.
pub(crate) static CARGO_TEST: Tool = Tool {
    printed,
    ..Tool::tests(read, |call| {
        let krate = Crate::nearest(call.root, &call.file)?;
        let mut args = vec!["test".into(), "-p".into(), krate.package.clone()];
        args.extend(krate.target());
        args.extend(["--".into(), "--color=always".into()]);
        // A module's path filters to its tests only as a part of their names, and `--exact` applies to every name.
        if !(call.name.is_none() && call.keys.iter().any(module)) {
            args.push("--exact".into());
        }
        args.extend(call.printed.iter().cloned());
        Ok(Invocation::new("cargo", args, krate.dir))
    })
};

/// The `main` of a Rust binary.
pub(crate) static CARGO_RUN: Tool = Tool::main("Run Main", |call| {
    let krate = Crate::nearest(call.root, &call.file)?;
    let mut args = vec!["run".into(), "-p".into(), krate.package.clone()];
    args.extend(krate.target());
    Ok(Invocation::new("cargo", args, krate.dir))
});

/// The tool of a runnable that rust-analyzer reports by its label, such as a benchmark, but not a test or a `main`.
static SERVED: Tool = Tool::new("Run", |_| Err("A language server runs it".to_string()));

/// The name that libtest prints for the test `name` of the file `path` in `root`.
fn printed(root: &Path, path: &str, name: &str) -> String {
    let parts = Crate::nearest(root, &root.join(path)).map(|c| c.parts).unwrap_or_default();
    let [src, rest @ ..] = &parts[..] else { return name.to_string() };
    if src != "src" || rest.first().is_some_and(|p| p == "bin") {
        return name.to_string();
    }
    let mut modules: Vec<&str> = rest.iter().map(String::as_str).collect();
    match modules.pop() {
        Some("lib.rs" | "main.rs" | "mod.rs") | None => {}
        Some(file) => modules.push(file.strip_suffix(".rs").unwrap_or(file)),
    }
    modules.push(name);
    modules.join("::")
}

/// Whether `target` runs the tests of a module.
fn module(target: &Target) -> bool {
    target.server_command.as_ref().is_some_and(|s| !s.command.args.iter().any(|a| a == "--exact"))
}

/// The Cargo package that a Rust file belongs to, and where the file is in it.
struct Crate {
    package: String,
    /// The folder of its `Cargo.toml`.
    dir: PathBuf,
    /// The parts of the file's path from that folder, such as `["src", "a", "b.rs"]`.
    parts: Vec<String>,
}

impl Crate {
    /// Reads the nearest `Cargo.toml` above `file` within `root` that has a named `[package]`.
    fn nearest(root: &Path, file: &Path) -> Result<Crate, String> {
        for dir in file.ancestors().skip(1).take_while(|dir| dir.starts_with(root)) {
            let Ok(manifest) = std::fs::read_to_string(dir.join("Cargo.toml")) else { continue };
            let Some(package) = package(&manifest) else { continue };
            let parts = file.strip_prefix(dir).unwrap_or(file).iter();
            let parts = parts.map(|p| p.to_string_lossy().into_owned()).collect();
            return Ok(Crate { package, dir: dir.to_path_buf(), parts });
        }
        Err("The file is not in a Cargo package".to_string())
    }

    /// The flag that picks the file's own target.
    fn target(&self) -> Vec<String> {
        let stem = |name: &str| name.strip_suffix(".rs").unwrap_or(name).to_string();
        match &self.parts[..] {
            [src, bin, name] if src == "src" && bin == "bin" => vec!["--bin".into(), stem(name)],
            [src, bin, name, main] if src == "src" && bin == "bin" && main == "main.rs" => {
                vec!["--bin".into(), name.clone()]
            }
            [tests, name] if tests == "tests" => vec!["--test".into(), stem(name)],
            [src, main] if src == "src" && main == "main.rs" => {
                vec!["--bin".into(), self.package.clone()]
            }
            _ => Vec::new(),
        }
    }
}

/// The name in the `[package]` table of `manifest`.
fn package(manifest: &str) -> Option<String> {
    let mut within = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            within = line == "[package]";
        } else if within && let Some(value) = line.strip_prefix("name").map(str::trim_start) {
            let value = value.strip_prefix('=')?.trim().trim_matches(['"', '\'']);
            return Some(value.to_string());
        }
    }
    None
}

/// Extracts the name of the function that `line` declares with `fn`.
fn function(line: &str) -> Option<&str> {
    if !line.contains("fn") {
        return None;
    }
    let mut words = line.split_whitespace();
    words.find(|w| *w == "fn")?;
    let name = words.next()?;
    let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(name.len());
    Some(&name[..end]).filter(|n| !n.is_empty())
}

/// Whether `line` is a test attribute, such as `#[test]` or `#[tokio::test(flavor = "multi_thread")]`.
fn test_attribute(line: &str) -> bool {
    let Some(rest) = line.trim().strip_prefix("#[") else { return false };
    let path = rest.split(['(', ']']).next().unwrap_or_default().trim();
    path == "test" || path.ends_with("::test")
}

/// Collects the tests of a Rust file by path, and its top-level `main` where the file is the root of a binary.
pub(crate) fn runnables(&Scan { path, lines }: &Scan) -> Vec<Runnable> {
    let mut found = keys(lines);
    let parts: Vec<&str> =
        Path::new(path).iter().rev().take(4).filter_map(|p| p.to_str()).collect();
    if !matches!(
        parts[..],
        ["main.rs", "src", ..] | [_, "bin", "src", ..] | ["main.rs", _, "bin", "src", ..]
    ) {
        found.retain(|r| r.target != Target::whole(&CARGO_RUN));
    }
    found
}

/// Collects the tests of a Rust file by path, and a top-level `main` in any file.
fn keys(lines: &[&str]) -> Vec<Runnable> {
    let mut found = Vec::new();
    // The inline modules that the lines are in, each by its name and the depth of braces inside it.
    let (mut modules, mut depth): (Vec<(&str, usize)>, usize) = (Vec::new(), 0);
    let mut tested = false;
    for (line, &text) in lines.iter().enumerate() {
        let trimmed = text.trim_start();
        if test_attribute(trimmed) {
            tested = true;
        } else if let Some(name) = function(trimmed).filter(|_| !trimmed.starts_with("//")) {
            let target = match (tested, name) {
                (true, _) => {
                    let path = modules.iter().map(|(m, _)| *m).chain([name]);
                    Some(Target::block(&CARGO_TEST, path.collect::<Vec<_>>().join("::")))
                }
                (false, "main") if modules.is_empty() && depth == 0 => {
                    Some(Target::whole(&CARGO_RUN))
                }
                _ => None,
            };
            if let Some(target) = target {
                found.push(Runnable { line, end: braced_end(lines, line), target });
            }
            tested = false;
        } else if !trimmed.starts_with("#[") && !trimmed.starts_with("//") && !trimmed.is_empty() {
            tested = false;
        }
        let module = trimmed.contains("mod").then(|| {
            let mut words = trimmed.split_whitespace();
            words.find(|w| *w == "mod").and_then(|_| words.next())
        });
        let mut module = module.flatten().map(|m| m.trim_end_matches('{'));
        for open in braces(text) {
            if open {
                depth += 1;
                if let Some(name) = module.take() {
                    modules.push((name, depth));
                }
            } else {
                if modules.last().is_some_and(|(_, d)| *d == depth) {
                    modules.pop();
                }
                depth = depth.saturating_sub(1);
            }
        }
    }
    found
}

/// Reads a line of what `cargo test` printed.
fn read(results: &mut Results, line: &str) {
    if results.continued > 0 {
        let more = line.trim();
        let ends =
            more.is_empty() || more.starts_with("note:") || more.starts_with("stack backtrace");
        match (ends, results.failures.last_mut()) {
            (false, Some(failure)) => {
                results.continued -= 1;
                let joint = if failure.message.is_empty() { "" } else { " " };
                failure.message = format!("{}{joint}{more}", failure.message);
                return;
            }
            _ => results.continued = 0,
        }
    }
    if let Some((name, outcome)) = line.strip_prefix("test ").and_then(|l| l.rsplit_once(" ... ")) {
        let name = name.strip_suffix(" - should panic").unwrap_or(name);
        // A doc test is named by its file and item, such as `src/lib.rs - add (line 3)`.
        let state = match outcome.trim() {
            "ok" => RunState::Passed,
            "FAILED" => RunState::Failed,
            _ => return,
        };
        if !name.contains(" - ") {
            results.ended(name, state);
        }
    } else if let Some(rest) = line.strip_prefix("thread '") {
        // Such as `thread 'tests::fails' (1298) panicked at src/lib.rs:14:9:`, where the thread's id is newer.
        let Some((test, rest)) = rest.split_once('\'') else { return };
        let Some((_, rest)) = rest.split_once("panicked at ") else { return };
        let Some((file, at, _)) = located(rest) else { return };
        results.failed(Some(test.to_string()), (file, at), "");
        let panicked = results.failures.iter_mut().rfind(|f| f.test.as_deref() == Some(test));
        panicked.into_iter().for_each(|failure| failure.verb = "panicked at");
        results.continued = 3;
    } else if let Some(rest) = line.strip_prefix("error") {
        // Such as `error[E0308]: mismatched types`, and not the summary that cargo ends a failed build with.
        let message = rest.split_once(": ").map(|(_, m)| m.trim());
        let summary = message
            .is_some_and(|m| m.starts_with("could not compile") || m.starts_with("test failed"));
        results.error = message.filter(|_| !summary).map(String::from);
    } else if let Some(rest) = line.trim_start().strip_prefix("--> ")
        && let Some(message) = results.error.take()
        && let Some((file, at, _)) = located(rest)
    {
        results.failed(None, (file, at), &message);
    }
}

/// Converts a runnable of rust-analyzer to its command.
///
/// A `cargo` runnable runs its Cargo arguments, then the test binary's after `--`. A `shell` one runs its program.
pub(crate) fn served(item: &Value, root: &Path) -> Option<ServerRunnable> {
    let label = item["label"].as_str()?.to_string();
    let location = item.get("location").filter(|l| l.is_object())?;
    if label.starts_with("doctest") {
        return None;
    }
    let strings = |value: &Value| -> Vec<String> {
        let values = value.as_array().into_iter().flatten();
        values.filter_map(|v| v.as_str().map(String::from)).collect()
    };
    let args = &item["args"];
    let dir = args["cwd"].as_str().or(args["workspaceRoot"].as_str());
    let dir = dir.map_or_else(|| root.to_path_buf(), PathBuf::from);
    let (program, arguments, executable) = match item["kind"].as_str()? {
        "cargo" => {
            let program = args["overrideCargo"].as_str().unwrap_or("cargo").to_string();
            let mut cargo = strings(&args["cargoArgs"]);
            cargo.extend(strings(&args["cargoExtraArgs"]));
            let executable = strings(&args["executableArgs"]);
            if !executable.is_empty() {
                cargo.push("--".to_string());
                cargo.extend(executable.iter().cloned());
            }
            (program, cargo, executable)
        }
        "shell" => (args["program"].as_str()?.to_string(), strings(&args["args"]), Vec::new()),
        _ => return None,
    };
    let mut env = colored(&[]);
    let environment = args["environment"].as_object().into_iter().flatten();
    env.extend(environment.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))));
    let test = executable.into_iter().find(|a| !a.starts_with('-'));
    let (tool, name, shown) = match (label.split_once(' ').map_or("", |(kind, _)| kind), test) {
        ("test", Some(test)) => (&CARGO_TEST, Some(test), "Run Test".to_string()),
        ("test-mod", Some(test)) => (&CARGO_TEST, Some(test), "Run Tests".to_string()),
        ("run", _) => (&CARGO_RUN, None, "Run Main".to_string()),
        _ => (&SERVED, Some(label.clone()), format!("Run {label}")),
    };
    let command = Invocation { program, args: arguments, dir, env, origin: None };
    let served = Some(Box::new(ServerCommand { label: shown, command }));
    Some(ServerRunnable {
        start: position(&location["targetSelectionRange"]["start"]),
        end: position(&location["targetRange"]["end"]),
        target: Target { tool, name, server_command: served },
    })
}

/// The formatter of Rust.
pub(crate) static RUSTFMT: FormatterSpec =
    FormatterSpec::command("rustfmt", &["rustfmt", "--emit", "stdout"]);
/// The formatters of Rust, Automatic first.
pub(crate) const FORMATTERS: &[&FormatterSpec] = &[&AUTOMATIC, &RUSTFMT, &LANGUAGE_SERVER];

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&lsp::RUST_ANALYZER];

/// Picks the folder that a Rust file's project starts at.
pub(crate) fn project<'a>(a: &Ancestors<'a>) -> Option<&'a Path> {
    let krate = a.nearest(&["Cargo.toml"]);
    let workspace = krate.and_then(|krate| a.declaring(krate, "Cargo.toml", "[workspace]"));
    workspace.or(krate).or_else(|| a.nearest(&["rust-project.json"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{failures, found, read_all};

    #[test]
    fn rust_finds_tests_by_their_module_path_and_skips_a_main_outside_a_binary() {
        let text = "fn main() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    /// Adds.\n    fn adds() {\n        let c = '{';\n        assert_eq!(1, 1);\n    }\n\n    #[tokio::test(flavor = \"multi_thread\")]\n    async fn waits() {}\n}\n\n#[test]\nfn top() { let s = \"}\"; }\n";
        let test = |path: &str| Target::block(&CARGO_TEST, path);
        assert_eq!(
            found(runnables, "src/lib.rs", text),
            [(8, 11, test("tests::adds")), (14, 14, test("tests::waits")), (18, 18, test("top"))]
        );
    }

    #[test]
    fn a_rust_main_is_a_key_only_in_the_root_of_a_binary_by_its_path() {
        let main = |path| found(runnables, path, "fn main() {}\n").len();
        let roots = ["src/main.rs", "crates/a/src/main.rs", "src/bin/b.rs", "src/bin/b/main.rs"];
        assert_eq!(roots.map(main), [1; 4]);
        assert_eq!(
            ["src/lib.rs", "src/bin/b/util.rs", "main.rs", "tests/main.rs"].map(main),
            [0; 4]
        );
    }

    #[test]
    fn libtest_gives_each_test_an_outcome_and_a_panic_its_line_and_message() {
        let output = "running 2 tests
test tests::adds ... ok
test tests::fails ... FAILED
test src/lib.rs - add (line 3) ... ok

failures:

---- tests::fails stdout ----

thread 'tests::fails' (1298783420) panicked at src/lib.rs:14:9:
assertion `left == right` failed
  left: 2
 right: 3
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
";
        let results = read_all(read, output);
        assert_eq!(results.outcome("tests::adds"), Some(RunState::Passed));
        assert_eq!(results.outcome("tests"), Some(RunState::Failed));
        assert_eq!(results.outcomes.len(), 2, "a doc test has no key");
        let message = "assertion `left == right` failed left: 2 right: 3";
        assert_eq!(failures(&results), [("src/lib.rs", 14, message)]);
    }

    #[test]
    fn a_compile_error_is_a_failure_at_its_location_and_not_cargos_summary() {
        let output = "error[E0308]: mismatched types
 --> src/lib.rs:1:23
  |
1 | pub fn add() -> i32 { \"x\" }
error: could not compile `calc` (lib test) due to 1 previous error
";
        let results = read_all(read, output);
        assert_eq!(failures(&results), [("src/lib.rs", 1, "mismatched types")]);
        assert!(results.outcomes.is_empty());
    }
}
