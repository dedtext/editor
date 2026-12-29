//! The Terraform or OpenTofu on `PATH` and the keys that plan a module.
//!
//! A plan is the one command that a key runs. An apply is left to a terminal. A key on a resource, a data source or a
//! module plans only that block, by `-target`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use lex::{Fences, Lang, LineState, Token};
use ui::RunState;

use crate::features::runner::{Invocation, Origin, Ran, Results, Runnable, Target, Tool};
use crate::filetype::context::{Candidate, Context, Contexts, name_in};
use crate::system::installed;

/// The programs that are looked for on `PATH`, in the order that one is chosen where the lock file does not choose.
pub(crate) const TOOLS: [&str; 2] = ["terraform", "tofu"];

/// The registry whose providers a lock file names.
const REGISTRIES: [(&str, &str); 2] =
    [("terraform", "registry.terraform.io/"), ("tofu", "registry.opentofu.org/")];

/// The program to use among those in the folders of `path`.
///
/// A lock file that names the providers of only one registry picks that registry's program if it is installed.
/// Otherwise the first of [`TOOLS`] that is installed is used.
pub(crate) fn find(path: Option<&OsStr>, lock: Option<&str>) -> Option<&'static str> {
    let writers: Vec<&str> = (REGISTRIES.iter())
        .filter(|(_, registry)| lock.is_some_and(|lock| lock.contains(registry)))
        .map(|(tool, _)| *tool)
        .collect();
    let preferred = match writers[..] {
        [tool] => tool,
        _ => "",
    };
    let found = installed(&TOOLS, path);
    found.iter().find(|&&name| name == preferred).or(found.first()).copied()
}

/// The program for the module in `dir`.
pub(crate) fn here(dir: &Path) -> Option<&'static str> {
    let lock = std::fs::read_to_string(dir.join(".terraform.lock.hcl")).ok();
    find(crate::system::search_path::path().as_deref(), lock.as_deref())
}

/// Why a plan cannot run.
pub(crate) fn none_installed() -> String {
    format!("Neither `{}` is installed", TOOLS.join("` nor `"))
}

/// The files that `init` writes in a root module.
pub(crate) const ROOT_MARKERS: [&str; 2] = [".terraform.lock.hcl", ".terraform"];

/// The errors of a plan that an `init` mends.
///
/// The tool also names its `init` in the message of most of them, which the first pattern finds.
const UNINITIALIZED: &str = "(terraform|tofu) init|Backend initialization required|Backend configuration changed|\
Module not installed|Module source has changed|Module version requirements have changed|\
Inconsistent dependency lock file|Required plugins are not installed";

/// The longest chain of module calls that is followed from a root module to the module of a file.
const CALL_DEPTH: usize = 8;

/// The most folders that are read in the search of a workspace for its root modules.
const ROOT_SEARCH: usize = 4096;

/// A root module that calls a child module, and the address of each of its calls of the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Caller {
    pub(crate) root: PathBuf,
    /// The addresses of the calls, such as `module.net.module.vpc`.
    pub(crate) calls: Vec<String>,
}

/// The root modules within `top` that call the module in `dir`, nearest first.
///
/// A child module has no backend or providers of its own, so a root module that calls the child plans it. The root
/// modules above `dir` come first, and then the rest by how near they are, such as `envs/prod` for `modules/vpc`.
pub(crate) fn callers(dir: &Path, top: &Path) -> Vec<Caller> {
    if rooted(dir) {
        return Vec::new();
    }
    let above = dir.ancestors().skip(1).take_while(|folder| folder.starts_with(top));
    let above: Vec<PathBuf> =
        above.filter(|folder| rooted(folder)).map(Path::to_path_buf).collect();
    let mut others: Vec<PathBuf> = roots(top).into_iter().filter(|r| !above.contains(r)).collect();
    others.sort_by_key(|root| (distance(root, dir), root.clone()));
    (above.into_iter().chain(others))
        .map(|root| {
            let calls = calls(&root, dir);
            Caller { root, calls }
        })
        .filter(|caller| !caller.calls.is_empty())
        .collect()
}

/// The root module that plans a child module.
pub(crate) static ROOT_MODULE: Context = Context {
    noun: "root module",
    none: None,
    by_module: true,
    own_search: false,
    find: |folder, dir| {
        let callers = callers(dir, folder);
        let candidates: Vec<Candidate> = (callers.into_iter())
            .map(|caller| {
                let name = name_in(folder, &caller.root);
                let detail = caller.calls.first().cloned().unwrap_or_default();
                Candidate { path: caller.root, item: name.clone(), name, detail, installed: false }
            })
            .collect();
        Contexts { implied: (!candidates.is_empty()).then_some(0), candidates, by: None }
    },
    launch: None,
    bin: None,
    installed: |_| false,
    uses: |uses| Some(format!("Plans `{}` from `{}`", uses.module, uses.context)),
    other: None,
};

/// Whether `folder` is a root module.
fn rooted(folder: &Path) -> bool {
    ROOT_MARKERS.iter().any(|name| folder.join(name).exists())
}

/// The root modules at or below `top`, outside hidden folders and `node_modules`.
fn roots(top: &Path) -> Vec<PathBuf> {
    let (mut found, mut queue, mut read) = (Vec::new(), std::collections::VecDeque::new(), 0);
    queue.push_back(top.to_path_buf());
    while let Some(folder) = queue.pop_front() {
        read += 1;
        if read > ROOT_SEARCH {
            break;
        }
        if rooted(&folder) {
            found.push(folder.clone());
        }
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.') && name != "node_modules" && entry.path().is_dir() {
                queue.push_back(entry.path());
            }
        }
    }
    found
}

/// Counts the steps from the folder `a` to the folder `b`, up to the folder that contains both and down again.
fn distance(a: &Path, b: &Path) -> usize {
    let shared = a.components().zip(b.components()).take_while(|(x, y)| x == y).count();
    a.components().count() + b.components().count() - 2 * shared
}

/// Collects the address of each local call of `target` from the module in `from`.
fn calls(from: &Path, target: &Path) -> Vec<String> {
    let target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let mut found = Vec::new();
    let mut chain = vec![dunce::canonicalize(from).unwrap_or_else(|_| from.to_path_buf())];
    descend(&mut chain, "", &target, &mut found);
    found
}

/// Adds to `found` the address of each call of `target` below the last module of `chain`.
fn descend(chain: &mut Vec<PathBuf>, address: &str, target: &Path, found: &mut Vec<String>) {
    let Some(folder) = chain.last().cloned() else { return };
    for (name, source) in module_calls(&folder) {
        let called = folder.join(&source);
        let called = dunce::canonicalize(&called).unwrap_or(called);
        let address = match address {
            "" => format!("module.{name}"),
            _ => format!("{address}.module.{name}"),
        };
        if called == target {
            found.push(address);
        } else if chain.len() < CALL_DEPTH && !chain.contains(&called) {
            chain.push(called);
            descend(chain, &address, target, found);
            chain.pop();
        }
    }
}

/// The name and the local source of each `module` block in the `.tf` files of `folder`.
fn module_calls(folder: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "tf"));
    paths.sort();
    let mut calls = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for block in blocks(&lines) {
            let Some(name) = block.address.as_deref().and_then(|a| a.strip_prefix("module."))
            else {
                continue;
            };
            let source = lines[block.line..=block.end].iter().find_map(|line| local_source(line));
            calls.extend(source.map(|source| (name.to_string(), source)));
        }
    }
    calls
}

/// The path that the line `line` sets a module's `source` to.
///
/// The argument may follow the brace of a block on one line, as in `module "app" { source = "./app" }`.
fn local_source(line: &str) -> Option<String> {
    let starts = line.match_indices("source").map(|(at, _)| at);
    let mut argument = starts
        .filter(|&at| line[..at].trim_end().is_empty() || line[..at].trim_end().ends_with('{'));
    argument.find_map(|at| {
        let value = line[at + "source".len()..].trim_start().strip_prefix('=')?.trim_start();
        let path = value.strip_prefix('"')?.split('"').next()?;
        (path.starts_with("./") || path.starts_with("../")).then(|| path.to_string())
    })
}

/// The command that plans each address of `targets` with `tool`.
///
/// The `var_file` is passed by `-var-file`, and a module that is not `initialized`, which is one without `.terraform`,
/// is first initialized. A plan through `sh` is initialized and run again where the plan fails for want of an `init`,
/// as after a change to the backend, modules or providers.
pub(crate) fn plan(
    tool: &str,
    targets: &[String],
    var_file: Option<&str>,
    initialized: bool,
) -> (String, Vec<String>) {
    let mut args = vec!["plan".to_string(), "-input=false".into(), "-lock-timeout=30s".into()];
    args.extend(targets.iter().map(|address| format!("-target={address}")));
    args.extend(var_file.map(|name| format!("-var-file={name}")));
    if !cfg!(unix) {
        return (tool.to_string(), args);
    }
    let init = if initialized { "" } else { r#""$0" init -input=false || exit; "# };
    let script = format!(
        r#"{init}err=$(mktemp) || exit; "$0" "$@" 2>"$err"; s=$?; cat "$err" >&2; if [ "$s" -ne 0 ] && grep -Eq '{UNINITIALIZED}' "$err"; then rm -f "$err"; "$0" init -input=false && exec "$0" "$@"; fi; rm -f "$err"; exit "$s""#
    );
    let mut wrapped = vec!["-c".to_string(), script, tool.to_string()];
    wrapped.append(&mut args);
    ("sh".to_string(), wrapped)
}

/// Whether the file `name` is a variables file that a plan reads only where it is passed by `-var-file`.
pub(crate) fn passed(name: &str) -> bool {
    name.ends_with(".tfvars") && !auto_loaded(name)
}

/// Whether the file `name` is a variables file that a plan reads without `-var-file`.
fn auto_loaded(name: &str) -> bool {
    name == "terraform.tfvars" || name.ends_with(".auto.tfvars")
}

/// A top-level block of a Terraform file, through its closing brace.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    line: usize,
    end: usize,
    /// The address that `-target` takes, which only a resource, a data source and a module have.
    address: Option<String>,
}

/// A plan of a Terraform module, or of only the block at that address.
///
/// A child module is planned from the root module that calls it, the one picked as its context or else the nearest.
pub(crate) static PLAN: Tool = Tool {
    block_label: |address| format!("Plan {address}"),
    reader: Some(read),
    folder: true,
    marks: Some(planned),
    read_only: true,
    ..Tool::new("Plan", |call| {
        let (dir, name) = (&call.dir, &call.file_name);
        let callers = callers(dir, call.root);
        let at = callers.iter().position(|c| Some(c.root.as_path()) == call.context).unwrap_or(0);
        let (module, calls) = match callers.get(at) {
            Some(caller) => (caller.root.clone(), caller.calls.clone()),
            None => (dir.clone(), Vec::new()),
        };
        let tool = here(&module).ok_or_else(none_installed)?;
        let initialized = module.join(".terraform").is_dir();
        let targets: Vec<String> = match (call.name, &calls[..]) {
            (Some(address), []) => vec![address.to_string()],
            (Some(address), calls) => {
                calls.iter().map(|call| format!("{call}.{address}")).collect()
            }
            (None, calls) => calls.to_vec(),
        };
        let var_file = passed(name).then(|| {
            let relative = call.file.strip_prefix(&module).unwrap_or(&call.file);
            crate::workspace::paths::native(relative)
        });
        let (program, args) = plan(tool, &targets, var_file.as_deref(), initialized);
        let mut command = Invocation::new(program, args, module).with("TF_IN_AUTOMATION", "1");
        let root = callers.get(at).map(|caller| caller.root.clone());
        command.origin = root.map(|root| Box::new(Origin { root, calls }));
        Ok(command)
    })
};

/// Reads what the plan `ran` does to the block of `runnable`, and its state.
fn planned(ran: &Ran, runnable: &Runnable) -> Option<(RunState, String)> {
    let address = runnable.target.name.as_deref()?;
    if !ran.results.planned {
        return None;
    }
    let calls = ran.origin.as_ref().map_or(&[][..], |o| &o.calls[..]);
    let changes = ran.results.changes.iter();
    let changes: Vec<&str> = (changes.filter(|(changed, _)| {
        inside(changed, calls).is_some_and(|changed| within(changed, address))
    }))
    .map(|(_, change)| change.as_str())
    .collect();
    Some(match changes[..] {
        [] => (RunState::Passed, "No changes".to_string()),
        [change] => (RunState::Changed, format!("It {change}")),
        _ => (RunState::Changed, format!("{} changes", changes.len())),
    })
}

/// Picks the plan of the whole module for a configuration or variables file, and none for a backup.
pub(crate) fn unit(path: &str) -> Option<Target> {
    (path.ends_with(".tf") || path.ends_with(".tfvars")).then(|| Target::whole(&PLAN))
}

/// Lists the keys of the Terraform file `path`.
///
/// The whole module is the file's unit, which its tab bar plans. A variables file has no blocks, and a backup, such as
/// `main.tf.bak`, has no keys.
pub(crate) fn runnables(path: &str, lines: &[&str]) -> Vec<Runnable> {
    if !path.ends_with(".tf") {
        return Vec::new();
    }
    (blocks(lines).into_iter())
        .filter_map(|b| {
            Some(Runnable { line: b.line, end: b.end, target: Target::block(&PLAN, b.address?) })
        })
        .collect()
}

/// Splits `lines` into top-level blocks by the braces outside strings and comments.
fn blocks(lines: &[&str]) -> Vec<Block> {
    let (mut blocks, mut state, mut depth, mut tokens) =
        (Vec::new(), LineState::default(), 0u32, Vec::new());
    let mut open: Option<(usize, Option<String>)> = None;
    for (k, text) in lines.iter().enumerate() {
        let starts_in_code = state.is_code();
        state = lex::line_into(Lang::Hcl, Fences::default(), state, text, &mut tokens);
        if depth == 0 && starts_in_code && open.is_none() {
            let header = tokens.first().is_some_and(|(range, token)| {
                *token == Token::Keyword && text[..range.start].trim().is_empty()
            });
            if header {
                open = Some((k, address(text)));
            }
        }
        // The code of the line is what lies between its strings and comments, and past the last of them.
        let ends = tokens
            .iter()
            .map(|(range, _)| range.clone())
            .chain(std::iter::once(text.len()..text.len()));
        let mut at = 0;
        for range in ends {
            for &b in &text.as_bytes()[at.min(range.start)..range.start] {
                match b {
                    b'{' => depth += 1,
                    b'}' => depth = depth.saturating_sub(1),
                    _ => continue,
                }
                if depth == 0
                    && let Some((line, address)) = open.take()
                {
                    blocks.push(Block { line, end: k, address });
                }
            }
            at = at.max(range.end);
        }
    }
    blocks
}

/// Converts a block header `text` to its address.
fn address(text: &str) -> Option<String> {
    let header = text.split('{').next()?;
    let mut words = header.split_whitespace().map(|w| w.trim_matches('"'));
    let address = match (words.next()?, words.next(), words.next()) {
        ("resource", Some(kind), Some(name)) => format!("{kind}.{name}"),
        ("data", Some(kind), Some(name)) => format!("data.{kind}.{name}"),
        ("module", Some(name), _) => format!("module.{name}"),
        _ => return None,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
    address.chars().all(plain).then_some(address)
}

/// Whether the change to `changed` is a change to the block at `address`.
///
/// The plan prints every instance, such as `aws_instance.web[0]`, and every resource inside a module, such as
/// `module.vpc.aws_subnet.a`.
fn within(changed: &str, address: &str) -> bool {
    let Some(rest) = changed.strip_prefix(address) else { return false };
    rest.is_empty()
        || rest.starts_with('[')
        || (address.starts_with("module.") && rest.starts_with('.'))
}

/// Strips the calls in `calls` from the address `changed`.
///
/// It is `changed` itself where `calls` is empty. An instance of a call, such as `module.vpc["eu"]`, is a call too.
fn inside<'a>(changed: &'a str, calls: &[String]) -> Option<&'a str> {
    if calls.is_empty() {
        return Some(changed);
    }
    calls.iter().find_map(|call| {
        let mut rest = changed;
        for part in call.split(".module.") {
            let part = part.strip_prefix("module.").unwrap_or(part);
            rest = rest.strip_prefix("module.")?.strip_prefix(part)?;
            if rest.starts_with('[') {
                rest = &rest[rest.find("].")? + 1..];
            }
            rest = rest.strip_prefix('.')?;
        }
        Some(rest)
    })
}

/// The words after an address in a line of a plan.
///
/// A line that says an object `has changed` or `has been deleted` reports drift, and not a change that the plan makes.
const PLANNED: [&str; 4] = [" will ", " must ", " is tainted", " has moved to "];

/// Reads a line of a plan.
pub(crate) fn read(results: &mut Results, line: &str) {
    // A plan in color draws a diagnostic in a box, whose edge a plain one leaves out.
    let trimmed = line.trim_start_matches(['│', '╷', '╵', ' ']).trim_end();
    if let Some(message) = trimmed.strip_prefix("Error: ") {
        results.error = Some(message.to_string());
    } else if trimmed.starts_with("Warning: ") {
        results.error = None;
    } else if let Some(rest) = trimmed.strip_prefix("on ")
        && let Some((file, rest)) = rest.split_once(" line ")
        && let Some(message) = results.error.take()
    {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        if let Ok(at) = rest[..digits].parse::<usize>() {
            results.failed(None, (file, at.saturating_sub(1)), &message);
        }
    } else if let Some(rest) = trimmed.strip_prefix("# ")
        && !rest.starts_with('(')
        && let Some(at) = PLANNED.iter().filter_map(|words| rest.find(words)).min()
    {
        let (address, change) = (&rest[..at], rest[at..].trim());
        results.changes.push((address.to_string(), change.to_string()));
    } else if trimmed.starts_with("Plan: ") || trimmed.starts_with("No changes.") {
        results.planned = true;
    }
}

/// The server of Terraform by HashiCorp.
pub(crate) static TERRAFORM_LS: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "terraform-ls",
    &["terraform-ls", "serve"],
    crate::filetype::Install::Command("brew install hashicorp/tap/terraform-ls"),
    &crate::features::lsp::dialect::Plain,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&TERRAFORM_LS];

#[cfg(test)]
mod tests;
