use base64::Engine as _;

use crate::features::terminal::screen::{Colors, Fit, Point, Screen};

fn screen(cols: usize, rows: usize) -> Screen {
    let mut screen = Screen::new(cols, rows, 100, Colors::default());
    screen.resize(cols, rows, (8, 16));
    screen.limit_images(1 << 20);
    screen
}

fn replies(screen: &mut Screen, bytes: &str) -> String {
    screen.feed(bytes.as_bytes());
    String::from_utf8(screen.take_replies()).unwrap()
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The command that sends an RGBA image of `width` by `height` pixels in red with the keys `keys`.
fn rgba(keys: &str, width: usize, height: usize) -> String {
    let pixels: Vec<u8> = [255, 0, 0, 255].repeat(width * height);
    format!("\x1b_Gf=32,s={width},v={height},{keys};{}\x1b\\", base64(&pixels))
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 255, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn decode(screen: &mut Screen) {
    for (key, encoded) in screen.take_undecoded() {
        screen.deliver(key, encoded.decode(1 << 20));
    }
}

fn text(screen: &Screen) -> Vec<String> {
    let (_, rows) = screen.size();
    let history = screen.history();
    let rows = screen.rows(history, history + rows);
    let line = |row: &ui::terminal::Row| row.cells.iter().map(|c| c.ch).collect::<String>();
    rows.iter().map(|row| line(row).trim_end().to_string()).collect()
}

#[test]
fn a_query_is_answered_before_the_device_attributes_that_follow_it() {
    let mut screen = screen(20, 5);
    let reply = replies(&mut screen, "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c");
    assert_eq!(reply, "\x1b_Gi=31;OK\x1b\\\x1b[?62;4;22c");
    assert!(screen.placed().is_empty());
}

#[test]
fn a_query_for_a_file_is_refused_so_the_app_sends_the_data_itself() {
    let mut screen = screen(20, 5);
    let reply = replies(&mut screen, "\x1b_Gi=32,s=1,v=1,a=q,t=f;L3RtcC94\x1b\\");
    assert!(reply.starts_with("\x1b_Gi=32;EINVAL:"), "{reply:?}");
}

#[test]
fn a_feature_query_reports_placeholders_and_the_cursor_policy() {
    let mut screen = screen(20, 5);
    let reply = replies(&mut screen, "\x1b_Ga=q,i=31,e=T,U=1,C=1\x1b\\");
    assert_eq!(reply, "\x1b_Gi=31,e=T,U=1,C=1;OK\x1b\\");
}

#[test]
fn an_image_shows_at_the_cursor_and_moves_the_cursor_past_it() {
    let mut screen = screen(20, 5);
    screen.feed(b"ab");
    // 20 by 40 pixels take 3 columns and 3 rows of 8 by 16 pixels.
    let reply = replies(&mut screen, &rgba("a=T,i=7", 20, 40));
    assert_eq!(reply, "\x1b_Gi=7;OK\x1b\\");
    let placed = screen.placed();
    assert_eq!(placed[0].top, Point { line: 0, col: 2 });
    assert_eq!((placed[0].cells, placed[0].fit), ((3, 3), Fit::Pixels));
    assert_eq!(screen.cursor(), Some((5, 2)));
}

#[test]
fn the_cursor_stays_when_the_app_asks() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,C=1", 20, 40).as_bytes());
    assert_eq!(screen.placed()[0].cells, (3, 3));
    assert_eq!(screen.cursor(), Some((0, 0)));
}

#[test]
fn a_png_sent_in_chunks_shows_once_its_last_chunk_comes() {
    let mut screen = screen(20, 5);
    let data = base64(&png(16, 16));
    let (first, rest) = data.split_at(8);
    assert_eq!(replies(&mut screen, &format!("\x1b_Ga=T,f=100,i=3,m=1;{first}\x1b\\")), "");
    assert!(screen.placed().is_empty());
    let reply = replies(&mut screen, &format!("\x1b_Gm=0;{rest}\x1b\\"));
    assert_eq!(reply, "\x1b_Gi=3;OK\x1b\\");
    decode(&mut screen);
    let placed = screen.placed();
    assert_eq!((placed[0].picture.width, placed[0].picture.height), (16, 16));
    assert_eq!(&placed[0].picture.rgba[..4], [0, 0, 255, 255]);
}

#[test]
fn compressed_rgb_is_inflated() {
    use std::io::Write as _;
    let mut screen = screen(20, 5);
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zlib.write_all(&[0, 255, 0].repeat(4)).unwrap();
    let data = base64(&zlib.finish().unwrap());
    let reply = replies(&mut screen, &format!("\x1b_Ga=T,f=24,o=z,s=2,v=2,i=4;{data}\x1b\\"));
    assert_eq!(reply, "\x1b_Gi=4;OK\x1b\\");
    assert_eq!(&screen.placed()[0].picture.rgba[..4], [0, 255, 0, 255]);
}

#[test]
fn an_image_number_gets_an_id_that_the_reply_names() {
    let mut screen = screen(20, 5);
    let reply = replies(&mut screen, &rgba("I=13", 1, 1));
    let id = reply.strip_prefix("\x1b_Gi=").and_then(|rest| rest.strip_suffix(",I=13;OK\x1b\\"));
    let id: u32 = id.and_then(|id| id.parse().ok()).unwrap();
    assert_eq!(replies(&mut screen, "\x1b_Ga=p,I=13\x1b\\"), format!("\x1b_Gi={id},I=13;OK\x1b\\"));
    assert_eq!(screen.placed().len(), 1);
}

#[test]
fn placing_an_image_that_is_not_kept_is_an_error_and_quiet_hides_it() {
    let mut screen = screen(20, 5);
    let reply = replies(&mut screen, "\x1b_Ga=p,i=99\x1b\\");
    assert!(reply.starts_with("\x1b_Gi=99;ENOENT:"), "{reply:?}");
    assert_eq!(replies(&mut screen, "\x1b_Ga=p,i=99,q=2\x1b\\"), "");
}

#[test]
fn a_placement_with_the_same_ids_moves_instead_of_adding_one() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("i=5,q=2", 8, 16).as_bytes());
    screen.feed(b"\x1b_Ga=p,i=5,p=1,q=2\x1b\\\x1b[3;1H\x1b_Ga=p,i=5,p=1,q=2\x1b\\");
    let placed = screen.placed();
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].top, Point { line: 2, col: 0 });
}

#[test]
fn deleting_by_id_hides_the_image_and_an_uppercase_delete_frees_it() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,i=8,q=2", 8, 16).as_bytes());
    let key = screen.placed()[0].picture.key;
    screen.feed(b"\x1b_Ga=d,d=i,i=8\x1b\\");
    assert!(screen.placed().is_empty());
    assert!(screen.keeps_picture(key));
    screen.feed(b"\x1b_Ga=p,i=8,q=2\x1b\\\x1b_Ga=d,d=I,i=8\x1b\\");
    assert!(screen.placed().is_empty());
    assert!(!screen.keeps_picture(key));
}

#[test]
fn deleting_the_visible_placements_leaves_the_image_to_show_again() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,i=9,q=2", 8, 16).as_bytes());
    screen.feed(b"\x1b_Ga=d\x1b\\");
    assert!(screen.placed().is_empty());
    screen.feed(b"\x1b_Ga=p,i=9,q=2\x1b\\");
    assert_eq!(screen.placed().len(), 1);
}

#[test]
fn deleting_at_a_cell_takes_only_the_placement_over_that_cell() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("i=1,q=2", 8, 16).as_bytes());
    screen.feed(b"\x1b_Ga=p,i=1,q=2\x1b\\\x1b[3;5H\x1b_Ga=p,i=1,q=2\x1b\\");
    screen.feed(b"\x1b_Ga=d,d=p,x=5,y=3\x1b\\");
    let placed = screen.placed();
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].top, Point { line: 0, col: 0 });
}

#[test]
fn an_image_scrolls_with_its_text_and_goes_when_the_scrollback_drops_it() {
    let mut screen = Screen::new(10, 3, 2, Colors::default());
    screen.resize(10, 3, (8, 16));
    screen.limit_images(1 << 20);
    screen.feed(rgba("a=T,q=2", 8, 16).as_bytes());
    screen.feed(b"\r\nx\r\n");
    assert_eq!(screen.placed()[0].top.line, 0);
    screen.feed(b"y\r\nz\r\n");
    assert_eq!(screen.placed()[0].top.line, 0);
    assert_eq!(screen.history(), 2);
    screen.feed(b"1\r\n2\r\n3\r\n");
    assert!(screen.placed().is_empty());
}

#[test]
fn a_reset_forgets_every_image() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,q=2", 8, 16).as_bytes());
    screen.feed(b"\x1bc");
    assert!(screen.placed().is_empty());
}

#[test]
fn the_alternate_screen_hides_the_images_of_the_main_screen_until_it_closes() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,q=2", 8, 16).as_bytes());
    screen.feed(b"\x1b[?1049h");
    assert!(screen.placed().is_empty());
    screen.feed(b"\x1b[?1049l");
    assert_eq!(screen.placed().len(), 1);
}

#[test]
fn a_new_image_past_the_limit_drops_the_oldest_unshown_image_first() {
    let mut screen = screen(20, 5);
    // Each image takes 400 bytes, and the screen keeps 1000.
    screen.limit_images(1000);
    screen.feed(rgba("i=1,q=2", 10, 10).as_bytes());
    screen.feed(rgba("a=T,i=2,q=2", 10, 10).as_bytes());
    screen.feed(rgba("i=3,q=2", 10, 10).as_bytes());
    assert_eq!(replies(&mut screen, "\x1b_Ga=p,i=1\x1b\\").get(..13), Some("\x1b_Gi=1;ENOENT"));
    assert_eq!(replies(&mut screen, "\x1b_Ga=p,i=2\x1b\\"), "\x1b_Gi=2;OK\x1b\\");
    let reply = replies(&mut screen, "\x1b_Gi=4,s=100,v=100;AAAA\x1b\\");
    assert!(reply.starts_with("\x1b_Gi=4;EFBIG:"), "{reply:?}");
}

#[test]
fn shedding_images_drops_the_oldest_unshown_image_first_and_counts_the_bytes_freed() {
    let mut screen = screen(20, 5);
    // Each image takes 400 bytes.
    screen.feed(rgba("i=1,q=2", 10, 10).as_bytes());
    screen.feed(rgba("a=T,i=2,q=2", 10, 10).as_bytes());
    screen.feed(rgba("i=3,q=2", 10, 10).as_bytes());
    assert_eq!(screen.image_bytes(), 1200);
    assert_eq!(screen.shed_images(1), 400);
    assert_eq!(replies(&mut screen, "\x1b_Ga=p,i=1\x1b\\").get(..13), Some("\x1b_Gi=1;ENOENT"));
    assert_eq!(screen.shed_images(800), 800);
    assert_eq!(screen.image_bytes(), 0);
    assert!(screen.placed().is_empty());
}

#[test]
fn placeholder_cells_take_their_marks_without_taking_cells_of_their_own() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,U=1,i=42,c=2,r=2,q=2", 16, 32).as_bytes());
    assert_eq!(screen.cursor(), Some((0, 0)));
    screen.feed(
        "\x1b[38;5;42m\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}\x1b[39m\r\n".as_bytes(),
    );
    screen.feed("\x1b[38;5;42m\u{10EEEE}\u{30D}\u{305}\u{10EEEE}\u{30D}\u{30D}\x1b[39m".as_bytes());
    assert_eq!(text(&screen)[..2], ["\u{10EEEE}\u{10EEEE}", "\u{10EEEE}\u{10EEEE}"]);
    let tiles: Vec<(Point, (u32, u32))> =
        screen.tiles(0, 5).iter().map(|t| (t.point, t.at)).collect();
    let at = |line, col| Point { line, col };
    assert_eq!(
        tiles,
        [(at(0, 0), (0, 0)), (at(0, 1), (0, 1)), (at(1, 0), (1, 0)), (at(1, 1), (1, 1))]
    );
    assert_eq!(screen.tiles(0, 5)[0].cells, (2, 2));
}

#[test]
fn placeholder_cells_without_marks_take_them_from_the_cell_to_their_left() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,U=1,i=42,c=3,r=2,q=2", 8, 8).as_bytes());
    screen.feed("\x1b[38;5;42m\u{10EEEE}\u{305}\u{10EEEE}\u{10EEEE}\r\n".as_bytes());
    screen.feed("\u{10EEEE}\u{30D}\u{10EEEE}\u{10EEEE}\x1b[39m".as_bytes());
    let at: Vec<(u32, u32)> = screen.tiles(0, 5).iter().map(|tile| tile.at).collect();
    assert_eq!(at, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)]);
}

#[test]
fn a_third_mark_gives_the_high_byte_of_the_id_and_a_24_bit_color_the_rest() {
    let mut screen = screen(20, 5);
    let id = 42 + (2 << 24);
    screen.feed(rgba(&format!("a=T,U=1,i={id},c=1,r=1,q=2"), 8, 8).as_bytes());
    screen.feed("\x1b[38;2;0;0;42m\u{10EEEE}\u{305}\u{305}\u{30E}\x1b[39m".as_bytes());
    assert_eq!(screen.tiles(0, 5).len(), 1);
}

#[test]
fn a_sixel_image_shows_at_the_cursor_and_the_cursor_goes_under_it() {
    let mut screen = screen(20, 5);
    screen.feed(b"ab\x1bPq#1;2;100;0;0!9~-!9~-!9~\x1b\\");
    let placed = screen.placed();
    assert_eq!((placed[0].picture.width, placed[0].picture.height), (9, 18));
    assert_eq!(placed[0].cells, (2, 2));
    assert_eq!(&placed[0].picture.rgba[..4], [255, 0, 0, 255]);
    assert_eq!(screen.cursor(), Some((2, 2)));
}

#[test]
fn a_string_of_another_kind_prints_nothing_and_places_nothing() {
    let mut screen = screen(20, 5);
    screen.feed(b"\x1bP$qm\x1b\\\x1b_Xhello\x1b\\ok");
    assert!(screen.placed().is_empty());
    assert_eq!(text(&screen)[0], "ok");
}

#[test]
fn erasing_a_row_below_the_top_of_an_image_leaves_the_image_whole() {
    let mut screen = screen(20, 5);
    screen.feed(rgba("a=T,q=2", 20, 40).as_bytes());
    screen.feed(b"\x1b[2;1H\x1b[2K\x1b[3;1H\x1b[X");
    assert_eq!(screen.placed()[0].cells, (3, 3));
}

#[test]
fn many_placements_whose_cells_left_the_scrollback_are_forgotten() {
    let mut screen = Screen::new(10, 3, 2, Colors::default());
    screen.resize(10, 3, (8, 16));
    screen.limit_images(1 << 20);
    screen.feed(rgba("i=1,q=2", 8, 16).as_bytes());
    for _ in 0..200 {
        screen.feed(b"\x1b_Ga=p,i=1,q=2\x1b\\\r\n");
    }
    assert!(screen.placed().len() <= 5);
    assert!(screen.state.images.placements.len() < 140);
}

#[test]
fn a_png_moves_the_cursor_at_once_and_shows_once_decoded_off_the_frame() {
    let mut screen = screen(20, 5);
    let data = base64(&png(16, 40));
    screen.feed(format!("\x1b_Ga=T,f=100,q=2;{data}\x1b\\").as_bytes());
    assert_eq!(screen.cursor(), Some((2, 2)));
    assert!(screen.placed().is_empty());
    decode(&mut screen);
    assert_eq!(screen.placed()[0].cells, (2, 3));
}

#[test]
fn a_png_that_does_not_decode_is_forgotten() {
    let mut screen = screen(20, 5);
    let mut data = png(8, 8);
    data.truncate(40);
    screen.feed(format!("\x1b_Ga=T,f=100,i=6,q=2;{}\x1b\\", base64(&data)).as_bytes());
    decode(&mut screen);
    assert!(screen.placed().is_empty());
    let reply = replies(&mut screen, "\x1b_Ga=p,i=6\x1b\\");
    assert!(reply.starts_with("\x1b_Gi=6;ENOENT:"), "{reply:?}");
}

#[test]
fn a_sixel_image_that_gives_its_size_is_decoded_off_the_frame() {
    let mut screen = screen(20, 5);
    screen.feed(b"\x1bPq\"1;1;9;18#1;2;100;0;0!9~-!9~-!9~\x1b\\");
    assert_eq!(screen.cursor(), Some((0, 2)));
    assert!(screen.placed().is_empty());
    decode(&mut screen);
    assert_eq!(&screen.placed()[0].picture.rgba[..4], [255, 0, 0, 255]);
}

#[test]
fn a_sixel_image_fills_its_cells_and_a_write_over_a_cell_takes_that_cell_back() {
    let mut screen = screen(20, 5);
    screen.feed(b"ab\x1bPq#1;2;100;0;0!9~-!9~-!9~\x1b\\");
    let cell = crate::features::terminal::screen::PLACEHOLDER;
    let filled = format!("ab{cell}{cell}");
    assert_eq!(text(&screen)[..2], [filled.clone(), format!("  {cell}{cell}")]);
    screen.feed(b"\x1b[2;3H ");
    assert_eq!(text(&screen)[..2], [filled, format!("   {cell}")]);
    let all = screen.text(Point { line: 0, col: 0 }, Point { line: 1, col: 4 });
    assert_eq!(all, "ab\n    ");
    assert_eq!(screen.placed().len(), 1);
}

#[test]
fn a_placement_of_billions_of_cells_takes_a_bounded_count() {
    for keys in ["r=4294967295", "c=4294967295", "c=4294967295,r=4294967295", "X=4294967295"] {
        let mut screen = screen(20, 5);
        screen.feed(rgba(&format!("a=T,i=7,{keys}"), 2, 2).as_bytes());
        assert!(screen.placed().iter().all(|p| p.cells.0 <= 4096 && p.cells.1 <= 4096), "{keys}");
    }
}
