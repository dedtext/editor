use ui::testing::{Screen, Screenshot};

use super::*;
use crate::drivers::{
    go::GO_RUN,
    make::MAKE,
    python::{PYTEST, SCRIPT},
    rust::{self, CARGO_RUN, CARGO_TEST},
};
use crate::features::lsp::Server;
use crate::filetype::Kind;
use crate::testing::{FAKE, app, draw_until, folder, key, opened, opened_in, retype, soon, until};
#[cfg(unix)]
use crate::testing::{click_on, frames, window, within};
use crate::window::Root;
use crate::workspace::FilePath;

/// Pumps `runner` until none of its runs is running, failing the test after a minute.
fn ended(runner: &mut Runner) {
    soon(|| {
        runner.pump();
        !runner.runs.iter().any(Ran::running)
    });
}

#[cfg(unix)]
/// Opens `path` holding `text` in a window whose folder's Python is the script `python`.
fn with_python(name: &str, (path, text): (&str, &str), python: &str) -> (Screen, Root) {
    let (screen, mut app) = window(name, &[(path, text), (".venv/bin/python3", python)]);
    let program = app.root().join(".venv/bin/python3");
    std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .unwrap();
    opened(&screen, &mut app, path);
    (screen, app)
}

#[test]
fn a_rust_test_runs_by_its_exact_path_in_its_package_and_a_binary_main_runs_its_binary() {
    let manifest = "[package]\nname = \"calc\"\n\n[dependencies]\nname = \"not this\"\n";
    let root = folder("runner-cargo", &[("crates/calc/Cargo.toml", manifest)]);
    let command = |target: Target, path: &str| target.command(&root, path, &[], None).unwrap();
    let test = command(Target::block(&CARGO_TEST, "tests::adds"), "crates/calc/src/ops/add.rs");
    let args = ["test", "-p", "calc", "--", "--color=always", "--exact", "ops::add::tests::adds"];
    assert_eq!((test.program.as_str(), test.args), ("cargo", args.map(String::from).to_vec()));
    assert_eq!(test.dir, root.join("crates/calc"));
    let run = command(Target::whole(&CARGO_RUN), "crates/calc/src/bin/tool.rs");
    assert_eq!(run.args, ["run", "-p", "calc", "--bin", "tool"].map(String::from));
    let main = "fn main() {}\n";
    let found = runnables(Some(Kind::Rust), "crates/calc/src/bin/tool.rs", &main.into());
    assert_eq!(found.len(), 1);
    assert!(Target::whole(&CARGO_RUN).command(&root, "elsewhere/main.rs", &[], None).is_err());
}

#[test]
fn run_tests_with_a_modules_key_filters_by_its_path_without_exact_so_that_its_tests_run() {
    let root = folder("runner-module", &[("calc/Cargo.toml", "[package]\nname = \"calc\"\n")]);
    let command =
        Invocation { program: "cargo".into(), dir: root.clone(), ..Invocation::default() };
    let served = Some(Box::new(ServerCommand { label: "Run Tests".into(), command }));
    let module =
        Target { tool: &CARGO_TEST, name: Some("c::tests".into()), server_command: served };
    let tests =
        Target::whole(&CARGO_TEST).command(&root, "calc/src/c.rs", &[module], None).unwrap();
    assert_eq!(
        tests.args,
        ["test", "-p", "calc", "--", "--color=always", "c::tests"].map(String::from)
    );
    let test = Target::block(&CARGO_TEST, "tests::adds");
    let tests = Target::whole(&CARGO_TEST).command(&root, "calc/src/c.rs", &[test], None).unwrap();
    assert_eq!(
        tests.args,
        ["test", "-p", "calc", "--", "--color=always", "--exact", "c::tests::adds"]
            .map(String::from)
    );
}

#[test]
fn a_run_joins_stderr_to_stdout_and_says_how_it_ended() {
    let text = "pass:\n\t@echo out\n\t@echo err >&2\nfail:\n\t@echo before\n\t@exit 3\n";
    let root = folder("runner-make", &[("Makefile", text)]);
    let (ctx, mut runner) = (egui::Context::default(), Runner::default());
    for target in ["pass", "fail"] {
        runner.request(
            (DocId::default(), &FilePath::from("Makefile"), &[]),
            Target::block(&MAKE, target),
        );
    }
    assert!(runner.waiting("Makefile"));
    runner.start(&ctx, &root, ("Makefile", 4, &[]), None);
    ended(&mut runner);
    let [pass, fail] = &runner.runs[..] else { panic!("{} runs", runner.runs.len()) };
    assert_eq!(
        (pass.state(), pass.output.as_str(), pass.version),
        (RunState::Passed, "out\nerr", 4)
    );
    assert_eq!((fail.state(), fail.output.lines().next()), (RunState::Failed, Some("before")));
    assert!(fail.status().starts_with("Failed · "), "{}", fail.status());
    assert!(fail.why.as_ref().is_some_and(|why| why.contains("exited with 2")), "{:?}", fail.why);
}

#[test]
fn a_run_whose_command_cannot_be_built_fails_with_why_and_no_time() {
    let root = folder("runner-unbuilt", &[("main.rs", "fn main() {}\n")]);
    let (ctx, mut runner) = (egui::Context::default(), Runner::default());
    runner.request((DocId::default(), &FilePath::from("main.rs"), &[]), Target::whole(&CARGO_RUN));
    runner.start(&ctx, &root, ("main.rs", 1, &[]), None);
    ended(&mut runner);
    let ran = &runner.runs[0];
    assert_eq!((ran.state(), ran.status()), (RunState::Failed, "Failed".to_string()));
    assert_eq!(ran.why.as_deref(), Some("The file is not in a Cargo package"));
    assert!(!runner.waiting("main.rs"));
}

#[test]
fn a_run_asks_for_color_and_keeps_its_codes_as_runs_of_its_plain_text() {
    let env = "\t@printf '%s\\n' \"$$CARGO_TERM_COLOR $$FORCE_COLOR $${NO_COLOR-unset}\"\n";
    let bar = "\t@printf '\\033[1;32mok\\033[0m 10%%\\r\\033[31mfailed\\n'\n";
    let erased = "\t@printf 'still red\\033[K\\033[0m\\n'\n";
    let root = folder("runner-color", &[("Makefile", &format!("color:\n{env}{bar}{erased}"))]);
    let (ctx, mut runner) = (egui::Context::default(), Runner::default());
    runner.request(
        (DocId::default(), &FilePath::from("Makefile"), &[]),
        Target::block(&MAKE, "color"),
    );
    runner.start(&ctx, &root, ("Makefile", 1, &[]), None);
    ended(&mut runner);
    let ran = &runner.runs[0];
    assert_eq!(ran.output, "always 1 unset\nfailed\nstill red");
    let red = lex::ansi::Style { fg: Some(lex::ansi::Color::Ansi(1)), ..Default::default() };
    let runs: Vec<_> = ran.runs.iter().map(|run| (&ran.output[run.range()], run.style)).collect();
    assert_eq!(runs, [("failed", red), ("still red", red)]);
}

#[test]
fn a_run_colors_the_numbers_and_constants_of_the_lines_that_its_program_left_plain() {
    let plain = "\t@printf '%s\\n' 'vol 0.243 True'\n";
    let colored = "\t@printf '\\033[31m42 None\\033[0m\\n'\n";
    let root = folder("runner-literals", &[("Makefile", &format!("literals:\n{plain}{colored}"))]);
    let (ctx, mut runner) = (egui::Context::default(), Runner::default());
    runner.request(
        (DocId::default(), &FilePath::from("Makefile"), Kind::Python.constants()),
        Target::block(&MAKE, "literals"),
    );
    runner.start(&ctx, &root, ("Makefile", 1, &[]), None);
    ended(&mut runner);
    let ran = &runner.runs[0];
    assert_eq!(ran.output, "vol 0.243 True\n42 None");
    let tokens: Vec<_> =
        ran.tokens.iter().map(|(range, token)| (&ran.output[range.clone()], *token)).collect();
    assert_eq!(tokens, [("0.243", lex::Token::Number), ("True", lex::Token::Keyword)]);
}

#[test]
fn the_lines_split_from_a_ropes_chunks_are_its_lines_without_their_line_breaks() {
    // The texts are long enough to span many chunks, with lines that cross from one chunk to the next.
    let long = "x".repeat(5000);
    let texts = [
        String::new(),
        "\n".to_string(),
        "a\r\nb\r\n".repeat(3000),
        format!("{long}\n{long}\n\n{long}"),
        "fn a() {}\n// é ü 😀\n".repeat(4000) + "end",
        format!("{}\n", "ab\ncd".repeat(3000)),
    ];
    for text in texts {
        let rope = Rope::from(text.as_str());
        let crossing = crossing(&rope);
        let lines = split(&rope, &crossing);
        let expected: Vec<String> = rope
            .lines()
            .map(|l| String::from(l).trim_end_matches(['\n', '\r']).to_string())
            .collect();
        assert!(rope.chunks().count() > 1 || text.len() < 5000, "{} chunks", rope.chunks().count());
        assert_eq!(lines, expected);
    }
}

#[test]
fn the_unit_of_a_file_is_its_main_or_script_and_its_output_goes_to_the_drawer() {
    let keyed = |target: Target| vec![Runnable { line: 0, end: 0, target }];
    let unit = |kind, path, runnables: &[Runnable]| unit(Some(kind), path, runnables);
    assert_eq!(
        unit(Kind::Python, "a.py", &keyed(Target::whole(&SCRIPT))),
        Some(Target::whole(&SCRIPT))
    );
    assert_eq!(
        unit(Kind::Rust, "src/main.rs", &keyed(Target::whole(&CARGO_RUN))),
        Some(Target::whole(&CARGO_RUN))
    );
    assert_eq!(unit(Kind::Python, "t.py", &keyed(Target::block(&PYTEST, "test_a"))), None);
    assert_eq!(unit(Kind::Make, "Makefile", &keyed(Target::block(&MAKE, "build"))), None);
    assert_eq!(super::unit(None, "a", &[]), None);
    let served = |label: &str| {
        let item = serde_json::json!({"label": label, "kind": "shell", "args": {"program": "x"}, "location": {}});
        rust::served(&item, Path::new("/")).unwrap().target
    };
    assert!(served("run edit").drawn());
    assert!(!served("bench edit").drawn());
    assert_eq!(served("run edit").unit_label(), "Run");
    for target in [Target::whole(&PYTEST), Target::whole(&GO_RUN)] {
        assert!(target.drawn(), "{target:?}");
    }
    assert!(!Target::block(&MAKE, "a").drawn());
    assert_eq!(Target::whole(&SCRIPT).label(), "Run Script");
    assert_eq!(Target::whole(&SCRIPT).unit_label(), "Run");
}

#[test]
fn a_makefile_target_key_saves_the_file_and_shows_the_run_under_the_target() {
    let (screen, mut app) =
        opened_in("make-key", &[("Makefile", "hi:\n\t@echo hello\n")], "Makefile");
    let mut doc = app.text("Makefile");
    doc.splice(11..16, "typed");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(key(&shot, "hi:"), |ui| app.draw(ui));
    let is_time =
        |text: &str| text.starts_with(|c: char| c.is_ascii_digit()) && text.ends_with('s');
    let timed = |shot: &Screenshot| shot.texts.iter().any(|p| is_time(&p.text));
    draw_until(&screen, &mut app, |shot| shot.has("typed") && timed(shot));
    let disk = std::fs::read_to_string(app.root().join("Makefile")).unwrap();
    assert_eq!(disk, "hi:\n\t@echo typed\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (output, status) = (shot.find("typed"), shot.texts.iter().find(|p| is_time(&p.text)));
    let status = status.unwrap_or_else(|| panic!("no time was painted: {:?}", shot.texts()));
    assert!(output.pos.y > shot.find("\t@echo typed").pos.y, "the output is under the recipe");
    assert!((status.rect.center().y - shot.find("\t@echo typed").rect.center().y).abs() < 4.0);
}

/// Locates the lowest output's close key that `shot` paints, below the tabs' own.
fn lowest_close(shot: &Screenshot) -> &ui::testing::Text {
    let close = shot.texts.iter().filter(|p| p.text == ui::icon::X);
    close.max_by(|a, b| a.rect.top().total_cmp(&b.rect.top())).expect("a close key")
}

/// A click on the close key of the lowest output that `shot` paints, below the tabs' own.
fn close_output(shot: &Screenshot) -> Vec<egui::Event> {
    ui::testing::click(lowest_close(shot).rect.center())
}

#[test]
fn the_close_key_of_a_scrolled_output_clears_a_targets_run_and_a_cells_output() {
    let (screen, mut app) =
        opened_in("close-run", &[("Makefile", "many:\n\t@seq 1 100\n")], "Makefile");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(key(&shot, "many:"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.texts.iter().any(|p| p.text.ends_with("\n100")));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(close_output(&shot), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| !shot.texts.iter().any(|p| p.text.ends_with("\n100")));
    assert!(app.extensions.runner.runs.is_empty());

    let text = "# %% Count\nfor i in range(100):\n    print(i)\n";
    let (screen, mut app) = opened_in("close-cell", &[("n.py", text)], "n.py");
    app.window.tabs.tab_mut(app.view("n.py")).unwrap().preview =
        Some(&crate::features::notebook::cells::PREVIEW);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let run = shot.texts.iter().find(|p| p.text == ui::icon::PLAY).unwrap();
    screen.draw(ui::testing::click(run.rect.center()), |ui| app.draw(ui));
    let has_last_line = |shot: &Screenshot| shot.texts.iter().any(|p| p.text.ends_with("\n99"));
    draw_until(&screen, &mut app, |shot| has_last_line(shot) && !shot.has("Stop"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(close_output(&shot), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| !has_last_line(shot));
}

#[cfg(unix)]
#[test]
fn run_tests_marks_each_test_key_by_how_it_went_and_shows_the_output_in_the_drawer() {
    let text =
        "def test_adds():\n    assert 1 + 1 == 2\n\n\ndef test_fails():\n    assert 1 + 1 == 3\n";
    // A stand-in for the folder's Python that prints what pytest prints for these tests.
    let pytest = "#!/bin/sh\ncat <<'OUT'\nt.py::test_adds PASSED [ 50%]\nt.py::test_fails FAILED [100%]\n___ test_fails ___\nt.py:6: in test_fails\nE   assert (1 + 1) == 3\nOUT\nexit 1\n";
    let (screen, mut app) = with_python("run-tests", ("t.py", text), pytest);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count(ui::icon::PLAY), 2, "a key by each test");
    assert_eq!(shot.count(ui::icon::FAST_FORWARD), 1, "Run Tests runs every test");
    screen.draw(shot.click("Run Tests"), |ui| app.draw(ui));
    let ended = |shot: &Screenshot| shot.texts.iter().any(|p| p.text.starts_with("Failed · "));
    draw_until(&screen, &mut app, ended);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let row = |line: &str| shot.find(line).rect.y_range();
    let on = |glyph: &str, line: &str| {
        shot.texts.iter().any(|p| p.text == glyph && row(line).contains(p.rect.center().y))
    };
    assert!(on(ui::icon::CHECK_CIRCLE, "def test_adds():"), "{shot:?}");
    assert!(on(ui::icon::X_CIRCLE, "def test_fails():"), "{shot:?}");
    let output = shot.texts.iter().find(|p| p.text.starts_with("t.py::test_adds PASSED")).unwrap();
    assert!(output.pos.y > shot.find("    assert 1 + 1 == 3").pos.y);
    assert!(
        !shot.starts(&FilePath::from(app.root())),
        "the tests say why they failed, not the exit"
    );
    let regions =
        app.extensions.runner.runs[0].failures().iter().map(|f| f.line).collect::<Vec<_>>();
    assert_eq!(regions, [5]);
}

/// A stand-in for the folder's Python that prints its arguments, then what pytest prints for a passing `test_adds`.
#[cfg(unix)]
const PYTEST_ADDS: &str = "#!/bin/sh\necho \"ran $*\"\necho 't.py::test_adds PASSED [100%]'\n";

#[cfg(unix)]
#[test]
fn run_tests_opens_a_drawer_of_its_output_that_closes_while_the_keys_keep_their_marks() {
    let text = "x = 1\n\n\ndef test_adds():\n    assert 1 + 1 == 2\n";
    let (screen, mut app) = with_python("run-tests-drawer", ("t.py", text), PYTEST_ADDS);
    let ran = |shot: &Screenshot| shot.starts("ran ") && !shot.has("Stop");
    for _ in 0..2 {
        click_on(&screen, &mut app, "Run Tests");
        draw_until(&screen, &mut app, |shot| ran(shot));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let output = shot.texts.iter().find(|p| p.text.starts_with("ran ")).unwrap();
        let page = screen.draw(Vec::new(), |ui| app.draw(ui));
        let height = page.shapes.iter().map(|c| c.clip_rect.bottom()).fold(0.0, f32::max);
        assert!(
            output.pos.y > height * 0.4,
            "the drawer is at the foot, not under the file's five lines"
        );
        assert!(lowest_close(&shot).rect.top() < output.pos.y, "the close key is above the output");
        screen.draw(close_output(&shot), |ui| app.draw(ui));
        draw_until(&screen, &mut app, |shot| !shot.starts("ran "));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let row = shot.find("def test_adds():").rect.y_range();
        let marked = shot
            .texts
            .iter()
            .any(|p| p.text == ui::icon::CHECK_CIRCLE && row.contains(p.rect.center().y));
        assert!(marked, "{shot:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_close_key_of_the_drawer_stops_its_run_and_run_tests_opens_it_again() {
    let text = "def test_adds():\n    assert 1 + 1 == 2\n";
    let slow = "#!/bin/sh\necho \"ran $*\"\nexec sleep 30\n";
    let (screen, mut app) = with_python("run-tests-drawer-stop", ("t.py", text), slow);
    for _ in 0..2 {
        click_on(&screen, &mut app, "Run Tests");
        draw_until(&screen, &mut app, |shot| shot.starts("ran ") && shot.has("Stop"));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        screen.draw(close_output(&shot), |ui| app.draw(ui));
        let stopped = |shot: &Screenshot| !shot.starts("ran ") && shot.has("Run Tests");
        within(Duration::from_secs(5), || stopped(&screen.draw(Vec::new(), |ui| app.draw(ui))));
    }
}

#[cfg(unix)]
#[test]
fn run_tests_jumps_to_a_test_where_none_is_on_screen() {
    let text = format!("{}def test_adds():\n    assert 1 + 1 == 2\n", "x = 1\n".repeat(200));
    let (screen, mut app) = with_python("run-tests-jump", ("t.py", &text), PYTEST_ADDS);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("def test_adds():"));
    screen.draw(shot.click("Run Tests"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("def test_adds():"));
}

#[cfg(unix)]
#[test]
fn a_scripts_run_from_its_key_or_the_tab_bar_prints_in_the_drawer_and_not_under_its_lines() {
    let text = "print('top')\n\nif __name__ == \"__main__\":\n    print('main')\n";
    let python = "#!/bin/sh\necho \"script $*\"\n";
    let (screen, mut app) = with_python("run-script", ("s.py", text), python);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(shot.count(ui::icon::PLAY), 2, "Run in the tab bar and Run Script by the guard");
    let row = shot.find("if __name__ == \"__main__\":").rect.y_range();
    let key =
        shot.texts.iter().find(|p| p.text == ui::icon::PLAY && row.contains(p.rect.center().y));
    let key = ui::testing::click(key.unwrap().rect.center());
    let tab_bar = shot.click("Run");
    for (press, events) in [("the key", key), ("the tab bar", tab_bar)] {
        app.extensions.runner.runs.clear();
        screen.draw(events, |ui| app.draw(ui));
        draw_until(&screen, &mut app, |shot| shot.starts("script ") && !shot.has("Stop"));
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        let output = shot.texts.iter().find(|p| p.text.starts_with("script ")).unwrap();
        let height = shot.shapes.iter().map(|c| c.clip_rect.bottom()).fold(0.0, f32::max);
        assert!(output.pos.y > height * 0.4, "{press}: the output is in the drawer at the foot");
    }
}

#[cfg(unix)]
#[test]
fn the_drawer_fits_a_short_output_and_keeps_the_height_that_its_edge_is_dragged_to() {
    let text = "if __name__ == \"__main__\":\n    print('main')\n";
    let python = "#!/bin/sh\necho \"script $*\"\n";
    let (screen, mut app) = with_python("drawer-fit", ("s.py", text), python);
    let run = |screen: &Screen, app: &mut Root| {
        click_on(screen, app, "Run");
        draw_until(screen, app, |shot| shot.starts("script ") && !shot.has("Stop"));
        // The drawer slides up and fits what was printed the frame before.
        let shot = frames(screen, app, vec![Vec::new(); 30]);
        let close = lowest_close(&shot).rect;
        let height = shot.shapes.iter().map(|c| c.clip_rect.bottom()).fold(0.0, f32::max);
        (close, height)
    };
    let (close, height) = run(&screen, &mut app);
    let row = ui::Theme::dark().row;
    assert!(close.top() > height - row * 4.0, "one line takes a drawer of a few rows");
    let edge = egui::pos2(close.left() - 200.0, close.top() - 4.0);
    let to = edge - egui::vec2(0.0, 150.0);
    frames(&screen, &mut app, ui::testing::drag_frames(edge, to));
    frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)], Vec::new()]);
    let (dragged, _) = run(&screen, &mut app);
    assert!(
        (dragged.top() - (close.top() - 150.0)).abs() < row,
        "the drawer keeps its dragged height through the next run, at {} from {}",
        dragged.top(),
        close.top()
    );
}

#[test]
fn rust_analyzers_runnables_take_the_place_of_the_keys_that_the_text_reads_as() {
    let text = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {}\n}\n";
    let root = folder("served", &[("a.rs", text)]);
    let log = FilePath::from(&*root.join("log"));
    let screen = Screen::new(egui::vec2(800.0, 300.0));
    let mut app = app(&screen.ctx, root.clone());
    let command = ["python3", "-c", FAKE, &log, "listen"];
    let server = Server::run(
        Kind::Rust.servers()[0].clone(),
        Kind::Rust,
        &root,
        &screen.ctx,
        app.shared.limits,
        &command,
    );
    app.extensions.servers.insert_server(
        (app.root().to_path_buf(), Kind::Rust, Kind::Rust.servers()[0].name),
        server,
    );
    opened(&screen, &mut app, "a.rs");
    let lines = |app: &Root| -> Vec<(usize, String)> {
        let found = app
            .tabs
            .doc(&app.at("a.rs"))
            .unwrap()
            .runnables()
            .into_iter()
            .flat_map(|(_, found)| found);
        found.map(|r| (r.line, r.target.label())).collect()
    };
    assert_eq!(lines(&app), [(3, "Run Test".to_string())]);
    until(&screen, &mut app, |app| lines(app) == [(1, "Run Tests".to_string())]);
    let found = app.tabs.doc(&app.at("a.rs")).unwrap().runnables().cloned().unwrap().1;
    let (command, test) =
        (&found[0].target.server_command.as_ref().unwrap().command, &found[0].target.name);
    let args = ["test", "--package", "calc", "--lib", "--", "tests", "--show-output"];
    assert_eq!(
        (command.args.clone(), test.as_deref()),
        (args.map(String::from).to_vec(), Some("tests"))
    );
}

#[test]
fn runnables_follow_their_lines_through_typing_and_undo() {
    let text = "a:\n\techo a\n\nb:\n\techo b\n";
    let mut doc = crate::document::Doc::new("Makefile", text.into(), None);
    let mut view = crate::document::TextView::default();
    let mut doc = crate::document::Text::new(&mut doc, &mut view);
    doc.scan(&egui::Context::default(), 256 << 10);
    let lines = |doc: &crate::document::Text| -> Vec<(usize, String)> {
        let found = doc.runnables().into_iter().flat_map(|(_, found)| found);
        found.map(|r| (r.line, doc.text().line(r.line).to_string())).collect()
    };
    let before = lines(&doc);
    assert_eq!(before.len(), 2);
    for _ in 0..70 {
        let at = text.find("b:").unwrap() - 1;
        doc.splice(at..at, "\n");
    }
    let after = lines(&doc);
    assert_eq!(after.iter().map(|(_, line)| line).collect::<Vec<_>>(), ["a:\n", "b:\n"]);
    assert_eq!(after[1].0, before[1].0 + 70);
    doc.undo(false);
    let undone = lines(&doc);
    assert_eq!(undone.iter().map(|(_, line)| line).collect::<Vec<_>>(), ["a:\n", "b:\n"]);
}

#[test]
fn a_run_follows_its_file_into_a_renamed_folder_whether_it_ended_runs_or_waits_on_a_save() {
    let text = "done:\n\t@echo ended\nslow:\n\t@sleep 0.5; echo slept\nlate:\n\t@echo written\n";
    let (screen, mut app) = opened_in("run-rename", &[("a/Makefile", text)], "a/Makefile");
    let (old, new) = (app.at("a"), app.at("b"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(key(&shot, "done:"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.has("ended"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(key(&shot, "slow:"), |ui| app.draw(ui));
    let file = app.at("a/Makefile");
    app.text(&file).splice(text.len()..text.len(), "\n");
    let id = app.tabs.documents.id(&file).unwrap();
    app.extensions.runner.request((id, &file, &[]), Target::block(&MAKE, "late"));
    crate::testing::rename(&old, &new);
    app.renamed(&screen.ctx, &old, &new);
    app.window.tabs.save(&screen.ctx, &app.at("b/Makefile"));
    draw_until(&screen, &mut app, |shot| shot.has("written") && shot.has("slept"));
    assert!(app.extensions.runner.runs.iter().all(|r| r.path == app.at("b/Makefile")));
    assert_eq!(app.extensions.runner.runs.len(), 3);
}

#[test]
fn a_failed_runs_card_says_where_it_panicked_as_a_link_to_the_line() {
    let text = "fn price(prices: &[u32], at: usize) -> u32 {\n    prices[at]\n}\n";
    let (screen, mut app) = opened_in("panicked", &[("src/lib.rs", text)], "src/lib.rs");
    let path = app.at("src/lib.rs");
    let (id, version) = app.tabs.doc(&path).map(|d| (d.id(), d.version())).unwrap();
    let output = "thread 'tests::free' (1) panicked at src/lib.rs:2:5:\nindex out of bounds: the len is 2 but the index is 2\n";
    let run = Ran::failed(id, &path, Target::whole(&CARGO_TEST), version, output);
    app.extensions.runner.runs.push(run);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let found = app.tabs.doc(&path).unwrap().diagnostics().to_vec();
    let (_, meaning) = found.first().expect("a finding at the line");
    let (_, why) = meaning.finding().expect("a finding");
    assert_eq!(why.headline, "index out of bounds: the len is 2 but the index is 2");
    let at = why.related.first().and_then(|r| r.at.clone());
    assert_eq!(at, Some(("panicked at line 2".to_string(), path.to_string(), (1, 4))));
}

#[test]
fn the_squiggle_of_a_failed_run_goes_once_its_file_is_edited_or_the_run_is_forgotten() {
    let text = "fn price(prices: &[u32], at: usize) -> u32 {\n    prices[at]\n}\n";
    let (screen, mut app) = opened_in("failure-goes", &[("src/lib.rs", text)], "src/lib.rs");
    let path = app.at("src/lib.rs");
    let output = "thread 'tests::free' (1) panicked at src/lib.rs:2:5:\nindex out of bounds\n";
    let failed = |app: &Root| {
        let (id, version) = app.tabs.doc(&path).map(|d| (d.id(), d.version())).unwrap();
        Ran::failed(id, &path, Target::whole(&CARGO_TEST), version, output)
    };
    let found = |app: &Root| app.tabs.doc(&path).unwrap().diagnostics().len();
    let run = failed(&app);
    app.extensions.runner.runs.push(run);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(found(&app), 1);
    retype(&mut app.text("src/lib.rs"), &format!("{text}\n"));
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(found(&app), 0, "a run of an older version squiggles nothing");
    let run = failed(&app);
    app.extensions.runner.runs = vec![run];
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(found(&app), 1, "a new run of the version squiggles again");
    app.extensions.runner.runs.clear();
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert_eq!(found(&app), 0);
}

#[cfg(unix)]
#[test]
fn a_window_that_shows_a_finished_run_in_its_drawer_stays_idle() {
    let text = "if __name__ == \"__main__\":\n    print('main')\n";
    let (screen, mut app) =
        with_python("rest-run", ("s.py", text), "#!/bin/sh\necho \"script $*\"\n");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click("Run"), |ui| app.draw(ui));
    draw_until(&screen, &mut app, |shot| shot.starts("script ") && !shot.has("Stop"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn run_at_caret_runs_the_key_of_the_block_that_holds_the_caret() {
    let text = "hi:\n\t@echo hello\n\nbye:\n\t@echo later\n";
    let (screen, mut app) = opened_in("run-at-caret", &[("Makefile", text)], "Makefile");
    let view = app.tabs.active().unwrap();
    app.tabs.tab_mut(view).unwrap().views.text.selection = (30, 30);
    let command = crate::window::Command::RunAtCaret;
    assert!(app.runs(command, crate::window::On::Shown));
    app.run_command(&screen.ctx, command, crate::window::On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("later"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has("hello"), "only the block of the caret ran");
    app.tabs.tab_mut(view).unwrap().views.text.selection = (17, 17);
    assert!(!app.runs(command, crate::window::On::Shown), "the blank line has no key");
}

#[cfg(unix)]
#[test]
fn run_file_runs_the_action_of_the_files_unit_into_the_drawer() {
    let text = "print('top')\n\nif __name__ == \"__main__\":\n    print('main')\n";
    let python = "#!/bin/sh\necho \"script $*\"\n";
    let (screen, mut app) = with_python("run-file", ("s.py", text), python);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    let command = crate::window::Command::RunFile;
    assert!(app.runs(command, crate::window::On::Shown));
    app.run_command(&screen.ctx, command, crate::window::On::Shown);
    draw_until(&screen, &mut app, |shot| shot.starts("script ") && !shot.has("Stop"));
}

#[test]
fn long_output_is_cut_between_chars() {
    let path = FilePath::from("a.rs");
    let doc = crate::document::DocId::default();
    let mut ran = Ran::failed(doc, &path, Target::whole(&CARGO_TEST), 0, "");
    let ctx = egui::Context::default();
    ran.work = Some(Work::start(&ctx, None, |job| {
        job.send(Message::Line("é".repeat(OUTPUT_BYTES / 2) + "a"));
        Ok(())
    }));
    soon(|| {
        ran.pump();
        !ran.output.is_empty()
    });
    assert_eq!(ran.output.len(), OUTPUT_BYTES - 1);
}
