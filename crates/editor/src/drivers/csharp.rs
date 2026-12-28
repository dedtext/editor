//! How csharp-ls differs from the protocol.

use std::path::{Path, PathBuf};

use crate::features::lsp::lambdas::{Lambdas, arrow, modified, word};
use crate::filetype::context::{
    Candidate, Context, Contexts, Launch, Other, Uses, folders_below, name_in,
};
use crate::filetype::markers::Marker;
use crate::filetype::{FILE, FormatterSpec, LANGUAGE_SERVER, NONE};

/// The dialect of csharp-ls.
pub(crate) static LAMBDAS: Lambdas =
    Lambdas { names: &["f", "fn", "func", "callback", "lambda"], body: lambda };

/// Reads an arrow or an anonymous `delegate`.
fn lambda(text: &str) -> Option<&str> {
    let text = modified(text, &["static", "async"]);
    word(text, "delegate").or_else(|| arrow(text, "=>"))
}

/// The server of C#.
pub(crate) static CSHARP_LS: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "csharp-ls",
    &["csharp-ls"],
    crate::filetype::Install::Command("dotnet tool install --global csharp-ls"),
    &LAMBDAS,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&CSHARP_LS];

/// CSharpier finds the project's options and ignore file by the path of the file.
static CSHARPIER: FormatterSpec =
    FormatterSpec::command("csharpier", &["dotnet", "csharpier", "format", "--stdin-path", FILE]);

/// The formatters of C# that format only where the project declares one or a person picks one.
pub(crate) const FORMATTERS: &[&FormatterSpec] = &[&NONE, &LANGUAGE_SERVER, &CSHARPIER];

/// The files of a C# project that imply CSharpier, as its options, its ignore file or a local tool.
pub(crate) const MARKERS: &[(&str, Marker)] = &[
    ("csharpier", Marker::File(".csharpierrc")),
    ("csharpier", Marker::File(".csharpierrc.json")),
    ("csharpier", Marker::File(".csharpierrc.yaml")),
    ("csharpier", Marker::File(".csharpierignore")),
    ("csharpier", Marker::Key(".config/dotnet-tools.json", "tools.csharpier")),
];

/// The solution that csharp-ls loads.
pub(crate) static SOLUTION: Context = Context {
    noun: "solution",
    none: Some("No sln"),
    by_module: false,
    own_search: false,
    find,
    launch: Some(|solution| Launch {
        args: vec!["--solution".into(), crate::workspace::paths::native(solution)],
        env: Vec::new(),
    }),
    bin: None,
    installed: |_| false,
    uses: |_: &Uses| None,
    other: Some(Other { label: "Choose solution…", candidate }),
};

/// How deep below a project's folder a solution is looked for.
const DEPTH: usize = 2;

/// Finds the solutions in `folder`.
fn find(folder: &Path, dir: &Path) -> Contexts {
    let solution = |path: &PathBuf| path.extension().is_some_and(|e| e == "sln" || e == "slnx");
    let solutions_in = |dir: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).filter(solution).collect()
    };
    let dirs = folders_below(folder, DEPTH, &|dir| !solutions_in(dir).is_empty());
    let mut solutions: Vec<PathBuf> = dirs.iter().flat_map(|dir| solutions_in(dir)).collect();
    solutions.sort();
    let candidates: Vec<Candidate> =
        solutions.iter().filter_map(|path| candidate(folder, path)).collect();
    let solution_at = |above: &Path| candidates.iter().position(|c| c.path.parent() == Some(above));
    let implied =
        dir.ancestors().take_while(|above| above.starts_with(folder)).find_map(solution_at);
    Contexts { implied: implied.or((!candidates.is_empty()).then_some(0)), candidates, by: None }
}

/// Describes the solution at `path`.
fn candidate(folder: &Path, path: &Path) -> Option<Candidate> {
    let solution = path.extension().is_some_and(|e| e == "sln" || e == "slnx");
    let text = std::fs::read_to_string(path).ok().filter(|_| solution)?;
    let name = name_in(folder, path);
    Some(Candidate {
        path: path.to_path_buf(),
        item: name.clone(),
        name,
        detail: projects(&text),
        installed: false,
    })
}

/// Counts the projects of a solution's text, such as `2 projects`, by its `Project(` lines or `<Project` elements.
fn projects(text: &str) -> String {
    let count = text
        .lines()
        .filter(|l| l.starts_with("Project(") || l.trim_start().starts_with("<Project "))
        .count();
    match count {
        0 => String::new(),
        1 => "1 project".into(),
        count => format!("{count} projects"),
    }
}

#[cfg(test)]
mod tests {
    use super::LAMBDAS;
    use crate::features::lsp::lambdas::assert_hides;

    #[test]
    fn the_solution_nearest_above_a_file_is_implied_among_those_of_its_project() {
        let shop = "Project(\"{X}\") = \"A\", \"A.csproj\"\nEndProject\n".repeat(2);
        let tools = "<Solution>\n  <Project Path=\"t.csproj\" />\n</Solution>\n";
        let files = [("Shop.sln", &*shop), ("tools/Tools.slnx", tools)];
        let root = crate::testing::folder("csharp-sln", &files);
        std::fs::create_dir_all(root.join("tools/src")).unwrap();
        let solutions = super::find(&root, &root.join("tools/src"));
        let rows: Vec<(&str, &str)> =
            solutions.candidates.iter().map(|c| (c.name.as_str(), c.detail.as_str())).collect();
        assert_eq!(rows, [("Shop.sln", "2 projects"), ("tools/Tools.slnx", "1 project")]);
        assert_eq!(solutions.implied, Some(1));
    }

    #[test]
    fn a_lambda_is_an_arrow_or_a_delegate() {
        let hidden = [
            "Go(1, ^static async x => x)",
            "Go(1, ^(int a, int b) => a)",
            "Go(1, ^delegate (int a, int b) { })",
        ];
        assert_hides(&LAMBDAS, "func:", &hidden, &["Go(1, ^Run)", "Go(1, ^a >= b)"]);
    }
}
