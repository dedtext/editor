use ui::testing::{Screen, wheel};

use crate::testing::{frames, opened, window};
use crate::views::Spot;
use crate::window::{Command, On, Root, Tab};

/// The tab that the pane at `at` shows.
fn active(app: &Root, at: usize) -> &Tab {
    app.tabs.panes()[at].active_tab().unwrap()
}

/// The line at the top of the tab `view`.
fn line(app: &Root, view: crate::focus::ViewId) -> f32 {
    match app.tabs.tab_by_id(view).unwrap().views.scroll.at {
        Some(Spot::Line(line)) => line,
        other => panic!("{other:?}"),
    }
}

/// Turns the wheel over `over` for `turning` frames and then lets it rest.
///
/// After each frame it gives the top lines of `lead` and `follower`, and whether `lead` was a screen from either end.
fn wheeled(
    screen: &Screen,
    app: &mut Root,
    over: egui::Pos2,
    (lead, follower): (crate::focus::ViewId, crate::focus::ViewId),
    turning: usize,
) -> Vec<(f32, f32, bool)> {
    frames(screen, app, vec![vec![egui::Event::PointerMoved(over)]]);
    (0..turning + 20)
        .map(|k| {
            let events = if k < turning { vec![wheel(-12.0)] } else { Vec::new() };
            frames(screen, app, vec![events]);
            let ends = app.tabs.tab_by_id(lead).unwrap().views.scroll.ends;
            (line(app, lead), line(app, follower), ends == (1.0, 1.0))
        })
        .collect()
}

#[test]
fn the_code_and_its_rendered_view_in_the_two_panes_scroll_together_to_the_same_source_line() {
    // Headings and a long fence take more or less height than their lines, so a part of the way down would drift.
    let para: String = (0..40).map(|n| format!("## Part {n}\n\nA line of words.\n\n")).collect();
    let fence: String = (0..120).map(|n| format!("let x{n} = {n};\n")).collect();
    let text = format!("{para}```rust\n{fence}```\n\n{para}");
    let (screen, mut app) = window("link-scroll", &[("notes.md", &text)]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![], vec![], vec![]]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    let close = |app: &Root, to: f32| {
        let (code, render) = (line(app, code), line(app, render));
        assert!((code - to).abs() < 2.0, "the code reaches line {code}, not {to}");
        assert!(
            (render - code).abs() < 3.0,
            "the preview's line {render} follows the code's {code}"
        );
    };
    for to in [200.0, 320.0, 60.0] {
        app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(to).into());
        frames(&screen, &mut app, vec![vec![]; 6]);
        close(&app, to);
    }
    // A wheel over the preview leads the code to the line at the preview's top.
    let over = egui::pos2(screen.ctx.content_rect().right() - 200.0, 400.0);
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(over)], vec![wheel(-1500.0)]]);
    frames(&screen, &mut app, vec![vec![]; 30]);
    let (code, render) = (line(&app, code), line(&app, render));
    assert!(render > 90.0, "the wheel moved the preview to line {render}");
    assert!((code - render).abs() < 3.0, "the code's line {code} follows the preview's {render}");
}

#[test]
fn a_small_wheel_over_the_code_moves_its_top_part_of_a_line_and_the_preview_follows_at_once() {
    let fence: String = (0..200).map(|n| format!("let x{n} = {n};\n")).collect();
    let text = format!("# Notes\n\n```rust\n{fence}```\n");
    let (screen, mut app) = window("link-smooth", &[("notes.md", &text)]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(100.5).into());
    frames(&screen, &mut app, vec![vec![]; 6]);
    let before = line(&app, code);
    assert!((before - 100.5).abs() < 0.1, "the code's top is part of the way through, at {before}");
    let over = egui::pos2(500.0, 400.0);
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(over)], vec![wheel(-6.0)]]);
    frames(&screen, &mut app, vec![vec![]; 10]);
    let after = line(&app, code);
    assert!(
        after > before && after - before < 1.0,
        "six points move the code from {before} to {after}"
    );
    let follows = line(&app, render);
    assert!(
        (follows - after).abs() < 0.6,
        "the preview's line {follows} follows the code's {after}"
    );
    // The preview moving on its own, as its layout settles, leaves the code where the wheel put it.
    app.window.tabs.tab_mut(render).unwrap().views.scroll.target =
        Some(Spot::Line(after + 30.0).into());
    frames(&screen, &mut app, vec![vec![]; 6]);
    assert!((line(&app, render) - after).abs() > 20.0, "the preview moved on its own");
    assert_eq!(line(&app, code), after, "the code stays, since only the leader leads");
}

#[test]
fn the_view_that_follows_a_wheel_has_the_leaders_top_line_on_every_frame_and_stops_with_it() {
    let para: String = (0..30).map(|n| format!("## Part {n}\n\nA line of words.\n\n")).collect();
    let fence: String = (0..80).map(|n| format!("let x{n} = {n};\n")).collect();
    let text = format!("{para}```rust\n{fence}```\n\n{para}");
    let (screen, mut app) = window("link-frames", &[("notes.md", &text)]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    // The wheel starts a screen or more from either end, where the follower blends toward its own end.
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(60.0).into());
    frames(&screen, &mut app, vec![vec![]; 4]);
    let page = screen.ctx.content_rect();
    let sides = [
        (egui::pos2(500.0, 400.0), (code, render)),
        (egui::pos2(page.right() - 200.0, 400.0), (render, code)),
    ];
    for (over, views) in sides {
        let lines = wheeled(&screen, &mut app, over, views, 40);
        // Within a screen of either end the follower blends toward its own end, so the lines match only away from both.
        for (k, (lead, follower, _)) in lines.iter().enumerate().filter(|(_, l)| l.2) {
            assert!(
                (lead - follower).abs() < 0.3,
                "frame {k}: the follower is at {follower}, the leader at {lead}"
            );
        }
        assert!(lines[39].0 > lines[0].0 + 5.0, "the wheel moved the leader: {lines:?}");
        assert!(
            lines.iter().filter(|l| l.2).count() > 10,
            "the leader stayed near an end: {lines:?}"
        );
        let rested = &lines[lines.len() - 10..];
        assert!(
            rested.windows(2).all(|w| w[0] == w[1]),
            "both rest once the wheel does: {rested:?}"
        );
    }
}

#[test]
fn a_tex_paper_follows_its_code_by_source_line_past_a_preamble_that_draws_nothing() {
    let preamble: String = (0..30).map(|n| format!("\\usepackage{{p{n}}}\n")).collect();
    let body: String = (0..30)
        .map(|n| {
            format!("\\section{{Part {n}}}\n\nSome words of part {n}.\n\n\\[x_{{{n}}} = {n}\\]\n\n")
        })
        .collect();
    let text = format!(
        "\\documentclass{{article}}\n{preamble}\\begin{{document}}\n{body}\\end{{document}}\n"
    );
    let (screen, mut app) = window("link-tex", &[("paper.tex", &text)]);
    opened(&screen, &mut app, "paper.tex");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    // The code starts in the body, since a preamble's lines all stand at the paper's top.
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(60.0).into());
    frames(&screen, &mut app, vec![vec![]; 4]);
    let page = screen.ctx.content_rect();
    let sides = [
        (egui::pos2(500.0, 400.0), (code, render)),
        (egui::pos2(page.right() - 200.0, 400.0), (render, code)),
    ];
    for (over, views) in sides {
        let lines = wheeled(&screen, &mut app, over, views, 30);
        // Within a screen of either end the follower blends toward its own end, so the lines match only away from both.
        for (k, (lead, follower, _)) in lines.iter().enumerate().filter(|(_, l)| l.2) {
            assert!(
                (lead - follower).abs() < 0.3,
                "frame {k}: the follower is at {follower}, the leader at {lead}"
            );
        }
        assert!(lines[29].0 > lines[0].0 + 3.0, "the wheel moved the leader: {lines:?}");
        assert!(
            lines.iter().filter(|l| l.2).count() > 10,
            "the leader stayed near an end: {lines:?}"
        );
        let rested = &lines[lines.len() - 10..];
        assert!(
            rested.windows(2).all(|w| w[0] == w[1]),
            "both rest once the wheel does: {rested:?}"
        );
    }
}

#[test]
fn a_preview_that_follows_a_steady_wheel_through_one_part_moves_at_a_steady_speed() {
    // One long line of prose wraps to many rows of code, and the blank lines under it take a row each.
    let prose = "words ".repeat(120);
    // Parts before and after keep the paragraph a screen or more from either end, where the follower blends.
    let rest: String = (0..60).map(|n| format!("## Part {n}\n\nA line of words.\n\n")).collect();
    let text = format!("{rest}## Head\n\n{prose}\n\n\n\n\n## Next\n\n{prose}\n\n{rest}");
    let (screen, mut app) = window("link-speed", &[("notes.md", &text)]);
    app.shared.settings.toggle_wrap();
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(238.0).into());
    frames(&screen, &mut app, vec![vec![]; 4]);
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(egui::pos2(500.0, 400.0))]]);
    let scroll = |app: &Root, view| app.tabs.tab_by_id(view).unwrap().views.scroll.at;
    let mut steps = Vec::new();
    let mut last = None;
    for _ in 0..120 {
        frames(&screen, &mut app, vec![vec![wheel(-6.0)]]);
        let offset = app.tabs.tab_by_id(render).unwrap().views.scroll.offset();
        // The paragraph's part spans its own line and the blank lines under it, up to the next heading on line 247.
        let inside =
            matches!(scroll(&app, code), Some(Spot::Line(line)) if (242.3..246.7).contains(&line));
        if let (true, Some(last)) = (inside, last) {
            steps.push(offset - last);
        }
        last = Some(offset);
    }
    assert!(steps.len() > 8, "the wheel crossed the part in {} frames", steps.len());
    let settled = &steps[2..];
    let (slowest, fastest) =
        settled.iter().fold((f32::MAX, 0.0f32), |(a, b), &s| (a.min(s), b.max(s)));
    // A step within a point of the next is the rounding of an offset, and the rows of a line are an estimate.
    assert!(
        fastest < slowest * 1.5,
        "the preview's steps through one part range from {slowest} to {fastest}: {steps:?}"
    );
}

#[test]
fn either_view_at_its_start_or_its_end_brings_the_other_to_the_same_end() {
    let rest: String = (0..60).map(|n| format!("## Part {n}\n\nA line of words.\n\n")).collect();
    let text = format!("# Title\n\n{rest}Last words.\n");
    let (screen, mut app) = window("link-ends", &[("notes.md", &text)]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    let scroll = |app: &Root, view| {
        let scroll = &app.tabs.tab_by_id(view).unwrap().views.scroll;
        (scroll.offset(), scroll.range(), scroll.at)
    };
    let page = screen.ctx.content_rect();
    let (over_code, over_render) =
        (egui::pos2(500.0, 400.0), egui::pos2(page.right() - 200.0, 400.0));
    let turn = |screen: &Screen, app: &mut Root, over, by: f32| {
        frames(screen, app, vec![vec![egui::Event::PointerMoved(over)]]);
        frames(screen, app, (0..60).map(|_| vec![wheel(by)]).collect());
        frames(screen, app, vec![vec![]; 20]);
    };
    // The code at its end puts the preview at its end, and at its start puts the preview at its start.
    turn(&screen, &mut app, over_code, -400.0);
    let (offset, range, _) = scroll(&app, render);
    assert!(range > 100.0 && (range - offset).abs() < 1.0, "the preview is at {offset} of {range}");
    turn(&screen, &mut app, over_code, 400.0);
    assert!(scroll(&app, render).0.abs() < 1.0, "the preview is at {:?}", scroll(&app, render));
    // The preview at its end puts the code where it scrolls no further, and at its start puts the code at line 0.
    turn(&screen, &mut app, over_render, -400.0);
    let at_end = scroll(&app, code).2;
    turn(&screen, &mut app, over_code, -400.0);
    assert_eq!(scroll(&app, code).2, at_end, "the code went further than the preview took it");
    turn(&screen, &mut app, over_render, 400.0);
    assert_eq!(
        scroll(&app, code).2,
        Some(Spot::Line(0.0)),
        "the code is at {:?}",
        scroll(&app, code)
    );
}

#[test]
fn a_preview_that_follows_a_steady_wheel_across_headings_changes_speed_gradually() {
    // A heading takes a row or two of code and a tall block of the page, which the preview crosses faster.
    // A heading takes far more of the page per row of code than a long paragraph of prose does.
    let prose = "words ".repeat(80);
    let parts: String = (0..40).map(|n| format!("## Heading {n}\n\n{prose}\n\n")).collect();
    let (screen, mut app) = window("link-headings", &[("notes.md", &parts)]);
    app.shared.settings.toggle_wrap();
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(60.0).into());
    frames(&screen, &mut app, vec![vec![]; 4]);
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(egui::pos2(500.0, 400.0))]]);
    let mut offsets = Vec::new();
    for _ in 0..90 {
        frames(&screen, &mut app, vec![vec![wheel(-4.0)]]);
        offsets.push(app.tabs.tab_by_id(render).unwrap().views.scroll.offset());
    }
    let steps: Vec<f32> = offsets.windows(2).map(|w| w[1] - w[0]).skip(10).collect();
    let mean = steps.iter().sum::<f32>() / steps.len() as f32;
    // A jump in speed shows as one step far from the step before it.
    let jolts: Vec<f32> = steps.windows(2).map(|w| (w[1] - w[0]).abs() / mean).collect();
    let worst = jolts.iter().copied().fold(0.0, f32::max);
    assert!(
        worst < 0.5,
        "the preview's speed jumps by {worst} of its mean between frames: {steps:?}"
    );
}

#[test]
fn the_code_that_follows_a_preview_over_lists_never_moves_back() {
    // A part after a list once took the list's first line, which sent the map back up the page.
    let parts: String = (0..30)
        .map(|n| format!("## Part {n}\n\n1. One\n2. Two\n\n- Three\n- Four\n\n  * Nested\n\nAfter the lists.\n\n"))
        .collect();
    let (screen, mut app) = window("link-lists", &[("notes.md", &parts)]);
    opened(&screen, &mut app, "notes.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    let (code, render) = (active(&app, 0).id(), active(&app, 1).id());
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(60.0).into());
    frames(&screen, &mut app, vec![vec![]; 4]);
    let page = screen.ctx.content_rect();
    let lines =
        wheeled(&screen, &mut app, egui::pos2(page.right() - 200.0, 400.0), (render, code), 60);
    let backs: Vec<_> = lines.windows(2).filter(|w| w[1].1 < w[0].1 - 0.01).collect();
    assert!(backs.is_empty(), "the code moved back: {backs:?}");
}

/// The files whose preview draws each part of the text at its source line.
fn long_texts() -> [(&'static str, String); 2] {
    let parts = |head: &str, tail: &str| -> String {
        (0..80).map(|n| format!("{head}Part {n}{tail}\n\nA line of words.\n\n")).collect()
    };
    let body = parts("\\section{", "}");
    let tex = format!("\\documentclass{{article}}\n\\begin{{document}}\n{body}\\end{{document}}\n");
    [("notes.md", parts("## ", "")), ("paper.tex", tex)]
}

/// The line at the top of the tab that the pane at `at` shows.
fn top_line(app: &Root, at: usize) -> f32 {
    line(app, active(app, at).id())
}

/// Opens `name` and scrolls its code to `line`.
fn open_at_line(screen: &Screen, app: &mut Root, name: &str, line: f32) {
    opened(screen, app, name);
    let code = active(app, 0).id();
    app.window.tabs.tab_mut(code).unwrap().views.scroll.target = Some(Spot::Line(line).into());
    frames(screen, app, vec![vec![]; 4]);
}

#[test]
fn a_preview_opens_at_the_codes_top_line_on_its_first_frame() {
    for (name, text) in long_texts() {
        let (screen, mut app) = window(&format!("link-open-{name}"), &[(name, &text)]);
        open_at_line(&screen, &mut app, name, 180.0);
        app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
        frames(&screen, &mut app, vec![vec![]]);
        let (code, render) = (top_line(&app, 0), top_line(&app, 1));
        assert!((code - 180.0).abs() < 0.5, "{name}: the code moved to {code}");
        assert!((render - code).abs() < 0.5, "{name}: the preview is at {render}, not {code}");
    }
}

#[test]
fn the_first_wheel_over_either_view_of_a_new_preview_moves_both_a_little() {
    for (name, text) in long_texts() {
        for over_render in [false, true] {
            let case = format!("link-first-{name}-{over_render}");
            let (screen, mut app) = window(&case, &[(name, &text)]);
            open_at_line(&screen, &mut app, name, 180.0);
            app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
            frames(&screen, &mut app, vec![vec![]; 3]);
            let x = if over_render { screen.ctx.content_rect().right() - 200.0 } else { 500.0 };
            let views = (active(&app, 0).id(), active(&app, 1).id());
            wheeled(&screen, &mut app, egui::pos2(x, 400.0), views, 1);
            for at in [0, 1] {
                let line = top_line(&app, at);
                assert!(line > 180.0 && line < 183.0, "{case}: pane {at} went to line {line}");
            }
        }
    }
}

#[test]
fn a_wheel_that_still_turns_as_a_preview_opens_under_it_leaves_the_code_in_place() {
    let [(name, text), _] = long_texts();
    let (screen, mut app) = window("link-turning", &[(name, &text)]);
    open_at_line(&screen, &mut app, name, 180.0);
    let over = egui::pos2(screen.ctx.content_rect().right() - 200.0, 400.0);
    frames(&screen, &mut app, vec![vec![egui::Event::PointerMoved(over)]]);
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![wheel(-6.0)]]);
    frames(&screen, &mut app, vec![vec![]; 20]);
    let (code, render) = (top_line(&app, 0), top_line(&app, 1));
    assert!((code - 180.0).abs() < 3.0, "the code went to line {code}");
    assert!((render - code).abs() < 0.5, "the preview is at {render}, not {code}");
}

#[test]
fn a_preview_that_follows_to_a_scrolled_tab_shows_its_top_line() {
    let [(name, text), _] = long_texts();
    let (screen, mut app) = window("link-switch", &[(name, &text), ("short.md", "# Short\n")]);
    open_at_line(&screen, &mut app, name, 180.0);
    opened(&screen, &mut app, "short.md");
    app.run_command(&screen.ctx, Command::OpenPreview, On::Shown);
    frames(&screen, &mut app, vec![vec![]; 3]);
    opened(&screen, &mut app, name);
    frames(&screen, &mut app, vec![vec![]]);
    let (code, render) = (top_line(&app, 0), top_line(&app, 1));
    assert!((code - 180.0).abs() < 0.5, "the code moved to {code}");
    assert!((render - code).abs() < 0.5, "the preview is at {render}, not {code}");
}

/// Shows the view of `command` in the tab, and gives the line at its top on its first frame.
fn top_line_after(screen: &Screen, app: &mut Root, command: Command) -> f32 {
    app.run_command(&screen.ctx, command, On::Shown);
    frames(screen, app, vec![vec![]]);
    top_line(app, 0)
}

#[test]
fn the_toggle_shows_the_preview_and_then_the_code_at_the_line_that_was_at_the_top() {
    for (name, text) in long_texts() {
        let (screen, mut app) = window(&format!("toggle-place-{name}"), &[(name, &text)]);
        open_at_line(&screen, &mut app, name, 180.0);
        let preview_line = top_line_after(&screen, &mut app, Command::ShowDocument);
        assert!((preview_line - 180.0).abs() < 0.5, "{name}: the preview is at {preview_line}");
        let tab = active(&app, 0).id();
        app.window.tabs.tab_mut(tab).unwrap().views.scroll.target = Some(Spot::Line(100.0).into());
        frames(&screen, &mut app, vec![vec![]; 3]);
        let code_line = top_line_after(&screen, &mut app, Command::ShowCode);
        assert!((code_line - 100.0).abs() < 0.5, "{name}: the code is at {code_line}");
    }
}

#[test]
fn toggling_to_the_preview_and_back_without_a_scroll_leaves_the_code_where_it_was() {
    for (name, text) in long_texts() {
        let (screen, mut app) = window(&format!("toggle-back-{name}"), &[(name, &text)]);
        // Within a screen of an end, the preview blends toward its own end and shows another line than the code.
        for line in [0.0, 12.0, 30.0, 180.5, 262.0, 400.0] {
            open_at_line(&screen, &mut app, name, line);
            let (code_line, mut entry) = (top_line(&app, 0), None);
            for round in 0..3 {
                let preview_line = top_line_after(&screen, &mut app, Command::ShowDocument);
                let entry_line = *entry.get_or_insert(preview_line);
                assert!(
                    (preview_line - entry_line).abs() < 0.1,
                    "{name} {round}: preview {entry_line} to {preview_line}"
                );
                let next_code_line = top_line_after(&screen, &mut app, Command::ShowCode);
                assert!(
                    (next_code_line - code_line).abs() < 0.1,
                    "{name} {round}: code {code_line} to {next_code_line}"
                );
            }
        }
    }
}
