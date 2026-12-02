use std::cell::Cell;
use std::time::Duration;

use egui::epaint::CircleShape;

use super::{Pick, Server, State, Task};
use crate::fixtures::WINDOW;
use crate::testing::{Screen, Screenshot, is_accent, is_danger, is_subtle};
use crate::{spinner, testing};

fn ready(name: &str) -> Server<'_> {
    Server { name, version: Some("1.4.0"), state: State::Ready, tasks: &[], collapsed: false }
}

fn dots(shot: &Screenshot) -> Vec<CircleShape> {
    shot.circles().filter(|circle| circle.fill != egui::Color32::TRANSPARENT).copied().collect()
}

#[test]
fn a_stopped_server_has_a_danger_dot_and_says_so_and_a_missing_one_a_subtle_dot() {
    let screen = Screen::new(WINDOW);
    let stopped = Server { state: State::Stopped { why: None }, ..ready("ty") };
    let shot = screen.draw(Vec::new(), |ui| _ = super::server(ui, "ty", &stopped));
    assert!(shot.has("ty stopped"));
    assert!(dots(&shot).iter().any(|dot| is_danger(dot.fill)), "{:?}", dots(&shot));
    let draw = |events| screen.draw(events, |ui| _ = super::server(ui, "ty", &stopped));
    draw(draw(Vec::new()).click("ty stopped"));
    let open = draw(Vec::new());
    assert!(open.has("Restart") && !open.has("Stop"), "{open:?}");
    let missing = State::Missing { program: "ty", installing: false, line: None, install: None };
    let missing = Server { state: missing, ..ready("ty") };
    let shot = screen.draw(Vec::new(), |ui| _ = super::server(ui, "ty", &missing));
    assert!(shot.has("ty not installed"));
    assert!(dots(&shot).iter().any(|dot| is_subtle(dot.fill)), "{:?}", dots(&shot));
}

#[test]
fn a_ready_server_shows_only_its_name_and_its_popover_offers_restart_stop_and_the_log() {
    let screen = Screen::new(WINDOW);
    let picked = Cell::new(None);
    let draw = |events| {
        screen.draw(events, |ui| {
            picked.set(super::server(ui, "ty", &ready("ty")).or(picked.take()));
        })
    };
    let rest = draw(Vec::new());
    assert_eq!(rest.texts(), ["ty"]);
    draw(rest.click("ty"));
    let open = draw(Vec::new());
    assert!(open.has("1.4.0 · ready") && open.has("Restart") && open.has("Open log"), "{open:?}");
    assert!(open.has("Stop"), "a running server offers Stop beside Restart");
    assert_eq!(open.count("ty"), 1, "the popover never repeats the name");
    draw(open.click("Open log"));
    assert_eq!(picked.get(), Some(Pick::OpenLog));
    assert!(!draw(Vec::new()).has("Restart"), "a pick closes the popover");
}

#[test]
fn a_working_server_shows_its_newest_task_in_place_of_its_name_and_lists_each_with_its_cancel() {
    let screen = Screen::new(WINDOW);
    let tasks = [
        Task { title: "Indexing", message: Some("13/22"), percentage: Some(50), cancellable: true },
        Task { title: "cargo check", message: None, percentage: None, cancellable: false },
    ];
    let working = Server { state: State::Working, tasks: &tasks, ..ready("rust-analyzer") };
    let picked = Cell::new(None);
    let draw = |events| {
        screen.draw(events, |ui| {
            picked.set(super::server(ui, "ra", &working).or(picked.take()));
        })
    };
    let rest = draw(Vec::new());
    assert!(rest.has("cargo check") && !rest.has("Indexing 13/22"), "{rest:?}");
    let older = [tasks[0]];
    let one = Server { tasks: &older, ..working };
    let shot = Screen::new(WINDOW).draw(Vec::new(), |ui| _ = super::server(ui, "one", &one));
    assert!(shot.has("Indexing 13/22"));
    assert!(!shot.starts("rust-analyzer"), "{shot:?}");
    draw(rest.click("cargo check"));
    let open = draw(Vec::new());
    assert!(
        open.has("rust-analyzer 1.4.0 · working") && open.has("Indexing") && open.has("50%"),
        "{open:?}"
    );
    assert!(open.has("13/22") && open.has("cargo check"));
    assert_eq!(open.count("Cancel"), 1, "only a cancellable task offers Cancel");
    draw(open.click("Cancel"));
    assert_eq!(picked.get(), Some(Pick::Cancel(0)));
}

/// Finds the left and right ends of the line of a server's progress in `shot`.
fn progress_line(shot: &Screenshot) -> Option<(f32, f32)> {
    let line = shot.segments().find(|(_, stroke)| is_accent(stroke.color))?;
    Some((line.0[0].x, line.0[1].x))
}

/// Draws the status line with `server` left of `edge` and the word `main` after it.
fn with_main(
    screen: &Screen,
    events: Vec<egui::Event>,
    edge: Option<f32>,
    server: Option<&Server>,
) -> Screenshot {
    screen.draw(events, |ui| {
        let show = |ui: &mut egui::Ui, (): &mut ()| {
            server.map(|server| super::server(ui, "ty", server));
        };
        let left = |ui: &mut egui::Ui, (): &mut ()| _ = ui.label("main");
        super::line(ui, &mut (), edge, |_, ()| {}, show, left);
    })
}

#[test]
fn what_follows_the_server_starts_at_the_sidebars_edge_whatever_the_server_shows() {
    let screen = Screen::new(WINDOW);
    let message = "crates/editor/src/features/notebook/cells/mod.rs";
    let tasks = [Task { title: "Indexing", message: Some(message), ..Task::default() }];
    let working = Server { state: State::Working, tasks: &tasks, ..ready("ty") };
    let (idle, starting) = (ready("ty"), Server { state: State::Starting, ..ready("ty") });
    let at = |edge, server| with_main(&screen, Vec::new(), edge, server).find("main").rect.left();
    let edge = at(Some(200.0), Some(&idle));
    assert!((200.0..=206.0).contains(&edge), "{edge}");
    for server in [&idle, &starting, &working] {
        assert_eq!(at(Some(200.0), Some(server)), edge);
        let bare = at(None, Some(server));
        assert!((bare - edge - (super::SERVER_ROOM - 200.0)).abs() < 1.0, "{bare}");
    }
    assert!(at(None, None) < 20.0, "nothing keeps room for a server that a file does not have");
}

#[test]
fn what_follows_takes_the_servers_place_under_the_sidebar_where_no_server_shows() {
    let screen = Screen::new(WINDOW);
    let at = |edge| with_main(&screen, Vec::new(), edge, None).find("main").rect.left();
    assert!(at(Some(200.0)) < 20.0, "{}", at(Some(200.0)));
    assert_eq!(at(Some(200.0)), at(None));
}

#[test]
fn a_tasks_percentage_fills_a_line_over_the_servers_room_and_one_without_draws_none() {
    let screen = Screen::new(WINDOW);
    let line = |percentage| {
        let tasks = [Task { title: "Indexing", percentage, ..Task::default() }];
        let working = Server { state: State::Working, tasks: &tasks, ..ready("ty") };
        progress_line(&with_main(&screen, Vec::new(), Some(200.0), Some(&working)))
    };
    let (left, half) = line(Some(50)).expect("a line");
    let (_, whole) = line(Some(100)).expect("a line");
    assert_eq!(whole, 200.0);
    assert!((half - left - (whole - left) / 2.0).abs() < 0.01, "{left} {half} {whole}");
    assert_eq!(line(None), None);
}

#[test]
fn a_long_task_is_cut_at_the_servers_room_and_runs_on_over_what_follows_under_the_pointer() {
    let screen = Screen::new(WINDOW);
    let message = "crates/editor/src/features/notebook/cells/mod.rs";
    let tasks = [Task { title: "Indexing", message: Some(message), ..Task::default() }];
    let working = Server { state: State::Working, tasks: &tasks, ..ready("ty") };
    let draw = |events| with_main(&screen, events, Some(200.0), Some(&working));
    let clip = |shot: &Screenshot| {
        let task = shot.texts.iter().find(|text| text.text.starts_with("Indexing"));
        task.expect("the task").clip.right()
    };
    let rest = draw(Vec::new());
    let words = rest.text_starting("Indexing crates");
    let end = words.pos.x + words.galley.size().x;
    assert!(!words.galley.elided && end > 200.0 && clip(&rest) < 200.0, "{end} {}", clip(&rest));
    let main = rest.find("main").rect;
    draw(vec![egui::Event::PointerMoved(rest.at(&format!("Indexing {message}")))]);
    let over = draw(Vec::new());
    assert!(clip(&over) > end, "the words are whole");
    assert_eq!(over.find("main").rect, main, "nothing moves");
    let fill = over.rects().filter(|r| r.rect.contains_rect(main)).last().expect("the run's fill");
    assert!(fill.fill.is_opaque(), "{fill:?}");
}

#[test]
fn a_missing_servers_popover_offers_its_install_command_and_then_shows_the_installers_last_line() {
    let screen = Screen::new(WINDOW);
    let offer = crate::Offer::Run { value: (), running: false };
    let missing = State::Missing {
        program: "ty",
        installing: false,
        line: None,
        install: Some(("uv tool install ty", offer)),
    };
    let server = Server { version: None, state: missing, ..ready("ty") };
    let picked = Cell::new(None);
    let draw = |server: &Server, events| {
        screen.draw(events, |ui| {
            picked.set(super::server(ui, "ty", server).or(picked.take()));
        })
    };
    let rest = draw(&server, Vec::new());
    assert!(rest.has("ty not installed") && !rest.has("No `ty` found on path"), "{rest:?}");
    draw(&server, rest.click("ty not installed"));
    let open = draw(&server, Vec::new());
    assert!(!open.has("No `ty` found on path") && open.has("uv tool install ty"), "{open:?}");
    assert!(!open.has("Restart") && open.count("ty") == 0, "{open:?}");
    let key = open.find(crate::icon::PLAY).rect.center();
    testing::click_frames(key).into_iter().for_each(|events| _ = draw(&server, events));
    assert_eq!(picked.get(), Some(Pick::Install));
    let offer = crate::Offer::Run { value: (), running: true };
    let installing = State::Missing {
        program: "ty",
        installing: true,
        line: Some("Downloading"),
        install: Some(("uv tool install ty", offer)),
    };
    let server = Server { state: installing, ..server };
    draw(&server, draw(&server, Vec::new()).click("ty installing"));
    let open = draw(&server, Vec::new());
    assert!(
        open.has("ty installing") && open.has("Downloading") && open.has("uv tool install ty"),
        "{open:?}"
    );
}

#[test]
fn the_popovers_links_are_underlined_only_under_the_pointer_and_its_words_start_where_a_menus_do() {
    let screen = Screen::new(WINDOW);
    let draw = |events| screen.draw(events, |ui| _ = super::server(ui, "ty", &ready("ty")));
    draw(draw(Vec::new()).click("ty"));
    let open = draw(Vec::new());
    let link = open.find("Restart").rect;
    let ruled = open.segments().any(|(points, _)| (points[0].y - link.bottom()).abs() < 1.0);
    assert!(!ruled, "Restart is underlined at rest");
    let t = crate::Theme::dark();
    let head = open.find("1.4.0 · ready").rect;
    let frame = open.rects().map(|r| r.rect).filter(|r| r.contains_rect(head) && r.width() < 600.0);
    let frame = frame.min_by(|a, b| a.area().total_cmp(&b.area())).expect("the popover");
    let across = crate::button::row_padding(&t).x + (t.gap * 0.5).round();
    assert!((head.left() - frame.left() - across).abs() <= 1.0, "{head:?} in {frame:?}");
}

#[test]
fn a_spinner_and_a_starting_servers_ring_ask_for_a_frame_a_step_later_rather_than_at_once() {
    let ctx = testing::context();
    let starting = Server { state: State::Starting, ..ready("ty") };
    let spinners: [&dyn Fn(&mut egui::Ui); 2] =
        [&|ui| _ = spinner(ui), &|ui| _ = super::server(ui, "ty", &starting)];
    let delay = |add: &dyn Fn(&mut egui::Ui)| {
        let output = ctx.run_ui(testing::input_at(WINDOW, Vec::new()), add);
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        output.drop_without_applying_deltas();
        delay
    };
    // egui draws a new context's first frames again at once, so the third frame is the one that counts.
    let delays = spinners.map(|add| [delay(add), delay(add), delay(add)][2]);
    let steps = delays.map(|delay| delay.abs_diff(crate::spinner::SPIN_STEP));
    assert!(steps.iter().all(|off| *off < Duration::from_millis(1)), "{delays:?}");
}

#[test]
fn a_missing_servers_install_fills_its_popover_inside_the_popovers_stroke() {
    let screen = Screen::new(WINDOW);
    let guide = "https://clojure-lsp.io/installation/";
    let missing = State::Missing {
        program: "ty",
        installing: false,
        line: None,
        install: Some((guide, crate::Offer::Open)),
    };
    let server = Server { version: None, state: missing, ..ready("ty") };
    let draw = |events| screen.draw(events, |ui| _ = super::server(ui, "ty", &server));
    draw(draw(Vec::new()).click("ty not installed"));
    let open = draw(Vec::new());
    let address = open.find(guide).rect;
    let inside = |r: &&egui::epaint::RectShape| r.rect.contains_rect(address);
    let mut boxes: Vec<_> = open.rects().filter(inside).collect();
    boxes.sort_by(|a, b| a.rect.area().total_cmp(&b.rect.area()));
    let (band, popover) =
        (boxes[0], boxes.iter().find(|r| r.stroke.width > 0.0).expect("the popover"));
    assert_eq!(band.rect, popover.rect.shrink(popover.stroke.width), "{boxes:?}");
    assert!(band.corner_radius.nw < popover.corner_radius.nw, "{boxes:?}");
}

#[test]
fn a_server_offers_switch_and_one_that_cannot_be_installed_offers_to_edit_its_command() {
    let missing = State::Missing { program: "pylps", installing: false, line: None, install: None };
    let missing = Server { state: missing, version: None, ..ready("pylps") };
    for (server, item, link, pick) in [
        (ready("ty"), "ty", "Switch…", Pick::Switch),
        (missing, "pylps not installed", "Edit…", Pick::Edit),
    ] {
        let screen = Screen::new(WINDOW);
        let picked = Cell::new(None);
        let draw = |events| {
            screen.draw(events, |ui| {
                picked.set(super::server(ui, "server", &server).or(picked.take()));
            })
        };
        draw(draw(Vec::new()).click(item));
        let open = draw(Vec::new());
        assert!(open.has("Switch…"), "{open:?}");
        assert_eq!(open.has("No `pylps` found on path"), link == "Edit…", "{open:?}");
        draw(open.click(link));
        assert_eq!(picked.get(), Some(pick));
    }
}

#[test]
fn a_collapsed_server_shows_only_its_ring_and_its_popover_names_it() {
    let screen = Screen::new(WINDOW);
    let tasks = [Task { title: "Indexing", ..Task::default() }];
    let working = Server { state: State::Working, tasks: &tasks, collapsed: true, ..ready("ty") };
    let draw = |events| screen.draw(events, |ui| _ = super::server(ui, "ty", &working));
    let rest = draw(Vec::new());
    assert!(rest.texts().is_empty(), "{rest:?}");
    let face = screen.clickable()[0].rect.center();
    draw(testing::click(face));
    let open = draw(Vec::new());
    assert!(open.has("ty 1.4.0 · working"), "{open:?}");
    assert!(open.has("Indexing"), "{open:?}");
}
