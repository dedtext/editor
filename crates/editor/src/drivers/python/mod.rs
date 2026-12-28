//! Python's runnables, servers and formatters, and the reader of pytest.

pub(crate) mod env;
pub(crate) mod hints;
pub(crate) mod overloads;
pub(crate) mod pyright;
pub(crate) mod ty;

use std::path::Path;

use lex::{Fences, Lang, LineState};
use ui::RunState;

use crate::features::runner::{
    Invocation, Results, Runnable, Scan, Target, Tool, indent, indented_end, located,
};
use crate::filetype::{AUTOMATIC, FILE, FormatterSpec, Kind, LANGUAGE_SERVER, Marker};
use crate::workspace::project::Ancestors;

/// The pytest nodes of a file, such as `test_adds` or `TestMath::test_adds`.
pub(crate) static PYTEST: Tool = Tool {
    block_label: |node| match !node.contains("::") && node.starts_with("Test") {
        true => "Run Tests".to_string(),
        false => "Run Test".to_string(),
    },
    ..Tool::tests(read, |call| {
        let node = call.name.map_or(call.path.to_string(), |node| format!("{}::{node}", call.path));
        let args = ["-m", "pytest", "--color=yes", "-v", "--tb=short", &node];
        Ok(Invocation::new(
            Kind::Python.program((call.root, call.context), crate::system::PYTHON),
            args.map(String::from).to_vec(),
            call.root.to_path_buf(),
        ))
    })
};

/// A Python file run as `__main__`.
pub(crate) static SCRIPT: Tool = Tool::main("Run Script", |call| {
    let args = vec!["-u".into(), call.file_name.clone()];
    Ok(Invocation::new(
        Kind::Python.program((call.root, call.context), crate::system::PYTHON),
        args,
        call.dir.clone(),
    ))
});

/// Extracts the name of the function that `line` defines.
fn def(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let rest = rest.strip_prefix("async ").map_or(rest, str::trim_start).strip_prefix("def ")?;
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    Some(&rest[..end])
}

/// Reads the name of the class that `line` defines where pytest collects the class.
///
/// It collects a class named `Test…` and one with a base such as `unittest.TestCase`.
fn test_class(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("class ")?.trim_start();
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    let (name, after) = rest.split_at(end);
    let bases = after.split_once('(').map_or("", |(_, bases)| bases);
    let mut bases = bases.split([',', ')']).map(str::trim);
    (name.starts_with("Test") || bases.any(|base| base.ends_with("TestCase"))).then_some(name)
}

/// The pytest tests, test classes and `if __name__ == "__main__":` block of a Python file.
pub(crate) fn runnables(&Scan { lines, .. }: &Scan) -> Vec<Runnable> {
    // The lines that begin in a string or in brackets, whose indent says nothing about the block that they are in.
    let mut inside = Vec::with_capacity(lines.len());
    let (mut state, mut tokens) = (LineState::default(), Vec::new());
    for line in lines {
        inside.push(!state.is_code());
        state = lex::line_into(Lang::Python, Fences::default(), state, line, &mut tokens);
    }
    let statements: Vec<&str> =
        lines.iter().zip(&inside).map(|(line, inside)| if *inside { "" } else { line }).collect();
    let end = |line: usize| {
        let end = indented_end(&statements, line);
        end + inside[end + 1..].iter().take_while(|inside| **inside).count()
    };
    let mut found = Vec::new();
    // The functions and classes that the lines are in by their indents, with the pytest node of each test class.
    let mut scopes: Vec<(usize, Option<String>)> = Vec::new();
    for (line, &text) in statements.iter().enumerate() {
        let trimmed = text.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let at = indent(text);
        while scopes.pop_if(|(within, _)| at <= *within).is_some() {}
        let node = |name: &str| match scopes.last() {
            None => (at == 0).then(|| name.to_string()),
            Some((_, class)) => class.as_ref().map(|class| format!("{class}::{name}")),
        };
        let target = if let Some(name) = def(text) {
            let test = node(name).filter(|_| name.starts_with("test"));
            scopes.push((at, None));
            test.map(|test| Target::block(&PYTEST, test))
        } else if trimmed.starts_with("class ") {
            let class = test_class(text).and_then(node);
            scopes.push((at, class.clone()));
            class.map(|class| Target::block(&PYTEST, class))
        } else {
            (at == 0 && main_guard(text)).then(|| Target::whole(&SCRIPT))
        };
        if let Some(target) = target {
            found.push(Runnable { line, end: end(line), target });
        }
    }
    found
}

/// Whether `line` is `if __name__ == "__main__":`.
fn main_guard(line: &str) -> bool {
    let squeezed = || line.chars().filter(|c| !c.is_whitespace());
    ["if__name__==\"__main__\":", "if__name__=='__main__':"]
        .iter()
        .any(|g| squeezed().eq(g.chars()))
}

/// Reads a line of pytest `-v --tb=short`.
pub(crate) fn read(results: &mut Results, line: &str) {
    let mut words = line.split_whitespace();
    let (node, word) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let state = match word {
        "PASSED" | "XFAIL" | "XPASS" => Some(RunState::Passed),
        "FAILED" | "ERROR" => Some(RunState::Failed),
        _ => None,
    };
    if let (Some(state), Some((_, name))) = (state, node.split_once("::")) {
        // A parametrized case, such as `test_adds[2-3]`, counts toward its function.
        let name = name.split_once('[').map_or(name, |(name, _)| name);
        return results.ended(name, state);
    }
    let trimmed = line.trim();
    if trimmed.starts_with("___") && trimmed.ends_with("___") {
        let header = trimmed.trim_matches('_').trim();
        let header = header.split_once('[').map_or(header, |(name, _)| name);
        results.current = Some(header.replace('.', "::"));
    } else if trimmed.starts_with("===") {
        results.current = None;
    } else if let Some(message) = line.strip_prefix("E ").map(str::trim) {
        let test = results.current.clone();
        let failures =
            results.failures.iter_mut().filter(|f| f.test == test && f.message.is_empty());
        failures.for_each(|f| f.message = message.to_string());
    } else if !line.starts_with(char::is_whitespace)
        && results.current.is_some()
        && let Some((file, at, _)) = located(line)
    {
        results.failed(results.current.clone(), (file, at), "");
    }
}

/// The server of Python by Meta.
pub(crate) static PYREFLY: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "pyrefly",
    &["pyrefly", "lsp"],
    crate::filetype::Install::Command("uv tool install pyrefly"),
    &hints::LAMBDAS,
);

/// Ruff's formatter.
pub(crate) static RUFF: FormatterSpec =
    FormatterSpec::command("ruff format", &["ruff", "format", "--stdin-filename", FILE]);
/// Black, the formatter.
pub(crate) static BLACK: FormatterSpec =
    FormatterSpec::command("black", &["black", "--quiet", "--stdin-filename", FILE, "-"]);
/// The formatters of Python, Automatic first.
pub(crate) const FORMATTERS: &[&FormatterSpec] = &[&AUTOMATIC, &RUFF, &BLACK, &LANGUAGE_SERVER];

/// The files of a Python project that imply its server or formatter.
pub(crate) const MARKERS: &[(&str, Marker)] = &[
    ("ty", Marker::File("ty.toml")),
    ("ty", Marker::Table("pyproject.toml", "tool.ty")),
    ("pyright", Marker::File("pyrightconfig.json")),
    ("pyright", Marker::Table("pyproject.toml", "tool.pyright")),
    ("basedpyright", Marker::Table("pyproject.toml", "tool.basedpyright")),
    ("pyrefly", Marker::File("pyrefly.toml")),
    ("pyrefly", Marker::Table("pyproject.toml", "tool.pyrefly")),
    ("ruff format", Marker::File("ruff.toml")),
    ("ruff format", Marker::File(".ruff.toml")),
    ("ruff format", Marker::Toml("pyproject.toml", ruff_formats)),
    ("black", Marker::Table("pyproject.toml", "tool.black")),
];

/// Whether a `pyproject.toml` has ruff format its files.
///
/// A `tool.ruff` table without `format` counts only where `tool.black` is absent, since it may be for the linter.
fn ruff_formats(pyproject: &toml::Table) -> bool {
    let has = |path| crate::filetype::markers::has(pyproject, path);
    has("tool.ruff.format") || (has("tool.ruff") && !has("tool.black"))
}

/// The programs of Python's tools that `uvx` runs where they are not on the `PATH`, fetching each the first time.
pub(crate) const UVX: [&str; 3] = ["ty", "ruff", "black"];

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] =
    &[&ty::TY, &pyright::PYRIGHT, &pyright::BASEDPYRIGHT, &PYREFLY];

/// Picks the folder that a Python file's project starts at.
pub(crate) fn project<'a>(a: &Ancestors<'a>) -> Option<&'a Path> {
    let project = a.nearest(&["pyproject.toml", "ty.toml", "setup.py", "setup.cfg"]);
    let workspace =
        project.and_then(|project| a.declaring(project, "pyproject.toml", "[tool.uv.workspace]"));
    workspace.or(project).or_else(|| a.nearest(&[".venv"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{failures, found, read_all};

    #[test]
    fn a_comment_at_the_margin_does_not_end_a_test() {
        let text = "def test_a():\n    x = 1\n# An aside.\n    assert x\n\n# The next.\ny = 2\n";
        assert_eq!(found(runnables, "t.py", text), [(0, 3, Target::block(&PYTEST, "test_a"))]);
    }

    #[test]
    fn text_at_the_margin_in_a_string_or_in_brackets_does_not_end_a_test() {
        let pytest = |node: &str| Target::block(&PYTEST, node);
        let text = "class TestA:\n    def test_a(self):\n        q = '''\nselect 1\n'''\n\n    def test_b(self): pass\n";
        assert_eq!(
            found(runnables, "t.py", text),
            [
                (0, 6, pytest("TestA")),
                (1, 4, pytest("TestA::test_a")),
                (6, 6, pytest("TestA::test_b")),
            ]
        );
        let text = "def test_a(\n    x,\n):\n    assert x\n\ny = 1\n";
        assert_eq!(found(runnables, "t.py", text), [(0, 3, pytest("test_a"))]);
        let text = "A = '''\ndef test_a():\n    pass\n'''\n";
        assert_eq!(found(runnables, "t.py", text), []);
    }

    #[test]
    fn only_what_pytest_collects_has_a_key() {
        let pytest = |node: &str| Target::block(&PYTEST, node);
        let text =
            "class Store(unittest.TestCase):\n    def test_a(self):\n        def test_b(): pass\n";
        assert_eq!(
            found(runnables, "t.py", text),
            [(0, 2, pytest("Store")), (1, 2, pytest("Store::test_a"))]
        );
        let text = "class TestA:\n    class TestB(Base):\n        def test_a(self): pass\n    class C:\n        def test_b(self): pass\n";
        assert_eq!(
            found(runnables, "t.py", text),
            [
                (0, 4, pytest("TestA")),
                (1, 2, pytest("TestA::TestB")),
                (2, 2, pytest("TestA::TestB::test_a")),
            ]
        );
        let text = "def make():\n    class TestA:\n        def test_a(self): pass\n";
        assert_eq!(found(runnables, "t.py", text), []);
    }

    #[test]
    fn python_finds_tests_test_classes_and_methods_and_the_main_guard() {
        let text = "import pytest\n\ndef test_adds():\n    assert 1 + 1 == 2\n\n\nasync def test_waits():\n    pass\n\nclass TestMath:\n    def test_one(self):\n        pass\n\n    def helper(self):\n        pass\n\nclass Other:\n    def test_not(self):\n        pass\n\nif __name__ == '__main__':\n    main()\n";
        let pytest = |node: &str| Target::block(&PYTEST, node);
        assert_eq!(
            found(runnables, "t.py", text),
            [
                (2, 3, pytest("test_adds")),
                (6, 7, pytest("test_waits")),
                (9, 14, pytest("TestMath")),
                (10, 11, pytest("TestMath::test_one")),
                (20, 21, Target::whole(&SCRIPT)),
            ]
        );
    }

    #[test]
    fn pytest_gives_each_test_and_class_an_outcome_and_the_line_of_a_failed_assert() {
        let output = "collecting ... collected 4 items

test_math.py::test_adds PASSED                                           [ 25%]
test_math.py::test_fails FAILED                                          [ 50%]
test_math.py::test_cases[1-2] PASSED                                     [ 75%]
test_math.py::TestMath::test_one PASSED                                  [100%]

=================================== FAILURES ===================================
__________________________________ test_fails __________________________________
test_math.py:6: in test_fails
    assert 1 + 1 == 3
E   assert (1 + 1) == 3
=========================== short test summary info ============================
FAILED test_math.py::test_fails - assert (1 + 1) == 3
";
        let results = read_all(read, output);
        let outcome = |name: &str| results.outcome(name);
        assert_eq!(outcome("test_adds"), Some(RunState::Passed));
        assert_eq!(outcome("test_fails"), Some(RunState::Failed));
        assert_eq!(outcome("test_cases"), Some(RunState::Passed));
        assert_eq!(outcome("TestMath"), Some(RunState::Passed));
        assert_eq!(outcome("test_add"), None);
        assert_eq!(failures(&results), [("test_math.py", 6, "assert (1 + 1) == 3")]);
    }
}
