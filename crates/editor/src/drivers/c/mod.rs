//! The ways in which clangd, the server of C, C++ and Objective-C, differs from the protocol.

mod hints;

use std::path::{Path, PathBuf};

use ropey::Rope;
use serde_json::Value;
use ui::code::{FootPart, Inlay};

use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::{Dialect, Tier};
use crate::features::lsp::lambdas::{Lambdas, enclosed};
use crate::filetype::context::{Candidate, Context, Contexts, Launch, Other, Uses, folders_below};
use crate::workspace::FilePath;
use crate::workspace::project::Ancestors;

/// The lambdas of C++.
static LAMBDAS: Lambdas = Lambdas {
    names: &["f", "fn", "func", "callback", "lambda"],
    body: |text| {
        let captures = text.starts_with('[');
        enclosed(text).filter(|rest| captures && rest.trim_start().starts_with(['(', '{', '<']))
    },
};

/// The dialect of clangd.
pub(crate) struct Clangd;

impl Dialect for Clangd {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        for related in &mut diagnostic.related {
            related.message = quoted(&related.message);
        }
        diagnostic.message = message(&diagnostic.message);
    }

    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        LAMBDAS.hint(inlay, source, text).min(hints::value(inlay, text))
    }

    fn tiers(&self, inlays: &[Inlay], text: &Rope) -> Vec<Tier> {
        hints::indices(text, inlays)
    }

    fn hover(&self, markdown: String) -> (String, Vec<FootPart>) {
        (hover(&markdown).unwrap_or(markdown), Vec::new())
    }
}

/// Reshapes clangd's hover so that its declaration heads the card.
///
/// clangd heads a hover with the kind and name of the symbol, as `### variable `label``, and ends it with the
/// declaration. These parts say again what the declaration shows, so they are cut:
///
/// - the heading of the kind and name;
/// - the comment of the scope in the declaration, as `// In report`;
/// - the `Type:` of a variable, and the return type and plain parameters of a function.
///
/// The lines of a macro are [`unwrapped`].
///
/// A hover without a closing declaration, such as that of a literal, stays as it is.
pub(crate) fn hover(markdown: &str) -> Option<String> {
    let markdown = markdown.trim_end();
    let body = markdown.strip_prefix("### ")?.split_once('\n')?.1;
    let (rest, fence) = body.rsplit_once("\n```")?.0.rsplit_once("```")?;
    let (info, code) = fence.split_once('\n')?;
    if !["c", "cpp", "objective-c", "objective-cpp"].contains(&info.trim()) {
        return None;
    }
    let code: Vec<&str> = code.lines().skip_while(|line| line.starts_with("// In ")).collect();
    let code = match code.first().is_some_and(|line| line.starts_with("#define ")) {
        true => unwrapped(&code),
        false => code.join("\n"),
    };
    let mut notes = Vec::new();
    let mut parameters = false;
    for line in rest.lines() {
        let words = line.trim_end();
        let code_only = |prefix: &str| {
            words.strip_prefix(prefix).is_some_and(|w| {
                w.starts_with('`') && w.ends_with('`') && w.matches('`').count() == 2
            })
        };
        parameters =
            (parameters || words == "Parameters:") && (words == "Parameters:" || code_only("- "));
        if parameters || code_only("Type: ") || code_only("→ ") || words == "---" {
            continue;
        }
        notes.push(words);
    }
    let notes = notes.join("\n");
    Some(format!("```{info}\n{}\n```\n\n{}", code, notes.trim()).trim_end().to_string())
}

/// Joins the lines of a macro and its expansion that clangd wraps to the width of a page.
///
/// A line that starts inside parentheses joins the one before it. The `\` at the end of a line of the macro is cut.
fn unwrapped(lines: &[&str]) -> String {
    let lines = lines.iter().map(|line| line.strip_suffix('\\').unwrap_or(line).trim_end());
    let text: Vec<char> = lines.collect::<Vec<_>>().join("\n").chars().collect();
    let (mut out, mut open) = (String::with_capacity(text.len()), Vec::new());
    let mut joining = false;
    for (&c, code) in text.iter().zip(hints::code(&text)) {
        if joining && c == ' ' {
            continue;
        }
        joining = c == '\n' && open.last() == Some(&'(');
        match c {
            '(' | '[' | '{' if code => open.push(c),
            ')' | ']' | '}' if code => _ = open.pop(),
            _ => {}
        }
        match joining {
            true if out.ends_with('(') => {}
            true => out.push(' '),
            false => out.push(c),
        }
    }
    out
}

/// Shapes a message of clangd for the editor.
///
/// - The ` (fix available)` after a headline with a code action is cut, because the editor applies no code actions.
/// - A guess at the name that was meant, as in `; did you mean 'total'?`, moves to a line of its own under the
///   headline, so that the headline fits a chip.
/// - Code in clang's quotes, as in `'char *'`, is set between backticks.
pub(crate) fn message(message: &str) -> String {
    let (headline, notes) = message.split_at(message.find('\n').unwrap_or(message.len()));
    let offers = [" (fix available)", " (fixes available)"];
    let headline = offers.iter().find_map(|offer| headline.strip_suffix(offer)).unwrap_or(headline);
    let guess = headline.rfind("; did you mean ").filter(|_| headline.ends_with('?'));
    let (headline, guess) = match guess {
        Some(at) => (
            &headline[..at],
            format!("\nDid you mean {}", &headline[at + "; did you mean ".len()..]),
        ),
        None => (headline, String::new()),
    };
    quoted(&format!("{headline}{guess}{notes}"))
}

/// Sets each span of `text` in clang's single quotes between backticks.
pub(crate) fn quoted(text: &str) -> String {
    quoted_by(text, '\'')
}

/// Sets each span of `text` between two of `quote` between backticks.
///
/// A quote opens only where no letter or digit comes before it, so that an apostrophe inside a word stays. A quote
/// closes only where no letter or digit follows.
pub(crate) fn quoted_by(text: &str, quote: char) -> String {
    let chars: Vec<char> = text.chars().collect();
    let word = |at: Option<&char>| at.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        let opens =
            chars[at] == quote && !word(at.checked_sub(1).and_then(|before| chars.get(before)));
        let close = opens
            .then(|| {
                (at + 2..chars.len()).find(|&end| chars[end] == quote && !word(chars.get(end + 1)))
            })
            .flatten();
        let span = close.map(|end| &chars[at + 1..end]);
        match (close, span) {
            (Some(end), Some(span)) if !span.iter().any(|c| matches!(c, '\n' | '`')) => {
                out.push('`');
                out.extend(span);
                out.push('`');
                at = end + 1;
            }
            _ => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
    out
}

/// The server of C, C++ and Objective-C.
pub(crate) static CLANGD: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "clangd",
    &["clangd"],
    crate::filetype::Install::Guide("https://clangd.llvm.org/installation"),
    &Clangd,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&CLANGD];

/// Picks the folder that a C or C++ file's project starts at.
///
/// - The nearest folder with clangd's own files comes first: `.clangd`, `compile_commands.json` or `compile_flags.txt`.
/// - Else the project starts at the outermost `CMakeLists.txt` or `meson.build` of the nearest unbroken run.
pub(crate) fn project<'a>(a: &Ancestors<'a>) -> Option<&'a Path> {
    let clangd = a.nearest(&[".clangd", DATABASE, "compile_flags.txt"]);
    clangd.or_else(|| a.outermost("CMakeLists.txt")).or_else(|| a.outermost("meson.build"))
}

/// The compilation database that clangd reads the flags of each file from.
const DATABASE: &str = "compile_commands.json";

/// How deep below a project's folder a build folder is looked for.
const DEPTH: usize = 3;

/// The build folder whose compilation database clangd reads.
pub(crate) static BUILD: Context = Context {
    noun: "build folder",
    none: Some("No build"),
    by_module: false,
    own_search: true,
    find,
    launch: Some(|build| Launch {
        args: vec![format!("--compile-commands-dir={}", crate::workspace::paths::native(build))],
        env: Vec::new(),
    }),
    bin: None,
    installed: |_| false,
    uses: |_: &Uses| None,
    other: Some(Other { label: "Choose build folder…", candidate }),
};

/// Finds the build folders in `folder` that have a compilation database.
///
/// clangd looks in each folder above the file's folder `dir`, the nearest first. It takes the first of these:
///
/// - the `CompilationDatabase` of a `.clangd`
/// - a `compile_commands.json`, or the one that it links to
/// - a `compile_commands.json` in its `build` folder
fn find(folder: &Path, dir: &Path) -> Contexts {
    // A database that links to another, as the top's often does, is the same build as its target.
    let has_database =
        |dir: &Path| dir.join(DATABASE).is_file() && !dir.join(DATABASE).is_symlink();
    let builds = folders_below(folder, DEPTH, &has_database);
    let mut candidates: Vec<Candidate> =
        builds.iter().filter_map(|b| candidate(folder, b)).collect();
    let place = |build: &Path| {
        let database = dunce::canonicalize(build.join(DATABASE)).ok()?;
        let same = |c: &Candidate| {
            dunce::canonicalize(c.path.join(DATABASE)).ok() == Some(database.clone())
        };
        candidates.iter().position(same)
    };
    let mut above = dir.ancestors().take_while(|above| above.starts_with(folder));
    let nearest = above.find_map(|above| match configured(above) {
        Some(build) => Some((build, Some(".clangd"))),
        None => [above.to_path_buf(), above.join("build")]
            .into_iter()
            .find(|build| build.join(DATABASE).is_file())
            .map(|build| (build, None)),
    });
    let Some((build, by)) = nearest else {
        return Contexts { candidates, implied: None, by: None };
    };
    // A database that the search did not reach, such as one deeper down or outside the folder, is still clangd's.
    let implied = place(&build).or_else(|| {
        let database = dunce::canonicalize(build.join(DATABASE)).ok()?;
        candidates.push(candidate(folder, database.parent()?)?);
        Some(candidates.len() - 1)
    });
    Contexts { candidates, implied, by: by.map(String::from) }
}

/// Reads the `CompilationDatabase` of the `.clangd` in `dir`.
fn configured(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join(".clangd")).ok()?;
    let line = text.lines().find_map(|line| line.trim().strip_prefix("CompilationDatabase:"))?;
    let path = line.split('#').next()?.trim().trim_matches(['"', '\'']);
    (!path.is_empty()).then(|| dir.join(path))
}

/// Describes the build folder `build` that has a database by its CMake build type.
fn candidate(folder: &Path, build: &Path) -> Option<Candidate> {
    build.join(DATABASE).is_file().then_some(())?;
    let name = match build.strip_prefix(folder) {
        Ok(path) if !path.as_os_str().is_empty() => FilePath::from(path).to_string(),
        _ => crate::workspace::folders::name(build),
    };
    let cache = std::fs::read_to_string(build.join("CMakeCache.txt")).unwrap_or_default();
    let kind = cache.lines().find_map(|line| line.strip_prefix("CMAKE_BUILD_TYPE:STRING="));
    let detail = kind.unwrap_or_default().to_string();
    Some(Candidate {
        path: build.to_path_buf(),
        item: name.clone(),
        name,
        detail,
        installed: false,
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::path::Path;

    use super::find;
    use super::{Clangd, hover, message};
    use crate::features::lsp::lambdas::assert_hides;
    use crate::testing::folder;

    #[test]
    fn a_callbacks_name_is_hidden_before_a_lambda_and_not_before_a_message() {
        let hidden = ["go(1, ^[&, n](int a, int b) { return a; })", "go(1, ^[] { })"];
        assert_hides(&Clangd, "func:", &hidden, &["go(1, ^[self run])", "go(1, ^(a)(b))"]);
    }

    #[test]
    fn code_in_clangs_quotes_is_set_between_backticks() {
        let raw = "Incompatible integer to pointer conversion initializing 'char *' with an expression of type \
            'unsigned int'";
        let shaped = "Incompatible integer to pointer conversion initializing `char *` with an expression of type \
            `unsigned int`";
        assert_eq!(message(raw), shaped);
        let raw = "Use of undeclared identifier 'totl'; did you mean 'total'? (fix available)";
        assert_eq!(message(raw), "Use of undeclared identifier `totl`\nDid you mean `total`?");
    }

    #[test]
    fn a_variables_hover_is_headed_by_its_declaration_alone() {
        let raw = "### variable `label`  \n\n---\nType: `char *`  \n\n---\n```cpp\n// In report\n\
            char *label = total(&items[0])\n```";
        assert_eq!(hover(raw).unwrap(), "```cpp\nchar *label = total(&items[0])\n```");
    }

    #[test]
    fn a_functions_hover_keeps_its_documentation_under_its_declaration() {
        let raw = "### function `total`  \n\n---\n→ `unsigned int`  \nParameters:  \n- `const struct item * item`\n\n\
            The value of every unit of the item on the shelf, in cents.  \n\n---\n```cpp\n\
            static unsigned int total(const struct item *item)\n```";
        let shaped = "```cpp\nstatic unsigned int total(const struct item *item)\n```\n\n\
            The value of every unit of the item on the shelf, in cents.";
        assert_eq!(hover(raw).unwrap(), shaped);
    }

    #[test]
    fn a_hover_that_says_more_than_its_declaration_keeps_the_rest() {
        let raw = "### field `price`  \n\n---\nType: `unsigned int`  \nOffset: 8 bytes  \nSize: 4 bytes\n\n---\n\
            ```cpp\n// In item\nunsigned int price\n```";
        assert_eq!(
            hover(raw).unwrap(),
            "```cpp\nunsigned int price\n```\n\nOffset: 8 bytes\nSize: 4 bytes"
        );
        assert_eq!(
            hover("### `string-literal`  \n\n---\nType: `char[19]`  \nSize: 19 bytes"),
            None
        );
    }

    #[test]
    fn a_macros_hover_joins_the_lines_inside_parentheses_and_keeps_those_of_a_block() {
        let raw = "### macro `raised`  \n\n---\n```cpp\n#define raised(...)              \\\n  \
            slots(sizeof((double[]){__VA_ARGS__}),       \\\n        __VA_ARGS__)\n\n// Expands to\n\
            slots(sizeof((double[]){a, b}), a,\n      b)\n```";
        let shaped = "```cpp\n#define raised(...)\n  slots(sizeof((double[]){__VA_ARGS__}), __VA_ARGS__)\n\n\
            // Expands to\nslots(sizeof((double[]){a, b}), a, b)\n```";
        assert_eq!(hover(raw).unwrap(), shaped);
        let raw = "### macro `SWAP`  \n\n---\n```cpp\n#define SWAP(a, b)   \\\n  do {     \\\n    a = b; \\\n  \
            } while (0)\n\n// Expands to\ndo {\n  x = y;\n} while (0)\n```";
        let shaped = "```cpp\n#define SWAP(a, b)\n  do {\n    a = b;\n  } while (0)\n\n\
            // Expands to\ndo {\n  x = y;\n} while (0)\n```";
        assert_eq!(hover(raw).unwrap(), shaped);
    }

    #[test]
    fn an_apostrophe_inside_a_word_is_not_a_quote() {
        assert_eq!(
            message("the item's 'price' can't be negative"),
            "the item's `price` can't be negative"
        );
        assert_eq!(message("a lone ' quote"), "a lone ' quote");
    }

    #[cfg(unix)]
    fn implied(root: &Path) -> (Option<String>, Option<String>) {
        let builds = find(root, &root.join("src"));
        (builds.implied.map(|at| builds.candidates[at].name.clone()), builds.by)
    }

    #[cfg(unix)]
    #[test]
    fn the_implied_build_folder_is_the_one_that_clangd_finds_by_itself() {
        let files = [
            ("build/compile_commands.json", "[]"),
            ("build/CMakeCache.txt", "CMAKE_BUILD_TYPE:STRING=Debug\n"),
            ("out/release/compile_commands.json", "[]"),
        ];
        let root = folder("c-build", &files);
        assert_eq!(implied(&root), (Some("build".into()), None));
        assert_eq!(find(&root, &root).candidates[0].detail, "Debug");
        let clangd = (".clangd", "CompileFlags:\n  CompilationDatabase: out/release\n");
        let root = folder("c-clangd", &[files[0], files[2], clangd]);
        assert_eq!(implied(&root), (Some("out/release".into()), Some(".clangd".into())));
        let root = folder("c-top", &[files[2]]);
        let database = root.join("out/release/compile_commands.json");
        std::os::unix::fs::symlink(database, root.join("compile_commands.json")).unwrap();
        assert_eq!(implied(&root), (Some("out/release".into()), None));
        let root = folder("c-missed", &[("cmake-build-debug/compile_commands.json", "[]")]);
        let builds = find(&root, &root.join("src"));
        assert_eq!((builds.candidates.len(), builds.implied), (1, None));
    }

    #[test]
    fn a_project_without_a_compilation_database_has_no_build_folder() {
        let root = folder("c-none", &[("CMakeLists.txt", ""), ("src/main.c", "")]);
        assert_eq!(find(&root, &root.join("src")), Default::default());
    }
}
