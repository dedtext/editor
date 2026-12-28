//! A Homebrew Bundle file.
//!
//! Each entry has a key that installs it alone, and the file's tab bar installs every entry. A key pipes the lines
//! of its entry to `brew bundle`.

use crate::features::runner::{Invocation, Results, Runnable, Target, Tool};
use ui::RunState;

/// The calls of a Brewfile that each name one tap or package as their first argument.
const DIRECTIVES: &[&str] = &[
    "tap", "brew", "cask", "mas", "vscode", "go", "cargo", "uv", "npm", "krew", "flatpak",
    "winget", "whalebrew",
];

/// The script that installs the Brewfile given as its first argument.
const INSTALL_ONE: &str = "printf '%s\\n' \"$1\" | brew bundle install --file=-";

/// A Brewfile's entries, or the entry of a directive and a name, such as `cask firefox`.
pub(crate) static BUNDLE: Tool = Tool {
    block_label: |entry| label(directive(entry).0, directive(entry).1),
    covers: true,
    reader: Some(read),
    printed: |_, _, entry| printed(directive(entry).0, directive(entry).1),
    ..Tool::new("Install", |call| {
        let (program, args) = match call.name.map(directive) {
            None => install_all(&call.file_name),
            Some((directive, name)) => {
                let text = std::fs::read_to_string(&call.file).map_err(|e| e.to_string())?;
                install_one(&text, directive, name)?
            }
        };
        let command = Invocation::new(program, args, call.dir.clone()).with("HOMEBREW_COLOR", "1");
        Ok(command.with("HOMEBREW_NO_ENV_HINTS", "1"))
    })
};

/// The directive and the name of the key of an entry.
fn directive(entry: &str) -> (&str, &str) {
    entry.split_once(' ').unwrap_or((entry, ""))
}

/// Whether the file at `path` is a Brewfile, such as `Brewfile` or the global `~/.Brewfile`.
pub(crate) fn brewfile(path: &str) -> bool {
    matches!(path.rsplit('/').next(), Some("Brewfile" | ".Brewfile"))
}

/// Labels the key of the entry `directive` `name` by what `brew bundle` does with it.
pub(crate) fn label(directive: &str, name: &str) -> String {
    let verb = if directive == "tap" { "Tap" } else { "Install" };
    format!("{verb} {name}")
}

/// The directive and the name of the entry that `line` starts, such as `cask` and `firefox`.
fn call(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let end = line.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
    let directive = &line[..end];
    if !DIRECTIVES.contains(&directive) {
        return None;
    }
    let after = &line[end..];
    let rest = match after.strip_prefix('(') {
        Some(rest) => rest.trim_start(),
        None if after.starts_with(char::is_whitespace) => after.trim_start(),
        None => return None,
    };
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let name = &rest[1..];
    let name = &name[..name.find(quote)?];
    (!name.is_empty()).then_some((directive, name))
}

/// Returns how far `line` opens brackets past those that it closes, outside its strings and comment.
fn depth(line: &str) -> isize {
    let (mut depth, mut quote) = (0, None);
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '#') => break,
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Follows the entry that starts at `line` to its last line.
///
/// An entry continues while a bracket is open, or while a line ends in a comma or a backslash.
fn end(lines: &[&str], line: usize) -> usize {
    let (mut at, mut open) = (line, 0);
    loop {
        open += depth(lines[at]);
        let text = lines[at].split(" #").next().unwrap_or_default().trim_end();
        let continues = open > 0 || text.ends_with(',') || text.ends_with('\\');
        if !continues || at + 1 == lines.len() {
            return at;
        }
        at += 1;
    }
}

/// Each entry of a Brewfile, through the lines that continue its arguments.
pub(crate) fn runnables(lines: &[&str]) -> Vec<Runnable> {
    let mut found = Vec::new();
    let mut line = 0;
    while line < lines.len() {
        let Some((directive, name)) = call(lines[line]) else {
            line += 1;
            continue;
        };
        let end = end(lines, line);
        let target = Target::block(&BUNDLE, format!("{directive} {name}"));
        found.push(Runnable { line, end, target });
        line = end + 1;
    }
    found
}

/// The Brewfile that installs only the entry `directive` `name` of `text`.
pub(crate) fn entry(text: &str, directive: &str, name: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let runnable = runnables(&lines)
        .into_iter()
        .find(|r| r.target.name_of(&BUNDLE) == Some(format!("{directive} {name}").as_str()))?;
    let cask_args = (0..runnable.line).filter(|&k| calls(lines[k], "cask_args"));
    let cask_args = cask_args.flat_map(|k| &lines[k..=end(&lines, k)]);
    let entry = cask_args.chain(&lines[runnable.line..=runnable.end]);
    Some(entry.copied().collect::<Vec<_>>().join("\n"))
}

/// Whether `line` calls the method `method`.
fn calls(line: &str, method: &str) -> bool {
    let rest = line.trim_start().strip_prefix(method);
    rest.is_some_and(|rest| rest.starts_with(|c: char| c == '(' || c.is_whitespace()))
}

/// The program and the arguments that install only the entry `directive` `name` of the Brewfile `text`.
pub(crate) fn install_one(
    text: &str,
    directive: &str,
    name: &str,
) -> Result<(String, Vec<String>), String> {
    let entry = entry(text, directive, name)
        .ok_or_else(|| format!("The Brewfile no longer has `{directive} \"{name}\"`"))?;
    let args = ["-c", INSTALL_ONE, "sh", &entry].map(String::from).to_vec();
    Ok(("sh".to_string(), args))
}

/// The normalized name that `brew bundle` prints for the entry `directive` `name`.
///
/// It drops a tap's `homebrew-` prefix and lowercases a formula, a cask or a tap. A cask is named without its tap.
pub(crate) fn printed(directive: &str, name: &str) -> String {
    let tap = |tap: &str| tap.to_lowercase().replacen("/homebrew-", "/", 1);
    match directive {
        "tap" => tap(name),
        "cask" => name.rsplit('/').next().unwrap_or(name).to_lowercase(),
        "brew" => match name.rsplit_once('/') {
            Some((within, formula)) if within.eq_ignore_ascii_case("homebrew/homebrew") => {
                formula.to_lowercase()
            }
            Some((within, formula)) => format!("{}/{}", tap(within), formula.to_lowercase()),
            None => name.to_lowercase(),
        },
        _ => name.to_string(),
    }
}

/// The program and the arguments that install every entry of the Brewfile named `name`.
pub(crate) fn install_all(name: &str) -> (String, Vec<String>) {
    let args = vec!["bundle".to_string(), "install".to_string(), format!("--file={name}")];
    ("brew".to_string(), args)
}

/// Reads a line of `brew bundle`.
pub(crate) fn read(results: &mut Results, line: &str) {
    if let Some(name) = line.strip_prefix("Using ") {
        return results.ended(name, RunState::Passed);
    }
    if let Some((name, _)) =
        line.strip_prefix("Failed to install ").and_then(|r| r.split_once(": "))
    {
        return results.ended(name, RunState::Failed);
    }
    let Some((verb, rest)) = line.split_once(' ') else { return };
    if !["Installing", "Upgrading", "Tapping"].contains(&verb) {
        return;
    }
    match rest.strip_suffix(" has failed!") {
        Some(name) => results.ended(name, RunState::Failed),
        None => results.ended(rest, RunState::Running),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(usize, usize, String)> {
        let lines: Vec<&str> = text.lines().collect();
        let labels = runnables(&lines).into_iter().map(|r| (r.line, r.end, r.target.label()));
        labels.collect()
    }

    #[test]
    fn each_entry_has_a_key_through_the_lines_of_its_arguments() {
        let text = "# Tools\ntap \"user/tools\"\nbrew \"wget\"\nbrew(\"jq\")\nbrew \"postgresql@16\", restart_service: :changed,\n  link: true\ncask 'firefox', args: [\n  \"no-quarantine\",\n]\nmas \"Xcode\", id: 497799835\n# brew \"curl\"\nbrewery \"x\"\nvscode \"rust-lang.rust-analyzer\"\nif OS.mac?\n  cask \"iterm2\"\nend\n";
        assert_eq!(
            found(text),
            [
                (1, 1, "Tap user/tools".to_string()),
                (2, 2, "Install wget".to_string()),
                (3, 3, "Install jq".to_string()),
                (4, 5, "Install postgresql@16".to_string()),
                (6, 8, "Install firefox".to_string()),
                (9, 9, "Install Xcode".to_string()),
                (12, 12, "Install rust-lang.rust-analyzer".to_string()),
                (14, 14, "Install iterm2".to_string()),
            ]
        );
    }

    #[test]
    fn an_entry_installs_alone_with_the_cask_args_above_it() {
        let text = "cask_args appdir: \"~/Applications\"\nbrew \"wget\"\ncask \"firefox\", args: {\n  require_sha: true }\n";
        assert_eq!(
            entry(text, "brew", "wget").unwrap(),
            "cask_args appdir: \"~/Applications\"\nbrew \"wget\""
        );
        let (program, args) = install_one(text, "cask", "firefox").unwrap();
        assert_eq!(program, "sh");
        assert_eq!(
            args[3],
            "cask_args appdir: \"~/Applications\"\ncask \"firefox\", args: {\n  require_sha: true }"
        );
        assert!(install_one(text, "cask", "chrome").is_err());
    }

    #[test]
    fn a_brewfile_is_ruby_known_by_its_name_and_installs_whole_from_its_tab_bar() {
        use crate::filetype::Kind;
        assert!(brewfile("Brewfile") && brewfile("dot/.Brewfile"));
        assert!(!brewfile("Brewfile.lock.json") && !brewfile("Brewfile.bak"));
        assert_eq!(Kind::detect("Brewfile", ""), Some(Kind::Brewfile));
        assert_eq!(Kind::Brewfile.command(), None);
        assert_eq!(Kind::Brewfile.lang(), Some(lex::Lang::Ruby));
        assert_eq!(Kind::detect("Brewfile.lock.json", ""), Some(Kind::Json));
        let unit = |kind, path| crate::features::runner::unit(Some(kind), path, &[]);
        assert_eq!(unit(Kind::Brewfile, "Brewfile"), Some(Target::whole(&BUNDLE)));
        assert_eq!(unit(Kind::Ruby, "Gemfile"), None);
        assert!(Target::whole(&BUNDLE).drawn());
        assert!(!Target::block(&BUNDLE, "brew wget").drawn());
        assert_eq!(Target::whole(&BUNDLE).unit_label(), "Install");
        let key = Target::block(&BUNDLE, "brew wget");
        assert_eq!(key.whole_unit(), Some(Target::whole(&BUNDLE)));
        let keys = |kind, path| {
            crate::features::runner::runnables(Some(kind), path, &"brew \"wget\"\n".into())
        };
        assert_eq!(keys(Kind::Brewfile, "Brewfile").len(), 1);
        assert_eq!(keys(Kind::Ruby, "Gemfile"), []);
    }

    #[test]
    fn an_entry_is_named_as_brew_bundle_prints_it() {
        let names = [
            ("brew", "WGet"),
            ("brew", "homebrew/homebrew/jq"),
            ("brew", "hashicorp/homebrew-tap/terraform"),
            ("cask", "homebrew/cask/Firefox"),
            ("tap", "User/homebrew-Tools"),
            ("mas", "Final Cut Pro"),
        ]
        .map(|(directive, name)| printed(directive, name));
        let expected =
            ["wget", "jq", "hashicorp/tap/terraform", "firefox", "user/tools", "Final Cut Pro"];
        assert_eq!(names, expected);
    }

    #[test]
    fn brew_bundle_marks_each_entry_as_passed_failed_or_running() {
        let mut results = Results::new(BUNDLE.reader);
        let output = "Using wget\nInstalling jq\nTapping user/tools\nTapping user/tools has failed!\nInstalling Final Cut Pro\nFailed to install Final Cut Pro: no account\n";
        output.lines().for_each(|line| results.read(line));
        let outcomes =
            ["wget", "jq", "user/tools", "Final Cut Pro", "curl"].map(|n| results.outcome(n));
        let expected = [
            Some(RunState::Passed),
            Some(RunState::Running),
            Some(RunState::Failed),
            Some(RunState::Failed),
            None,
        ];
        assert_eq!(outcomes, expected);
    }
}
