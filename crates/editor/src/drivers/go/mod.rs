//! Go's tests and `main`.

pub(crate) mod gopls;

use ui::RunState;

use crate::features::runner::{
    Failure, Invocation, Results, Runnable, Scan, Target, Tool, braced_end, located,
};
use crate::filetype::{AUTOMATIC, FormatterSpec, LANGUAGE_SERVER};

/// The tests of a Go test file.
pub(crate) static GO_TEST: Tool = Tool::tests(read, |call| {
    let args = ["test", "-v", "-run", &format!("^({})$", call.printed.join("|")), "."];
    Ok(Invocation::new("go", args.map(String::from).to_vec(), call.dir.clone()))
});

/// The `main` of a Go package.
pub(crate) static GO_RUN: Tool = Tool::main("Run Main", |call| {
    Ok(Invocation::new("go", vec!["run".into(), ".".into()], call.dir.clone()))
});

/// Collects the tests of a Go test file, and the `main` of a `main` package.
pub(crate) fn runnables(&Scan { path, lines, .. }: &Scan) -> Vec<Runnable> {
    let tests = path.ends_with("_test.go");
    let main = lines.iter().any(|l| l.trim() == "package main");
    let mut found = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let Some(rest) = text.strip_prefix("func ") else { continue };
        let name = &rest[..rest.find('(').unwrap_or(0)];
        let target = match name {
            "main" if main && !tests => Target::whole(&GO_RUN),
            _ if tests && name.starts_with("Test") && rest.contains("*testing.T") => {
                Target::block(&GO_TEST, name)
            }
            _ => continue,
        };
        found.push(Runnable { line, end: braced_end(lines, line), target });
    }
    found
}

/// Reads a line of `go test -v`, which prints `=== RUN`, `--- PASS: name` and the lines that a test logged.
pub(crate) fn read(results: &mut Results, line: &str) {
    let trimmed = line.trim_start();
    if let Some(name) = trimmed.strip_prefix("=== RUN") {
        let name = name.trim();
        results.current = Some(name.split('/').next().unwrap_or(name).to_string());
        return;
    }
    let ended = [("--- PASS: ", RunState::Passed), ("--- FAIL: ", RunState::Failed)];
    if let Some((rest, state)) =
        ended.iter().find_map(|(p, s)| Some((trimmed.strip_prefix(p)?, *s)))
    {
        let name = rest.split_whitespace().next().unwrap_or_default();
        let top = name.split('/').next().unwrap_or(name);
        results.ended(top, state);
        // What a passing test logged is not a failure.
        if state == RunState::Passed && !line.starts_with(char::is_whitespace) {
            results.failures.retain(|f| f.test.as_deref() != Some(top));
        }
        return;
    }
    let Some((file, at, message)) = located(trimmed) else { return };
    if !file.ends_with(".go") {
        return;
    }
    // A compile error is unindented, such as `./calc_test.go:7:2: undefined: x`, and a test's log is indented.
    let test = if line.starts_with(char::is_whitespace) { results.current.clone() } else { None };
    let file = file.strip_prefix("./").unwrap_or(file).to_string();
    let message = message.to_string();
    results.failures.push(Failure { file, line: at, message, test, verb: "failed at" });
}

/// The formatter of Go.
pub(crate) static GOFMT: FormatterSpec = FormatterSpec::command("gofmt", &["gofmt"]);
/// The formatters of Go, Automatic first.
pub(crate) const FORMATTERS: &[&FormatterSpec] = &[&AUTOMATIC, &GOFMT, &LANGUAGE_SERVER];

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&gopls::GOPLS];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{failures, found, read_all};

    #[test]
    fn go_finds_tests_in_a_test_file_and_main_in_a_main_package() {
        let tests = "package calc\n\nimport \"testing\"\n\nfunc TestAdds(t *testing.T) {\n\tif 1+1 != 2 {\n\t\tt.Fail()\n\t}\n}\n\nfunc helper() {}\n";
        let main = "package main\n\nfunc main() {\n\tprintln(\"hi\")\n}\n";
        assert_eq!(
            found(runnables, "calc_test.go", tests),
            [(4, 8, Target::block(&GO_TEST, "TestAdds"))]
        );
        assert_eq!(found(runnables, "main.go", main), [(2, 4, Target::whole(&GO_RUN))]);
        assert_eq!(found(runnables, "calc_test.go", main), []);
    }

    #[test]
    fn go_takes_a_subtests_failure_to_its_test_and_drops_what_a_passing_test_logged() {
        let output = "=== RUN   TestAdds
    calc_test.go:6: fine
--- PASS: TestAdds (0.00s)
=== RUN   TestFails
=== RUN   TestFails/sub
    calc_test.go:11: got 2
--- FAIL: TestFails (0.00s)
    --- FAIL: TestFails/sub (0.00s)
FAIL
/abs/calc/bad_test.go:3:1: wrong signature for TestX
";
        let results = read_all(read, output);
        assert_eq!(results.outcome("TestAdds"), Some(RunState::Passed));
        assert_eq!(results.outcome("TestFails"), Some(RunState::Failed));
        let wrong = "wrong signature for TestX";
        assert_eq!(
            failures(&results),
            [("calc_test.go", 11, "got 2"), ("/abs/calc/bad_test.go", 3, wrong)]
        );
    }
}
