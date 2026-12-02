//! A Justfile's recipes.

use lex::{Carried, Lang};

use crate::features::runner::{Invocation, Runnable, Scan, Target, Tool, indented_end};

/// A Justfile's recipes.
pub(crate) static JUST: Tool = Tool::new("Run", |call| {
    // `just` colors what it prints through a pipe only where a flag asks for it.
    let args = ["--color", "always", "--justfile", &call.file_name, call.name.unwrap_or_default()];
    Ok(Invocation::new("just", args.map(String::from).to_vec(), call.dir.clone()))
});

/// Whether a file called `name` is a Justfile, such as `justfile`, `Justfile` or `.justfile`, in any case.
pub(crate) fn justfile(name: &str) -> bool {
    name.strip_prefix('.').unwrap_or(name).eq_ignore_ascii_case("justfile")
}

/// Lists the recipes of a Justfile.
pub(crate) fn runnables(&Scan { lines, .. }: &Scan) -> Vec<Runnable> {
    let mut found = Vec::new();
    let (mut line, mut carried) = (0, Carried::Code);
    while line < lines.len() {
        // A line inside a string that spans lines is not a recipe's, whatever it reads as.
        let recipe = lex::recipe(lines[line]).filter(|_| carried == Carried::Code);
        let Some(recipe) = recipe else {
            carried = lex::line(Lang::Just, carried, lines[line]).1;
            line += 1;
            continue;
        };
        let end = indented_end(lines, line);
        if !recipe.requires {
            found.push(Runnable { line, end, target: Target::block(&JUST, recipe.name) });
        }
        line = end + 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::found;

    #[test]
    fn a_recipe_runs_through_its_body_and_one_that_requires_arguments_does_not() {
        let text = "set quiet\nnote := '''\nfake:\n'''\nalias b := build\n\n# Builds it.\n[group('ci')]\nbuild target='all': lint\n    cargo build\n\n    echo it's done:\n\n@lint:\n\techo lint\ndeploy host:\n    fake:\n_all: build lint\n";
        let just = |name: &str| Target::block(&JUST, name);
        assert_eq!(
            found(runnables, "justfile", text),
            [(8, 11, just("build")), (13, 14, just("lint")), (17, 17, just("_all"))]
        );
    }
}
