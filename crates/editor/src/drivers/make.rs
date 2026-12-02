//! A Makefile's targets.

use crate::features::runner::{Invocation, Runnable, Scan, Target, Tool, block_end};

/// A Makefile's targets.
pub(crate) static MAKE: Tool = Tool::new("Run", |call| {
    let args = vec!["-f".into(), call.file_name.clone(), call.name.unwrap_or_default().into()];
    Ok(Invocation::new("make", args, call.dir.clone()))
});

/// Lists the targets of a Makefile.
pub(crate) fn runnables(&Scan { lines, .. }: &Scan) -> Vec<Runnable> {
    let mut found = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let code = text.split('#').next().unwrap_or_default();
        let Some((names, rest)) = code.split_once(':') else { continue };
        // A variable's assignment, such as `X := 1` or `X ::= 1`, is not a rule, and nor is a target-specific one.
        if names.contains(['=', '$'])
            || rest.starts_with('=')
            || rest.starts_with(":=")
            || rest.contains('=') && !rest.contains(';')
        {
            continue;
        }
        let Some(name) = names.split_whitespace().next() else { continue };
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-./+".contains(c);
        if text.starts_with(char::is_whitespace)
            || name.starts_with('.')
            || !name.chars().all(plain)
        {
            continue;
        }
        let end = block_end(lines, line, |text| text.starts_with('\t'));
        found.push(Runnable { line, end, target: Target::block(&MAKE, name) });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::found;

    #[test]
    fn a_makefile_target_runs_through_its_recipe_and_special_targets_and_assignments_do_not() {
        let text = "CARGO ?= cargo\nX := a:b\n.PHONY: build\nbuild:\n\t$(CARGO) build\n\n## Every test.\ntest: build\n\t$(CARGO) test\n\t@echo done\n%.o: %.c\n\tcc $<\nlint: lint-names\n";
        let make = |name: &str| Target::block(&MAKE, name);
        assert_eq!(
            found(runnables, "Makefile", text),
            [(3, 4, make("build")), (7, 9, make("test")), (12, 12, make("lint"))]
        );
    }

    #[test]
    fn a_comment_neither_hides_a_target_nor_ends_its_recipe() {
        let text = "test: build ## Runs with V=1.\n\techo a\n# An aside.\n\techo b\n# The end.\n";
        assert_eq!(found(runnables, "Makefile", text), [(0, 3, Target::block(&MAKE, "test"))]);
    }
}
