//! Replays of whole sessions of full-screen apps.
//!
//! The `.bin` streams were recorded from vim, less and top on a pty of 80 columns and 24 rows, with only `TERM`,
//! `PATH`, `HOME`, `TMPDIR` and `LANG` set. The `.esc` streams are written by hand after apps that are not installed.

use super::*;

const VIM: &[u8] = include_bytes!("vim.bin");
const LESS: &[u8] = include_bytes!("less.bin");
const TOP: &[u8] = include_bytes!("top.bin");
const INK: &str = include_str!("ink_like.esc");
const BUBBLE_TEA: &str = include_str!("bubbletea_like.esc");
const TMUX: &str = include_str!("tmux_like.esc");

/// Decodes a stream that is written by hand.
///
/// A line that starts with `#` is a comment, a line break is dropped, and `\e`, `\a`, `\r`, `\n` and `\\` are escapes.
fn decode(text: &str) -> Vec<u8> {
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    let mut bytes = Vec::new();
    for line in lines {
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            let c = match c {
                '\\' => match chars.next() {
                    Some('e') => '\x1b',
                    Some('a') => '\x07',
                    Some('r') => '\r',
                    Some('n') => '\n',
                    Some('\\') => '\\',
                    other => panic!("an unknown escape \\{other:?}"),
                },
                c => c,
            };
            bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }
    bytes
}

/// Cuts `stream` short at the first `marker`.
fn before<'a>(stream: &'a [u8], marker: &[u8]) -> &'a [u8] {
    let at = stream.windows(marker.len()).position(|window| window == marker);
    let at = at.unwrap_or_else(|| panic!("no {:?} in the stream", String::from_utf8_lossy(marker)));
    &stream[..at]
}

fn screen() -> Screen {
    Screen::new(80, 24, 100, Colors::default())
}

/// Feeds `stream` in reads of `chunk` bytes.
fn replay(stream: &[u8], chunk: usize) -> Screen {
    let mut screen = screen();
    for bytes in stream.chunks(chunk) {
        screen.feed(bytes);
    }
    screen
}

/// Feeds `stream` whole, then byte by byte and in reads of 7 bytes, and checks that each gives the same screen.
fn replay_in_chunks(stream: &[u8]) -> Screen {
    let whole = replay(stream, stream.len().max(1));
    for chunk in [1, 7] {
        let chunked = replay(stream, chunk);
        let all = |screen: &Screen| screen.rows(0, screen.history() + screen.size().1);
        assert_eq!(all(&chunked), all(&whole), "reads of {chunk} bytes");
        assert_eq!(chunked.cursor(), whole.cursor(), "reads of {chunk} bytes");
        assert_eq!(chunked.alternate(), whole.alternate(), "reads of {chunk} bytes");
        assert_eq!(chunked.modes(), whole.modes(), "reads of {chunk} bytes");
        assert_eq!(chunked.title(), whole.title(), "reads of {chunk} bytes");
    }
    whole
}

/// Reads the text of each row of the screen without trailing spaces.
fn lines(screen: &Screen) -> Vec<String> {
    let (_, rows) = screen.size();
    let history = screen.history();
    let rows = screen.rows(history, history + rows);
    let text = |row: &ui::terminal::Row| row.cells.iter().map(|c| c.ch).collect::<String>();
    rows.iter().map(|row| text(row).trim_end().to_string()).collect()
}

fn style(screen: &Screen, line: usize, col: usize) -> lex::ansi::Style {
    let history = screen.history();
    screen.rows(history + line, history + line + 1)[0].cells[col].style
}

#[test]
fn vim_draws_numbers_and_a_split_with_two_status_lines() {
    let screen = replay_in_chunks(before(VIM, b"\x1b[24;1H\x1b[K\x1b[24;1H/gamma"));
    let lines = lines(&screen);
    assert!(screen.alternate());
    assert_eq!(
        lines[..5],
        ["  1 alpha", "  2 beta", "  3 gamma", "  4 delta", "  5 new line here"]
    );
    assert_eq!(lines[5], "~");
    assert_eq!(lines[11], "notes.txt [+]");
    assert_eq!(lines[12], "  1 alpha");
    assert_eq!(lines[22], "notes.txt [+]");
    assert_eq!(style(&screen, 0, 2).fg, Some(lex::ansi::indexed(130)));
    assert!(style(&screen, 11, 0).inverse && style(&screen, 11, 0).bold);
    assert_eq!(screen.cursor(), None);
    assert!(screen.cursor_keys() && screen.bracketed_paste());
    assert!(screen.modes().keypad && screen.modes().focus);
}

#[test]
fn vim_reports_a_search_that_wraps_on_its_last_row() {
    let screen = replay_in_chunks(before(VIM, b"\x1b[24;1H\x1b[K\x1b[24;1H:q!"));
    assert_eq!(lines(&screen)[23], "search hit BOTTOM, continuing at TOP");
    assert_eq!(style(&screen, 23, 0).fg, Some(lex::ansi::Color::Ansi(1)));
}

#[test]
fn vim_answers_its_questions_without_printing_its_probes() {
    let mut screen = screen();
    screen.feed(before(VIM, b"\x1b[1;1Halpha"));
    let replies = String::from_utf8(screen.take_replies()).unwrap();
    assert_eq!(replies, "\x1b[2;2R\x1b[3;1R\x1b[>0;0;0c");
    let lines = lines(&screen);
    assert_eq!(lines[23], "\"notes.txt\" 4L, 23B");
    assert!(lines[..23].iter().all(|line| line.is_empty()));
}

#[test]
fn vim_gives_back_the_main_screen_and_its_modes_on_exit() {
    let screen = replay_in_chunks(VIM);
    assert!(!screen.alternate());
    assert!(lines(&screen).iter().all(|line| line.is_empty()));
    assert_eq!(screen.cursor(), Some((0, 0)));
    assert!(!screen.cursor_keys() && !screen.bracketed_paste());
    assert_eq!(screen.modes(), Modes::default());
    assert_eq!(screen.history(), 0);
}

#[test]
fn vim_survives_a_resize_in_the_middle_of_its_output() {
    let middle = before(VIM, b"\x1b[24;1H\x1b[K\x1b[24;1H/gamma").len();
    for chunk in [1, 7, VIM.len()] {
        let mut screen = screen();
        for bytes in VIM[..middle].chunks(chunk) {
            screen.feed(bytes);
        }
        screen.resize(60, 20, (8, 16));
        assert_eq!(screen.size(), (60, 20));
        let lines = lines(&screen);
        assert_eq!(lines[..2], ["  1 alpha", "  2 beta"]);
        assert_eq!(lines[11..13], ["notes.txt [+]", "  1 alpha"]);
        let rest = &VIM[middle..];
        let running = before(rest, b"\x1b[?1049l");
        for bytes in running.chunks(chunk) {
            screen.feed(bytes);
        }
        // The rows that vim still draws for 24 rows land on the last row.
        assert!(screen.alternate());
        assert_eq!(screen.state.grid.cursor_at(), (0, 19));
        for bytes in rest[running.len()..].chunks(chunk) {
            screen.feed(bytes);
        }
        assert!(!screen.alternate());
        let (col, row) = screen.cursor().unwrap();
        assert!(col < 60 && row < 20);
    }
}

#[test]
fn less_pages_down_and_highlights_a_match_at_the_top() {
    let screen = replay_in_chunks(before(LESS, b"\r\x1b[K\x1b[?1l"));
    let lines = lines(&screen);
    assert!(screen.alternate());
    assert_eq!(lines[0], "line 150");
    assert_eq!(lines[22], "line 172");
    assert_eq!(lines[23], ":");
    assert!(style(&screen, 0, 0).inverse);
    assert!(!style(&screen, 1, 0).inverse);
    assert_eq!(screen.cursor(), Some((1, 23)));
}

#[test]
fn less_leaves_the_main_screen_as_it_found_it() {
    let screen = replay_in_chunks(LESS);
    assert!(!screen.alternate());
    assert!(lines(&screen).iter().all(|line| line.is_empty()));
    assert!(!screen.cursor_keys() && !screen.modes().keypad);
}

#[test]
fn top_redraws_its_header_through_inserted_and_deleted_lines() {
    let screen = replay_in_chunks(before(TOP, b"\x1b[24;1H\x1b[?1049l"));
    let lines = lines(&screen);
    assert!(lines[0].starts_with("Processes: ") && lines[0].ends_with("07:41:48"));
    assert!(lines[1].starts_with("Load Avg: ") && lines[1].ends_with("80.43% idle"));
    assert!(lines[2].starts_with("SharedLibs: "));
    assert_eq!(lines[3], "MemRegions: 268 total, 4672K resident, 452M private, 20G shared.");
    assert!(lines[7].starts_with("Disks: "));
    assert_eq!(lines[8], "");
    assert!(lines[9].starts_with("PID    COMMAND      %CPU TIME"));
    assert!(lines[10].starts_with("54223  top          3.9  00:00.29"));
    assert!(lines[11..].iter().all(|line| line.is_empty()));
    assert!(style(&screen, 9, 20).inverse);
    assert!(!style(&screen, 9, 25).inverse);
}

#[test]
fn ink_redraws_its_frames_in_place_and_keeps_what_scrolled_above() {
    let screen = replay_in_chunks(&decode(INK));
    let lines = lines(&screen);
    assert_eq!(lines[0], "$ agent");
    assert_eq!(lines[2], "│ ✻ Welcome to the app!      │");
    assert_eq!(lines[4..10], ["> fix the bug", "", "● Fixed it. See the docs.", "", ">", "$"]);
    assert!(!lines.iter().any(|line| line.contains("Thinking") || line.contains("shortcuts")));
    assert_eq!(style(&screen, 1, 0).fg, Some(lex::ansi::Color::Rgb(215, 119, 87)));
    assert!(style(&screen, 8, 2).inverse);
    assert_eq!(screen.title(), Some("✳ Agent"));
    let links = screen.links(0, 24);
    assert_eq!(
        links,
        [(Point { line: 6, col: 16 }, Point { line: 6, col: 24 }, "https://example.com/docs")]
    );
    assert_eq!(screen.cursor(), Some((1, 9)));
}

#[test]
fn ink_sets_its_modes_of_input_until_it_exits() {
    let stream = decode(INK);
    let running = replay_in_chunks(before(&stream, b"\x1b[<u"));
    assert!(running.bracketed_paste() && running.modes().focus);
    assert_eq!(running.keyboard(), KeyboardModes::DISAMBIGUATE_ESC_CODES);
    assert_eq!(running.cursor(), None);
    let ended = replay_in_chunks(&stream);
    assert!(!ended.bracketed_paste() && !ended.modes().focus);
    assert_eq!(ended.keyboard(), KeyboardModes::NO_MODE);
}

#[test]
fn ink_shows_a_spinner_only_once_its_update_ends() {
    let stream = decode(INK);
    let spinner = "\x1b[38;2;215;119;87m✻".as_bytes();
    let mut screen = replay(before(&stream, spinner), stream.len());
    assert_eq!(lines(&screen)[6], "✶ Thinking…");
    screen.feed(b"\x1b[38;2;215;119;87m\xe2\x9c\xbb\x1b[39m Thinking\xe2\x80\xa6\r\n");
    assert_eq!(lines(&screen)[6], "✶ Thinking…");
    screen.feed(b"\x1b[?2026l");
    assert_eq!(lines(&screen)[6], "✻ Thinking…");
}

#[test]
fn ink_keeps_its_text_across_a_resize_between_frames() {
    let stream = decode(INK);
    let middle = before(&stream, "\x1b[38;2;215;119;87m✻".as_bytes()).len();
    let mut screen = screen();
    screen.feed(&stream[..middle]);
    screen.resize(40, 12, (8, 16));
    screen.feed(&stream[middle..]);
    let lines = lines(&screen);
    assert!(lines.iter().any(|line| line == "● Fixed it. See the docs."));
    assert!(lines.iter().any(|line| line == "> fix the bug"));
    let (col, row) = screen.cursor().unwrap();
    assert!(col < 40 && row < 12);
}

#[test]
fn bubble_tea_draws_a_full_screen_frame_and_asks_for_the_pointer() {
    let screen = replay_in_chunks(before(&decode(BUBBLE_TEA), b"\x1b[?1002l"));
    let lines = lines(&screen);
    assert!(screen.alternate());
    assert_eq!(lines[0], "Pick what to buy at the market.");
    assert_eq!(lines[2..5], ["  [ ] Carrots", "> [x] Celery", "  [ ] Kohlrabi"]);
    assert_eq!(lines[6], "Press q to quit.");
    assert_eq!(style(&screen, 2, 4).fg, None);
    assert_eq!(style(&screen, 3, 4).fg, Some(lex::ansi::indexed(170)));
    assert_eq!(screen.title(), Some("Groceries"));
    assert_eq!(screen.cursor(), None);
    let modes = screen.modes();
    assert_eq!((modes.mouse, modes.encoding), (Mouse::Drags, Encoding::Sgr));
}

#[test]
fn bubble_tea_restores_the_shell_on_quit() {
    let screen = replay_in_chunks(&decode(BUBBLE_TEA));
    assert!(!screen.alternate());
    assert_eq!(lines(&screen)[..3], ["$ shop", "$", ""]);
    assert_eq!(screen.cursor(), Some((1, 1)));
    assert_eq!(screen.modes(), Modes::default());
    assert!(!screen.bracketed_paste());
}

#[test]
fn tmux_scrolls_its_region_under_a_fixed_status_line() {
    let screen = replay_in_chunks(&decode(TMUX));
    let lines = lines(&screen);
    assert_eq!(lines[..4], ["9", "10", "11", "12"]);
    assert_eq!(lines[22], "$");
    assert!(lines[23].starts_with("[0] 0:sh*") && lines[23].ends_with("12:00"));
    assert_eq!(style(&screen, 23, 0).bg, Some(lex::ansi::Color::Ansi(2)));
    assert_eq!(screen.history(), 0);
}

#[test]
fn tmux_inserts_and_deletes_lines_inside_an_origin_relative_region() {
    let screen = replay_in_chunks(&decode(TMUX));
    let lines = lines(&screen);
    let pane = ["first inserted", "second inserted", "13", "14", "15", "", "19"];
    assert_eq!(lines[4..11], pane);
    assert_eq!(screen.cursor(), Some((2, 22)));
}
