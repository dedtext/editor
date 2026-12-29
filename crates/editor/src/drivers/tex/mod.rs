//! TeX as a format.
//!
//! A document builds by the first of these that is installed:
//!
//!   - `latexmk`, which runs the engine and BibTeX as often as the references need;
//!   - `tectonic`, which is one program that fetches the packages that a document uses;
//!   - a bare engine, such as `pdflatex`, which runs once and leaves references unresolved until a second build.
//!
//! A document without any of them installed has no key and no button.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::features::runner::{Invocation, Results, Runnable, Target, Tool, located};
use crate::system::installed;

pub(crate) use syntax::{equations, output_math};

pub(crate) mod paper;
mod reader;
mod syntax;

/// The engines that a document can name in a `% !TEX program` line, in the order that one is chosen where it names none.
const ENGINES: [&str; 3] = ["pdflatex", "lualatex", "xelatex"];

/// The programs that are looked for on `PATH`.
pub(crate) const TOOLS: [&str; 5] = ["latexmk", "tectonic", "pdflatex", "lualatex", "xelatex"];

/// The time that the programs on `PATH` are trusted.
const FRESH: Duration = Duration::from_secs(10);

/// The count of lines at the top of a document that are read for a `% !TEX program` line.
const MAGIC_LINES: usize = 20;

/// The program that builds a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Builder {
    /// `latexmk` with the engine that the document names.
    Latexmk(Option<&'static str>),
    Tectonic,
    /// A bare engine, such as `pdflatex`.
    Engine(&'static str),
}

/// Lists the programs of [`TOOLS`] on `PATH`, searching again only once the last search is older than [`FRESH`].
fn here() -> Vec<&'static str> {
    static FOUND: Mutex<Option<(Instant, Vec<&'static str>)>> = Mutex::new(None);
    let mut found = FOUND.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match &*found {
        Some((at, tools)) if at.elapsed() < FRESH => tools.clone(),
        _ => {
            let tools = installed(&TOOLS, crate::system::search_path::path().as_deref());
            *found = Some((Instant::now(), tools.clone()));
            tools
        }
    }
}

/// The builder among the programs `installed` for a document that names the engine `program`.
///
/// A named engine is passed to `latexmk`, and is run alone where it is installed and neither `latexmk` nor `tectonic`
/// is. Tectonic has an engine of its own, so it does not take one.
pub(crate) fn choose(installed: &[&'static str], program: Option<&str>) -> Option<Builder> {
    let has = |name: &str| installed.contains(&name);
    let requested = ENGINES.into_iter().find(|&engine| program == Some(engine));
    if has("latexmk") {
        return Some(Builder::Latexmk(requested));
    }
    if has("tectonic") {
        return Some(Builder::Tectonic);
    }
    let available = requested.filter(|&engine| has(engine));
    available.or_else(|| ENGINES.into_iter().find(|&engine| has(engine))).map(Builder::Engine)
}

/// The engine that `text` names in a `% !TEX program = xelatex` line near its top.
pub(crate) fn program(text: &str) -> Option<&str> {
    text.lines().take(MAGIC_LINES).find_map(|line| {
        let rest = line.trim_start().strip_prefix('%')?.trim_start().strip_prefix('!')?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix("TEX").or_else(|| rest.strip_prefix("TeX"))?.trim_start();
        let (key, value) = rest.split_once('=')?;
        (key.trim().eq_ignore_ascii_case("program")).then(|| value.trim())
    })
}

/// The program and arguments that build the document `name` with `builder`.
///
/// Each prints an error as `file:line: message`, which [`crate::features::runner::Failure`] is read from, and writes the SyncTeX
/// file that a viewer jumps between the source and the PDF by.
pub(crate) fn build(builder: Builder, name: &str, configured: bool) -> (String, Vec<String>) {
    let tex = ["-interaction=nonstopmode", "-file-line-error", "-synctex=1"];
    let (program, args): (&str, Vec<&str>) = match builder {
        Builder::Latexmk(engine) => {
            // Without a named engine, a `latexmkrc` chooses, and otherwise `-pdf` makes a PDF by `pdflatex`.
            let mode = match engine {
                Some("lualatex") => Some("-lualatex"),
                Some("xelatex") => Some("-xelatex"),
                Some(_) => Some("-pdf"),
                None if configured => None,
                None => Some("-pdf"),
            };
            ("latexmk", mode.into_iter().chain(tex).collect())
        }
        Builder::Tectonic => ("tectonic", vec!["--synctex"]),
        Builder::Engine(engine) => (engine, tex.to_vec()),
    };
    let args = args.into_iter().chain([name]).map(String::from).collect();
    (program.to_string(), args)
}

/// Picks the builder of the document at `file` among the programs on `PATH`.
pub(crate) fn builder(file: &Path) -> Option<Builder> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    choose(&here(), program(&text))
}

/// A TeX document, built into its PDF by the best program that is installed.
pub(crate) static DOCUMENT: Tool = Tool {
    reader: Some(read),
    ..Tool::new("Build", |call| {
        let builder = builder(&call.file).ok_or_else(none_installed)?;
        let (program, args) = build(builder, &call.file_name, configured(&call.dir));
        // TeX breaks its lines at 79 columns, which would split a long path from the line of its error.
        Ok(Invocation::new(program, args, call.dir.clone()).with("max_print_line", "10000"))
    })
};

/// Whether the folder `dir` has a `latexmkrc`.
pub(crate) fn configured(dir: &Path) -> bool {
    ["latexmkrc", ".latexmkrc"].iter().any(|name| dir.join(name).is_file())
}

/// Why a document cannot build.
pub(crate) fn none_installed() -> String {
    format!("No TeX program is installed, such as `{}`", TOOLS.join("`, `"))
}

/// Lists the key of a TeX document on `\begin{document}` to `\end{document}`.
///
/// A file that is `\input` by another has no `document` environment, so it has no key and no button.
pub(crate) fn runnables(lines: &[&str], installed: bool) -> Vec<Runnable> {
    if !installed {
        return Vec::new();
    }
    let opens = |text: &&str| text.trim_start().starts_with("\\begin{document}");
    let Some(line) = lines.iter().position(opens) else { return Vec::new() };
    let closes = |text: &&str| text.trim_start().starts_with("\\end{document}");
    let end = lines[line..].iter().position(closes).map_or(lines.len() - 1, |k| line + k);
    vec![Runnable { line, end, target: Target::whole(&DOCUMENT) }]
}

/// Whether a program to build a document is on this process's `PATH`.
pub(crate) fn any_installed() -> bool {
    !here().is_empty()
}

/// Reads a line of a TeX build.
pub(crate) fn read(results: &mut Results, line: &str) {
    let line = line.strip_prefix("error: ").unwrap_or(line);
    let Some((file, at, message)) = located(line) else { return };
    let extension = file.rsplit_once('.').map(|(_, extension)| extension);
    if matches!(extension, Some("tex" | "ltx" | "latex" | "sty" | "cls" | "dtx")) {
        results.failed(None, (file, at), message);
    }
}

/// The server of TeX.
pub(crate) static TEXLAB: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "texlab",
    &["texlab"],
    crate::filetype::Install::Command("cargo install --locked texlab"),
    &crate::features::lsp::dialect::Plain,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&TEXLAB];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{failures, folder, frames, opened_in, read_all};

    #[test]
    fn the_programs_installed_are_those_of_tools_in_the_folders_of_the_path() {
        let dir = crate::testing::programs("installed", &["tectonic", "xelatex", "texlab"]);
        assert_eq!(installed(&TOOLS, Some(dir.as_os_str())), ["tectonic", "xelatex"]);
        assert!(installed(&TOOLS, None).is_empty());
    }

    #[test]
    fn latexmk_is_chosen_before_tectonic_and_tectonic_before_an_engine_alone() {
        assert_eq!(choose(&[], None), None);
        assert_eq!(choose(&["xelatex", "tectonic", "latexmk"], None), Some(Builder::Latexmk(None)));
        assert_eq!(choose(&["xelatex", "tectonic"], None), Some(Builder::Tectonic));
        assert_eq!(choose(&["xelatex", "lualatex"], None), Some(Builder::Engine("lualatex")));
    }

    #[test]
    fn a_named_engine_goes_to_latexmk_or_runs_alone_where_it_is_installed() {
        assert_eq!(choose(&["latexmk"], Some("xelatex")), Some(Builder::Latexmk(Some("xelatex"))));
        assert_eq!(
            choose(&["pdflatex", "xelatex"], Some("xelatex")),
            Some(Builder::Engine("xelatex"))
        );
        assert_eq!(choose(&["pdflatex"], Some("xelatex")), Some(Builder::Engine("pdflatex")));
        assert_eq!(choose(&["tectonic"], Some("lualatex")), Some(Builder::Tectonic));
        assert_eq!(choose(&["latexmk"], Some("rm -rf")), Some(Builder::Latexmk(None)));
    }

    #[test]
    fn the_program_is_read_from_a_magic_comment_near_the_top() {
        assert_eq!(program("% !TEX program = xelatex\n\\documentclass{article}"), Some("xelatex"));
        assert_eq!(program("%!TeX program=lualatex"), Some("lualatex"));
        assert_eq!(program("% !TEX root = main.tex"), None);
        assert_eq!(program("% TEX program = xelatex"), None);
        let late = format!("{}% !TEX program = xelatex", "\n".repeat(MAGIC_LINES));
        assert_eq!(program(&late), None);
    }

    #[test]
    fn each_builder_prints_errors_with_their_lines_and_writes_synctex() {
        let line = |builder, configured| {
            let (program, args) = build(builder, "main.tex", configured);
            format!("{program} {}", args.join(" "))
        };
        let tex = "-interaction=nonstopmode -file-line-error -synctex=1";
        assert_eq!(line(Builder::Latexmk(None), false), format!("latexmk -pdf {tex} main.tex"));
        assert_eq!(line(Builder::Latexmk(None), true), format!("latexmk {tex} main.tex"));
        assert_eq!(
            line(Builder::Latexmk(Some("xelatex")), true),
            format!("latexmk -xelatex {tex} main.tex")
        );
        assert_eq!(
            line(Builder::Latexmk(Some("pdflatex")), true),
            format!("latexmk -pdf {tex} main.tex")
        );
        assert_eq!(line(Builder::Tectonic, false), "tectonic --synctex main.tex");
        assert_eq!(line(Builder::Engine("lualatex"), false), format!("lualatex {tex} main.tex"));
    }

    #[test]
    fn a_folder_with_a_latexmkrc_is_configured() {
        let dir = folder("configured", &[]);
        assert!(!configured(&dir));
        std::fs::write(dir.join(".latexmkrc"), "$pdf_mode = 5;").unwrap();
        assert!(configured(&dir));
    }

    #[test]
    fn a_document_has_one_key_on_its_document_environment_where_a_program_is_installed() {
        let text =
            "\\documentclass{article}\n\\begin{document}\nHello.\n  \\end{document}\n% after";
        let lines: Vec<&str> = text.lines().collect();
        let keys: Vec<_> =
            runnables(&lines, true).into_iter().map(|r| (r.line, r.end, r.target)).collect();
        assert_eq!(keys, [(1, 3, Target::whole(&DOCUMENT))]);
        assert!(runnables(&lines, false).is_empty());
        assert!(runnables(&["\\section{Intro}", "% \\begin{document}"], true).is_empty());
        let open: Vec<_> =
            runnables(&["\\begin{document}", "x"], true).iter().map(|r| r.end).collect();
        assert_eq!(open, [1]);
    }

    #[test]
    fn every_builder_is_a_tool_whose_output_is_read_as_tex() {
        let mut results = crate::features::runner::Results::new(DOCUMENT.reader);
        results.read("./main.tex:12: Undefined control sequence.");
        assert_eq!(results.failures.len(), 1);
    }

    #[test]
    fn the_unit_of_a_document_is_its_build_which_is_drawn_in_the_drawer_and_a_chapter_has_none() {
        let keyed = [Runnable { line: 0, end: 0, target: Target::whole(&DOCUMENT) }];
        let unit = |path, runnables: &[Runnable]| {
            crate::features::runner::unit(Some(crate::filetype::Kind::Tex), path, runnables)
        };
        assert_eq!(unit("a.tex", &keyed), Some(Target::whole(&DOCUMENT)));
        assert_eq!(unit("chapter.tex", &[]), None);
        assert!(Target::whole(&DOCUMENT).drawn());
        assert_eq!(Target::whole(&DOCUMENT).label(), "Build");
        assert_eq!(Target::whole(&DOCUMENT).unit_label(), "Build");
    }

    #[test]
    fn a_tex_file_offers_its_preview_which_sets_it_as_a_paper() {
        use crate::window::{Command, On};
        let source = "\\documentclass{article}\n\\begin{document}\n\\section{Rates}\nA fee of $r$ a day.\n\\end{document}\n";
        let (screen, mut app) = opened_in("paper", &[("fees.tex", source)], "fees.tex");
        assert!(app.runs(Command::ShowDocument, On::Shown));
        app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(shot.has("fee") && shot.has("day.") && !shot.has("\\section"), "{shot:?}");
    }

    #[test]
    fn a_tex_build_gives_the_line_of_each_error_in_a_tex_source() {
        let output = "(./main.tex
LaTeX2e <2024-11-01>
(/usr/local/texlive/2024/texmf-dist/tex/latex/base/article.cls
Document Class: article 2024/06/29 v1.4n Standard LaTeX document class
(/usr/local/texlive/2024/texmf-dist/tex/latex/base/size10.clo))
./main.tex:12: Undefined control sequence.
l.12 \\foo
./chapters/intro.tex:3: LaTeX Error: Environment itemiz undefined.
main.aux:4: not a source
Output written on main.pdf (1 page, 12345 bytes).
Latexmk: Errors, so I did not complete making targets";
        assert_eq!(
            failures(&read_all(read, output)),
            [
                ("./main.tex", 12, "Undefined control sequence."),
                ("./chapters/intro.tex", 3, "LaTeX Error: Environment itemiz undefined."),
            ]
        );
    }

    #[test]
    fn a_tectonic_error_is_read_after_its_prefix() {
        let output = "note: Running TeX ...\nerror: main.tex:5: Undefined control sequence\nerror: halted on potentially-recoverable error as specified";
        assert_eq!(
            failures(&read_all(read, output)),
            [("main.tex", 5, "Undefined control sequence")]
        );
    }
}
