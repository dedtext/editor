//! A Taskfile's tasks.

use crate::drivers::yaml::{Entry, entries, top_level};
use crate::features::runner::{Invocation, Runnable, Scan, Target, Tool};

/// A Taskfile's tasks.
pub(crate) static TASK: Tool = Tool::new("Run", |call| {
    let name = call.name.unwrap_or_default().to_string();
    let args = vec!["--taskfile".into(), call.file_name.clone(), name];
    Ok(Invocation::new("task", args, call.dir.clone()))
});

/// Whether a file called `name` is a Taskfile, such as `Taskfile.yml`, `taskfile.yaml` or `Taskfile.dist.yml`.
pub(crate) fn taskfile(name: &str) -> bool {
    let yaml = name.ends_with(".yaml") || name.ends_with(".yml");
    yaml && (name.starts_with("Taskfile.") || name.starts_with("taskfile."))
}

/// Lists the tasks of a Taskfile.
///
/// It leaves out the tasks that `task` does not run by name, which are internal ones and patterns such as `start:*`.
pub(crate) fn runnables(&Scan { lines, .. }: &Scan) -> Vec<Runnable> {
    let plain = |c: char| c.is_alphanumeric() || "_-./+:".contains(c);
    let tasks = top_level(lines, "tasks").into_iter().flat_map(|at| entries(lines, at));
    tasks
        .filter(|task| !task.key.is_empty() && task.key.chars().all(plain))
        .filter(|task| !entries(lines, task.line).iter().any(internal))
        .map(|Entry { line, end, key, .. }| Runnable {
            line,
            end,
            target: Target::block(&TASK, key),
        })
        .collect()
}

/// Whether `field` of a task says that only other tasks run it.
fn internal(field: &Entry) -> bool {
    field.key == "internal" && field.value == "true"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::found;

    #[test]
    fn a_task_runs_through_its_lines_and_internal_tasks_and_patterns_do_not() {
        let text = "version: '3'\nvars:\n  NAME: shop\ntasks:\n  default: task --list # all: of them\n\n  # Builds it.\n  build:\n    deps: [lint]\n# An aside.\n    cmds:\n      - go build {{.NAME}}\n  \"docs:build\":\n    cmds:\n      - |\n        internal: true\n\n  lint: # quick\n    internal: true # only for build\n    cmd: golint\n  'start:*':\n    cmd: echo\n  test: [go test]\nincludes:\n  other: ./other\n";
        let task = |name: &str| Target::block(&TASK, name);
        assert_eq!(
            found(runnables, "Taskfile.yml", text),
            [
                (4, 4, task("default")),
                (7, 11, task("build")),
                (12, 15, task("docs:build")),
                (22, 22, task("test")),
            ]
        );
        assert_eq!(found(runnables, "Taskfile.yml", "version: '3'\n"), []);
    }
}
