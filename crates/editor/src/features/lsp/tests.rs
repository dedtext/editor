use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Modifiers;
use ropey::Rope;
use serde_json::{Value, json};
use ui::testing::{Screen, press};

use crate::filetype::ServerSpec;
use crate::workspace::FilePath;

use crate::document::marks::Semantic;
use crate::document::{Doc, Syntax, Text, TextView};
use crate::drivers::rust::RUSTFMT;
use crate::features::lsp::{Event, Server};
use crate::filetype::{Kind, LANGUAGE_SERVER};

use crate::system::Limits;
#[cfg(unix)]
use crate::testing::window;
use crate::testing::{
    FAKE, app, char_pos, click_on, code_text, colors, completing, dot_and_pick, draw_until, folder,
    frames, keyed, logged, opened, opened_in, retype, selection, sent, serve, served, soon,
    text_edit, until, with_settings, within,
};
use crate::window::{On, Root, Scope};
use crate::workspace::paths;

/// Picks the first server that `kind` lists.
fn spec(kind: Kind) -> &'static ServerSpec {
    kind.filetype().servers[0]
}

#[test]
fn a_suggestion_is_split_from_a_related_message_of_rust_analyzer_alone() {
    let raw = json!({"message": "x", "relatedInformation": [{"message": "consider borrowing here: `&`"}]});
    let related = |kind| {
        let d = refined(kind, &raw);
        d.related.into_iter().map(|r| (r.message, r.replacements)).collect::<Vec<_>>()
    };
    assert_eq!(related(Kind::Rust), [("consider borrowing here".into(), vec!["&".to_string()])]);
    for kind in [Kind::Python, Kind::Go, Kind::TypeScript] {
        assert_eq!(related(kind), [("consider borrowing here: `&`".into(), Vec::new())]);
    }
}

#[test]
fn the_info_before_each_note_of_ty_is_cut_and_the_spaces_after_it_set_a_list_item_in() {
    let raw = "Cannot resolve imported module `fontTools.ttLib`\n\
        info: Searched in the following paths during module resolution:\n\
        info:   1. vendored://stdlib (stdlib typeshed stubs vendored by ty)\n\
        info:\n\
        info: make sure your Python environment is properly configured: https://docs.astral.sh/ty";
    let shaped = "Cannot resolve imported module `fontTools.ttLib`\n\
        Searched in the following paths during module resolution:\n  \
        1. vendored://stdlib (stdlib typeshed stubs vendored by ty)\n\
        \n\
        make sure your Python environment is properly configured: https://docs.astral.sh/ty";
    assert_eq!(message(Kind::Python, raw), shaped);
}

#[test]
fn the_info_before_a_line_is_kept_in_a_message_of_a_server_other_than_ty() {
    let raw = "unused variable\ninfo: it is never read";
    for kind in [Kind::Rust, Kind::Go, Kind::TypeScript] {
        assert_eq!(message(kind, raw), raw);
    }
}

#[test]
fn the_offer_of_a_fix_after_a_headline_of_clangd_is_cut() {
    let raw = "Use of undeclared identifier 'totl'; did you mean 'total'? (fix available)";
    let shaped = "Use of undeclared identifier `totl`\nDid you mean `total`?";
    for kind in [Kind::C, Kind::Cpp, Kind::ObjC] {
        assert_eq!(message(kind, raw), shaped);
    }
    let raw = "Unused include (fixes available)\n\nIncluded here";
    assert_eq!(message(Kind::C, raw), "Unused include\n\nIncluded here");
    let plain = "Format specifies type `char *` but the argument has type `unsigned int`";
    assert_eq!(message(Kind::C, plain), plain);
}

#[test]
fn clangd_keeps_the_note_of_where_the_name_that_it_guesses_is_declared() {
    let place = json!({"uri": "file:///a.rs", "range": {"start": {"line": 1, "character": 0}}});
    let raw = json!({
        "message": "Use of undeclared identifier 'totl'; did you mean 'total'? (fix available)",
        "relatedInformation": [
            {"location": place, "message": "'total' declared here"},
            {"location": place, "message": "'other' declared here"},
        ],
    });
    let notes =
        |kind| refined(kind, &raw).related.into_iter().map(|r| r.message).collect::<Vec<_>>();
    assert_eq!(notes(Kind::C), ["`total` declared here", "`other` declared here"]);
    assert_eq!(notes(Kind::Rust), ["'total' declared here", "'other' declared here"]);
}

#[test]
fn only_clangd_heads_a_hover_with_its_declaration() {
    let contents = json!({"kind": "markdown", "value": "### variable `n`\n\n---\nType: `int`\n\n---\n```cpp\nint n\n```"});
    let head = |kind| {
        super::hovered(&contents, spec(kind).dialect).and_then(|h| h.head).map(|(code, _)| code)
    };
    assert_eq!(head(Kind::C), Some("int n".into()));
    assert_eq!(head(Kind::Rust), None);
}

#[test]
fn rust_analyzer_heads_a_hover_with_its_declaration_and_puts_its_module_in_the_foot() {
    let value =
        "```rust\ncore::time\n```\n\n```rust\npub struct Duration\n```\n\n---\n\nA span of time.";
    let contents = json!({"kind": "markdown", "value": value});
    let hover = super::hovered(&contents, spec(Kind::Rust).dialect).expect("a hover");
    assert_eq!(hover.head, Some(("pub struct Duration".into(), "rust".into())));
    assert_eq!(hover.body, "A span of time.");
    assert_eq!(hover.foot.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["core::time"]);
}

#[test]
fn the_offer_of_a_fix_is_kept_in_a_message_of_a_server_other_than_clangd() {
    let raw = "unused import (fix available)";
    for kind in [Kind::Rust, Kind::Python, Kind::Go] {
        assert_eq!(message(kind, raw), raw);
    }
}

#[test]
fn only_the_checks_that_rust_analyzer_relays_describe_the_saved_file() {
    let saved = |kind, source| refined(kind, &json!({"message": "x", "source": source})).saved;
    assert!(saved(Kind::Rust, "rustc") && saved(Kind::Rust, "clippy"));
    assert!(!saved(Kind::Rust, "rust-analyzer") && !saved(Kind::Python, "ty"));
}

#[test]
fn only_a_run_of_cargo_by_rust_analyzer_is_a_check_that_leaves_it_answering() {
    for title in ["cargo check", "cargo clippy", "cargo check (1/2)"] {
        assert!(spec(Kind::Rust).dialect.checking(title), "{title}");
    }
    for title in ["Indexing", "Roots Scanned", "Fetching", "Building CrateGraph"] {
        assert!(!spec(Kind::Rust).dialect.checking(title), "{title}");
    }
    assert!(!spec(Kind::Python).dialect.checking("cargo check"));
}

#[test]
fn a_rust_module_defines_its_name_only_where_its_body_is_in_place() {
    let defines = |after: &str| {
        let text = Rope::from_str(after);
        spec(Kind::Rust).dialect.defines("namespace", &|| text.chars())
    };
    assert!(!defines(";\n") && !defines("  ;"));
    assert!(defines(" {}") && defines(" {\n    fn f() {}\n}") && defines(""));
}

#[test]
fn a_declaration_defines_its_name_for_a_server_other_than_rust_analyzer() {
    let text = Rope::from_str(";");
    assert!(spec(Kind::Python).dialect.defines("namespace", &|| text.chars()));
    assert!(spec(Kind::Rust).dialect.defines("function", &|| text.chars()));
}

#[test]
fn only_rust_analyzer_is_asked_what_runs() {
    assert!(spec(Kind::Rust).dialect.runnables().is_some());
    assert!(spec(Kind::Python).dialect.runnables().is_none());
    assert!(spec(Kind::Go).dialect.runnables().is_none());
}

#[test]
fn jdtls_keeps_the_state_of_each_project_by_its_whole_path() {
    let arguments = |root: &str| spec(Kind::Java).dialect.arguments(Path::new(root));
    let data = |root: &str| PathBuf::from(&arguments(root)[1]);
    assert_eq!(arguments("/w/one/server")[0], "-data");
    assert_ne!(data("/w/one/server"), data("/w/two/server"));
    assert_eq!(data("/w/one/server"), data("/w/one/server"));
    assert!(data("/w/one/server").starts_with(crate::system::storage::cache().join("jdtls")));
}

#[test]
fn only_jdtls_is_given_arguments_after_its_command() {
    assert!(spec(Kind::Rust).dialect.arguments(Path::new("/w")).is_empty());
}

#[test]
fn jdtls_is_started_with_options_and_alone_is_asked_for_the_text_of_a_library_class() {
    let options = spec(Kind::Java).dialect.initialization().unwrap();
    assert_eq!(options["extendedClientCapabilities"]["classFileContentsSupport"], true);
    assert_eq!(spec(Kind::Java).dialect.library(), Some("java/classFileContents"));
    assert!(spec(Kind::Rust).dialect.initialization().is_none());
    assert!(spec(Kind::Go).dialect.library().is_none());
}

#[test]
fn a_server_that_asks_for_configuration_gets_each_section_in_order_and_null_for_one_not_given() {
    let items = json!({"items": [{"section": "editor"}, {"section": "js/ts"}, {}]});
    let answers = spec(Kind::TypeScript).configured(&items);
    assert_eq!(answers[1]["inlayHints"]["parameterNames"]["enabled"], "all");
    assert_eq!((&answers[0], &answers[2]), (&Value::Null, &Value::Null));
    assert_eq!(spec(Kind::Rust).configured(&items), json!([null, null, null]));
}

#[test]
fn ty_names_the_name_that_it_says_is_not_defined_between_backticks() {
    let undefined = |kind, code| {
        let raw = json!({"message": "Name `display` used when not defined", "code": code});
        refined(kind, &raw).undefined_name
    };
    assert_eq!(undefined(Kind::Python, "unresolved-reference"), Some("display".into()));
    assert_eq!(undefined(Kind::Python, "unresolved-import"), None);
    assert_eq!(undefined(Kind::Rust, "unresolved-reference"), None);
}

/// The diagnostic that the server of `kind` means by `raw`.
fn refined(kind: Kind, raw: &Value) -> crate::features::lsp::ServerDiagnostic {
    let mut diagnostic = error((0, 0), (0, 0), raw["message"].as_str().unwrap_or_default());
    let related = raw["relatedInformation"].as_array().into_iter().flatten();
    diagnostic.related = (related.map(|r| crate::features::lsp::Related {
        path: "a.rs".into(),
        at: (0, 0),
        message: r["message"].as_str().unwrap_or_default().into(),
        replacements: Vec::new(),
    }))
    .collect();
    spec(kind).dialect.diagnostic(&mut diagnostic, raw);
    diagnostic
}

/// The message that the server of `kind` means by `raw`.
fn message(kind: Kind, raw: &str) -> String {
    refined(kind, &json!({"message": raw})).message
}

/// Collects the events of `server` until `done` accepts one, or a minute passes.
fn events_until(server: &mut Server, mut done: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let (start, mut seen) = (Instant::now(), Vec::new());
    while start.elapsed() < Duration::from_secs(60) {
        for event in server.events() {
            if let Event::Failed(why) = &event {
                panic!("{why}");
            }
            if let Some(why) = server.missing() {
                panic!("{why}");
            }
            let found = done(&event);
            seen.push(event);
            if found {
                return seen;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the server said nothing in time");
}

/// An error that runs from `start` to `end` of the version that the server stamps it with, and says `message`.
fn error(
    start: (usize, usize),
    end: (usize, usize),
    message: &str,
) -> crate::features::lsp::ServerDiagnostic {
    let (related, undefined, message) = (Vec::new(), None, message.into());
    crate::features::lsp::ServerDiagnostic {
        start,
        end,
        severity: ui::code::Severity::Error,
        message,
        code_lines: Vec::new(),
        related,
        saved: false,
        undefined_name: undefined,
        code: None,
        unused: false,
        deprecated: false,
    }
}

#[test]
fn ty_and_ruff_are_run_by_uvx_where_they_are_not_on_the_path() {
    let ruff = format!("ruff{EXE_SUFFIX}");
    let (root, bin) = (folder("uvx-root", &[]), folder("bin", &[(&ruff, "")]));
    let path = std::env::join_paths([folder("empty", &[]), bin.clone()]).unwrap();
    let resolve = |command: &[&str]| Kind::Python.resolve((&root, None), command, Some(&path));
    let ruff = crate::workspace::paths::native(&bin.join(ruff));
    assert_eq!(resolve(&["ty", "server"]), ["uvx", "ty", "server"]);
    assert_eq!(resolve(&["ruff", "format"]), [ruff.as_str(), "format"]);
    assert_eq!(resolve(&["gofmt"]), ["gofmt"], "uvx fetches only Python's tools");
    assert_eq!(Kind::Python.resolve((&root, None), &["ruff"], None), ["uvx", "ruff"]);
}

#[test]
fn a_python_project_runs_its_own_ruff_before_the_one_on_the_path() {
    let (script, ruff) = ("#!/bin/sh\n", format!("ruff{EXE_SUFFIX}"));
    let relative = format!("{}/{ruff}", crate::drivers::python::env::VENV_BIN);
    let root = folder("venv-ruff", &[(&relative, script)]);
    let bin = folder("path-ruff", &[(&ruff, script)]);
    let path = bin.clone().into_os_string();
    let project_ruff = crate::workspace::paths::native(&root.join(relative));
    assert_eq!(
        Kind::Python.resolve((&root, None), &["ruff", "format"], Some(&path)),
        [project_ruff.as_str(), "format"]
    );
    let global = crate::workspace::paths::native(&bin.join(ruff));
    assert_eq!(
        Kind::Go.resolve((&root, None), &["ruff"], Some(&path)),
        [global],
        "Go keeps no programs"
    );
}

#[cfg(unix)]
#[test]
fn a_formatter_that_fails_is_named_by_its_program_and_not_by_its_path() {
    let ruff = "#!/bin/sh\nexit 3\n";
    let (screen, mut app) = window("ruff-fails", &[("a.py", "x=1\n"), (".venv/bin/ruff", ruff)]);
    let ruff = app.root().join(".venv/bin/ruff");
    std::fs::set_permissions(&ruff, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // macOS checks a new program before its first run, which can take longer than a save waits.
    app.shared.limits.save = Duration::from_secs(60);
    opened(&screen, &mut app, "a.py");
    retype(&mut app.text("a.py"), "x=2\n");
    app.window.tabs.save(&screen.ctx, &app.at("a.py"));
    draw_until(&screen, &mut app, |shot| {
        shot.has("Saved `a.py` without formatting") && shot.has("`ruff` exited with 3")
    });
}

#[test]
fn a_typescript_project_runs_its_own_server_before_the_one_on_the_path() {
    let (script, tsgo) = ("#!/bin/sh\n", if cfg!(windows) { "tsgo.cmd" } else { "tsgo" });
    let relative = format!("node_modules/.bin/{tsgo}");
    let root = folder("node-tsgo", &[(&relative, script)]);
    let path = folder("path-tsgo", &[(tsgo, script)]).into_os_string();
    let project_tsgo = crate::workspace::paths::native(&root.join(relative));
    let (_, command) = Kind::TypeScript.command().unwrap();
    assert_eq!(
        Kind::TypeScript.resolve((&root, None), command, Some(&path)),
        [project_tsgo.as_str(), "--lsp", "--stdio"]
    );
    assert_eq!(Kind::JavaScript.resolve((&root, None), command, Some(&path))[0], project_tsgo);
}

#[test]
fn ty_reports_an_unresolved_name_and_colors_and_finds_a_definition() {
    let text = "def f(x):\n    return x\n\nprint(f(1))\nprint(undefined)\n";
    let root = folder("ty", &[("a.py", text)]);
    assert_eq!(Kind::Python.command(), Some(("ty", &["ty", "server"][..])));
    let mut server = Server::start(
        Kind::Python.servers()[0].clone(),
        (Kind::Python, &root, None),
        &Default::default(),
        Limits::default(),
    );
    let file = FilePath::from(&*root.join("a.py"));
    server.open(&file, 0, text.into());
    let seen = events_until(
        &mut server,
        |e| matches!(e, Event::Diagnostics { items, .. } if !items.is_empty()),
    );
    let Some(Event::Diagnostics { path, items, .. }) = seen.last() else {
        panic!("another event came")
    };
    assert_eq!((path.as_str(), server.program()), (file.as_str(), "ty"));
    let found: Vec<_> = items.iter().map(|d| (d.start, d.undefined_name.as_deref())).collect();
    assert_eq!(found, [((4, 6), Some("undefined"))]);
    assert_eq!(items[0].severity, ui::code::Severity::Error);
    server.tokens(&file, 0, text.into());
    let seen = events_until(&mut server, |e| matches!(e, Event::Tokens { .. }));
    assert!(matches!(seen.last(), Some(Event::Tokens { tokens, .. }) if !tokens.is_empty()));
    server.definition(&file, (3, 6));
    let seen =
        events_until(&mut server, |e| matches!(e, Event::Definition { .. } | Event::NoDefinition));
    assert!(matches!(seen.last(), Some(Event::Definition { path, at: (0, _) }) if *path == file));
    server.change(&file, 1, vec![(Some(((4, 6), (4, 15))), "f".into())]);
    events_until(
        &mut server,
        |e| matches!(e, Event::Diagnostics { version: Some(1), items, .. } if items.is_empty()),
    );
}

/// Asks `server` with `request` until `done` takes an answer, and gives that answer.
///
/// The answers that `done` refuses ask again once the server is not indexing, and `done` ignores the other events.
fn ask_until(
    server: &mut Server,
    mut request: impl FnMut(&mut Server),
    done: impl Fn(&Event) -> Option<bool>,
) -> Event {
    let (mut requested, mut answer) = (false, None);
    within(Duration::from_secs(120), || {
        if !requested && !server.indexing() {
            request(server);
            requested = true;
        }
        for event in server.events() {
            if let Event::Failed(why) = &event {
                panic!("{why}");
            }
            if let Some(why) = server.missing() {
                panic!("{why}");
            }
            match done(&event) {
                Some(true) => answer = Some(event),
                Some(false) => requested = false,
                None => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
        answer.is_some()
    });
    answer.unwrap()
}

#[test]
fn rust_analyzer_colors_and_finds_a_definition() {
    let text = "fn helper() -> u32 {\n    1\n}\n\nfn main() {\n    let _ = helper();\n    assert!(true);\n}\n\nmod other;\n\nmod inline {}\n";
    // A workspace of its own, since the folder is under this repository's, whose members do not list it.
    let manifest =
        "[workspace]\n\n[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    let root =
        folder("ra", &[("Cargo.toml", manifest), ("src/main.rs", text), ("src/other.rs", "")]);
    // A request never expires, since a server slowed by load answers late but still answers.
    let wait = Duration::from_secs(86_400);
    let limits = Limits { interactive: wait, background: wait, ..Limits::default() };
    let mut server = Server::start(
        Kind::Rust.servers()[0].clone(),
        (Kind::Rust, &root, None),
        &Default::default(),
        limits,
    );
    let file = FilePath::from(&*root.join("src/main.rs"));
    server.open(&file, 0, text.into());
    // It knows no definition and colors nothing until it has loaded the package, so each is requests again.
    let definition = ask_until(
        &mut server,
        |server| server.definition(&file, (5, 13)),
        |event| match event {
            Event::Definition { .. } => Some(true),
            Event::NoDefinition => Some(false),
            _ => None,
        },
    );
    assert!(matches!(definition, Event::Definition { path, at: (0, 3) } if path == file));
    let token = |tokens: &[(_, _, Semantic)], at| {
        tokens.iter().find(|(start, ..)| *start == at).map(|(.., s)| (s.defines, s.foreign))
    };
    // Its tokens mark `assert` as a library's only once it has loaded the standard library too.
    let tokens = ask_until(
        &mut server,
        |server| server.tokens(&file, 0, text.into()),
        |event| match event {
            Event::Tokens { tokens, .. } => Some(token(tokens, (6, 4)) == Some((false, true))),
            _ => None,
        },
    );
    let Event::Tokens { tokens, .. } = tokens else { panic!("another event came") };
    let expected = (Some((true, false)), Some((false, false)));
    assert_eq!((token(&tokens, (0, 3)), token(&tokens, (5, 12))), expected, "{tokens:?}");
    let expected = (Some((false, false)), Some((true, false)));
    let found = (token(&tokens, (9, 4)), token(&tokens, (11, 4)));
    assert_eq!(found, expected, "{tokens:?}");
}

#[test]
fn a_finding_for_an_older_version_lands_on_its_chars_after_an_edit_before_it() {
    let root = folder("versions", &[("a.py", "z = '😀' + y\n")]);
    let mut doc = Doc::read(&root, "a.py").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    retype(&mut doc, "import os\nz = '😀' + y\n");
    // In version 0, `y` is on line 0 at UTF-16 column 11, which is char 10.
    let regions = doc.regions(0, [((0, 11), (0, 12), ())], true);
    let at = regions[0].0.clone();
    assert_eq!(doc.text().chars().skip(at.start).take(at.len()).collect::<String>(), "y");
    assert_eq!(doc.regions(1, [((1, 11), (1, 12), ())], true)[0].0, at);
    assert_eq!(doc.regions(0, [((0, 10), (0, 11), ())], false)[0].0, at, "in chars");
    assert_eq!(doc.regions(1, [((1, 99), (1, 99), ())], true)[0].0, 21..22, "at its line's end");
    // A version newer than the text describes nothing.
    assert!(doc.regions(2, [((0, 0), (0, 1), ())], true).is_empty());
    // Diagnostics converted on arrival move with each later splice.
    let found = doc.regions(0, [((0, 11), (0, 12), ui::code::Meaning::Kind)], true);
    doc.set_diagnostics(found);
    retype(&mut doc, "import os\nzz = '😀' + y\n");
    let at = doc.diagnostics()[0].0.clone();
    assert_eq!(doc.text().slice(at).to_string(), "y");
}

/// Lists the hints of the names of parameters in the window's file at `path`.
fn parameter_hints(app: &Root, path: &str) -> Vec<(String, String)> {
    let Some(doc) = app.tabs.doc(&app.at(path)) else { return Vec::new() };
    let inlays = app.extensions.servers.inlays(doc, true);
    let parameters = inlays.iter().filter(|inlay| inlay.kind == ui::code::InlayKind::Parameter);
    let code = |at: usize| doc.text().chars_at(at).take(4).collect();
    parameters.map(|inlay| (inlay.label.clone(), code(inlay.at))).collect()
}

#[test]
fn gopls_reports_the_names_of_parameters_except_a_callbacks_before_a_function_literal() {
    let text = "package main\n\nfunc each(count int, f func(int) int) int {\n\treturn count\n}\n\n\
        func double(n int) int { return n * 2 }\n\nfunc main() {\n\tshown := each(3, double)\n\t\
        hidden := each(2, func(n int) int { return n })\n\t_ = shown + hidden\n}\n";
    let files = [("go.mod", "module probe\n\ngo 1.24\n"), ("a.go", text)];
    let (screen, mut app) = opened_in("gopls-hints", &files, "a.go");
    within(Duration::from_secs(60), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        parameter_hints(&app, "a.go").len() >= 3
    });
    let hints = [("count:", "3, d"), ("f:", "doub"), ("count:", "2, f")];
    assert_eq!(parameter_hints(&app, "a.go"), hints.map(|(a, b)| (a.into(), b.into())));
}

#[test]
fn tsgo_reports_the_names_of_parameters_except_a_callbacks_before_an_arrow() {
    let text = "function each(count: number, fn: (n: number) => number): number {\n  return count;\n}\n\
        const double = (n: number) => n * 2;\nconst shown = each(3, double);\n\
        const hidden = each(2, (n) => n);\n";
    let (screen, mut app) = opened_in("tsgo-hints", &[("a.ts", text)], "a.ts");
    within(Duration::from_secs(60), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        parameter_hints(&app, "a.ts").len() >= 3
    });
    let hints = [("count:", "3, d"), ("fn:", "doub"), ("count:", "2, (")];
    assert_eq!(parameter_hints(&app, "a.ts"), hints.map(|(a, b)| (a.into(), b.into())));
}

#[test]
fn clangd_reports_an_undeclared_name() {
    let text = "int main(void) {\n    return undefined;\n}\n";
    let root = folder("clangd", &[("a.c", text)]);
    let mut server = Server::start(
        Kind::C.servers()[0].clone(),
        (Kind::C, &root, None),
        &Default::default(),
        Limits::default(),
    );
    let file = FilePath::from(&*root.join("a.c"));
    server.open(&file, 0, text.into());
    let seen = events_until(
        &mut server,
        |e| matches!(e, Event::Diagnostics { items, .. } if !items.is_empty()),
    );
    let Some(Event::Diagnostics { path, items, .. }) = seen.last() else {
        panic!("another event came")
    };
    assert_eq!(*path, file);
    assert!(
        items.iter().any(|d| d.severity == ui::code::Severity::Error && d.start.0 == 1),
        "{:?}",
        items.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn a_notebook_keeps_every_finding_but_that_an_ipython_builtin_is_not_defined() {
    let undefined = |name: &str| {
        let undefined = Some(name.to_string());
        crate::features::lsp::ServerDiagnostic {
            undefined_name: undefined,
            ..error((1, 0), (1, 7), name)
        }
    };
    let script = "display(displays)\n";
    let root = folder("builtin", &[("a.py", &format!("# %%\n{script}")), ("b.py", script)]);
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, root);
    for (path, found) in [("a.py", ["displays"].as_slice()), ("b.py", &["display", "displays"])] {
        let path = &app.at(path);
        opened(&screen, &mut app, path);
        app.set_diagnostics(path.clone(), 0, vec![undefined("display"), undefined("displays")]);
        let headlines: Vec<_> = app.diagnostics.tallied(path).map(|f| &f.why.headline).collect();
        assert_eq!(headlines, found, "{path}");
    }
}

#[test]
fn an_overload_is_cut_to_the_parameters_of_its_call_wherever_edits_moved_the_call() {
    let signature = "(a: int, b: int = 0, c: int = 0, d: int = 0) -> int";
    let row = |app: &mut Root, version: i32| {
        let path = app.at("a.py");
        let code = ui::code::DiagnosticCode { text: "no-matching-overload".into(), href: None };
        let line = ui::code::CodeLine { code: signature.into(), ..Default::default() };
        let found = crate::features::lsp::ServerDiagnostic {
            code: Some(code),
            code_lines: vec![line],
            ..error((0, 4), (0, 12), "No overload")
        };
        app.set_diagnostics(path.clone(), version, vec![found]);
        app.diagnostics.tallied(&path).next().unwrap().why.code_lines[0].code.clone()
    };
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, folder("overload", &[("a.py", "x = go(1, 2)\n")]));
    let path = app.at("a.py");
    opened(&screen, &mut app, &path);
    let sent = app.tabs.doc(&path).unwrap().version();
    assert_eq!(row(&mut app, sent), "(a: int, b: int = 0, …) -> int");
    retype(&mut app.text("a.py"), "y = 1\nx = go(1, 2)\n");
    assert_eq!(row(&mut app, sent), "(a: int, b: int = 0, …) -> int", "the call moved a line down");
    let now = app.tabs.doc(&path).unwrap().version();
    assert_eq!(row(&mut app, now + 1), signature, "the text of that version is not known");
}

#[test]
fn picking_a_finding_puts_the_caret_at_its_line_and_column_in_a_file_already_active_too() {
    let text = "x = 1\ny = shape.heigh\n";
    let root = folder("finding", &[("a.txt", text)]);
    let screen = ui::testing::Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, root);
    app.set_diagnostics(app.at("a.txt"), 0, vec![error((1, 10), (1, 15), "No field heigh")]);
    let mut shot;
    let caret = "Line 2, Column 11";
    for click in [Some("x = 1"), None] {
        draw_until(&screen, &mut app, |shot| shot.has(ui::icon::X_CIRCLE));
        click_on(&screen, &mut app, ui::icon::X_CIRCLE);
        draw_until(&screen, &mut app, |shot| shot.has("a.txt") && shot.has("Ln 2, Col 11"));
        shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        // The file's line ends in a chip of the same words, under the tally's popup.
        screen.draw(shot.click_top("No field heigh"), |ui| app.draw(ui));
        draw_until(&screen, &mut app, |shot| shot.has(caret));
        shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        if let Some(click) = click {
            screen.draw(shot.click(click), |ui| app.draw(ui));
            shot = screen.draw(Vec::new(), |ui| app.draw(ui));
            assert!(!shot.has(caret) && shot.starts("Line 1, Column"), "{shot:?}");
        }
    }
}

#[test]
fn typing_beside_a_server_that_never_reads_keeps_the_frames_coming_until_it_stops() {
    // A frame that waited on the server would hang for the 60 seconds that the fake does not read. A loaded machine
    // needs a few seconds for the rest, so the limit lies between.
    let limit = Duration::from_secs(30);
    let root = folder("deaf", &[("a.py", &"x = 1\n".repeat(200))]);
    let (done, frames) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let screen = ui::testing::Screen::new(egui::vec2(800.0, 200.0));
        let mut app = app(&screen.ctx, root.clone());
        let limits = Limits { background: Duration::from_millis(50), ..app.shared.limits };
        let command = ["python3", "-c", FAKE, "/dev/null", "deaf"];
        let server = Server::run(
            Kind::Python.servers()[0].clone(),
            Kind::Python,
            &root,
            &screen.ctx,
            limits,
            &command,
        );
        app.extensions
            .servers
            .insert_server((root.clone(), Kind::Python, Kind::Python.servers()[0].name), server);
        opened(&screen, &mut app, "a.py");
        // The clock stands still, since a restart within the test would start a server that goes deaf too, and the
        // fourth stop would end the restarts.
        let time = screen.ctx.input(|i| i.time);
        // Typed before `initialize` is answered, the changes wait unbounded for it, and all fill the queue at once in
        // whichever frame it is read, too late for the queue to have stayed full for the background limit.
        within(limit, || screen.draw_at(time, Vec::new(), |ui| app.draw(ui)).starts("ty"));
        for _ in 0..200 {
            let mut doc = app.text("a.py");
            let typed = format!("{}x", doc.text());
            retype(&mut doc, &typed);
            screen.draw_at(time, Vec::new(), |ui| app.draw(ui));
        }
        let id = (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name);
        while app.extensions.servers.server(&id).unwrap().halt.is_none() {
            screen.draw_at(time, Vec::new(), |ui| app.draw(ui));
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = done.send(());
    });
    frames.recv_timeout(limit).expect("200 frames and then a stop of ty within the limit");
}

#[test]
fn a_late_request_is_cancelled_and_a_server_that_keeps_stopping_is_given_up() {
    let root = folder("restart", &[("a.py", "x = 1\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let screen = ui::testing::Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, root.clone());
    let ms = Duration::from_millis;
    let limits = Limits { interactive: ms(50), background: ms(50), ..app.shared.limits };
    let command = ["python3", "-c", FAKE, &log, "quit"];
    let server = Server::run(
        Kind::Python.servers()[0].clone(),
        Kind::Python,
        &root,
        &screen.ctx,
        limits,
        &command,
    );
    app.extensions
        .servers
        .insert_server((root.clone(), Kind::Python, Kind::Python.servers()[0].name), server);
    app.open(&screen.ctx, &app.at("a.py"), true);
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    let text = app.tabs.doc(&app.at("a.py")).unwrap().text().clone();
    let server = app
        .extensions
        .servers
        .server_mut(&(app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name))
        .unwrap();
    let file = FilePath::from(&*root.join("a.py"));
    server.definition(&file, (0, 0));
    let later = screen.ctx.input(|i| i.time) + 0.06;
    screen.draw_at(later, Vec::new(), |_| {});
    assert!(server.events().is_empty(), "a late definition says nothing");
    let late = "textDocument/definition was not answered in time";
    assert!(server.logged().any(|line| line == late));
    server.tokens(&file, 2, text);
    let methods = |method: &str| logged(&log, method).len();
    soon(|| server.events().is_empty() && methods("textDocument/semanticTokens/full") == 2);
    assert_eq!(methods("$/cancelRequest"), 1);
    let id = (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name);
    soon(|| {
        let mut doc = app.text("a.py");
        let typed = format!("{}x", doc.text());
        retype(&mut doc, &typed);
        screen.draw(Vec::new(), |ui| app.draw(ui)).has("ty stopped")
    });
    let why = "It stopped because `python3` exited with 1: it quit at a change";
    let server = app.extensions.servers.server(&id).unwrap();
    assert!(server.logged().any(|line| line == why));
    let stops = |why: &str| server.logged().filter(|line| line.starts_with(why)).count();
    assert_eq!(stops("It stopped because"), 4);
    // Something else may kill a start on a loaded machine before the file is opened, so only the others count.
    let quits = stops("It stopped because `python3` exited with 1");
    assert!(quits > 1, "{:?}", server.logged().collect::<Vec<_>>());
    assert_eq!(methods("textDocument/didOpen"), quits);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has(why), "no toast says why");
    screen.draw(shot.click("ty stopped"), |ui| app.draw(ui));
    let open = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(open.has("`python3` exited with 1: it quit at a change") && open.has("Restart"));
}

#[test]
fn a_text_too_large_to_send_is_closed_in_its_server_until_it_shrinks() {
    let (screen, mut app, log) = served("x = 1\n", "plain", "{}");
    app.shared.limits.message_size = 32;
    let path = app.at("a.py");
    app.text(&path).splice(0..0, "y = 2222222222\n");
    sent(&screen, &mut app, &log, "textDocument/didClose", 1);
    for _ in 0..3 {
        screen.draw(Vec::new(), |ui| app.draw(ui));
    }
    assert!(logged(&log, "textDocument/didChange").is_empty());
    app.text(&path).splice(0..15, "");
    let opened = sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    assert_eq!(opened["params"]["textDocument"]["text"], "x = 1\n");
}

#[test]
fn a_servers_work_shows_beside_its_name_once_it_has_run_a_while_until_it_ends() {
    let (screen, mut app, log) = served("x = 1\n", "progress", "{}");
    let capabilities = &logged(&log, "initialize")[0]["params"]["capabilities"];
    assert_eq!(capabilities["window"]["workDoneProgress"], true);
    let id = (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name);
    until(&screen, &mut app, |app| {
        !app.extensions.servers.server(&id).unwrap().progress.is_empty()
    });
    let young = app.extensions.servers.server(&id).unwrap().progress[0].began.elapsed();
    if young < Duration::from_millis(300) {
        assert!(!screen.draw(Vec::new(), |ui| app.draw(ui)).has("Indexing 5/10"));
    }
    draw_until(&screen, &mut app, |shot| shot.has("Indexing 5/10"));
    assert!(
        app.extensions.servers.server(&id).unwrap().progress[0].began.elapsed()
            >= app.shared.limits.quiet
    );
    app.text("a.py").splice(0..1, "y");
    draw_until(&screen, &mut app, |shot| shot.has("ty") && !shot.has("Indexing"));
}

#[test]
fn a_servers_popover_gives_its_version_and_cancels_a_task_that_the_server_lets_cancel() {
    let (screen, mut app, log) = served("x = 1\n", "progress", "{}");
    draw_until(&screen, &mut app, |shot| shot.has("Indexing 5/10"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Indexing 5/10"), |ui| app.draw(ui));
    let open = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(open.has("ty 0.1.0 · working") && open.has("50%") && open.has("Open log"), "{open:?}");
    screen.draw(open.click("Cancel"), |ui| app.draw(ui));
    let cancel = sent(&screen, &mut app, &log, "window/workDoneProgress/cancel", 1);
    assert_eq!(cancel["params"]["token"], 7);
}

#[test]
fn open_log_shows_what_the_server_printed_on_stderr_and_logged_in_a_read_only_tab() {
    let (screen, mut app, _) = served("x = 1\n", "progress", "{}");
    draw_until(&screen, &mut app, |shot| shot.has("Indexing 5/10"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Indexing 5/10"), |ui| app.draw(ui));
    let open = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(open.click("Open log"), |ui| app.draw(ui));
    let log = crate::workspace::paths::log("ty");
    draw_until(&screen, &mut app, |shot| shot.has("it began on stderr") && shot.has("it logged"));
    assert_eq!(app.tabs.active_path().map(FilePath::as_str), Some(log.as_str()));
    assert!(!crate::workspace::paths::on_disk(&log));
    let before = app.tabs.doc(&log).unwrap().text().to_string();
    screen.draw(vec![egui::Event::Text("x".into())], |ui| app.draw(ui));
    assert_eq!(app.tabs.doc(&log).unwrap().text().to_string(), before, "the log is read-only");
}

#[test]
fn while_its_server_indexes_a_files_code_waits_and_f2_renames_nothing() {
    let (screen, mut app, _) = served("x = 1\n", "progress", r#"{"renameProvider": true}"#);
    draw_until(&screen, &mut app, |shot| shot.has("Indexing 5/10"));
    assert!(crate::testing::code_editor(&app, &app.at("a.py")).waiting);
    let f2 = || vec![ui::testing::key(egui::Key::F2, Modifiers::NONE)];
    screen.draw(f2(), |ui| app.draw(ui));
    assert!(!screen.draw(Vec::new(), |ui| app.draw(ui)).has("Rename Symbol"));
    app.text("a.py").splice(0..1, "y");
    draw_until(&screen, &mut app, |shot| !shot.has("Indexing 5/10"));
    assert!(!crate::testing::code_editor(&app, &app.at("a.py")).waiting);
    screen.draw(f2(), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Rename Symbol"));
}

#[test]
fn a_change_is_sent_as_a_range_in_the_servers_encoding_or_as_the_whole_text_where_it_asks() {
    let at = |column: usize| json!({"line": 0, "character": column});
    let range =
        |column| json!([{"range": {"start": at(column), "end": at(column + 1)}, "text": "w"}]);
    for (capabilities, changes) in [
        (r#"{"textDocumentSync": 2}"#, range(11)),
        (r#"{"textDocumentSync": {"change": 2}, "positionEncoding": "utf-32"}"#, range(10)),
        ("{}", json!([{"text": "z = '😀' + w\n"}])),
    ] {
        let (screen, mut app, log) = served("z = '😀' + y\n", "listen", capabilities);
        app.text("a.py").splice(13..14, "w");
        let change = sent(&screen, &mut app, &log, "textDocument/didChange", 1);
        assert_eq!(change["params"]["contentChanges"], changes, "{capabilities}");
    }
}

#[test]
fn a_save_formats_by_the_servers_edits_as_one_step_of_the_history_keeping_the_selection() {
    let formats = r#"{"documentFormattingProvider": true}"#;
    let (screen, mut app, _) = served("x=1\n", "format", formats);
    let mut doc = app.text("a.py");
    retype(&mut doc, "x=1\ny=2\n");
    doc.set_selection((6, 6));
    app.window.tabs.save(&screen.ctx, &app.at("a.py"));
    clean(&screen, &mut app, "a.py");
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "x = 1\ny=2\n");
    assert_eq!(
        selection(&app, &app.at("a.py")),
        (8, 8),
        "the selection stays on the `2` after the edit before it"
    );
    let mut doc = app.text("a.py");
    doc.undo(false);
    assert_eq!(doc.text(), "x=1\ny=2\n");
    let overlapping = [((0, 0), (0, 2), "x".into()), ((0, 1), (0, 3), "y".into())];
    assert_eq!(crate::document::doc::edited(&"abc".into(), &overlapping, false), None);
}

#[test]
fn a_save_with_format_on_save_switched_off_writes_the_text_as_it_is() {
    let formats = r#"{"documentFormattingProvider": true}"#;
    let (screen, mut app, log) = served("x=1\n", "format", formats);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let item = if shot.has("4 spaces") { "4 spaces" } else { "Tabs" };
    frames(&screen, &mut app, vec![shot.click(item)]);
    let card = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(card.has("Format on save"), "{card:?}");
    let switch = card.shapes.iter().rev().find_map(|s| match &s.shape {
        egui::Shape::Circle(knob) => Some(knob.center),
        _ => None,
    });
    let switch = switch.expect("a knob");
    frames(&screen, &mut app, ui::testing::click_frames(switch).to_vec());
    let root = app.root().to_path_buf();
    assert!(!app.shared.settings.format_on_save(&Scope::new(Kind::Python, Some(&root))));
    retype(&mut app.text("a.py"), "x=1\ny=2\n");
    app.window.tabs.save(&screen.ctx, &app.at("a.py"));
    clean(&screen, &mut app, "a.py");
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "x=1\ny=2\n");
    assert!(logged(&log, "textDocument/formatting").is_empty());
}

#[test]
fn a_save_tells_the_server_once_the_file_is_written() {
    let (screen, mut app, log) = served("x = 1\n", "listen", "{}");
    retype(&mut app.text("a.py"), "x = 2\n");
    app.window.tabs.save(&screen.ctx, &app.at("a.py"));
    clean(&screen, &mut app, "a.py");
    let saved = sent(&screen, &mut app, &log, "textDocument/didSave", 1);
    assert!(saved["params"]["textDocument"]["uri"].as_str().unwrap().ends_with("/a.py"), "{saved}");
    frames(&screen, &mut app, vec![Vec::new(); 3]);
    assert_eq!(logged(&log, "textDocument/didSave").len(), 1);
}

#[test]
fn a_server_that_formats_too_slowly_leaves_the_file_saved_as_it_is_and_says_why() {
    let formats = r#"{"documentFormattingProvider": true}"#;
    let (screen, mut app, _) = served("x=1\n", "listen", formats);
    app.shared.limits.save = Duration::from_millis(100);
    retype(&mut app.text("a.py"), "x=1\ny=2\n");
    let start = Instant::now();
    app.window.tabs.save(&screen.ctx, &app.at("a.py"));
    // The toast comes as the formatting gives up, and the write that it starts ends a frame or more after.
    soon(|| {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        shot.has("Saved `a.py` without formatting")
            && !app.tabs.doc(&app.at("a.py")).unwrap().dirty()
    });
    // The server never answers, so only the format limit ends the wait, and the rest is slack for a loaded machine.
    assert!(start.elapsed() < Duration::from_secs(30));
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "x=1\ny=2\n");
}

#[test]
fn automatic_asks_the_server_and_falls_back_to_the_kinds_command_where_the_server_refuses() {
    let root = folder("rustfmt", &[("a.rs", "fn main() {}\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, root.clone());
    // A loaded machine can take over 10 s to start rustfmt.
    app.shared.limits.save = Duration::from_secs(30);
    let formats = r#"{"documentFormattingProvider": true}"#;
    let command = ["python3", "-c", FAKE, &log, "refuse", formats];
    serve(&screen, &mut app, Kind::Rust, &command);
    app.open(&screen.ctx, &app.at("a.rs"), true);
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    let ctx = screen.ctx.clone();
    let save = |app: &mut Root, text: &str| {
        retype(&mut app.text("a.rs"), text);
        app.window.tabs.save(&ctx, &app.at("a.rs"));
    };
    let read = || std::fs::read_to_string(root.join("a.rs")).unwrap();
    save(&mut app, "fn main(){let x=1;}\n");
    clean(&screen, &mut app, "a.rs");
    assert_eq!(logged(&log, "textDocument/formatting").len(), 1, "Automatic asks the server first");
    assert_eq!(read(), "fn main() {\n    let x = 1;\n}\n");
    save(&mut app, "fn main(){let x=;}\n");
    draw_until(&screen, &mut app, |shot| shot.has("Saved `a.rs` without formatting"));
    clean(&screen, &mut app, "a.rs");
    assert_eq!(read(), "fn main(){let x=;}\n");
    // The server picked alone leaves the file as it is where it refuses.
    app.shared.settings.choose_formatter(&Scope::new(Kind::Rust, Some(&root)), &LANGUAGE_SERVER);
    save(&mut app, "fn main(){let y=1;}\n");
    clean(&screen, &mut app, "a.rs");
    assert_eq!(read(), "fn main(){let y=1;}\n");
    // A command picked runs without asking the server.
    let requests = logged(&log, "textDocument/formatting").len();
    app.shared.settings.choose_formatter(&Scope::new(Kind::Rust, Some(&root)), &RUSTFMT);
    save(&mut app, "fn main(){let z=1;}\n");
    clean(&screen, &mut app, "a.rs");
    assert_eq!(logged(&log, "textDocument/formatting").len(), requests);
    assert_eq!(read(), "fn main() {\n    let z = 1;\n}\n");
}

#[test]
fn format_code_formats_the_text_as_one_step_of_the_history_without_a_save() {
    let formats = r#"{"documentFormattingProvider": true}"#;
    let (screen, mut app, _) = served("x=1\n", "format", formats);
    let path = app.at("a.py");
    app.run_command(&screen.ctx, crate::window::Command::FormatCode, On::Shown);
    until(&screen, &mut app, |app| app.tabs.doc(&path).unwrap().text() == "x = 1\n");
    assert!(app.tabs.doc(&path).unwrap().dirty() && !app.tabs.doc(&path).unwrap().writing());
    assert_eq!(std::fs::read_to_string(app.root().join("a.py")).unwrap(), "x=1\n");
    app.text("a.py").undo(false);
    assert_eq!(app.tabs.doc(&path).unwrap().text(), "x=1\n");
}

#[test]
fn format_code_reports_a_formatter_that_is_not_installed_and_a_save_does_not() {
    let (screen, mut app) = opened_in("absent-formatter", &[("a.css", "a{}\n")], "a.css");
    let command = r#"{"command": ["editor-no-such-program"]}"#;
    let language = r#"{"formatters": ["absent"], "formatter": "absent"}"#;
    let files = [("formatters/absent.json", command), ("languages/css.json", language)];
    with_settings(&screen, &mut app, &files);
    let css = app.at("a.css");
    until(&screen, &mut app, |app| app.shared.settings.format_on_save(&app.window.scope(&css)));
    retype(&mut app.text("a.css"), "b{}\n");
    app.window.tabs.save(&screen.ctx, &css);
    clean(&screen, &mut app, "a.css");
    assert_eq!(std::fs::read_to_string(app.root().join("a.css")).unwrap(), "b{}\n");
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!shot.has("Saved `a.css` without formatting"), "{shot:?}");
    app.run_command(&screen.ctx, crate::window::Command::FormatCode, On::Shown);
    draw_until(&screen, &mut app, |shot| {
        shot.has("Could not format `a.css`")
            && shot.has("`editor-no-such-program` is not installed")
    });
}

#[test]
fn a_component_that_rustup_offers_to_add_is_not_installed() {
    let why = "`rustfmt` exited with 1: help: run `rustup component add rustfmt` to install it";
    assert!(super::missing(why));
    assert!(!super::missing("`rustfmt` exited with 1: error: expected expression, found `;`"));
}

#[cfg(unix)]
fn write_program(folder: &Path, name: &str, script: &str) {
    let file = folder.join(name);
    std::fs::write(&file, script).unwrap();
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_formatter_in_a_folder_of_the_search_path_runs_with_that_folder_on_its_own_path() {
    let bin = folder("search-path-bin", &[]);
    write_program(&bin, "upper", "#!/bin/sh\nexec upper-inner\n");
    write_program(&bin, "upper-inner", "#!/bin/sh\nexec tr a-z A-Z\n");
    let (screen, mut app) = opened_in("search-path", &[("a.css", "a{}\n")], "a.css");
    // macOS checks a new program before its first run, which can take longer than a person waits.
    app.shared.limits.interactive = Duration::from_secs(60);
    let main = json!({"tools": {"path": [bin]}}).to_string();
    let language = r#"{"formatters": ["upper"], "formatter": "upper"}"#;
    let files = [
        ("preferences.json", main.as_str()),
        ("formatters/upper.json", r#"{"command": ["upper"]}"#),
        ("languages/css.json", language),
    ];
    with_settings(&screen, &mut app, &files);
    let css = app.at("a.css");
    until(&screen, &mut app, |app| app.shared.settings.format_on_save(&app.window.scope(&css)));
    app.run_command(&screen.ctx, crate::window::Command::FormatCode, On::Shown);
    within(Duration::from_secs(60), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        app.tabs.doc(&css).unwrap().text() == "A{}\n"
    });
}

#[cfg(unix)]
#[test]
fn a_folder_added_to_the_search_path_starts_the_server_that_was_missing() {
    let bin = folder("search-path-server", &[]);
    write_program(&bin, "late-ls", "#!/bin/sh\nexec cat > \"$0.log\"\n");
    let (screen, mut app) = opened_in("search-path-late", &[("a.css", "a{}\n")], "a.css");
    let language = r#"{"servers": ["late-ls"], "server": "late-ls"}"#;
    let files =
        [("servers/late-ls.json", r#"{"command": ["late-ls"]}"#), ("languages/css.json", language)];
    with_settings(&screen, &mut app, &files);
    draw_until(&screen, &mut app, |shot| shot.has("late-ls not installed"));
    let main = json!({"tools": {"path": ["...", bin]}}).to_string();
    std::fs::write(crate::testing::settings_path("preferences.json"), main).unwrap();
    app.shared.settings.store.refresh();
    let log = bin.join("late-ls.log");
    within(Duration::from_secs(60), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        std::fs::read_to_string(&log).is_ok_and(|text| text.contains("initialize"))
    });
}

#[test]
fn format_code_says_that_the_server_picked_does_not_format() {
    let (screen, mut app, _) = served("x=1\n", "listen", "{}");
    let scope = app.window.scope(&app.at("a.py"));
    app.shared.settings.choose_formatter(&scope, &LANGUAGE_SERVER);
    app.run_command(&screen.ctx, crate::window::Command::FormatCode, On::Shown);
    draw_until(&screen, &mut app, |shot| {
        shot.has("Could not format `a.py`") && shot.has("`ty` does not format this file")
    });
}

#[test]
fn format_code_asks_for_a_formatter_where_none_is_picked() {
    let (screen, mut app) = opened_in("no-formatter", &[("a.swift", "let x = 1\n")], "a.swift");
    app.run_command(&screen.ctx, crate::window::Command::FormatCode, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("Select a formatter"));
}

#[test]
fn change_formatter_lists_the_formatters_of_the_kind_and_a_pick_applies_to_the_files_folder() {
    let (screen, mut app, _) = served("x = 1\n", "listen", "{}");
    frames(&screen, &mut app, vec![Vec::new()]);
    app.run_command(&screen.ctx, crate::window::Command::ChangeFormatter, On::Shown);
    let picker = frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
    for name in ["Select a formatter", "Automatic", "ruff format", "black", "Language server"] {
        assert!(picker.has(name), "{name} is missing from {:?}", picker.texts());
    }
    frames(&screen, &mut app, ui::testing::click_frames(picker.at("black")).to_vec());
    let root = app.root().to_path_buf();
    let picked =
        app.shared.settings.formatter(&Scope::new(Kind::Python, Some(&root))).map(|f| f.name);
    assert_eq!(picked, Some("black"));
}

/// Paints `app` until the open file of `path` is clean.
fn clean(screen: &Screen, app: &mut Root, path: &str) {
    let path = &app.at(path);
    within(Duration::from_secs(60), || {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        !app.tabs.doc(path).unwrap().dirty()
    });
}

#[test]
fn hovering_a_name_shows_the_servers_markdown_in_the_popover() {
    let (screen, mut app, _) = served("def double(x):\n    return x * 2\n", "listen", "{}");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let pos = char_pos(&shot, "def double(x):", 6);
    screen.draw(vec![egui::Event::PointerMoved(pos)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Doubles its argument.") && shot.has("double"));
}

#[test]
fn describe_symbol_holds_the_card_of_the_word_at_the_caret_until_escape_or_a_move_of_the_caret() {
    let caps = r#"{"hoverProvider": true}"#;
    let (screen, mut app, _) = served("def double(x):\n    return x * 2\n", "listen", caps);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let view = app.tabs.active().unwrap();
    let place =
        |app: &mut Root, at: usize| app.tabs.tab_mut(view).unwrap().views.text.selection = (at, at);
    place(&mut app, 6);
    let describe = ui::testing::key(egui::Key::Space, Modifiers::CTRL | Modifiers::SHIFT);
    let describe = match cfg!(target_os = "macos") {
        true => describe,
        false => ui::testing::key(
            egui::Key::Space,
            Modifiers::CTRL | Modifiers::SHIFT | Modifiers::COMMAND,
        ),
    };
    screen.draw(vec![describe.clone()], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Doubles its argument."));
    let far = egui::Event::PointerMoved(egui::pos2(screen.size.x - 4.0, screen.size.y - 4.0));
    let shot = screen.draw(vec![far], |ui| app.draw(ui));
    assert!(shot.has("Doubles its argument."), "the card stays wherever the pointer is");
    screen.draw(vec![press(egui::Key::Escape)], |ui| app.draw(ui));
    assert!(!screen.draw(Vec::new(), |ui| app.draw(ui)).has("Doubles its argument."));
    screen.draw(vec![describe], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Doubles its argument."));
    place(&mut app, 1);
    assert!(!screen.draw(Vec::new(), |ui| app.draw(ui)).has("Doubles its argument."));
}

#[test]
fn a_fence_that_opens_a_hover_is_its_head_and_a_rule_under_it_is_dropped() {
    let contents = json!({"kind": "markdown", "value": "```python\nbound method Item.total() -> int\n```\n---\nThe value of every unit."});
    let hover = super::hovered(&contents, &super::dialect::Plain).expect("a hover");
    let head = Some(("bound method Item.total() -> int".to_string(), "python".to_string()));
    assert_eq!((hover.head, hover.body.as_str()), (head, "The value of every unit."));
}

#[test]
fn a_hover_of_plain_text_keeps_its_line_breaks_and_its_marks() {
    let contents = json!({"kind": "plaintext", "value": "int(x) -> integer\n*not* emphasis"});
    let hover = super::hovered(&contents, &super::dialect::Plain).expect("a hover");
    assert_eq!(
        (hover.head, hover.body.as_str()),
        (None, "int\\(x\\) \\-\\> integer\\\n\\*not\\* emphasis")
    );
}

#[test]
fn a_list_of_marked_strings_reads_as_markdown_with_its_code_block_as_the_head() {
    let contents = json!([{"language": "rust", "value": "fn main()"}, "Starts the *program*."]);
    let hover = super::hovered(&contents, &super::dialect::Plain).expect("a hover");
    let head = Some(("fn main()".to_string(), "rust".to_string()));
    assert_eq!((hover.head, hover.body.as_str()), (head, "Starts the *program*."));
}

#[test]
fn an_empty_hover_or_one_of_only_the_placeholder_unknown_says_nothing() {
    for contents in [
        json!(null),
        json!(""),
        json!([]),
        json!({"kind": "markdown", "value": "  "}),
        json!({"kind": "markdown", "value": "```python\nUnknown\n```"}),
    ] {
        assert_eq!(super::hovered(&contents, &super::dialect::Plain), None, "{contents}");
    }
}

#[test]
fn a_hovers_fence_heads_its_card_over_the_rest_of_the_hover() {
    let root = folder("hover-head", &[("a.py", "def double(x):\n    return x * 2\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let value = "```python\ndef double(x: int) -> int\n```\n---\nDoubles its argument.";
    let replies = json!({"textDocument/hover": {"result": {"contents": {"kind": "markdown", "value": value}}}});
    let screen = Screen::new(egui::vec2(800.0, 300.0));
    let mut app = app(&screen.ctx, root.clone());
    let command = ["python3", "-c", FAKE, &log, "listen", "{}", &replies.to_string()];
    serve(&screen, &mut app, Kind::Python, &command);
    opened(&screen, &mut app, "a.py");
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let pos = char_pos(&shot, "def double(x):", 6);
    screen.draw(vec![egui::Event::PointerMoved(pos)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| {
        shot.has("def double(x: int) -> int") && shot.has("Doubles its argument.")
    });
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("---"), "{shot:?}");
}

#[test]
fn cmd_click_on_a_parameter_sends_a_definition_request_for_its_position() {
    let (screen, mut app, log) = served("def twice(x):\n    return x * 2\n", "listen", "{}");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (pos, modifiers) = (char_pos(&shot, "    return x * 2", 11), Modifiers::COMMAND);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    let moved = vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(pos)];
    frames(&screen, &mut app, vec![moved, vec![button(true), button(false)]]);
    let request = sent(&screen, &mut app, &log, "textDocument/definition", 1);
    assert_eq!(request["params"]["position"], json!({"line": 1, "character": 11}));
}

#[test]
fn typing_five_keys_quickly_sends_one_tokens_request_after_the_pause() {
    let (screen, mut app, log) = served("x = 1\n", "listen", "{}");
    sent(&screen, &mut app, &log, "textDocument/semanticTokens/full", 1);
    for _ in 0..5 {
        app.text("a.py").splice(5..5, "1");
        screen.draw(Vec::new(), |ui| app.draw(ui));
    }
    assert_eq!(logged(&log, "textDocument/semanticTokens/full").len(), 1);
    sent(&screen, &mut app, &log, "textDocument/semanticTokens/full", 2);
    frames(&screen, &mut app, vec![Vec::new(); 30]);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(logged(&log, "textDocument/semanticTokens/full").len(), 2);
}

#[test]
fn a_restarted_server_is_sent_the_text_as_it_is_and_then_ranges_from_it() {
    let (screen, mut app, log) = served("x = 1\n", "quit", r#"{"textDocumentSync": 2}"#);
    app.text("a.py").splice(6..6, "y\n");
    let reopened = sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    assert_eq!(reopened["params"]["textDocument"]["text"], "x = 1\ny\n");
    app.text("a.py").splice(8..8, "z");
    let change = sent(&screen, &mut app, &log, "textDocument/didChange", 2);
    let at = json!({"line": 2, "character": 0});
    assert_eq!(
        change["params"]["contentChanges"],
        json!([{"range": {"start": at, "end": at}, "text": "z"}])
    );
}

#[test]
fn a_shebang_typed_into_a_file_colors_it_and_opens_it_in_its_server() {
    let root = folder("shebang", &[("run", "x = 1\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, root.clone());
    let command = ["python3", "-c", FAKE, &log, "listen"];
    serve(&screen, &mut app, Kind::Python, &command);
    opened(&screen, &mut app, "run");
    app.text("run").splice(0..0, "#!/usr/bin/env python3\n");
    let (doc, text) =
        (app.window.tabs.doc_mut(&app.at("run")).unwrap(), "#!/usr/bin/env python3\nx = 1\n");
    let python = colors(&mut Syntax::new(Some(lex::Lang::Python)), text);
    assert!(doc.kind() == Some(Kind::Python) && colors(doc.syntax_mut(), text) == python);
    let open = sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    assert_eq!(open["params"]["textDocument"]["languageId"], "python");
}

#[test]
fn a_related_place_reads_as_seen_from_its_diagnostics_line_and_opens_where_the_server_put_it() {
    let place = |path: &str, at| crate::features::lsp::Related {
        path: path.into(),
        at,
        message: format!("{path} at {at:?}"),
        replacements: Vec::new(),
    };
    let related = vec![place("b.py", (0, 3)), place("a.py", (1, 0)), place("a.py", (4, 9))];
    let finding = crate::features::lsp::ServerDiagnostic {
        related,
        ..error((4, 2), (4, 6), "`x` is defined twice")
    };
    let related = super::servers::related("a.py", &finding);
    let labels: Vec<_> = related.iter().map(|r| r.at.as_ref().map(|at| at.0.as_str())).collect();
    assert_eq!(labels, [Some("b.py:1"), Some("line 2"), None]);
    assert_eq!(related[0].at.as_ref().map(|at| (at.1.as_str(), at.2)), Some(("b.py", (0, 3))));
    assert_eq!(related[0].message, "b.py at (0, 3)");
}

#[test]
fn a_related_place_in_another_file_is_labelled_by_the_files_name_and_line() {
    let path =
        "/home/someone/.rustup/toolchains/stable/lib/rustlib/src/rust/library/core/src/cmp.rs";
    let place = crate::features::lsp::Related {
        path: path.into(),
        at: (1062, 4),
        message: "method defined here".into(),
        replacements: Vec::new(),
    };
    let finding = crate::features::lsp::ServerDiagnostic {
        related: vec![place],
        ..error((0, 0), (0, 1), "mismatched types")
    };
    let related = super::servers::related("src/main.rs", &finding);
    let at = related[0].at.as_ref().expect("a place");
    assert_eq!((at.0.as_str(), at.1.as_str(), at.2), ("cmp.rs:1063", path, (1062, 4)));
}

#[test]
fn a_reopened_file_leaves_out_the_findings_of_its_earlier_opening() {
    let (screen, mut app) = opened_in("reopen", &[("a.txt", "abc\n")], "a.txt");
    app.set_diagnostics(app.at("a.txt"), 0, vec![error((0, 1), (0, 2), "old")]);
    screen.draw(vec![ui::testing::key(egui::Key::W, Modifiers::COMMAND)], |ui| app.draw(ui));
    opened(&screen, &mut app, "a.txt");
    assert!(app.tabs.doc(&app.at("a.txt")).unwrap().diagnostics().is_empty());
}

#[test]
fn a_server_whose_rustup_proxy_has_no_component_is_not_installed_and_offers_only_its_install() {
    let (screen, mut app) = missing_rust("missing", super::install::Installs::default().argv);
    let open = screen.draw(Vec::new(), |ui| app.draw(ui));
    let command = "rustup component add rust-analyzer";
    assert!(!open.has("No `rust-analyzer` found on path") && open.has(command), "{open:?}");
    assert!(!open.has("Restart") && !open.has("is not installed"), "no toast says so");
    let server = app
        .extensions
        .servers
        .server(&(app.root().to_path_buf(), Kind::Rust, Kind::Rust.servers()[0].name))
        .unwrap();
    assert!(!server.starting(), "it is not restarted");
    use crate::window::Command;
    use crate::window::bar::queue;
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    assert!(!enabled.contains(&Command::RestartLanguageServer), "{enabled:?}");
    assert!(!enabled.contains(&Command::StopLanguageServer), "{enabled:?}");
}

#[test]
fn a_server_stopped_from_the_menu_bar_keeps_its_findings_until_restarted_from_its_popover() {
    let (screen, mut app, log) = served("x = 1\n", "plain", "{}");
    let version = app.tabs.doc(&app.at("a.py")).unwrap().version();
    app.set_diagnostics(app.at("a.py"), version, vec![error((0, 0), (0, 1), "old")]);
    use crate::window::Command;
    use crate::window::bar::queue;
    queue(&screen.ctx, |queued| queued.clicks = vec![Command::StopLanguageServer]);
    draw_until(&screen, &mut app, |shot| shot.has("ty stopped"));
    assert!(
        !app.extensions
            .servers
            .server(&(app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name))
            .unwrap()
            .running()
    );
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    assert!(!enabled.contains(&Command::StopLanguageServer), "{enabled:?}");
    assert_eq!(
        app.tabs.doc(&app.at("a.py")).unwrap().diagnostics().len(),
        1,
        "the diagnostics stay"
    );
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("ty stopped"), |ui| app.draw(ui));
    let open = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(open.has("0.1.0 · stopped") && !open.has("Stop Language Server"), "{open:?}");
    screen.draw(open.click("Restart"), |ui| app.draw(ui));
    sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    assert!(
        app.extensions
            .servers
            .server(&(app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name))
            .unwrap()
            .running()
    );
    assert_eq!(
        app.tabs.doc(&app.at("a.py")).unwrap().diagnostics().len(),
        1,
        "the diagnostics stay"
    );
}

#[test]
fn the_status_line_names_only_the_server_of_the_active_file() {
    let root = folder("one-server", &[("a.rs", "fn main() {}\n"), ("b.txt", "b\n")]);
    let screen = Screen::new(egui::vec2(900.0, 400.0));
    let mut app = app(&screen.ctx, root.clone());
    serve(&screen, &mut app, Kind::Rust, &["sleep", "60"]);
    opened(&screen, &mut app, "a.rs");
    draw_until(&screen, &mut app, |shot| shot.has("rust-analyzer starting"));
    opened(&screen, &mut app, "b.txt");
    draw_until(&screen, &mut app, |shot| !shot.starts("rust-analyzer"));
}

#[test]
fn a_finding_whose_chars_are_all_deleted_goes_while_one_beside_them_moves() {
    let root = folder("deleted-finding", &[("a.rs", "const foo: u8 = 1;\nconst bar: u8 = 2;\n")]);
    let mut doc = Doc::read(&root, "a.rs").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let spans = [((0, 6), (0, 9), "foo"), ((1, 6), (1, 9), "bar")];
    let found = doc.regions(0, spans.map(|(s, e, _)| (s, e, ui::code::Meaning::Kind)), false);
    doc.set_diagnostics(found);
    retype(&mut doc, "const bar: u8 = 2;\n");
    let found: Vec<_> =
        doc.diagnostics().iter().map(|(r, _)| doc.text().slice(r.clone()).to_string()).collect();
    assert_eq!(found, ["bar"]);
}

#[test]
fn a_check_of_the_saved_text_lands_where_it_was_saved_though_the_server_stamps_it_newer() {
    let text = "const foo: u8 = 1;\n/// Docs.\nfn f() {}\nlet bar = 2;\n";
    let (_screen, mut app) = opened_in("checked", &[("a.txt", text)], "a.txt");
    let finding = |line, start, end| crate::features::lsp::ServerDiagnostic {
        severity: ui::code::Severity::Warning,
        saved: true,
        ..error((line, start), (line, end), "is never used")
    };
    let mut doc = app.text("a.txt");
    retype(&mut doc, "/// Docs.\nfn f() {}\nlet bar = 2;\n");
    let version = doc.version();
    app.set_diagnostics(app.at("a.txt"), version, vec![finding(0, 6, 9), finding(3, 4, 7)]);
    app.window.place_diagnostics(&app.at("a.txt"));
    let doc = app.tabs.doc(&app.at("a.txt")).unwrap();
    let found: Vec<_> =
        doc.diagnostics().iter().map(|(r, _)| doc.text().slice(r.clone()).to_string()).collect();
    assert_eq!(found, ["bar"]);
}

/// A window with `a.py` open and `b.py` closed and the log of its fake server.
fn renaming(capabilities: &str, replies: impl Fn(&str) -> Value) -> (Screen, Root, String) {
    let files = [("a.py", "count = 1\nprint('é', count)\n"), ("b.py", "from a import count\n")];
    let root = folder(&format!("rename-{}", capabilities.len()), &files);
    let log = crate::workspace::paths::native(&root.join("log"));
    let replies = replies(&format!("{}/", url::Url::from_file_path(&root).unwrap())).to_string();
    let screen = Screen::new(egui::vec2(800.0, 300.0));
    let mut app = app(&screen.ctx, root.clone());
    let command = ["python3", "-c", FAKE, &log, "listen", capabilities, &replies];
    serve(&screen, &mut app, Kind::Python, &command);
    app.open(&screen.ctx, &app.at("a.py"), true);
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    app.text("a.py").set_selection((2, 2));
    (screen, app, log)
}

/// Presses F2 and enters `name` in the form that it opens.
fn rename_to(screen: &Screen, app: &mut Root, name: &str) {
    screen.draw(vec![ui::testing::key(egui::Key::F2, Modifiers::NONE)], |ui| app.draw(ui));
    draw_until(screen, app, |shot| shot.has("Rename Symbol"));
    screen.draw(vec![egui::Event::Text(name.into())], |ui| app.draw(ui));
    screen.draw(vec![ui::testing::press(egui::Key::Enter)], |ui| app.draw(ui));
}

#[test]
fn a_rename_edits_an_open_file_as_one_step_and_writes_a_closed_one_telling_the_server() {
    let capabilities = r#"{"renameProvider": {"prepareProvider": true}}"#;
    let (screen, mut app, log) = renaming(capabilities, |root| {
        let span = text_edit(0, 0, 5, "")["range"].clone();
        let open = [text_edit(0, 0, 5, "total"), text_edit(1, 11, 16, "total")];
        let changes = json!({format!("{root}a.py"): open, format!("{root}b.py"): [text_edit(0, 14, 19, "total")]});
        json!({
            "textDocument/prepareRename": {"result": {"range": span, "placeholder": "count"}},
            "textDocument/rename": {"result": {"changes": changes}},
        })
    });
    rename_to(&screen, &mut app, "total");
    draw_until(&screen, &mut app, |shot| shot.has("Renamed in 1 file"));
    let prepared = &logged(&log, "textDocument/prepareRename")[0]["params"];
    assert_eq!(prepared["position"], json!({"line": 0, "character": 2}));
    let renamed = &logged(&log, "textDocument/rename")[0]["params"];
    assert_eq!(
        (&renamed["newName"], &renamed["position"]["character"]),
        (&json!("total"), &json!(2))
    );
    let mut doc = app.text("a.py");
    assert_eq!(doc.text(), "total = 1\nprint('é', total)\n");
    assert!(doc.dirty());
    doc.undo(false);
    assert_eq!(doc.text(), "count = 1\nprint('é', count)\n");
    assert_eq!(std::fs::read_to_string(app.root().join("b.py")).unwrap(), "from a import total\n");
    let watched = sent(&screen, &mut app, &log, "workspace/didChangeWatchedFiles", 1);
    let uri = watched["params"]["changes"][0]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/b.py"), "{uri}");
}

#[test]
fn a_slow_rename_shows_in_the_servers_place_and_its_cancel_drops_it_without_a_failure() {
    let (screen, mut app, log) = renaming(r#"{"renameProvider": true }"#, |_| json!({}));
    rename_to(&screen, &mut app, "total");
    draw_until(&screen, &mut app, |shot| shot.has("Renaming to total"));
    let path = app.at("a.py");
    assert!(!app.extensions.servers.offers_rename(&app.window, &path));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Renaming to total"), |ui| app.draw(ui));
    let open = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(open.click("Cancel"), |ui| app.draw(ui));
    let cancel = sent(&screen, &mut app, &log, "$/cancelRequest", 1);
    assert_eq!(cancel["params"]["id"], logged(&log, "textDocument/rename")[0]["id"]);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("Renaming to total") && !shot.has("Could not rename"), "{shot:?}");
    assert!(app.extensions.servers.offers_rename(&app.window, &path));
}

#[test]
fn a_slow_definition_shows_beside_the_server() {
    let (screen, mut app, _) = served("x = 1\n", "plain", r#"{"definitionProvider": true}"#);
    let path = app.at("a.py");
    let window = &app.window;
    app.extensions.servers.definition(window, &path, 0);
    // The frames hold the clock of egui still, so the request stays pending while the quiet time passes.
    let time = screen.ctx.input(|i| i.time);
    soon(|| screen.draw_at(time, Vec::new(), |ui| app.draw(ui)).has("Finding the definition"));
}

#[test]
fn a_rename_in_a_closed_file_counts_columns_after_its_byte_order_mark() {
    let (screen, mut app, _) = renaming(r#"{"renameProvider": true}"#, |root| {
        let changes = json!({format!("{root}b.py"): [text_edit(0, 14, 19, "total")]});
        json!({"textDocument/rename": {"result": {"changes": changes}}})
    });
    let closed = app.root().join("b.py");
    std::fs::write(&closed, "\u{FEFF}from a import count\n").unwrap();
    rename_to(&screen, &mut app, "total");
    draw_until(&screen, &mut app, |shot| shot.has("Renamed in 1 file"));
    assert_eq!(std::fs::read_to_string(&closed).unwrap(), "\u{FEFF}from a import total\n");
}

#[test]
fn a_server_that_does_not_prepare_is_offered_the_word_at_the_caret_and_its_refusal_appears() {
    let (screen, mut app, log) = renaming(r#"{"renameProvider": true}"#, |_| {
        let refusal = json!({"code": -32602, "message": "No references found at position"});
        json!({"textDocument/rename": {"error": refusal}})
    });
    screen.draw(vec![ui::testing::key(egui::Key::F2, Modifiers::NONE)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Rename Symbol"));
    for event in
        [press(egui::Key::End), egui::Event::Text("_total".into()), press(egui::Key::Enter)]
    {
        screen.draw(vec![event], |ui| app.draw(ui));
    }
    draw_until(&screen, &mut app, |shot| shot.has("No references found at position"));
    assert!(logged(&log, "textDocument/prepareRename").is_empty());
    assert_eq!(logged(&log, "textDocument/rename")[0]["params"]["newName"], "count_total");
    assert_eq!(app.tabs.doc(&app.at("a.py")).unwrap().text(), "count = 1\nprint('é', count)\n");
}

#[test]
fn a_rename_that_edits_a_changed_file_or_makes_a_file_edits_nothing_and_says_why() {
    let capabilities = r#"{"renameProvider": true}"#;
    let elsewhere = if cfg!(windows) { "C:/elsewhere.py" } else { "/elsewhere.py" };
    let elsewhere_uri = url::Url::from_file_path(elsewhere).unwrap().to_string();
    for (change, why) in [
        (
            json!({"textDocument": {"uri": "FILE/a.py", "version": 999}, "edits": [text_edit(0, 0, 5, "total")]}),
            "`a.py` changed after the rename was sent".to_string(),
        ),
        (
            json!({"kind": "create", "uri": "FILE/c.py"}),
            "Creating, renaming or deleting files is not supported".to_string(),
        ),
        (
            json!({"textDocument": {"uri": elsewhere_uri, "version": null}, "edits": []}),
            format!("`{elsewhere}` is outside the folder"),
        ),
    ] {
        let (screen, mut app, _) = renaming(capabilities, |root| {
            let change = change.to_string().replace("FILE/", root);
            json!({"textDocument/rename": {"result": {"documentChanges": [serde_json::from_str::<Value>(&change).unwrap()]}}})
        });
        rename_to(&screen, &mut app, "total");
        draw_until(&screen, &mut app, |shot| shot.has("Could not rename"));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.texts().iter().any(|w| w.contains(&why)), "{why}: {:?}", shot.texts());
        assert_eq!(app.tabs.doc(&app.at("a.py")).unwrap().text(), "count = 1\nprint('é', count)\n");
        assert_eq!(
            std::fs::read_to_string(app.root().join("b.py")).unwrap(),
            "from a import count\n"
        );
    }
}

#[test]
fn a_right_click_on_a_name_offers_to_rename_it_at_the_char_clicked() {
    let capabilities = r#"{"renameProvider": {"prepareProvider": true}}"#;
    let (screen, mut app, log) = renaming(capabilities, |_| {
        let span = text_edit(1, 11, 16, "")["range"].clone();
        json!({"textDocument/prepareRename": {"result": {"range": span}}})
    });
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let clicked = char_pos(&shot, "print('é', count)", 13);
    screen.draw(ui::testing::right_click(clicked), |ui| app.draw(ui));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(ui::testing::click(shot.find("Rename Symbol…").rect.center()), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Rename Symbol"));
    let prepared = &logged(&log, "textDocument/prepareRename")[0]["params"];
    assert_eq!(prepared["position"], json!({"line": 1, "character": 13}));
}

#[test]
fn a_rename_whose_range_ends_before_its_start_opens_an_empty_form() {
    let capabilities = r#"{"renameProvider": {"prepareProvider": true}}"#;
    let (screen, mut app, _) = renaming(capabilities, |_| {
        let span = text_edit(0, 5, 0, "")["range"].clone();
        json!({"textDocument/prepareRename": {"result": {"range": span}}})
    });
    screen.draw(vec![ui::testing::key(egui::Key::F2, Modifiers::NONE)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("Rename Symbol"));
}

#[test]
fn a_file_outside_every_folder_opens_in_the_server_whose_definition_led_there() {
    let first = folder("home-a", &[("a.py", "a = 1\n")]);
    let second = folder("home-b", &[("b.py", "b = 1\n")]);
    let library = folder("home-lib", &[("lib.py", "def f(): pass\n")]);
    let lib = FilePath::from(&*library.join("lib.py"));
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, first.clone());
    app.add_folder(&screen.ctx, &second);
    let range = json!({"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 5}});
    let lib_uri = super::uri(lib.as_path());
    let location = json!({"uri": lib_uri, "range": range});
    let replies = json!({"textDocument/definition": {"result": location}}).to_string();
    let capabilities = r#"{"definitionProvider": true}"#;
    let logs = [&first, &second].map(|folder| FilePath::from(&*folder.join("log")));
    for (folder, log) in [&first, &second].into_iter().zip(&logs) {
        let command = ["python3", "-c", FAKE, log, "listen", capabilities, &replies];
        let server = Server::run(
            Kind::Python.servers()[0].clone(),
            Kind::Python,
            folder,
            &screen.ctx,
            app.shared.limits,
            &command,
        );
        app.extensions
            .servers
            .insert_server((folder.clone(), Kind::Python, Kind::Python.servers()[0].name), server);
    }
    let b = FilePath::from(&*second.join("b.py"));
    opened(&screen, &mut app, &b);
    sent(&screen, &mut app, &logs[1], "textDocument/didOpen", 1);
    app.go_to(&b, 0);
    let opening = sent(&screen, &mut app, &logs[1], "textDocument/didOpen", 2);
    assert_eq!(opening["params"]["textDocument"]["uri"], lib_uri);
    assert!(
        logged(&logs[0], "textDocument/didOpen").is_empty(),
        "the first folder's server never sees it"
    );
    assert_eq!(app.server_id(&lib), Some((second, Kind::Python, Kind::Python.servers()[0].name)));
}

#[test]
fn a_library_class_is_titled_by_its_class_file_and_is_neither_a_file_nor_a_buffer() {
    let class =
        "jdt://contents/java.base/java.lang/String.class?=java.base/%3Cjava.lang(String.class";
    assert_eq!(paths::title(class), "String.class");
    assert!(paths::library(class) && !paths::on_disk(class));
    assert!(!paths::on_disk(&paths::untitled_path("Untitled")));
    assert!(paths::on_disk("/w/App.java") && !paths::library("/w/App.java"));
}

#[test]
fn a_definition_in_a_library_class_opens_the_source_that_its_server_gives_read_only() {
    use crate::window::Command;
    let root = folder("library", &[("App.java", "class App { String s; }\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let class =
        "jdt://contents/java.base/java.lang/String.class?=java.base/%3Cjava.lang(String.class";
    let source = "package java.lang;\n\npublic final class String {}\n";
    let range = json!({"start": {"line": 2, "character": 19}, "end": {"line": 2, "character": 25}});
    let replies = json!({
        "textDocument/definition": {"result": {"uri": class, "range": range}},
        "java/classFileContents": {"result": source},
    })
    .to_string();
    let screen = Screen::new(egui::vec2(800.0, 400.0));
    let mut app = app(&screen.ctx, root.clone());
    let capabilities = r#"{"definitionProvider": true, "renameProvider": true}"#;
    let command = ["python3", "-c", FAKE, &log, "listen", capabilities, &replies];
    serve(&screen, &mut app, Kind::Java, &command);
    opened(&screen, &mut app, "App.java");
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    let options = &logged(&log, "initialize")[0]["params"]["initializationOptions"];
    assert_eq!(options["extendedClientCapabilities"]["classFileContentsSupport"], true);
    let file = app.at("App.java");
    app.go_to(&file, 14);
    let opening = sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    assert_eq!(opening["params"]["textDocument"]["uri"], class);
    assert_eq!(logged(&log, "java/classFileContents")[0]["params"]["uri"], class);
    assert_eq!(
        app.server_id(class),
        Some((root.clone(), Kind::Java, Kind::Java.servers()[0].name))
    );
    let doc = app.tabs.doc(class).unwrap();
    assert_eq!((doc.text().to_string().as_str(), doc.kind()), (source, Some(Kind::Java)));
    assert_eq!(selection(&app, class), (39, 39), "the cursor is at the definition");
    draw_until(&screen, &mut app, |shot| shot.has("String.class"));
    click_on(&screen, &mut app, "package java.lang;");
    let clicked = selection(&app, class);
    for key in [egui::Event::Text("x".into()), press(egui::Key::Backspace)] {
        frames(&screen, &mut app, vec![vec![key.clone()]]);
        let doc = app.tabs.doc(class).unwrap();
        assert_eq!((doc.text().to_string().as_str(), doc.dirty()), (source, false), "{key:?}");
        assert_eq!(
            selection(&app, class),
            clicked,
            "a key that would change it does not move the cursor"
        );
    }
    for command in
        [Command::Save, Command::Rename, Command::Delete, Command::CopyPath, Command::RenameSymbol]
    {
        assert!(!app.runs(command, On::View(app.tabs.tab(class).unwrap().id())), "{command:?}");
    }
    assert!(
        app.runs(Command::RenameSymbol, On::View(app.view(&file))),
        "a file of the project still renames"
    );
}

/// A window over a Rust file whose server misses `rust-analyzer`.
fn missing_rust(name: &str, argv: fn(&str) -> Vec<String>) -> (Screen, crate::window::Root) {
    let root = folder(name, &[("a.rs", "fn main() {}\n")]);
    let screen = Screen::new(egui::vec2(900.0, 400.0));
    let mut app = app(&screen.ctx, root.clone());
    app.extensions.servers.installs.argv = argv;
    let unknown = "echo \"error: Unknown binary 'rust-analyzer' in official toolchain 'stable'.\" >&2; exit 1";
    serve(&screen, &mut app, Kind::Rust, &["sh", "-c", unknown]);
    opened(&screen, &mut app, "a.rs");
    draw_until(&screen, &mut app, |shot| shot.has("rust-analyzer not installed"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("rust-analyzer not installed"), |ui| app.draw(ui));
    (screen, app)
}

/// Presses the run key of the install command in the open status popover.
fn run_install(screen: &Screen, app: &mut crate::window::Root) {
    let key = screen.draw(Vec::new(), |ui| app.draw(ui)).find(ui::icon::PLAY).rect.center();
    for events in ui::testing::click_frames(key) {
        screen.draw(events, |ui| app.draw(ui));
    }
}

#[test]
fn a_missing_servers_install_runs_from_its_menu_and_starts_the_server_again() {
    let argv = |_: &str| ["sh", "-c", "sleep 0.5"].map(str::to_string).to_vec();
    let (screen, mut app) = missing_rust("install-runs", argv);
    use crate::window::Command;
    use crate::window::bar::queue;
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    assert!(enabled.contains(&Command::InstallLanguageServer), "{enabled:?}");
    run_install(&screen, &mut app);
    draw_until(&screen, &mut app, |shot| shot.has("rust-analyzer installing"));
    let enabled = queue(&screen.ctx, |queued| queued.enabled.clone());
    assert!(!enabled.contains(&Command::InstallLanguageServer), "{enabled:?}");
    // The fake install changes nothing, so the server that starts again is missing still and says why.
    let unpathed = "`rustup component add rust-analyzer` finished, but its program is not on the editor's `PATH`";
    draw_until(&screen, &mut app, |shot| shot.has("rust-analyzer not installed"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("rust-analyzer not installed"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has(unpathed));
}

#[test]
fn an_installs_last_line_shows_in_the_popover_while_it_runs() {
    let argv = |_: &str| {
        // Two streams would race for the last line, so both lines go to stderr.
        // The install outlasts the test, whose waits may be slow under load.
        ["sh", "-c", "echo fetching >&2; echo unpacking >&2; sleep 60"].map(str::to_string).to_vec()
    };
    let (screen, mut app) = missing_rust("install-line", argv);
    run_install(&screen, &mut app);
    draw_until(&screen, &mut app, |shot| shot.has("rust-analyzer installing"));
    let id = (app.root().to_path_buf(), Kind::Rust, Kind::Rust.servers()[0].name);
    until(&screen, &mut app, |app| {
        app.extensions
            .servers
            .installs
            .line(Some(spec(id.1).install))
            .is_some_and(|line| line == "unpacking")
    });
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("rust-analyzer installing"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("unpacking") && !shot.has(ui::icon::PLAY));
}

#[test]
fn a_failed_install_says_why_and_offers_its_run_again() {
    let argv = |_: &str| {
        ["sh", "-c", "echo 'EACCES: permission denied' >&2; exit 243"].map(str::to_string).to_vec()
    };
    let (screen, mut app) = missing_rust("install-fails", argv);
    run_install(&screen, &mut app);
    let why = "`sh` exited with 243: EACCES: permission denied";
    draw_until(&screen, &mut app, |shot| {
        shot.has("Could not install the language server")
            && shot.has(why)
            && shot.has(ui::icon::PLAY)
    });
    assert!(
        app.extensions
            .servers
            .server(&(app.root().to_path_buf(), Kind::Rust, Kind::Rust.servers()[0].name))
            .unwrap()
            .missing()
            .is_some()
    );
}

#[test]
fn a_dot_asks_the_server_for_completions_and_a_pick_types_its_name_and_its_import() {
    let (screen, mut app, log) = completing("a.py", "import numpy as np\nnp\n");
    let code = code_text(&app, &app.at("a.py"));
    let text = dot_and_pick(&screen, &mut app, &log, "a.py", code);
    assert_eq!(text, "import math\nimport numpy as np\nnp.sort\n");
    let caret = text.find("sort").unwrap() + 4;
    assert_eq!(selection(&app, &app.at("a.py")), (caret, caret));
}

#[test]
fn a_pick_skips_an_extra_edit_that_ends_before_its_start() {
    let root = folder("complete-inverted", &[("a.py", "import numpy as np\nnp.\n")]);
    let log = paths::native(&root.join("log"));
    let item = json!({
        "label": "sort", "kind": 3, "textEdit": text_edit(1, 3, 3, "sort"),
        "additionalTextEdits": [text_edit(0, 5, 2, "x")],
    });
    let replies = json!({"textDocument/completion": {"result": [item]}}).to_string();
    let screen = Screen::new(egui::vec2(900.0, 400.0));
    let mut app = app(&screen.ctx, root);
    let capabilities = r#"{"completionProvider": {}}"#;
    let command = ["python3", "-c", FAKE, &log, "listen", capabilities, &replies];
    serve(&screen, &mut app, Kind::Python, &command);
    app.open(&screen.ctx, &app.at("a.py"), true);
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    app.text("a.py").set_selection((22, 22));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &app.at("a.py"))));
    frames(&screen, &mut app, vec![]);
    screen.draw(vec![ui::testing::key(egui::Key::Space, Modifiers::CTRL)], |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("sort"));
    screen.draw(vec![press(egui::Key::Enter)], |ui| app.draw(ui));
    frames(&screen, &mut app, vec![]);
    let text = app.tabs.doc(&app.at("a.py")).unwrap().text().to_string();
    assert_eq!(text, "import numpy as np\nnp.sort\n");
}

#[test]
fn a_move_left_in_the_word_asks_again_and_a_move_to_its_start_closes_the_list() {
    let (screen, mut app, log) = completing("a.py", "import numpy as np\nnp.so\n");
    let path = app.at("a.py");
    let caret = app.tabs.doc(&path).unwrap().text().len_chars() - 1;
    app.text("a.py").set_selection((caret, caret));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &path)));
    frames(&screen, &mut app, vec![]);
    screen.draw(vec![ui::testing::key(egui::Key::Space, Modifiers::CTRL)], |ui| app.draw(ui));
    sent(&screen, &mut app, &log, "textDocument/completion", 1);
    draw_until(&screen, &mut app, |shot| shot.has("sort(a)ndarray"));
    screen.draw(vec![press(egui::Key::ArrowLeft)], |ui| app.draw(ui));
    let request = sent(&screen, &mut app, &log, "textDocument/completion", 2);
    assert_eq!(request["params"]["position"], json!({"line": 1, "character": 4}));
    assert_eq!(request["params"]["context"]["triggerKind"], 1);
    draw_until(&screen, &mut app, |shot| shot.has("sort(a)ndarray"));
    screen.draw(vec![press(egui::Key::ArrowLeft)], |ui| app.draw(ui));
    let shot = frames(&screen, &mut app, vec![vec![], vec![], vec![]]);
    assert!(!shot.has("sort(a)ndarray"), "the list stayed open at the word's start");
    assert_eq!(logged(&log, "textDocument/completion").len(), 2);
}

#[test]
fn a_text_file_offers_its_own_words_nearest_first_only_when_asked() {
    let root = folder("words", &[("a.txt", "counter cobalt\nfar coupon\nco")]);
    let screen = ui::testing::Screen::new(egui::vec2(900.0, 400.0));
    let mut app = app(&screen.ctx, root);
    let path = app.at("a.txt");
    app.open(&screen.ctx, &path, true);
    draw_until(&screen, &mut app, |shot| shot.has("far coupon"));
    let caret = app.tabs.doc(&path).unwrap().text().len_chars();
    app.text("a.txt").set_selection((caret, caret));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &path)));
    frames(&screen, &mut app, vec![]);
    frames(&screen, &mut app, vec![vec![egui::Event::Text("u".into())]]);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(!shot.has(ui::icon::TEXT_AA), "typing in prose opened the list: {shot:?}");
    keyed(&screen, &mut app, &[egui::Key::Space], Modifiers::CTRL);
    draw_until(&screen, &mut app, |shot| shot.has("coupon") && shot.has("counter"));
    let shot = frames(&screen, &mut app, vec![vec![]]);
    let rows = ["coupon", "counter"].map(|word| shot.find(word).rect.top());
    assert!(rows[0] < rows[1], "{shot:?}");
    assert!(!shot.has("cobalt") && shot.has(ui::icon::TEXT_AA), "{shot:?}");
    frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Enter)]]);
    let text = app.tabs.doc(&path).unwrap().text().to_string();
    assert_eq!(text, "counter cobalt\nfar coupon\ncoupon");
}

#[test]
fn a_word_after_a_quote_offers_the_words_of_strings_only_when_asked() {
    let root = folder("quote-words", &[("a.ini", "name = \"kestrel\"\nkey = 1\nx = \"")]);
    let screen = ui::testing::Screen::new(egui::vec2(900.0, 400.0));
    let mut app = app(&screen.ctx, root);
    let path = app.at("a.ini");
    app.open(&screen.ctx, &path, true);
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.contains("kestrel")));
    let caret = app.tabs.doc(&path).unwrap().text().len_chars();
    app.text("a.ini").set_selection((caret, caret));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &path)));
    frames(&screen, &mut app, vec![]);
    frames(&screen, &mut app, vec![vec![egui::Event::Text("k".into())]]);
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(!shot.has(ui::icon::TEXT_AA), "typing after a quote opened the list: {shot:?}");
    keyed(&screen, &mut app, &[egui::Key::Space], Modifiers::CTRL);
    draw_until(&screen, &mut app, |shot| shot.has("kestrel"));
    assert!(!frames(&screen, &mut app, vec![vec![]]).has("key"));
}

#[test]
fn a_toml_file_offers_the_values_of_the_same_key_inside_a_string() {
    let root = folder("toml-values", &[("a.toml", "a = [\"derive\"]\nb = \"dry\"\na = [\"\"]")]);
    let screen = ui::testing::Screen::new(egui::vec2(900.0, 400.0));
    let mut app = app(&screen.ctx, root);
    let path = app.at("a.toml");
    app.open(&screen.ctx, &path, true);
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.contains("dry")));
    let caret = app.tabs.doc(&path).unwrap().text().len_chars() - 2;
    app.text("a.toml").set_selection((caret, caret));
    screen.ctx.memory_mut(|m| m.request_focus(code_text(&app, &path)));
    frames(&screen, &mut app, vec![]);
    frames(&screen, &mut app, vec![vec![egui::Event::Text("d".into())]]);
    draw_until(&screen, &mut app, |shot| shot.has("derive"));
    frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Enter)]]);
    let text = app.tabs.doc(&path).unwrap().text().to_string();
    assert_eq!(text, "a = [\"derive\"]\nb = \"dry\"\na = [\"derive\"]");
}

#[test]
fn tokens_and_findings_keep_their_words_through_fast_typing_undo_redo_and_a_reload() {
    let words: Vec<String> = (0..40).map(|k| format!("w{k}")).collect();
    let text = words.join("  ") + "\n";
    let root = folder("marks-typing", &[("a.rs", &text)]);
    let mut doc = Doc::read(&root, "a.rs").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let mut at = 0;
    let mut tokens = Vec::new();
    for word in &words {
        let semantic = Semantic { meaning: None, defines: false, foreign: false };
        tokens.push((at..at + word.len(), semantic));
        at += word.len() + 2;
    }
    let found = tokens.iter().map(|(range, _)| (range.clone(), ui::code::Meaning::Kind)).collect();
    doc.set_tokens(tokens);
    doc.set_diagnostics(found);
    // Every mark that remains covers a word of `words`, in their order.
    let mark_count = |doc: &Text| {
        let texts = |ranges: Vec<std::ops::Range<usize>>| -> Vec<String> {
            ranges.into_iter().map(|range| doc.text().slice(range).to_string()).collect()
        };
        let tokens = texts(doc.tokens().iter().map(|(range, _)| range.clone()).collect());
        let found = texts(doc.diagnostics().iter().map(|(range, _)| range.clone()).collect());
        let mut rest = words.iter();
        let ordered = tokens.iter().all(|token| rest.any(|word| word == token));
        assert!(ordered, "{tokens:?}");
        assert_eq!(found, tokens);
        tokens.len()
    };
    // A key lands only between two spaces, so that no edit touches a word.
    let mut seed: u64 = 7;
    for _ in 0..100 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let text = doc.text().to_string();
        let gaps: Vec<usize> = (1..text.len()).filter(|&k| &text[k - 1..=k] == "  ").collect();
        let gap = gaps[(seed >> 33) as usize % gaps.len()];
        let wide = text[gap..].starts_with("  ") && text[..gap].ends_with("  ");
        match (seed >> 20) % 3 {
            0 if wide => doc.splice(gap..gap + 1, ""),
            1 => doc.splice(gap..gap, " new "),
            _ => doc.splice(gap..gap, " "),
        }
    }
    assert_eq!(mark_count(&doc), words.len(), "after typing");
    for _ in 0..10 {
        doc.undo(false);
    }
    mark_count(&doc);
    for _ in 0..5 {
        doc.undo(true);
    }
    mark_count(&doc);
    let disk = doc.text().to_string();
    doc.reload(disk);
    mark_count(&doc);
}

#[test]
fn the_diagnostics_of_a_server_and_of_another_writer_are_squiggled_and_tallied_together() {
    let text = "x = 1\ny = shape.heigh\n";
    let root = folder("sources", &[("a.txt", text)]);
    let screen = ui::testing::Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, root);
    app.set_diagnostics(app.at("a.txt"), 0, vec![error((1, 10), (1, 15), "No field heigh")]);
    let why = ui::code::Explanation { chip: true, ..ui::code::Explanation::from("Not a word") };
    let other = crate::document::diagnostics::Diagnostic {
        start: (0, 0),
        end: (0, 1),
        severity: ui::code::Severity::Error,
        saved: false,
        why,
    };
    let file = crate::document::diagnostics::FileDiagnostics {
        version: 0,
        utf16: false,
        tallied: true,
        found: vec![other],
    };
    app.window.diagnostics.set("words", &app.at("a.txt"), file);
    draw_until(&screen, &mut app, |shot| shot.has(ui::icon::X_CIRCLE));
    click_on(&screen, &mut app, ui::icon::X_CIRCLE);
    draw_until(&screen, &mut app, |shot| shot.has("Filter 2 errors"));
    click_on(&screen, &mut app, "Not a word");
    // Each line ends in the chip of its own writer's diagnostic.
    draw_until(&screen, &mut app, |shot| {
        shot.has("Line 1, Column 1") && shot.has("No field heigh") && shot.has("Not a word")
    });
}

#[test]
fn a_served_file_renamed_and_closed_is_closed_at_each_path_and_leaves_no_findings() {
    let (screen, mut app, log) = served("x = 1\n", "listen", "{}");
    let (old, new) = (app.at("a.py"), app.at("b.py"));
    app.set_diagnostics(old.clone(), 0, vec![error((0, 0), (0, 1), "old")]);
    std::fs::rename(&old, &new).unwrap();
    app.renamed(&screen.ctx, &old, &new);
    sent(&screen, &mut app, &log, "textDocument/didOpen", 2);
    app.set_diagnostics(new.clone(), 0, vec![error((0, 0), (0, 1), "new")]);
    app.window.close_tab(app.view(&new));
    let closed = sent(&screen, &mut app, &log, "textDocument/didClose", 2);
    assert!(closed["params"]["textDocument"]["uri"].as_str().unwrap().ends_with("/b.py"));
    assert_eq!(app.diagnostics.paths().count(), 0);
}

#[test]
fn a_method_that_the_server_does_not_know_is_not_asked_again_and_a_failed_request_is_logged() {
    let root = folder("unsupported", &[("a.py", "x = 1\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let replies = json!({
        "textDocument/hover": {"error": {"code": -32601, "message": "Unhandled method"}},
        "textDocument/definition": {"error": {"code": -32603, "message": "it broke"}},
    })
    .to_string();
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let command = ["python3", "-c", FAKE, &log, "listen", "{}", &replies];
    let mut server = Server::run(
        Kind::Python.servers()[0].clone(),
        Kind::Python,
        &root,
        &screen.ctx,
        Limits::default(),
        &command,
    );
    let path = FilePath::from(&*root.join("a.py"));
    server.hover(&path, (0, 0));
    soon(|| {
        server.events();
        !server.supports("textDocument/hover")
    });
    server.hover(&path, (0, 0));
    server.definition(&path, (0, 0));
    events_until(&mut server, |e| matches!(e, Event::NoDefinition));
    assert_eq!(logged(&log, "textDocument/hover").len(), 1);
    assert_eq!(server.logged().collect::<Vec<_>>(), ["textDocument/definition failed: it broke"]);
}

#[test]
fn a_published_finding_keeps_its_details_and_is_stale_from_an_edit_to_the_next_publish() {
    let range = |line: u32, start: u32, end: u32| json!({"start": {"line": line, "character": start}, "end": {"line": line, "character": end}});
    let href = "https://docs.example/E1";
    let publish = json!([
        {"range": range(0, 0, 6), "severity": 1, "message": "Bad import\n\n  expected a module",
            "code": "E1", "codeDescription": {"href": href}},
        {"range": range(0, 7, 9), "severity": 2, "message": "Slow", "code": 42},
        {"range": range(1, 0, 1), "severity": 3, "message": "A note"},
        {"range": range(1, 4, 5), "severity": 4, "message": "Unused", "tags": [1]},
        {"range": range(1, 2, 3), "severity": 4, "message": "Old", "tags": [2]},
    ]);
    let replies = json!({"publish": publish}).to_string();
    let root = folder("published", &[("a.py", "import os\nx = 1\n")]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let mut app = app(&screen.ctx, root.clone());
    let command = ["python3", "-c", FAKE, &log, "listen", "{}", &replies];
    let server = Server::run(
        Kind::Python.servers()[0].clone(),
        Kind::Python,
        &root,
        &screen.ctx,
        app.shared.limits,
        &command,
    );
    app.extensions.servers.insert_server(
        (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name),
        server,
    );
    let path = app.at("a.py");
    app.open(&screen.ctx, &path, true);
    let found = |app: &Root| {
        // The file opens off the frame, and has no findings until then.
        let Some(doc) = app.tabs.doc(&path) else { return Vec::new() };
        let found =
            doc.diagnostics().iter().map(|(_, m)| m.finding().map(|(s, why)| (s, why.clone())));
        found.collect::<Option<Vec<_>>>().unwrap()
    };
    soon(|| {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        found(&app).len() == 5
    });
    use ui::code::{DiagnosticCode, Severity};
    let severities: Vec<_> = found(&app).iter().map(|(s, _)| *s).collect();
    let expected =
        [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint, Severity::Hint];
    assert_eq!(severities, expected);
    let whys: Vec<_> = found(&app).into_iter().map(|(_, why)| why).collect();
    assert_eq!(
        (whys[0].headline.as_str(), &whys[0].detail[..]),
        ("Bad import", &["  expected a module".to_string()][..])
    );
    assert_eq!(whys[0].code, Some(DiagnosticCode { text: "E1".into(), href: Some(href.into()) }));
    assert_eq!(whys[1].code, Some(DiagnosticCode { text: "42".into(), href: None }));
    assert_eq!((whys[3].unused, whys[3].deprecated, whys[4].deprecated), (false, true, false));
    assert!(whys[4].unused && whys.iter().all(|why| !why.stale && why.chip));
    let tallied: Vec<_> = app.diagnostics.tallied(&path).map(|f| f.severity).collect();
    assert_eq!(tallied, [Severity::Error, Severity::Warning]);
    retype(&mut app.text("a.py"), "import os\nx = 12\n");
    assert!(found(&app).iter().all(|(_, why)| why.stale));
    soon(|| {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        found(&app).iter().all(|(_, why)| !why.stale)
    });
    assert_eq!(logged(&log, "textDocument/didChange").len(), 1);
}

/// A window with `a.py` holding `text` open in a fake server that gives hints and signatures by `replies`, and its log.
fn hinting(name: &str, text: &str, replies: &Value) -> (Screen, Root, String) {
    let root = folder(name, &[("a.py", text)]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let capabilities = json!({
        "inlayHintProvider": true,
        "signatureHelpProvider": {"triggerCharacters": ["(", ","], "retriggerCharacters": [")"]},
    })
    .to_string();
    let screen = Screen::new(egui::vec2(900.0, 300.0));
    let mut app = app(&screen.ctx, root.clone());
    let replies = replies.to_string();
    let command = ["python3", "-c", FAKE, &log, "listen", &capabilities, &replies];
    let server = Server::run(
        Kind::Python.servers()[0].clone(),
        Kind::Python,
        &root,
        &screen.ctx,
        app.shared.limits,
        &command,
    );
    app.extensions.servers.insert_server(
        (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name),
        server,
    );
    app.open(&screen.ctx, &app.at("a.py"), true);
    sent(&screen, &mut app, &log, "textDocument/didOpen", 1);
    (screen, app, log)
}

fn hint(line: usize, character: usize, label: Value, kind: u8) -> Value {
    json!({"position": {"line": line, "character": character}, "label": label, "kind": kind})
}

#[test]
fn hints_of_the_lines_on_screen_are_drawn_and_a_lone_arguments_name_or_a_placeholder_only_peeks() {
    let text = "def f(n, k): pass\nx = f(1, 2)\ny = f(3)\nz = 4\n";
    let hints = json!([
        hint(1, 1, json!(": int"), 1),
        hint(1, 6, json!("n="), 2),
        hint(1, 9, json!("k="), 2),
        hint(2, 6, json!("lone="), 2),
        hint(3, 1, json!([{"value": ": "}, {"value": "Unknown"}]), 1),
    ]);
    let replies = json!({"textDocument/inlayHint": {"result": hints}});
    let (screen, mut app, log) = hinting("hints", text, &replies);
    let request = sent(&screen, &mut app, &log, "textDocument/inlayHint", 1);
    assert_eq!(request["params"]["range"]["start"], json!({"line": 0, "character": 0}));
    draw_until(&screen, &mut app, |shot| shot.has(": int") && shot.has("k="));
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(shot.has("n=") && !shot.has("lone=") && !shot.has("Unknown"));
    assert!(!shot.texts.iter().any(|p| p.text.contains("Unknown")), "{shot:?}");
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    let shot = frames(&screen, &mut app, option(Modifiers::ALT));
    assert!(shot.has("n=") && shot.has("lone=") && shot.has(": Unknown"), "{shot:?}");
    frames(&screen, &mut app, option(Modifiers::NONE));
    let doc = app.tabs.doc(&app.at("a.py")).unwrap();
    assert_eq!(doc.text().to_string(), text);
}

#[test]
fn parameters_named_by_letters_in_order_show_only_while_peeking() {
    let text = "f(1, 2, 3)\ng(4, 5)\n";
    let hints = json!([
        hint(0, 2, json!("a="), 2),
        hint(0, 5, json!("b="), 2),
        hint(0, 8, json!("m="), 2),
        hint(1, 2, json!("x="), 2),
        hint(1, 5, json!("y="), 2),
    ]);
    let replies = json!({"textDocument/inlayHint": {"result": hints}});
    let (screen, mut app, _log) = hinting("hints-letters", text, &replies);
    draw_until(&screen, &mut app, |shot| shot.has("m=") && shot.has("x=") && shot.has("y="));
    let shot = frames(&screen, &mut app, Vec::new());
    assert!(!shot.has("a=") && !shot.has("b="), "{shot:?}");
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    let shot = frames(&screen, &mut app, option(Modifiers::ALT));
    assert!(shot.has("a=") && shot.has("b="), "{shot:?}");
    frames(&screen, &mut app, option(Modifiers::NONE));
}

#[test]
fn a_callbacks_name_before_a_lambda_does_not_show_even_while_peeking() {
    let text = "g(1, lambda n: n)\ng(1, abs)\n";
    let hints = json!([hint(0, 5, json!("f="), 2), hint(1, 5, json!("callback="), 2)]);
    let replies = json!({"textDocument/inlayHint": {"result": hints}});
    let (screen, mut app, _log) = hinting("hints-lambda", text, &replies);
    draw_until(&screen, &mut app, |shot| shot.has("callback="));
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    let shot = frames(&screen, &mut app, option(Modifiers::ALT));
    assert!(shot.has("callback=") && !shot.has("f="), "{shot:?}");
    frames(&screen, &mut app, option(Modifiers::NONE));
}

#[test]
fn the_types_that_a_check_excludes_show_only_while_peeking() {
    let ty = ": int & ~Literal[0]";
    let replies = json!({"textDocument/inlayHint": {"result": [hint(0, 1, json!(ty), 1)]}});
    let (screen, mut app, _log) = hinting("hints-excluded", "r = rest\n", &replies);
    draw_until(&screen, &mut app, |shot| shot.has(": int"));
    assert!(!frames(&screen, &mut app, Vec::new()).has(ty));
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    let shot = frames(&screen, &mut app, option(Modifiers::ALT));
    assert!(shot.has(ty), "{shot:?}");
    let shot = frames(&screen, &mut app, option(Modifiers::NONE));
    assert!(shot.has(": int") && !shot.has(ty), "{shot:?}");
}

#[test]
fn hints_move_with_an_edit_and_are_asked_for_again_for_the_new_text() {
    let text = "x = f(1, 2)\n";
    let replies = json!({"textDocument/inlayHint": {"result": [hint(0, 1, json!(": int"), 1)]}});
    let (screen, mut app, log) = hinting("hints-edit", text, &replies);
    draw_until(&screen, &mut app, |shot| shot.has(": int"));
    let path = app.at("a.py");
    let at = |app: &Root| app.extensions.servers.inlays(app.tabs.doc(&path).unwrap(), false)[0].at;
    assert_eq!(at(&app), 1);
    let code = code_text(&app, &path);
    app.text(&path).set_selection((0, 0));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    frames(&screen, &mut app, vec![vec![egui::Event::Text("y".into())]]);
    assert_eq!(at(&app), 2);
    sent(&screen, &mut app, &log, "textDocument/inlayHint", 2);
}

#[test]
fn a_refresh_of_the_server_asks_for_every_files_hints_again() {
    let replies = json!({"textDocument/inlayHint": {"result": []}});
    let (screen, mut app, log) = hinting("hints-refresh", "x = 1\n", &replies);
    sent(&screen, &mut app, &log, "textDocument/inlayHint", 1);
    let id = (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name);
    let refresh = json!({"jsonrpc": "2.0", "id": 9, "method": "workspace/inlayHint/refresh"});
    let mut events = Vec::new();
    app.extensions.servers.server_mut(&id).unwrap().answer(refresh, Vec::new(), &mut events);
    assert!(matches!(&events[..], [Event::HintsChanged]));
    for event in events {
        app.extensions.servers.handle(&mut app.window, id.clone(), event);
    }
    sent(&screen, &mut app, &log, "textDocument/inlayHint", 2);
}

#[test]
fn a_call_that_shows_its_parameters_still_to_come_draws_no_hints_of_its_own() {
    let label = "f(price: int, count: int = 0) -> None";
    let parameters = json!([{"label": "price: int"}, {"label": "count: int = 0"}]);
    let signature = json!({"label": label, "parameters": parameters, "activeParameter": 1});
    let help = json!({"signatures": [signature], "activeSignature": 0, "activeParameter": 1});
    let hints = json!([hint(0, 2, json!("price="), 2), hint(1, 1, json!(": int"), 1)]);
    let replies = json!({
        "textDocument/signatureHelp": {"result": help},
        "textDocument/inlayHint": {"result": hints},
    });
    let (screen, mut app, _log) = hinting("signature-hints", "f(1\ny = 2\n", &replies);
    draw_until(&screen, &mut app, |shot| shot.has("price=") && shot.has(": int"));
    let path = app.at("a.py");
    let code = code_text(&app, &path);
    app.text(&path).set_selection((3, 3));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    frames(&screen, &mut app, vec![vec![egui::Event::Text(",".into())]]);
    draw_until(&screen, &mut app, |shot| shot.has(" count: int = 0") && shot.has(": int"));
    assert!(!frames(&screen, &mut app, Vec::new()).has("price="));
}

#[test]
fn a_call_typed_shows_its_parameters_still_to_come_after_the_caret_from_its_own_active_parameter() {
    let label = "f(name: str, price: int, count: int = 0) -> None";
    let offsets = |name: &str| {
        let start = label.find(name).unwrap();
        json!([start, start + name.len()])
    };
    let parameters = json!([
        {"label": offsets("name: str")},
        {"label": "price: int"},
        {"label": offsets("count: int = 0")},
    ]);
    let signature = json!({"label": label, "parameters": parameters, "activeParameter": 1});
    let help = json!({"signatures": [signature], "activeSignature": 0, "activeParameter": 0});
    let replies = json!({"textDocument/signatureHelp": {"result": help}});
    let text = "f(\"pen\"\n";
    let (screen, mut app, log) = hinting("signature", text, &replies);
    let path = app.at("a.py");
    let code = code_text(&app, &path);
    app.text(&path).set_selection((7, 7));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    frames(&screen, &mut app, vec![vec![egui::Event::Text(",".into())]]);
    let request = sent(&screen, &mut app, &log, "textDocument/signatureHelp", 1);
    assert_eq!(request["params"]["position"], json!({"line": 0, "character": 8}));
    let context = json!({"triggerKind": 2, "triggerCharacter": ",", "isRetrigger": false});
    assert_eq!(request["params"]["context"], context);
    draw_until(&screen, &mut app, |shot| shot.has(" price: int, count: int = 0"));
    let typed = [" ", "1", "2"].map(|c| vec![egui::Event::Text(c.into())]);
    frames(&screen, &mut app, typed.into());
    let request = sent(&screen, &mut app, &log, "textDocument/signatureHelp", 2);
    assert_eq!(request["params"]["context"]["isRetrigger"], json!(true));
    draw_until(&screen, &mut app, |shot| shot.has(", count: int = 0"));
    let doc = app.tabs.doc(&path).unwrap();
    assert_eq!(doc.text().to_string(), "f(\"pen\", 12\n");
}

#[test]
fn a_server_that_does_not_know_signatures_is_asked_once_and_draws_nothing() {
    let unknown = json!({"error": {"code": -32601, "message": "Unhandled method"}});
    let replies = json!({"textDocument/signatureHelp": unknown});
    let (screen, mut app, log) = hinting("signature-unknown", "f\n", &replies);
    let path = app.at("a.py");
    let code = code_text(&app, &path);
    app.text(&path).set_selection((1, 1));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    frames(&screen, &mut app, vec![vec![egui::Event::Text("(".into())]]);
    sent(&screen, &mut app, &log, "textDocument/signatureHelp", 1);
    let id = (app.root().to_path_buf(), Kind::Python, Kind::Python.servers()[0].name);
    soon(|| {
        frames(&screen, &mut app, Vec::new());
        !app.extensions.servers.server(&id).unwrap().supports("textDocument/signatureHelp")
    });
    frames(&screen, &mut app, vec![vec![egui::Event::Text("(".into())]]);
    frames(&screen, &mut app, vec![vec![egui::Event::Text(",".into())]]);
    assert_eq!(logged(&log, "textDocument/signatureHelp").len(), 1);
}

#[test]
fn the_arguments_of_a_call_are_counted_outside_strings_and_nested_brackets() {
    use super::signature::{arguments, call};
    let count = |text: &str, at: usize| {
        let text = Rope::from(text);
        call(&text, at).and_then(|c| arguments(&text, c.open)).map(|a| a.len())
    };
    assert_eq!(count("f(g(1, 2))", 2), Some(1));
    assert_eq!(count("f(\"a, b\", [1, 2], c)", 2), Some(3));
    assert_eq!(count("f(x: &'a str, y)", 2), Some(2));
    assert_eq!(count("f(a,\n  b,\n)", 2), Some(2));
    assert_eq!(count("v[1, 2]", 2), None);
    assert_eq!(count("open('r', 'w')", 5), Some(2));
}

#[test]
fn the_commas_between_a_closures_bars_do_not_part_arguments() {
    use super::signature::{arguments, call};
    let count = |text: &str| {
        let text = Rope::from(text);
        call(&text, 3).and_then(|c| arguments(&text, c.open)).map(|a| a.len())
    };
    assert_eq!(count("by(|a, b| a.0 == b.0)"), Some(1));
    assert_eq!(count("by(move |a, (b, c)| a)"), Some(1));
    assert_eq!(count("by(|| 1, 2)"), Some(2));
    assert_eq!(count("by(0, |a, b| a + b)"), Some(2));
    assert_eq!(count("by(A | B, c)"), Some(2));
    assert_eq!(count("by(a || b, c)"), Some(2));
}

#[test]
fn a_parameters_name_echoes_the_type_in_the_path_of_its_argument() {
    use super::inlay::names;
    let echoes_type = |text: &str, label: &str| names(&Rope::from(text), 2, label);
    assert!(echoes_type("f(Modifiers::NONE, Key::Z)", "modifiers:"));
    assert!(echoes_type("f(ui::Modifiers::default())", "modifiers:"));
    assert!(echoes_type("f(KeyAction.OPEN)", "key_action="));
    assert!(!echoes_type("f(Modifiers)", "modifiers:"));
    assert!(!echoes_type("f(self.modifiers)", "modifiers:"));
    assert!(!echoes_type("f(modifiers.shift)", "modifiers:"));
    assert!(!echoes_type("f(s.data + i)", "s:"));
    assert!(!echoes_type("f(Key::Z)", "modifiers:"));
}

#[test]
fn a_chain_steps_type_repeats_only_the_same_type_at_the_end_of_the_step_above() {
    use super::inlay::repeats;
    use ui::code::{Inlay, InlayKind};
    let text = Rope::from(
        "let v = (xs.iter())\n    .filter(f)\n    .map(g)\n    .collect();\nlet w = 1;\n",
    );
    let end = |line: usize| text.line_to_char(line + 1) - 1;
    let inlay = |at: usize, label: &str| Inlay {
        at,
        label: label.into(),
        kind: InlayKind::Type,
        droppable: false,
        peek: false,
    };
    let inlays = [
        inlay(end(0), ": Iter<u8>"),
        inlay(end(1), ": Iter<u8>"),
        inlay(end(2), ": Map<u8>"),
        inlay(text.line_to_char(4) + 5, ": Map<u8>"),
    ];
    assert_eq!(repeats(&text, &inlays), [false, true, false, false]);
}

fn typed(text: &Rope, after: &[&str], label: &str) -> Vec<ui::code::Inlay> {
    let source = text.to_string();
    let ats = after.iter().map(|word| text.byte_to_char(source.find(word).unwrap() + word.len()));
    let inlay = |at| ui::code::Inlay {
        at,
        label: label.into(),
        kind: ui::code::InlayKind::Type,
        droppable: false,
        peek: false,
    };
    ats.map(inlay).collect()
}

#[test]
fn a_parameters_name_is_hidden_before_a_variable_or_field_of_that_name_or_its_address() {
    use super::inlay::passes;
    let redundant = |argument: &str| passes(&Rope::from(format!("f({argument}, 1)")), 2, "h:");
    for argument in ["h", "&h", "*h", "&mut h", "&p.h", "&p->h", "&self.h_", "&ns::h"] {
        assert!(redundant(argument), "{argument}");
    }
    for argument in ["&l", "&H", "&h[0]", "&h + 1", "-h", "h()", "&h->x", "a - h", "\"h\""] {
        assert!(!redundant(argument), "{argument}");
    }
}

#[test]
fn letters_count_from_the_first_two_arguments_of_a_call_until_a_name_breaks_the_order() {
    use super::inlay::letters;
    use ui::code::{Inlay, InlayKind};
    // Each hint is written in the code as `<label>`.
    let quiet = |code: &str| {
        let (mut text, mut inlays) = (String::new(), Vec::new());
        for part in code.split('<') {
            let (label, rest) = part.split_once('>').unwrap_or(("", part));
            if !label.is_empty() {
                let (at, kind) = (text.chars().count(), InlayKind::Parameter);
                let label = label.into();
                inlays.push(Inlay { at, label, kind, droppable: false, peek: false });
            }
            text.push_str(rest);
        }
        let marks = letters(&Rope::from(text), &inlays);
        let marked = inlays.iter().zip(marks).filter(|(_, quiet)| *quiet);
        marked.map(|(inlay, _)| inlay.label.trim_end_matches([':', '='])).collect::<String>()
    };
    assert_eq!(quiet("f(<a=>1, <b=>2)"), "ab");
    assert_eq!(quiet("f(\n    <a:>1,\n    <b:>2,\n    <c:>3,\n)"), "abc");
    assert_eq!(quiet("f(<a:>1, <b:>2, <m:>3)"), "ab");
    assert_eq!(quiet("f(<a:>1, <b:>2, <d:>3, <c:>4)"), "ab");
    assert_eq!(quiet("f(<a:>1, <b:>g(<x:>2, <a:>3), <c:>4)"), "abc");
    assert_eq!(quiet("f(<x:>g(<a:>1, <b:>2), <b:>3)"), "ab");
    assert_eq!(quiet("f(a, <b:>2)"), "b");
    assert_eq!(quiet("f(<a:>1, &p.b, <c:>3)"), "ac");
    for shown in [
        "f(<a:>1)",
        "f(<a:>1, <c:>2)",
        "f(<b:>1, <a:>2)",
        "f(<b:>1, <c:>2)",
        "f(<x:>1, <a:>2, <b:>3)",
        "f(<a:>1, <by:>2)",
        "f(<A:>1, <B:>2)",
        "f(1, <b:>2)",
        "f(<a:>1) + g(<b:>2)",
    ] {
        assert_eq!(quiet(shown), "", "{shown}");
    }
}

#[test]
fn a_list_of_names_keeps_the_type_of_its_last_name_where_hints_follow_names() {
    use super::inlay::runs;
    let closure = Rope::from("xs.chunk_by(|a, mut b| a == b)");
    assert_eq!(runs(&closure, &typed(&closure, &["|a", "mut b"], ": &u8")), [true, false]);
    let unpacked = Rope::from("first, second, third = 1, 2, 3");
    let inlays = typed(&unpacked, &["first", "second", "third"], ": int");
    assert_eq!(runs(&unpacked, &inlays), [true, true, false]);
    let call = Rope::from("go(a, f(b))");
    assert_eq!(runs(&call, &typed(&call, &["(a", "(b"], ": u8")), [false, false]);
    let other = Rope::from("|a, b| a");
    let mut inlays = typed(&other, &["|a", ", b"], ": u8");
    inlays[1].label = ": i8".into();
    assert_eq!(runs(&other, &inlays), [false, false]);
}

#[test]
fn a_list_of_names_keeps_the_type_of_its_first_name_where_hints_lead_names() {
    use super::inlay::runs;
    let text = Rope::from("(a, b) => a + b");
    let inlays = typed(&text, &["(", ", "], "int ");
    assert_eq!(runs(&text, &inlays), [false, true]);
}

#[test]
fn a_type_that_is_an_item_of_a_collection_shown_before_it_in_the_chain_is_quiet() {
    use super::inlay::items;
    let text = Rope::from(
        "items\n    .chunk_by(|a, b| a.0 == b.0)\n    .map(|group| group.iter().map(|i| i.1))\n;\nlet x = y;",
    );
    let mut inlays = typed(&text, &["items"], "Vec<(u8, Command)>");
    inlays.extend(typed(&text, &["|a"], ": &(u8, Command)"));
    inlays.extend(typed(&text, &["|group"], ": &[(u8, Command)]"));
    inlays.extend(typed(&text, &["|i"], ": &(u8, Command)"));
    inlays.extend(typed(&text, &["let x"], ": (u8, Command)"));
    let element = crate::drivers::rust::hints::element;
    assert_eq!(items(&text, &inlays, &element), [false, true, false, true, false]);
}

#[test]
fn a_window_with_a_file_that_a_language_server_serves_stays_idle() {
    let (screen, mut app, _) = served("x = 1\n", "listen", "{}");
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_window_whose_pointer_rests_on_a_name_that_the_server_does_not_answer_stays_idle() {
    let (screen, mut app, _) = served("def double(x):\n    return x * 2\n", "plain", "{}");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let pos = char_pos(&shot, "def double(x):", 6);
    screen.draw(vec![egui::Event::PointerMoved(pos)], |ui| app.draw(ui));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_type_echoes_its_name_whatever_its_address_case_or_module() {
    use super::inlay::echoes;
    assert!(echoes(": Lowered", "lowered"));
    assert!(echoes(": &Why", "why"));
    assert!(echoes(": &mut KeyAction", "key_action"));
    assert!(echoes(": crate::ui::Screen", "screen"));
    assert!(echoes(": Account", "account"));
    assert!(!echoes(": Vec<Row>", "vec"));
    assert!(!echoes(": &Extern", "u"));
    assert!(!echoes(": Instant", "began"));
}

#[test]
fn a_type_that_echoes_its_name_only_peeks_with_its_whole_type() {
    let text = "point = make()\nx = 1\n";
    let hints = json!([hint(0, 5, json!(": Point"), 1), hint(1, 1, json!(": int"), 1)]);
    let replies = json!({"textDocument/inlayHint": {"result": hints}});
    let (screen, mut app, _log) = hinting("hints-echo", text, &replies);
    draw_until(&screen, &mut app, |shot| shot.has(": int"));
    assert!(!frames(&screen, &mut app, Vec::new()).has(": Point"));
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    assert!(frames(&screen, &mut app, option(Modifiers::ALT)).has(": Point"));
    frames(&screen, &mut app, option(Modifiers::NONE));
}

#[test]
fn a_name_that_its_arguments_type_says_and_a_chains_repeated_type_never_show() {
    let text = "f(Mode.FAST, 1)\nx = (y.a()\n    .b()\n    .c())\n";
    let hints = json!([
        hint(0, 2, json!("mode="), 2),
        hint(0, 13, json!("count="), 2),
        hint(1, 10, json!(": Rows"), 1),
        hint(2, 8, json!(": Rows"), 1),
    ]);
    let replies = json!({"textDocument/inlayHint": {"result": hints}});
    let (screen, mut app, _log) = hinting("hints-repeats", text, &replies);
    draw_until(&screen, &mut app, |shot| shot.has("count=") && shot.has(": Rows"));
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    let shot = frames(&screen, &mut app, option(Modifiers::ALT));
    assert!(!shot.has("mode="), "{shot:?}");
    assert_eq!(shot.texts().iter().filter(|t| t.contains(": Rows")).count(), 1);
    frames(&screen, &mut app, option(Modifiers::NONE));
}

#[test]
fn toggle_type_hints_hides_the_hints_and_option_alone_shows_them() {
    let replies = json!({"textDocument/inlayHint": {"result": [hint(0, 1, json!(": int"), 1)]}});
    let (screen, mut app, _log) = hinting("hints-toggle", "x = 1\n", &replies);
    draw_until(&screen, &mut app, |shot| shot.has(": int"));
    let palette = ui::testing::key(egui::Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
    let toggle = vec![
        vec![palette],
        vec![egui::Event::Text("Toggle Type Hints".into())],
        vec![press(egui::Key::Enter)],
    ];
    assert!(!frames(&screen, &mut app, toggle.clone()).has(": int"));
    let option = |modifiers| vec![vec![egui::Event::ModifiersChanged(modifiers)]];
    assert!(frames(&screen, &mut app, option(Modifiers::ALT)).has(": int"));
    assert!(!frames(&screen, &mut app, option(Modifiers::ALT | Modifiers::SHIFT)).has(": int"));
    assert!(!frames(&screen, &mut app, option(Modifiers::NONE)).has(": int"));
    assert!(frames(&screen, &mut app, toggle).has(": int"));
    assert!(frames(&screen, &mut app, option(Modifiers::ALT)).has(": int"));
    frames(&screen, &mut app, option(Modifiers::NONE));
}

#[test]
fn picking_another_server_closes_a_file_on_the_first_and_opens_it_on_the_second() {
    let root = folder("pick-server", &[("a.py", "x = 1\n")]);
    let log = |name: &str| FilePath::from(&*root.join(name));
    let (ty, pyright) = (log("ty.log"), log("pyright.log"));
    let screen = Screen::new(egui::vec2(800.0, 400.0));
    let mut app = app(&screen.ctx, root.clone());
    serve(&screen, &mut app, Kind::Python, &["python3", "-c", FAKE, &ty, "listen"]);
    app.open(&screen.ctx, &app.at("a.py"), true);
    sent(&screen, &mut app, &ty, "textDocument/didOpen", 1);
    // A server that the kind does not pick would stop once the folder's tools are detected, which ty waited on.
    let spec = Kind::Python.servers()[1].clone();
    let command = ["python3", "-c", FAKE, &pyright, "listen"];
    let name = spec.name;
    let server = Server::run(spec, Kind::Python, &root, &screen.ctx, app.shared.limits, &command);
    app.extensions.servers.insert_server((root.clone(), Kind::Python, name), server);
    assert!(logged(&pyright, "textDocument/didOpen").is_empty());
    app.run_command(&screen.ctx, crate::window::Command::ChangeLanguageServer, On::Shown);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.starts("Select a language server") && shot.has("None"), "{shot:?}");
    frames(&screen, &mut app, vec![shot.click("pyright")]);
    sent(&screen, &mut app, &pyright, "textDocument/didOpen", 1);
    assert!(app.extensions.servers.server(&(root.clone(), Kind::Python, "ty")).is_none());
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    assert!(shot.has("pyright") && !shot.starts("Select a language server"), "{shot:?}");
}

#[test]
fn change_language_server_applies_to_any_language_since_the_form_adds_a_server() {
    use crate::window::Command::ChangeLanguageServer;
    use crate::window::bar::queue;
    let files = [("a.txt", "a\n"), ("a.rs", "fn main() {}\n")];
    let (screen, mut app) = opened_in("one-server", &files, "a.txt");
    frames(&screen, &mut app, vec![Vec::new()]);
    assert!(!queue(&screen.ctx, |queued| queued.enabled.contains(&ChangeLanguageServer)));
    app.open(&screen.ctx, &app.at("a.rs"), true);
    let enabled = |_: &mut Root| queue(&screen.ctx, |q| q.enabled.contains(&ChangeLanguageServer));
    until(&screen, &mut app, enabled);
}

#[test]
fn hints_below_the_caret_keep_their_place_in_the_frame_that_types_before_them() {
    let text = "# note\nx = f(1, 2)\n";
    let replies = json!({"textDocument/inlayHint": {"result": [hint(1, 1, json!(": int"), 1)]}});
    let (screen, mut app, _log) = hinting("hints-typed-before", text, &replies);
    draw_until(&screen, &mut app, |shot| shot.has(": int"));
    let path = app.at("a.py");
    let code = code_text(&app, &path);
    app.text(&path).set_selection((6, 6));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    let place = |shot: &ui::testing::Screenshot| shot.at(": int");
    let before = place(&screen.draw(Vec::new(), |ui| app.draw(ui)));
    let typed = place(&screen.draw(vec![egui::Event::Text("s".into())], |ui| app.draw(ui)));
    let after = place(&screen.draw(Vec::new(), |ui| app.draw(ui)));
    assert_eq!((typed, after), (before, before));
}
