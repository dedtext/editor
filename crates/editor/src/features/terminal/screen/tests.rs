use super::*;

fn screen(cols: usize, rows: usize) -> Screen {
    let palette = std::array::from_fn(|i| [i as u8 * 10, i as u8 * 10 + 1, i as u8 * 10 + 2]);
    let colors = Colors {
        foreground: [0xdd; 3],
        background: [0x11, 0x22, 0x33],
        cursor: [0xff; 3],
        palette,
    };
    Screen::new(cols, rows, 100, colors)
}

/// Reads the text of each row of the screen without trailing spaces.
fn lines(screen: &Screen) -> Vec<String> {
    let (_, rows) = screen.size();
    let history = screen.history();
    let rows = screen.rows(history, history + rows);
    let text = |row: &ui::terminal::Row| row.cells.iter().map(|c| c.ch).collect::<String>();
    rows.iter().map(|row| text(row).trim_end().to_string()).collect()
}

fn replies(screen: &mut Screen, bytes: &str) -> String {
    screen.feed(bytes.as_bytes());
    String::from_utf8(screen.take_replies()).unwrap()
}

#[test]
fn prints_text_and_moves_the_cursor() {
    let mut screen = screen(10, 3);
    screen.feed(b"hello\r\nworld\x1b[1;3HX");
    assert_eq!(lines(&screen), ["heXlo", "world", ""]);
    assert_eq!(screen.cursor(), Some((3, 0)));
}

#[test]
fn a_wide_character_takes_two_columns() {
    let mut screen = screen(10, 2);
    screen.feed("a界b".as_bytes());
    let row = &screen.rows(0, 1)[0];
    assert!(row.cells[1].wide);
    assert_eq!(row.cells[2].ch, 'b');
    assert_eq!(screen.cursor(), Some((4, 0)));
}

#[test]
fn a_character_split_across_two_reads_prints_once() {
    let mut screen = screen(10, 2);
    let bytes = "é".as_bytes();
    screen.feed(&bytes[..1]);
    screen.feed(&bytes[1..]);
    assert_eq!(lines(&screen)[0], "é");
}

#[test]
fn answers_the_device_attributes_and_the_cursor_position() {
    let mut screen = screen(10, 3);
    assert_eq!(replies(&mut screen, "\x1b[c"), "\x1b[?62;4;22c");
    assert_eq!(replies(&mut screen, "ab\r\nc\x1b[6n"), "\x1b[2;2R");
    assert_eq!(replies(&mut screen, "\x1b[5n"), "\x1b[0n");
    assert_eq!(replies(&mut screen, "\x1b[18t"), "\x1b[8;3;10t");
}

#[test]
fn reports_the_state_of_a_mode() {
    let mut screen = screen(10, 3);
    assert_eq!(replies(&mut screen, "\x1b[?2026$p"), "\x1b[?2026;2$y");
    assert_eq!(replies(&mut screen, "\x1b[?2004h\x1b[?2004$p"), "\x1b[?2004;1$y");
    assert_eq!(replies(&mut screen, "\x1b[?1006h\x1b[?1006$p"), "\x1b[?1006;1$y");
    assert_eq!(replies(&mut screen, "\x1b[?9999$p"), "\x1b[?9999;0$y");
}

#[test]
fn answers_a_question_for_a_color_from_the_theme() {
    let mut screen = screen(10, 3);
    assert_eq!(replies(&mut screen, "\x1b]11;?\x07"), "\x1b]11;rgb:1111/2222/3333\x07");
    assert_eq!(replies(&mut screen, "\x1b]4;1;?\x1b\\"), "\x1b]4;1;rgb:0a0a/0b0b/0c0c\x1b\\");
    // A request to set a color does not change the answer.
    assert_eq!(
        replies(&mut screen, "\x1b]10;#ff0000\x07\x1b]10;?\x07"),
        "\x1b]10;rgb:dddd/dddd/dddd\x07"
    );
}

#[test]
fn keeps_the_modes_of_the_mouse_and_the_keys() {
    let mut screen = screen(10, 3);
    screen.feed(b"\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?1h\x1b=");
    let modes = screen.modes();
    assert_eq!((modes.mouse, modes.encoding), (Mouse::Drags, Encoding::Sgr));
    assert!(modes.focus && modes.keypad && screen.cursor_keys());
    screen.feed(b"\x1b[?1002l\x1b>");
    assert_eq!(screen.modes().mouse, Mouse::Off);
    assert!(!screen.modes().keypad);
}

#[test]
fn the_alternate_screen_keeps_the_main_screen_apart() {
    let mut screen = screen(10, 3);
    screen.feed(b"shell$ ");
    screen.feed(b"\x1b[?1049h\x1b[2J\x1b[Hfull");
    assert!(screen.alternate());
    assert_eq!(lines(&screen)[0], "full");
    screen.feed(b"\x1b[?1049l");
    assert!(!screen.alternate());
    assert_eq!(lines(&screen)[0], "shell$");
}

#[test]
fn marks_each_prompt_with_its_command_and_status() {
    let mut screen = screen(20, 5);
    screen.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07");
    let command = screen.commands().back().unwrap();
    assert_eq!(command.text.as_deref(), Some("false"));
    assert!(command.running());
    screen.feed(b"\x1b]133;D;1\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    let commands = screen.commands();
    assert_eq!(commands.len(), 2);
    assert_eq!((commands[0].status, commands[0].running()), (Some(1), false));
    let prompt = screen.resolve(&commands[1].prompt).unwrap();
    assert_eq!(prompt, Point { line: 1, col: 0 });
}

#[test]
fn a_mark_split_across_two_reads_still_counts() {
    let mut screen = screen(20, 5);
    screen.feed(b"\x1b]13");
    screen.feed(b"3;A\x1b");
    screen.feed(b"\\$ ");
    assert_eq!(screen.commands().len(), 1);
    assert_eq!(lines(&screen)[0], "$");
}

#[test]
fn keeps_the_folder_that_the_shell_reports() {
    let mut screen = screen(20, 5);
    screen.feed(b"\x1b]7;file://host/Users/me/my%20code\x07");
    assert_eq!(screen.folder(), Some(std::path::Path::new("/Users/me/my code")));
}

#[test]
fn a_link_holds_until_its_text_is_written_over() {
    let mut screen = screen(20, 3);
    screen.feed(b"see \x1b]8;;https://example.com\x07docs\x1b]8;;\x07 now");
    let links = screen.links(0, 3);
    assert_eq!(
        links,
        [(Point { line: 0, col: 4 }, Point { line: 0, col: 8 }, "https://example.com")]
    );
    screen.feed(b"\x1b[1;6Hxx");
    assert!(screen.links(0, 3).is_empty());
}

#[test]
fn a_link_moves_with_its_text_as_the_screen_scrolls() {
    let mut screen = screen(20, 2);
    screen.feed(b"\x1b]8;;file:///a\x07a.rs\x1b]8;;\x07\r\n\r\n\r\n");
    let links = screen.links(0, screen.history() + 2);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0, Point { line: 0, col: 0 });
    assert_eq!(screen.history(), 2);
}

#[test]
fn a_synchronized_update_waits_for_its_end_or_its_limit() {
    let mut screen = screen(10, 2);
    screen.feed(b"\x1b[?2026hheld");
    assert_eq!(lines(&screen)[0], "");
    assert!(screen.release(Duration::from_secs(60)).is_some());
    assert_eq!(screen.release(Duration::ZERO), None);
    assert_eq!(lines(&screen)[0], "held");
    screen.feed(b"\x1b[?2026h\r\nnext\x1b[?2026l");
    assert_eq!(lines(&screen)[1], "next");
}

#[test]
fn a_resize_reflows_the_main_screen() {
    let mut screen = screen(10, 3);
    screen.feed(b"abcdefghij");
    screen.resize(5, 3, (8, 16));
    let text = |row: &ui::terminal::Row| row.cells.iter().map(|c| c.ch).collect::<String>();
    let rows = screen.rows(0, screen.history() + 3);
    let rows: Vec<String> = rows.iter().map(text).collect();
    assert_eq!(rows[..2], ["abcde", "fghij"]);
    assert_eq!(replies(&mut screen, "\x1b[14t"), "\x1b[4;48;40t");
}

#[test]
fn keeps_a_stack_of_keyboard_modes_for_each_screen() {
    let mut screen = screen(10, 2);
    assert_eq!(replies(&mut screen, "\x1b[>1u\x1b[?u"), "\x1b[?1u");
    screen.feed(b"\x1b[?1049h");
    assert_eq!(replies(&mut screen, "\x1b[?u"), "\x1b[?0u");
    screen.feed(b"\x1b[?1049l\x1b[<1u");
    assert_eq!(screen.keyboard(), KeyboardModes::NO_MODE);
}

#[test]
fn keeps_the_title_and_its_stack() {
    let mut screen = screen(10, 2);
    screen.feed(b"\x1b]2;vim\x07\x1b[22t\x1b]0;less\x07");
    assert_eq!(screen.title(), Some("less"));
    screen.feed(b"\x1b[23t");
    assert_eq!(screen.title(), Some("vim"));
}

#[test]
fn copies_what_the_app_sends_with_osc_52_and_never_reads_the_clipboard() {
    let mut screen = screen(10, 2);
    assert_eq!(replies(&mut screen, "\x1b]52;c;aGVsbG8=\x07\x1b]52;c;?\x07"), "");
    assert_eq!(screen.take_copy().as_deref(), Some("hello"));
}

#[test]
fn rings_the_bell_once() {
    let mut screen = screen(10, 2);
    screen.feed(b"\x07");
    assert!(screen.take_bell());
    assert!(!screen.take_bell());
}

#[test]
fn reads_colors_and_weights_into_styles() {
    let mut screen = screen(10, 2);
    screen.feed(b"\x1b[1;31mA\x1b[0;38;5;200mB\x1b[48;2;1;2;3mC");
    let row = &screen.rows(0, 1)[0];
    assert_eq!(row.cells[0].style.fg, Some(lex::ansi::Color::Ansi(1)));
    assert!(row.cells[0].style.bold);
    assert_eq!(row.cells[1].style.fg, Some(lex::ansi::indexed(200)));
    assert_eq!(row.cells[2].style.bg, Some(lex::ansi::Color::Rgb(1, 2, 3)));
}

#[test]
fn draws_lines_with_the_special_graphics_set() {
    let mut screen = screen(10, 2);
    screen.feed(b"\x1b(0lqk\x1b(Bx");
    assert_eq!(lines(&screen)[0], "┌─┐x");
}

#[test]
fn a_notification_of_osc_9_or_777_rings_the_bell_and_progress_does_not() {
    let mut screen = screen(20, 4);
    screen.feed(b"\x1b]9;4;1;50\x07");
    assert!(!screen.take_bell());
    screen.feed(b"\x1b]9;Agent needs your input\x07");
    assert!(screen.take_bell());
    screen.feed(b"\x1b]777;notify;Build;Done\x1b\\");
    assert!(screen.take_bell());
}

#[test]
fn a_notification_of_osc_99_rings_the_bell_and_a_query_does_not() {
    let mut screen = screen(20, 4);
    screen.feed(b"\x1b]99;i=1:p=?;\x1b\\");
    assert!(!screen.take_bell());
    screen.feed(b"\x1b]99;i=1:d=0:p=title;Build\x1b\\\x1b]99;i=1:p=body;Done\x1b\\");
    assert!(screen.take_bell());
}

#[test]
fn the_command_line_survives_an_editor_that_erases_from_the_cursor_as_it_draws() {
    let mut screen = screen(40, 4);
    screen.feed(
        b"\x1b]133;A\x07% \x1b]133;B\x07\x1b[Kseq 1 3\x1b[K\r\n\x1b]133;C\x071\r\n\x1b]133;D;0\x07",
    );
    let text = screen.commands().back().and_then(|command| command.text.clone());
    assert_eq!(text.as_deref(), Some("seq 1 3"));
}

#[test]
fn the_output_of_a_command_ends_at_the_next_prompt_where_the_shell_erased_its_end() {
    let mut screen = screen(40, 6);
    screen
        .feed(b"\x1b]133;A\x07% \x1b]133;B\x07seq 1 2\r\n\x1b]133;C\x071\r\n2\r\n\x1b]133;D;0\x07");
    screen.feed(b"\x1b[7m%\x1b[0m   \r\x1b[K\x1b]133;A\x07% \x1b]133;B\x07");
    let output =
        screen.commands().front().and_then(|command| screen.resolve(command.output.as_ref()?));
    let lines = output.zip(screen.output_end(0)).map(|(from, to)| (from.line, to.line));
    assert_eq!(lines, Some((1, 3)));
}

#[test]
fn the_output_of_a_command_keeps_its_end_when_a_resize_draws_the_next_prompt_again() {
    let mut screen = screen(40, 6);
    screen
        .feed(b"\x1b]133;A\x07% \x1b]133;B\x07seq 1 2\r\n\x1b]133;C\x071\r\n2\r\n\x1b]133;D;0\x07");
    screen.feed(b"\x1b]133;A\x07% \x1b]133;B\x07");
    assert_eq!(screen.output_lines(0), Some(1..3));
    screen.feed(b"\r\x1b[K\x1b]133;A\x07% \x1b]133;B\x07");
    assert_eq!(screen.output_lines(0), Some(1..3));
}

#[test]
fn answers_whether_the_colors_are_dark_or_light_and_reports_a_change_after_mode_2031() {
    let mut screen = screen(20, 4);
    assert_eq!(replies(&mut screen, "\x1b[?996n"), "\x1b[?997;1n");
    assert_eq!(replies(&mut screen, "\x1b[?2031$p"), "\x1b[?2031;2$y");
    let light = Colors { background: [0xf8; 3], ..Colors::default() };
    screen.set_colors(light);
    assert!(screen.take_replies().is_empty());
    screen.feed(b"\x1b[?2031h");
    screen.set_colors(light);
    assert!(screen.take_replies().is_empty());
    screen.set_colors(Colors::default());
    assert_eq!(String::from_utf8(screen.take_replies()).unwrap(), "\x1b[?997;1n");
}

#[test]
fn a_question_for_the_colors_split_across_two_reads_is_answered_once() {
    let mut screen = screen(20, 4);
    screen.feed(b"ab\x1b[?99");
    assert_eq!(replies(&mut screen, "6n\x1b[996n\x1b[?996h"), "\x1b[?997;1n");
    assert_eq!(lines(&screen)[0], "ab");
}
