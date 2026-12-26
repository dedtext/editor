use std::time::{Duration, Instant};

use egui::Modifiers;
use ui::testing::{Screen, press};

use super::*;
use crate::document::{Doc, Text, TextView};
use crate::filetype::Kind;
use crate::system::work;
use crate::testing::{
    bare, draw_until, file, folder, frames, keyed, notice, opened, opened_in, soon, until, window,
    window_sizes,
};
use crate::views::image::vector::{Page, QUICK_WAITS, SvgImage};
use crate::views::image::{Zoom, draw_svg};
use crate::window::On;
use crate::window::Root;

/// The time that a load shows nothing.
fn refresh() -> Duration {
    crate::system::Limits::default().refresh
}

/// Encodes a PNG of `width` by `height` red pixels.
fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}

/// Encodes a GIF of `width` by `height` pixels that plays a frame for each of `delays`, in milliseconds.
fn gif(width: u32, height: u32, delays: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
    encoder.set_repeat(image::codecs::gif::Repeat::Infinite).unwrap();
    let frames = delays.iter().enumerate().map(|(index, &delay)| {
        let shade = (index * 60) as u8;
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([shade, 0, 0, 255]));
        let delay = image::Delay::from_numer_denom_ms(delay, 1);
        image::Frame::from_parts(image, 0, 0, delay)
    });
    encoder.encode_frames(frames).unwrap();
    drop(encoder);
    bytes
}

/// Encodes an animated PNG of `width` by `height` pixels that plays `frame_count` frames a tenth of a second each.
fn apng(width: u32, height: u32, frame_count: u32) -> Vec<u8> {
    let chunk = |bytes: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        bytes.extend((data.len() as u32).to_be_bytes());
        bytes.extend(kind);
        bytes.extend(data);
        bytes.extend(crc.sum().to_be_bytes());
    };
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let header = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    chunk(&mut bytes, b"IHDR", &header);
    chunk(&mut bytes, b"acTL", &[frame_count.to_be_bytes(), 0u32.to_be_bytes()].concat());
    let mut sequence = 0u32;
    for index in 0..frame_count {
        let shade = (index * 60) as u8;
        let row = [&[0u8][..], &[shade, 0, 0, 255].repeat(width as usize)].concat();
        let mut deflated = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut deflated, &row.repeat(height as usize)).unwrap();
        let deflated = deflated.finish().unwrap();
        let control = [
            &sequence.to_be_bytes()[..],
            &width.to_be_bytes(),
            &height.to_be_bytes(),
            &[0; 8],
            &[0, 1, 0, 10, 0, 0],
        ]
        .concat();
        chunk(&mut bytes, b"fcTL", &control);
        sequence += 1;
        if index == 0 {
            chunk(&mut bytes, b"IDAT", &deflated);
        } else {
            chunk(&mut bytes, b"fdAT", &[&sequence.to_be_bytes()[..], &deflated].concat());
            sequence += 1;
        }
    }
    chunk(&mut bytes, b"IEND", &[]);
    bytes
}

/// Makes a blue image of 40 by 30 pixels.
fn blue() -> image::RgbaImage {
    image::RgbaImage::from_pixel(40, 30, image::Rgba([0, 0, 255, 255]))
}

/// A window on a fresh folder of `files` with `image` saved as `a.png` and open.
fn showing(name: &str, files: &[(&str, &str)], image: &image::RgbaImage) -> (Screen, Root) {
    let (screen, mut app) = window(name, files);
    image.save(app.root().join("a.png")).unwrap();
    opened(&screen, &mut app, "a.png");
    let size = format!("{} × {}", image.width(), image.height());
    draw_until(&screen, &mut app, |shot| shot.has(&size));
    (screen, app)
}

/// Presses ⌘S and paints until the save of `file` ends, when Save no longer runs and Rotate Left runs again.
fn save_and_wait(screen: &Screen, app: &mut Root) {
    keyed(screen, app, &[egui::Key::S], Modifiers::COMMAND);
    until(screen, app, |app| {
        !app.runs(crate::window::Command::Save, On::Shown)
            && app.runs(crate::window::Command::RotateLeft, On::Shown)
    });
}

/// Returns how long each frame of `image` shows.
fn delays(image: &Image) -> Vec<Duration> {
    image.frames.iter().map(|frame| frame.delay).collect()
}

/// Measures in pixels what `image` uploads.
fn pixels(image: &Image) -> [usize; 2] {
    image.pixels().unwrap_or([0, 0])
}

#[test]
fn a_png_is_decoded_at_its_size_with_its_format_and_its_size_and_bytes_in_its_facts() {
    let bytes = png(3, 2);
    let image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert_eq!((pixels(&image), image.size), ([3, 2], Vec2::new(3.0, 2.0)));
    assert_eq!(
        (image.format.as_str(), image.facts),
        ("PNG", vec!["3 × 2".into(), format!("{} bytes", bytes.len())])
    );
}

#[test]
fn an_image_longer_than_egui_uploads_is_scaled_down_and_keeps_its_size_in_points() {
    let image = decode(&png(400, 100), 200, MAX_ANIMATION_PIXELS).unwrap();
    assert_eq!((pixels(&image), image.size), ([200, 50], Vec2::new(400.0, 100.0)));
    assert_eq!(image.facts[0], "400 × 100");
}

#[test]
fn bytes_of_no_format_that_is_decoded_say_so() {
    let why = decode(b"not an image", 4096, MAX_ANIMATION_PIXELS).err().unwrap();
    assert_eq!(why, "its format is not one that the editor decodes");
}

#[test]
fn a_truncated_png_says_why_it_could_not_be_decoded() {
    let bytes = png(30, 20);
    assert!(decode(&bytes[..bytes.len() / 2], 4096, MAX_ANIMATION_PIXELS).is_err());
}

#[test]
fn an_svg_is_drawn_at_its_size_times_the_pixels_of_a_point() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#;
    let image = Svg::parse(text, None).unwrap().draw(2.0, 4096).unwrap();
    assert_eq!((pixels(&image), image.size), ([40, 20], Vec2::new(20.0, 10.0)));
    assert_eq!((image.format.as_str(), image.facts), ("SVG", vec!["20 × 10".into()]));
}

#[test]
fn an_svgs_size_parts_its_thousands() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1920" height="1080"/>"#;
    let image = Svg::parse(text, None).unwrap().draw(1.0, 4096).unwrap();
    assert_eq!(image.facts, ["1,920 × 1,080"]);
}

#[test]
fn an_svgs_text_is_set_in_a_system_font() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><text x="4" y="30" font-family="sans-serif" font-size="30">Hi</text></svg>"#;
    let image = Svg::parse(text, None).unwrap().draw(1.0, 4096).unwrap();
    let Texels::Decoded(image) = &image.frames[0].texels else { panic!("it was uploaded") };
    assert!(image.pixels().iter().any(|pixel| pixel.a() > 0));
}

#[test]
fn an_svg_longer_than_egui_uploads_is_drawn_smaller() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="500"/>"#;
    let image = Svg::parse(text, None).unwrap().draw(2.0, 400).unwrap();
    assert_eq!(pixels(&image), [400, 200]);
}

#[test]
fn text_that_is_not_an_svg_says_why_it_could_not_be_drawn() {
    assert!(Svg::parse("<html></html>", None).is_err());
}

/// Each image that drawing `text` at a scale of 4 sends.
///
/// An image is given by its pixels or the reason that drawing failed, and by whether the drawing is quick.
fn drawings(text: &str, quick: bool, sent: usize) -> Vec<(Result<[usize; 2], String>, bool)> {
    let mut drawings = Vec::new();
    draw_svg(Svg::parse(text, None), 4.0, 4096, quick, |drawn, quick| {
        drawings.push((drawn.map(|image| pixels(&image)), quick));
        drawings.len() < sent
    });
    drawings
}

#[test]
fn a_quick_svg_image_comes_first_at_a_quarter_of_the_scale() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    assert_eq!(drawings(text, true, 2), [(Ok([20, 10]), true), (Ok([80, 40]), false)]);
    assert_eq!(drawings(text, false, 2), [(Ok([80, 40]), false)]);
}

#[test]
fn a_refused_quick_svg_image_ends_the_drawing() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    assert_eq!(drawings(text, true, 1), [(Ok([20, 10]), true)]);
}

#[test]
fn an_svg_that_does_not_parse_sends_only_why() {
    let drawings = drawings("<html></html>", true, 2);
    assert!(matches!(drawings.as_slice(), [(Err(_), false)]), "{drawings:?}");
}

#[test]
fn an_animated_gif_keeps_every_frame_with_its_delay_and_counts_them_in_its_facts() {
    let bytes = gif(4, 3, &[50, 200, 70]);
    let image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    let millis = [50, 200, 70].map(Duration::from_millis).to_vec();
    assert_eq!(delays(&image), millis);
    assert_eq!(image.facts, ["4 × 3".into(), "3 frames".into(), format!("{} bytes", bytes.len())]);
}

#[test]
fn a_frame_with_almost_no_delay_plays_for_a_tenth_of_a_second_as_browsers_play_it() {
    let image = decode(&gif(2, 2, &[0, 10, 20]), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let millis = [100, 100, 20].map(Duration::from_millis).to_vec();
    assert_eq!(delays(&image), millis);
}

#[test]
fn a_gif_of_one_frame_is_still_and_does_not_count_its_frames() {
    let bytes = gif(2, 2, &[50]);
    let image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert_eq!(delays(&image).len(), 1);
    assert_eq!(image.facts, ["2 × 2".into(), format!("{} bytes", bytes.len())]);
}

#[test]
fn an_animation_of_more_pixels_than_are_decoded_together_shows_its_first_frame_still() {
    let bytes = gif(10, 10, &[50, 50, 50]);
    let image = decode(&bytes, 4096, 250).unwrap();
    assert_eq!((delays(&image), pixels(&image)), (vec![Duration::ZERO], [10, 10]));
    assert_eq!(image.facts, ["10 × 10".into(), format!("{} bytes", bytes.len())]);
}

#[test]
fn a_loop_shows_the_frame_that_its_time_falls_in_and_how_long_that_frame_has_left() {
    let delays = [100, 300, 100].map(Duration::from_millis);
    let at = |seconds: f64| {
        let (index, left) = playing(delays.iter().copied(), seconds);
        (index, left.map(|left| left.as_millis()))
    };
    assert_eq!(at(0.0), (0, Some(100)));
    assert_eq!(at(0.15), (1, Some(250)));
    assert_eq!(at(0.45), (2, Some(50)));
    assert_eq!(at(0.55), (0, Some(50)));
    assert_eq!(at(10.25), (1, Some(150)));
}

#[test]
fn an_image_of_one_frame_never_asks_to_be_drawn_again() {
    assert_eq!(playing([Duration::ZERO].into_iter(), 3.0), (0, None));
    assert_eq!(playing([Duration::from_millis(50)].into_iter(), 3.0), (0, None));
}

#[test]
#[cfg(target_os = "macos")]
fn a_heic_photo_is_decoded_upright_with_its_size_and_bytes_in_its_facts() {
    let bytes = include_bytes!("sample.heic");
    let image = heic(bytes, 4096).unwrap();
    assert_eq!((pixels(&image), image.size), ([4, 6], Vec2::new(4.0, 6.0)));
    assert_eq!(
        (image.format.as_str(), image.facts),
        ("HEIC", vec!["4 × 6".into(), format!("{} bytes", bytes.len())])
    );
    let Texels::Decoded(image) = &image.frames[0].texels else { panic!("uploaded") };
    let (top, bottom) = (image.pixels()[0], image.pixels()[image.pixels().len() - 1]);
    assert!(top.r() > 200 && top.b() < 60, "{top:?}");
    assert!(bottom.b() > 200 && bottom.r() < 60, "{bottom:?}");
}

#[test]
#[cfg(target_os = "macos")]
fn a_heic_photo_longer_than_egui_uploads_is_scaled_down_and_keeps_its_size_in_points() {
    let image = heic(include_bytes!("sample.heic"), 3).unwrap();
    assert_eq!((pixels(&image), image.size), ([2, 3], Vec2::new(4.0, 6.0)));
}

#[test]
#[cfg(target_os = "macos")]
fn a_file_that_is_not_a_heic_photo_says_that_imageio_cannot_read_it() {
    assert!(heic(b"not a photo", 4096).is_err());
}

#[test]
fn a_zoom_steps_from_the_scale_shown_to_the_next_of_its_scales() {
    let mut zoom = Zoom { scale: ui::Scale::Auto, shown_scale: 0.4 };
    zoom.step(true);
    assert_eq!(zoom.scale, ui::Scale::Factor(0.5));
    zoom = Zoom { scale: ui::Scale::Auto, shown_scale: 0.4 };
    zoom.step(false);
    assert_eq!(zoom.scale, ui::Scale::Factor(0.33));
    zoom = Zoom { scale: ui::Scale::Factor(1.0), shown_scale: 1.0 };
    zoom.step(true);
    assert_eq!(zoom.scale, ui::Scale::Factor(1.5));
}

#[test]
fn a_zoom_stops_at_its_smallest_and_largest_scales() {
    let mut zoom = Zoom { scale: ui::Scale::Factor(16.0), shown_scale: 16.0 };
    assert!(!zoom.steps(true) && zoom.steps(false));
    zoom.step(true);
    assert_eq!(zoom.scale, ui::Scale::Factor(16.0));
    zoom = Zoom { scale: ui::Scale::Factor(0.0625), shown_scale: 0.0625 };
    assert!(zoom.steps(true) && !zoom.steps(false));
}

#[test]
fn an_svg_is_drawn_at_the_next_of_the_scales_of_zoom_and_never_below_its_size() {
    let zoom = |scale, shown_scale| Zoom { scale, shown_scale }.drawing_factor();
    assert_eq!(zoom(ui::Scale::Auto, 0.5), 1.0);
    assert_eq!(zoom(ui::Scale::Fit, 0.5), 1.0);
    assert_eq!(zoom(ui::Scale::Fit, 2.4), 3.0);
    assert_eq!(zoom(ui::Scale::Factor(4.0), 4.0), 4.0);
}

/// Encodes a 3 by 2 image of `format`, red at its top left and blue elsewhere.
fn corner(format: ImageFormat) -> Vec<u8> {
    let mut image = image::RgbImage::from_pixel(3, 2, image::Rgb([0, 0, 255]));
    image.put_pixel(0, 0, image::Rgb([255, 0, 0]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

/// Describes an edit that crops to `crop` and then turns to `orientation`.
fn changes(crop: Option<Rect>, orientation: ui::Orientation) -> ImageEdit {
    ImageEdit { crop, orientation, pastes: Vec::new(), marks: Vec::new() }
}

/// The image as stored.
const STORED: ui::Orientation = ui::Orientation { mirrored: false, turns: 0 };

#[test]
fn a_png_turned_left_keeps_every_pixel_with_its_top_left_at_its_bottom_left() {
    let left = STORED.turned(false);
    let turned =
        oriented_pixels(&corner(ImageFormat::Png), ImageFormat::Png, &changes(None, left)).unwrap();
    let image = image::load_from_memory_with_format(&turned, ImageFormat::Png).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (2, 3));
    assert_eq!(image.get_pixel(0, 2), &image::Rgb([255, 0, 0]));
    assert_eq!(image.pixels().filter(|p| p.0 == [0, 0, 255]).count(), 5);
}

#[test]
fn a_png_turned_and_saved_shows_turned_and_has_no_turns_left_to_save() {
    let mut selection = Marquee::default();
    let path = file("a.png", &corner(ImageFormat::Png));
    let mut image = Image::read(&path, 4096).unwrap();
    assert!(image.orients() && !image.dirty());
    selection.turn(&mut image, false);
    assert!(image.dirty());
    assert_eq!(image.size(), Vec2::new(2.0, 3.0));
    write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
    let saved = Image::read(&path, 4096).unwrap();
    assert_eq!((saved.size(), saved.dirty()), (Vec2::new(2.0, 3.0), false));
    assert!(!path.with_file_name(".a.png.saving").exists());
}

#[test]
fn an_animated_png_plays_and_does_not_turn_since_a_save_would_keep_only_its_first_frame() {
    let animated = decode(&apng(4, 3, 2), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let still = decode(&png(4, 3), 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert_eq!(animated.frames.len(), 2);
    assert!(!animated.orients() && still.orients());
}

#[test]
fn a_webp_or_an_animated_gif_does_not_turn() {
    let webp = decode(&corner(ImageFormat::WebP), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let animated = decode(&gif(4, 3, &[50, 50]), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let still = decode(&gif(4, 3, &[50]), 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert!(!webp.orients() && !animated.orients() && still.orients());
}

#[test]
fn a_jpeg_turned_right_and_saved_shows_turned_with_the_pixels_that_it_had() {
    let mut selection = Marquee::default();
    let path = file("a.jpg", &corner(ImageFormat::Jpeg));
    let mut image = Image::read(&path, 4096).unwrap();
    selection.turn(&mut image, true);
    write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
    let saved = Image::read(&path, 4096).unwrap();
    assert_eq!(saved.size(), Vec2::new(2.0, 3.0));
    let scan = |bytes: &[u8]| {
        let at = bytes.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        bytes[at..].to_vec()
    };
    assert_eq!(scan(&std::fs::read(&path).unwrap()), scan(&corner(ImageFormat::Jpeg)));
}

#[test]
fn a_turned_image_states_its_size_turned_until_it_turns_back() {
    let mut selection = Marquee::default();
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.turn(&mut image, true);
    assert_eq!((image.orientation.turns, image.facts()[0].as_str()), (3, "2 × 3"));
    selection.turn(&mut image, false);
    assert_eq!((image.dirty(), image.facts()[0].as_str()), (false, "3 × 2"));
}

#[test]
#[cfg(target_os = "macos")]
fn a_heic_photo_stored_on_its_side_and_turned_left_lies_on_its_side() {
    let turned = imageio::oriented(include_bytes!("sample.heic"), STORED.turned(false)).unwrap();
    let image = heic(&turned, 4096).unwrap();
    assert_eq!(image.size(), Vec2::new(6.0, 4.0));
}

#[test]
#[cfg(target_os = "macos")]
fn a_heic_photo_flipped_upside_down_keeps_its_size_and_two_flips_give_back_its_pixels() {
    let photo = include_bytes!("sample.heic");
    // The sample is red over blue, so only a flip top to bottom changes its pixels.
    let flipped = imageio::oriented(photo, STORED.flipped(true)).unwrap();
    let back = imageio::oriented(&flipped, STORED.flipped(true)).unwrap();
    let [photo, flipped, back] = [&photo[..], &flipped, &back].map(|b| heic(b, 4096).unwrap());
    assert_eq!((flipped.size(), back.size()), (photo.size(), photo.size()));
    let texels = |image: &Image| match &image.frames[0].texels {
        Texels::Decoded(image) => image.pixels().to_vec(),
        Texels::Uploaded(_) => Vec::new(),
    };
    assert_eq!(texels(&back), texels(&photo));
    assert_ne!(texels(&flipped), texels(&photo));
}

#[test]
fn a_png_flipped_either_way_and_saved_has_its_red_corner_across_that_way() {
    let mut selection = Marquee::default();
    for (vertical, red) in [(false, (2, 0)), (true, (0, 1))] {
        let path = file("a.png", &corner(ImageFormat::Png));
        let mut image = Image::read(&path, 4096).unwrap();
        selection.flip(&mut image, vertical);
        assert!(image.dirty() && image.size() == Vec2::new(3.0, 2.0));
        write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
        let saved = image::open(&path).unwrap().to_rgb8();
        assert_eq!(saved.get_pixel(red.0, red.1), &image::Rgb([255, 0, 0]));
        assert_eq!(saved.pixels().filter(|p| p.0 == [0, 0, 255]).count(), 5);
    }
}

#[test]
fn a_jpeg_flipped_after_a_turn_saves_the_same_pixels_under_a_mirrored_orientation() {
    let mut selection = Marquee::default();
    let path = file("a.jpg", &corner(ImageFormat::Jpeg));
    let mut image = Image::read(&path, 4096).unwrap();
    selection.turn(&mut image, true);
    selection.flip(&mut image, false);
    write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().unwrap();
    let orientation = reader.into_decoder().unwrap().orientation().unwrap();
    // A quarter turn to the right and then a mirror left to right is a mirror across the diagonal.
    assert_eq!(orientation, Orientation::Rotate90FlipH);
    assert_eq!(Image::read(&path, 4096).unwrap().size(), Vec2::new(2.0, 3.0));
}

#[test]
fn a_flipped_image_is_dirty_until_it_is_flipped_back() {
    let mut selection = Marquee::default();
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.flip(&mut image, true);
    assert!(image.dirty());
    selection.flip(&mut image, true);
    assert!(!image.dirty());
}

#[test]
fn an_image_is_clean_until_it_is_turned() {
    let mut selection = Marquee::default();
    let path = file("a.png", &png(4, 3));
    let mut image = Image::read(&path, 4096).unwrap();
    assert!(!image.dirty() && !image.saving());
    selection.turn(&mut image, false);
    assert!(image.dirty());
}

/// Builds a rectangle of pixels from `(x, y)` that is `width` by `height`.
fn pixels_at(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::from_min_size(egui::pos2(x, y), Vec2::new(width, height))
}

#[test]
fn a_copy_of_a_flipped_png_takes_the_selected_pixels_as_they_show() {
    let bytes = corner(ImageFormat::Png);
    let flipped = STORED.flipped(false);
    let source = Source::Raster(ImageFormat::Png);
    let part = copied(&bytes, source, &changes(None, flipped), Some(pixels_at(2.0, 0.0, 1.0, 1.0)))
        .unwrap();
    assert_eq!((part.dimensions(), part.get_pixel(0, 0).0), ((1, 1), [255, 0, 0, 255]));
    let whole = copied(&bytes, source, &changes(None, STORED.turned(false)), None).unwrap();
    assert_eq!(whole.dimensions(), (2, 3));
}

#[test]
fn a_copy_of_a_selection_past_the_edge_takes_only_the_pixels_inside() {
    let bytes = corner(ImageFormat::Png);
    let source = Source::Raster(ImageFormat::Png);
    let part = copied(&bytes, source, &changes(None, STORED), Some(pixels_at(1.0, 1.0, 9.0, 9.0)))
        .unwrap();
    assert_eq!(part.dimensions(), (2, 1));
    let outside =
        copied(&bytes, source, &changes(None, STORED), Some(pixels_at(5.0, 5.0, 2.0, 2.0)));
    assert!(outside.is_err());
}

#[test]
fn a_copy_of_a_jpeg_takes_its_pixels_upright_at_their_full_size() {
    let mut selection = Marquee::default();
    let path = file("a.jpg", &corner(ImageFormat::Jpeg));
    let mut image = Image::read(&path, 4096).unwrap();
    selection.turn(&mut image, true);
    write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
    // Read at 2 pixels a side, it shows scaled down, and a copy still takes every pixel.
    let image = Image::read(&path, 2).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let whole =
        copied(&bytes, image.source.unwrap(), &changes(None, image.orientation), None).unwrap();
    assert_eq!(whole.dimensions(), (2, 3));
}

#[test]
#[cfg(target_os = "macos")]
fn a_copy_of_a_heic_photo_takes_every_pixel_of_it_upright() {
    let photo = include_bytes!("sample.heic");
    let image = heic(photo, 4096).unwrap();
    let whole = copied(photo, Source::Heic, &changes(None, STORED), None).unwrap();
    assert_eq!(Vec2::new(whole.width() as f32, whole.height() as f32), image.size());
}

#[test]
fn a_selection_states_its_size_and_a_turn_drops_it() {
    let mut selection = Marquee::default();
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.rect = Some(pixels_at(0.0, 0.0, 2.0, 1.0));
    let selected = ImageSelection { image: &mut image, selection: &mut selection };
    assert_eq!(selected.summary().as_deref(), Some("2 × 1 selected"));
    assert_eq!(image.facts()[0], "3 × 2");
    selection.turn(&mut image, false);
    assert_eq!((selection.rect, image.facts()[0].as_str()), (None, "2 × 3"));
}

#[test]
fn an_animation_or_an_svg_selects_nothing() {
    let animated = decode(&gif(4, 3, &[50, 50]), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let drawn = Svg::parse(svg, None).unwrap().draw(1.0, 4096).unwrap();
    assert!(!animated.selects() && !drawn.selects());
}

#[test]
fn a_flipped_png_cropped_to_its_selection_saves_only_the_selected_pixels_as_they_show() {
    let mut selection = Marquee::default();
    let path = file("a.png", &corner(ImageFormat::Png));
    let mut image = Image::read(&path, 4096).unwrap();
    selection.flip(&mut image, false);
    // Flipped, the red pixel shows at the top right, and the selection takes it and the pixel left of it.
    selection.rect = Some(pixels_at(1.0, 0.0, 2.0, 1.0));
    assert!(image.crops(selection.rect));
    selection.crop(&mut image);
    assert_eq!((image.size(), selection.rect, image.dirty()), (Vec2::new(2.0, 1.0), None, true));
    assert_eq!(image.crop, Some(pixels_at(0.0, 0.0, 2.0, 1.0)));
    write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
    let saved = image::open(&path).unwrap().to_rgb8();
    assert_eq!(saved.dimensions(), (2, 1));
    assert_eq!((saved.get_pixel(0, 0).0, saved.get_pixel(1, 0).0), ([0, 0, 255], [255, 0, 0]));
    assert!(!Image::read(&path, 4096).unwrap().dirty());
}

#[test]
fn a_crop_of_a_cropped_image_is_measured_from_the_first_crop() {
    let mut selection = Marquee::default();
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.rect = Some(pixels_at(1.0, 0.0, 2.0, 2.0));
    selection.crop(&mut image);
    selection.rect = Some(pixels_at(1.0, 1.0, 5.0, 5.0));
    selection.crop(&mut image);
    assert_eq!(image.crop, Some(pixels_at(2.0, 1.0, 1.0, 1.0)));
    assert_eq!(image.facts()[0], "1 × 1");
}

#[test]
fn a_cropped_image_turns_and_copies_the_pixels_of_its_crop() {
    let mut selection = Marquee::default();
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.rect = Some(pixels_at(0.0, 0.0, 2.0, 1.0));
    selection.crop(&mut image);
    selection.turn(&mut image, false);
    assert_eq!((image.size(), image.facts()[0].as_str()), (Vec2::new(1.0, 2.0), "1 × 2"));
    let bytes = corner(ImageFormat::Png);
    let source = image.source.unwrap();
    let whole = copied(&bytes, source, &changes(image.crop, image.orientation), None).unwrap();
    // Turned left, the red pixel at the crop's top left shows at its bottom left.
    assert_eq!((whole.dimensions(), whole.get_pixel(0, 1).0), ((1, 2), [255, 0, 0, 255]));
}

#[test]
fn a_webp_or_an_image_without_a_selection_does_not_crop() {
    let mut selection = Marquee::default();
    let mut webp = decode(&corner(ImageFormat::WebP), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.rect = Some(pixels_at(0.0, 0.0, 1.0, 1.0));
    let png = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert!(webp.selects() && !webp.crops(selection.rect) && !png.crops(None));
    selection.crop(&mut webp);
    assert!(!webp.dirty());
}

impl Marquee {
    /// Places `pixels` on `image` as a paste that ends places them, and floats them.
    fn place(&mut self, image: &mut Image, pixels: image::RgbaImage) {
        image.place(pixels, 4096, *self);
        *self = Marquee { rect: None, floats: true };
    }
}

/// Fills an image of `width` by `height` pixels with `color`.
fn filled(width: u32, height: u32, color: [u8; 4]) -> image::RgbaImage {
    image::RgbaImage::from_pixel(width, height, image::Rgba(color))
}

const GREEN: [u8; 4] = [0, 255, 0, 255];

#[test]
fn an_image_pasted_on_a_selection_floats_at_its_corner_and_is_saved_into_the_file() {
    let mut selection = Marquee::default();
    let path = file("a.png", &corner(ImageFormat::Png));
    let mut image = Image::read(&path, 4096).unwrap();
    assert!(image.pastes() && !image.dirty());
    selection.rect = Some(pixels_at(2.0, 1.0, 1.0, 1.0));
    selection.place(&mut image, filled(1, 1, GREEN));
    assert_eq!(
        (image.floating(selection.floats), selection.rect),
        (Some(pixels_at(2.0, 1.0, 1.0, 1.0)), None)
    );
    assert!(image.dirty());
    write_oriented(&path, image.rewrite.unwrap(), &image.changes()).unwrap();
    let saved = image::open(&path).unwrap().to_rgba8();
    assert_eq!((saved.dimensions(), saved.get_pixel(2, 1).0), ((3, 2), GREEN));
    assert_eq!(saved.get_pixel(0, 0).0, [255, 0, 0, 255]);
}

#[test]
fn an_image_pasted_without_a_selection_floats_at_the_center() {
    let mut selection = Marquee::default();
    let mut image = decode(&png(10, 8), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.place(&mut image, filled(4, 2, GREEN));
    assert_eq!(image.floating(selection.floats), Some(pixels_at(3.0, 3.0, 4.0, 2.0)));
}

#[test]
fn an_image_pasted_on_a_flipped_image_keeps_its_own_look_and_turns_with_the_image() {
    let mut selection = Marquee::default();
    let bytes = corner(ImageFormat::Png);
    let mut image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.flip(&mut image, false);
    let mut pasted = filled(2, 1, GREEN);
    pasted.put_pixel(1, 0, image::Rgba([255, 255, 255, 255]));
    selection.rect = Some(pixels_at(0.0, 0.0, 1.0, 1.0));
    selection.place(&mut image, pasted);
    let source = image.source.unwrap();
    let whole = copied(&bytes, source, &image.changes(), None).unwrap();
    assert_eq!((whole.get_pixel(0, 0).0, whole.get_pixel(1, 0).0), (GREEN, [255; 4]));
    // Turned left, the top left of the image as it showed goes to its bottom left.
    selection.turn(&mut image, false);
    assert_eq!(image.floating(selection.floats), Some(pixels_at(0.0, 1.0, 1.0, 2.0)));
    let whole = copied(&bytes, source, &image.changes(), None).unwrap();
    assert_eq!(
        (whole.dimensions(), whole.get_pixel(0, 2).0, whole.get_pixel(0, 1).0),
        ((2, 3), GREEN, [255; 4])
    );
}

#[test]
fn a_crop_after_a_paste_cuts_the_paste_and_leaves_it_fixed() {
    let mut selection = Marquee::default();
    let bytes = corner(ImageFormat::Png);
    let mut image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.rect = Some(pixels_at(1.0, 0.0, 1.0, 1.0));
    selection.place(&mut image, filled(2, 2, GREEN));
    selection.rect = Some(pixels_at(0.0, 0.0, 2.0, 2.0));
    selection.crop(&mut image);
    assert_eq!(image.floating(selection.floats), None);
    let whole = copied(&bytes, image.source.unwrap(), &image.changes(), None).unwrap();
    assert_eq!(whole.dimensions(), (2, 2));
    assert_eq!([whole.get_pixel(0, 0).0, whole.get_pixel(1, 1).0], [[255, 0, 0, 255], GREEN]);
}

#[test]
fn a_webp_or_an_animation_takes_no_paste() {
    let webp = decode(&corner(ImageFormat::WebP), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let animated = decode(&gif(4, 3, &[50, 50]), 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert!(!webp.pastes() && !animated.pastes());
}

#[test]
fn a_paste_on_a_png_of_16_bits_a_channel_keeps_its_depth() {
    let mut selection = Marquee::default();
    let mut bytes = Cursor::new(Vec::new());
    let deep =
        image::ImageBuffer::<image::Rgb<u16>, _>::from_pixel(3, 2, image::Rgb([0, 0, 65535]));
    deep.write_to(&mut bytes, ImageFormat::Png).unwrap();
    let mut image = decode(bytes.get_ref(), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.place(&mut image, filled(1, 1, GREEN));
    let written = oriented_pixels(bytes.get_ref(), ImageFormat::Png, &image.changes()).unwrap();
    let saved = image::load_from_memory(&written).unwrap();
    assert_eq!(saved.color(), image::ColorType::Rgba16);
    assert_eq!(saved.to_rgba8().get_pixel(1, 1).0, GREEN);
}

#[test]
fn a_selection_that_runs_past_the_edge_states_crops_and_pastes_by_its_part_on_the_image() {
    let mut selection = Marquee::default();
    let mut image = decode(&png(10, 8), 4096, MAX_ANIMATION_PIXELS).unwrap();
    selection.rect = Some(pixels_at(-5.0, -5.0, 9.0, 8.0));
    let selected = ImageSelection { image: &mut image, selection: &mut selection };
    assert_eq!(selected.summary().as_deref(), Some("4 × 3 selected"));
    selection.place(&mut image, filled(2, 2, GREEN));
    assert_eq!(image.floating(selection.floats), Some(pixels_at(0.0, 0.0, 2.0, 2.0)));
    selection.rect = Some(pixels_at(6.0, 4.0, 20.0, 20.0));
    selection.crop(&mut image);
    assert_eq!(image.crop, Some(pixels_at(6.0, 4.0, 4.0, 4.0)));
}

#[test]
fn a_selection_wholly_past_the_edge_does_not_crop() {
    let mut image = decode(&png(10, 8), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let mut selection = Marquee { rect: Some(pixels_at(-9.0, -9.0, 4.0, 4.0)), floats: false };
    assert!(!image.crops(selection.rect));
    assert!(ImageSelection { image: &mut image, selection: &mut selection }.is_empty());
}

#[test]
fn an_undo_takes_back_a_turn_a_flip_and_a_crop_and_restores_the_selection_before_each() {
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let (mut selection, area) = (Marquee::default(), Some(pixels_at(0.0, 0.0, 2.0, 1.0)));
    selection.turn(&mut image, true);
    selection.flip(&mut image, false);
    selection.rect = area;
    selection.crop(&mut image);
    assert_eq!((image.size(), selection), (Vec2::new(2.0, 1.0), Marquee::default()));
    selection.undo(&mut image, false);
    assert_eq!((image.crop, selection.rect), (None, area));
    selection.undo(&mut image, false);
    assert_eq!(image.orientation, STORED.turned(true));
    selection.undo(&mut image, false);
    assert!(!image.dirty());
    selection.undo(&mut image, false);
    assert!(!image.dirty());
}

#[test]
fn a_redo_makes_again_each_edit_undone_and_restores_the_selection_after_it() {
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let mut selection = Marquee { rect: Some(pixels_at(1.0, 0.0, 2.0, 2.0)), floats: false };
    selection.crop(&mut image);
    selection.turn(&mut image, false);
    let (crop, orientation) = (image.crop, image.orientation);
    selection.undo(&mut image, false);
    selection.undo(&mut image, false);
    assert!(!image.dirty());
    selection.undo(&mut image, true);
    assert_eq!((image.crop, selection), (crop, Marquee::default()));
    selection.undo(&mut image, true);
    assert_eq!((image.crop, image.orientation), (crop, orientation));
    selection.undo(&mut image, true);
    assert_eq!(image.orientation, orientation);
}

#[test]
fn an_undo_takes_away_a_paste_and_a_redo_lays_it_where_it_was_moved() {
    let mut image = decode(&png(10, 8), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let mut selection = Marquee::default();
    selection.place(&mut image, filled(2, 2, GREEN));
    let moved = pixels_at(1.0, 1.0, 2.0, 2.0);
    image.pastes[0].rect = moved;
    selection.undo(&mut image, false);
    assert!(!image.dirty() && image.floating(true).is_none());
    assert_eq!(selection, Marquee::default());
    selection.undo(&mut image, true);
    assert_eq!((image.floating(selection.floats), image.dirty()), (Some(moved), true));
}

#[test]
fn an_undo_of_a_delete_lays_the_paste_back_floating() {
    let mut image = decode(&png(10, 8), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let mut selection = Marquee::default();
    selection.place(&mut image, filled(2, 2, GREEN));
    selection.unpaste(&mut image);
    assert!(!image.dirty() && !selection.floats);
    selection.undo(&mut image, false);
    assert_eq!(image.floating(selection.floats), Some(pixels_at(4.0, 3.0, 2.0, 2.0)));
    selection.undo(&mut image, false);
    assert!(!image.dirty());
}

#[test]
fn a_new_edit_after_an_undo_leaves_nothing_to_redo() {
    let mut image = decode(&corner(ImageFormat::Png), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let mut selection = Marquee::default();
    selection.turn(&mut image, true);
    selection.undo(&mut image, false);
    selection.flip(&mut image, true);
    selection.undo(&mut image, true);
    assert_eq!(image.orientation, STORED.flipped(true));
}

#[test]
fn the_tab_of_an_image_deleted_on_disk_is_struck_through() {
    let (screen, mut app) =
        showing("image-gone", &[("a.png", ""), ("b.txt", "")], &image::RgbaImage::new(3, 2));
    std::fs::remove_file(app.root().join("a.png")).unwrap();
    notice(&app, "a.png");
    draw_until(&screen, &mut app, |shot| shot.count("a.png") == 1);
    draw_until(&screen, &mut app, |shot| ui::testing::is_muted(shot.find("a.png").color));
}

#[test]
fn an_image_shows_with_its_size_bytes_and_format_in_the_status_line() {
    let (screen, mut app) = window("image", &[]);
    let image = image::RgbaImage::from_pixel(3, 2, image::Rgba([0, 0, 255, 255]));
    image.save(app.root().join("a.png")).unwrap();
    opened(&screen, &mut app, "a.png");
    draw_until(&screen, &mut app, |shot| {
        shot.has("PNG")
            && shot.has("3 × 2")
            && shot.texts().iter().any(|text| text.ends_with(" bytes"))
    });
}

#[test]
fn command_a_selects_the_whole_image_and_the_status_line_states_its_size() {
    let (screen, mut app) = showing(
        "image_all",
        &[],
        &image::RgbaImage::from_pixel(3, 2, image::Rgba([0, 0, 255, 255])),
    );
    keyed(&screen, &mut app, &[egui::Key::A], Modifiers::COMMAND);
    draw_until(&screen, &mut app, |shot| shot.has("3 × 2 selected"));
    assert_eq!(tab_selection(&mut app, "a.png").rect, Some(pixels_at(0.0, 0.0, 3.0, 2.0)));
}

#[test]
fn an_image_changed_on_disk_shows_its_new_image() {
    let (screen, mut app) =
        showing("image_reloaded", &[("a.png", "")], &image::RgbaImage::new(3, 2));
    image::RgbaImage::new(5, 4).save(app.root().join("a.png")).unwrap();
    notice(&app, "a.png");
    draw_until(&screen, &mut app, |shot| shot.has("5 × 4") && !shot.has("3 × 2"));
}

#[test]
fn an_image_changed_on_disk_shows_its_new_image_in_each_tab_of_it() {
    let (screen, mut app) =
        showing("image_reloaded_twice", &[("a.png", "")], &image::RgbaImage::new(3, 2));
    let (path, first) = (app.at("a.png"), app.view("a.png"));
    let open_ctx = crate::window::OpenCtx { label: "a.png", max_side: 4096, ctx: &screen.ctx };
    let content = crate::window::read_view(&path, Kind::detect(&path, ""), &open_ctx).unwrap();
    let mut tab = crate::window::Tab::new(path.clone(), None, content.unwrap());
    (tab.stamp, tab.transient) = (app.tabs.tab_by_id(first).unwrap().stamp, false);
    let second = tab.id();
    app.tabs.push(tab);
    image::RgbaImage::new(5, 4).save(&path).unwrap();
    let stamp = crate::document::doc::stamp(path.as_ref());
    notice(&app, "a.png");
    until(&screen, &mut app, |app| app.tabs.iter().all(|tab| tab.stamp == stamp));
    app.tabs.show_view(second);
    draw_until(&screen, &mut app, |shot| shot.has("5 × 4") && !shot.has("3 × 2"));
}

#[test]
fn an_animated_gif_counts_its_frames_under_its_image() {
    let (screen, mut app) = window("animated", &[]);
    let frames = [[255, 0, 0, 255], [0, 0, 255, 255]].map(|color| {
        let image = image::RgbaImage::from_pixel(3, 2, image::Rgba(color));
        image::Frame::from_parts(image, 0, 0, image::Delay::from_numer_denom_ms(500, 1))
    });
    let file = std::fs::File::create(app.root().join("a.gif")).unwrap();
    image::codecs::gif::GifEncoder::new(file).encode_frames(frames).unwrap();
    opened(&screen, &mut app, "a.gif");
    draw_until(&screen, &mut app, |shot| {
        shot.has("GIF") && shot.has("3 × 2") && shot.has("2 frames")
    });
}

#[test]
fn an_image_opened_in_a_window_of_no_folders_fits_the_window_to_it_once() {
    let loose = folder("fit-image", &[]);
    image::RgbaImage::new(600, 400).save(loose.join("a.png")).unwrap();
    let (screen, mut app) = bare(&loose);
    let path = FilePath::from(&*loose.join("a.png"));
    app.open(&screen.ctx, &path, true);
    let sizes = window_sizes(&screen, &mut app, &path);
    assert_eq!(sizes.len(), 1, "{sizes:?}");
    assert!(sizes[0].x >= 600.0 && sizes[0].x < 640.0 && sizes[0].y > 400.0, "{sizes:?}");
}

#[test]
fn an_image_opened_in_a_window_of_a_folder_leaves_the_window_as_it_is() {
    let (screen, mut app) = window("fit-folder", &[]);
    image::RgbaImage::new(600, 400).save(app.root().join("a.png")).unwrap();
    let path = app.at("a.png");
    app.open(&screen.ctx, &path, true);
    assert_eq!(window_sizes(&screen, &mut app, &path), Vec::<egui::Vec2>::new());
}

#[test]
fn an_image_opened_beside_another_tab_leaves_the_window_as_it_is() {
    let loose = folder("fit-beside", &[("a.txt", "a\n")]);
    image::RgbaImage::new(600, 400).save(loose.join("b.png")).unwrap();
    let (screen, mut app) = bare(&loose);
    let text = FilePath::from(&*loose.join("a.txt"));
    app.open(&screen.ctx, &text, true);
    let path = FilePath::from(&*loose.join("b.png"));
    app.open(&screen.ctx, &path, true);
    assert_eq!(window_sizes(&screen, &mut app, &path), Vec::<egui::Vec2>::new());
}

#[test]
fn an_image_that_cannot_be_decoded_says_why_in_its_tab() {
    let (screen, mut app) = opened_in("bad-image", &[("a.png", "not a png")], "a.png");
    draw_until(&screen, &mut app, |shot| shot.starts("Could not show `a.png`:"));
}

#[test]
fn an_image_zooms_by_its_keys_and_leaves_them_to_egui_where_no_image_is_shown() {
    let (screen, mut app) = showing("zoom", &[("b.txt", "text")], &blue());
    let scale = |app: &mut Root| image_file(app, "a.png").view.zoom.scale;
    let shown_scale = |app: &mut Root| image_file(app, "a.png").view.zoom.shown_scale;
    assert_eq!((scale(&mut app), shown_scale(&mut app)), (ui::Scale::Auto, 1.0));
    keyed(&screen, &mut app, &[egui::Key::Equals], Modifiers::COMMAND);
    assert_eq!(scale(&mut app), ui::Scale::Factor(1.5));
    keyed(&screen, &mut app, &[egui::Key::Minus, egui::Key::Minus], Modifiers::COMMAND);
    assert_eq!(scale(&mut app), ui::Scale::Factor(0.75));
    keyed(&screen, &mut app, &[egui::Key::Num0], Modifiers::COMMAND);
    assert_eq!(scale(&mut app), ui::Scale::Factor(1.0));
    // Zoom to Fit enlarges the small image to its page, which opening it did not.
    keyed(&screen, &mut app, &[egui::Key::Num9], Modifiers::COMMAND);
    assert_eq!(scale(&mut app), ui::Scale::Fit);
    assert!(shown_scale(&mut app) > 10.0, "{}", shown_scale(&mut app));
    assert_eq!(screen.ctx.zoom_factor(), 1.0);
    opened(&screen, &mut app, "b.txt");
    keyed(&screen, &mut app, &[egui::Key::Equals], Modifiers::COMMAND);
    assert!(screen.ctx.zoom_factor() > 1.0, "{}", screen.ctx.zoom_factor());
}

#[test]
fn an_image_shows_its_keys_to_turn_left_and_zoom_in_its_band_and_a_text_file_does_not() {
    let (screen, mut app) = window("zoom-keys", &[("b.txt", "text")]);
    blue().save(app.root().join("a.png")).unwrap();
    opened(&screen, &mut app, "a.png");
    let glyphs = [
        ui::icon::ARROW_ARC_LEFT,
        ui::icon::MAGNIFYING_GLASS_MINUS,
        ui::icon::MAGNIFYING_GLASS_ONE,
        ui::icon::MAGNIFYING_GLASS_PLUS,
    ];
    draw_until(&screen, &mut app, |shot| glyphs.iter().all(|glyph| shot.has(glyph)));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let x = glyphs.map(|glyph| shot.at(glyph).x);
    assert!(x.is_sorted(), "{x:?}");
    frames(&screen, &mut app, vec![shot.click(ui::icon::MAGNIFYING_GLASS_PLUS)]);
    assert_eq!(image_file(&mut app, "a.png").view.zoom.scale, ui::Scale::Factor(1.5));
    opened(&screen, &mut app, "b.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!glyphs.iter().any(|glyph| shot.has(glyph)));
}

#[test]
fn command_l_turns_an_image_left_until_command_s_saves_it_turned() {
    let (screen, mut app) = showing("turn", &[], &blue());
    let turn = |app: &mut Root| keyed(&screen, app, &[egui::Key::L], Modifiers::COMMAND);
    turn(&mut app);
    assert!(app.runs(crate::window::Command::Save, On::Shown));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has(ui::icon::ARROW_ARC_LEFT));
    // Neither Save nor Rotate Left runs while the save is in flight, and Rotate Left runs again once it ends.
    save_and_wait(&screen, &mut app);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("30 × 40"), "{shot:?}");
    let saved = image::open(app.root().join("a.png")).unwrap();
    assert_eq!((saved.width(), saved.height()), (30, 40));
}

#[test]
fn command_r_turns_an_image_right_and_states_its_size_turned_but_not_with_shift_or_option() {
    let (screen, mut app) = showing("turn-right", &[], &blue());
    for extra in [Modifiers::SHIFT, Modifiers::ALT] {
        keyed(&screen, &mut app, &[egui::Key::R], Modifiers::COMMAND | extra);
    }
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    let shot = keyed(&screen, &mut app, &[egui::Key::R], Modifiers::COMMAND);
    assert!(shot.has("30 × 40"), "{shot:?}");
    assert!(app.runs(crate::window::Command::Save, On::Shown));
}

#[test]
fn flip_horizontal_mirrors_an_image_until_command_s_saves_it_mirrored() {
    let mut image = blue();
    image.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    let (screen, mut app) = showing("flip", &[], &image);
    assert!(app.runs(crate::window::Command::FlipHorizontal, On::Shown));
    app.run_command(&screen.ctx, crate::window::Command::FlipHorizontal, On::Shown);
    assert!(app.runs(crate::window::Command::Save, On::Shown));
    keyed(&screen, &mut app, &[egui::Key::S], Modifiers::COMMAND);
    until(&screen, &mut app, |app| {
        !app.runs(crate::window::Command::Save, On::Shown)
            && app.runs(crate::window::Command::FlipVertical, On::Shown)
    });
    let saved = image::open(app.root().join("a.png")).unwrap().to_rgba8();
    assert_eq!(saved.dimensions(), (40, 30));
    assert_eq!(saved.get_pixel(39, 0), &image::Rgba([255, 0, 0, 255]));
}

#[test]
fn a_copy_of_an_image_puts_its_selected_pixels_on_the_clipboard() {
    let (screen, mut app) = showing("copy-image", &[], &blue());
    let clipboard = crate::testing::clipboard(&mut app);
    let selection = egui::Rect::from_min_size(egui::pos2(5.0, 5.0), egui::vec2(12.0, 8.0));
    tab_selection(&mut app, "a.png").rect = Some(selection);
    draw_until(&screen, &mut app, |shot| shot.has("12 × 8 selected"));
    frames(&screen, &mut app, vec![vec![egui::Event::Copy]]);
    draw_until(&screen, &mut app, |shot| shot.has("Copied 12 × 8 pixels"));
    assert!(screen.draw(Vec::new(), |ui| app.draw(ui)).has("12 × 8 selected"));
    let images = clipboard.images.lock().unwrap();
    assert_eq!(
        images.iter().map(|image| (image.width, image.height)).collect::<Vec<_>>(),
        [(12, 8)]
    );
}

#[test]
fn a_copy_goes_to_the_trees_selection_and_not_to_the_image_shown_beside_it() {
    let (screen, mut app) = showing("copy-tree-image", &[], &blue());
    let clipboard = crate::testing::clipboard(&mut app);
    // The tree lists `a.png` only once the walk finds it, and until then a click on its name lands on its tab.
    notice(&app, "a.png");
    draw_until(&screen, &mut app, |shot| shot.count("a.png") == 2);
    crate::testing::clicked_with(&screen, &mut app, "a.png", Modifiers::NONE);
    frames(&screen, &mut app, vec![vec![egui::Event::Copy]]);
    draw_until(&screen, &mut app, |shot| shot.has("Copied `a.png`"));
    assert!(!tab_image(&mut app, "a.png").copying());
    assert!(clipboard.images.lock().unwrap().is_empty());
}

#[test]
fn a_cut_of_an_image_with_alpha_copies_its_selection_and_leaves_it_transparent_until_command_z() {
    let (screen, mut app) = showing("cut-image", &[], &blue());
    let clipboard = crate::testing::clipboard(&mut app);
    let selection = egui::Rect::from_min_size(egui::pos2(5.0, 5.0), egui::vec2(12.0, 8.0));
    tab_selection(&mut app, "a.png").rect = Some(selection);
    frames(&screen, &mut app, vec![vec![egui::Event::Cut]]);
    draw_until(&screen, &mut app, |shot| shot.has("Copied 12 × 8 pixels"));
    let copied = clipboard.images.lock().unwrap().last().cloned().unwrap();
    let copied = image::RgbaImage::try_from(copied).unwrap();
    assert_eq!(copied.get_pixel(0, 0), &image::Rgba([0, 0, 255, 255]));
    assert!(app.runs(crate::window::Command::Save, On::Shown));
    undo(&screen, &mut app, false);
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    undo(&screen, &mut app, true);
    save_and_wait(&screen, &mut app);
    let saved = image::open(app.root().join("a.png")).unwrap().to_rgba8();
    assert_eq!(saved.get_pixel(5, 5)[3], 0);
    assert_eq!(saved.get_pixel(16, 12)[3], 0);
    assert_eq!(saved.get_pixel(17, 12), &image::Rgba([0, 0, 255, 255]));
}

#[test]
fn a_cut_of_a_bmp_without_alpha_fills_its_selection_with_white_until_command_z() {
    let (screen, mut app) = window("cut-bmp", &[]);
    let image = image::RgbImage::from_pixel(40, 30, image::Rgb([0, 0, 255]));
    image.save(app.root().join("a.bmp")).unwrap();
    opened(&screen, &mut app, "a.bmp");
    draw_until(&screen, &mut app, |shot| shot.has("40 × 30"));
    let selection = egui::Rect::from_min_size(egui::pos2(5.0, 5.0), egui::vec2(12.0, 8.0));
    tab_selection(&mut app, "a.bmp").rect = Some(selection);
    frames(&screen, &mut app, vec![vec![egui::Event::Cut]]);
    draw_until(&screen, &mut app, |shot| shot.has("Copied 12 × 8 pixels"));
    assert!(app.runs(crate::window::Command::Save, On::Shown));
    undo(&screen, &mut app, false);
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    undo(&screen, &mut app, true);
    save_and_wait(&screen, &mut app);
    let saved = image::open(app.root().join("a.bmp")).unwrap().to_rgba8();
    assert_eq!(saved.get_pixel(5, 5), &image::Rgba([255, 255, 255, 255]));
    assert_eq!(saved.get_pixel(16, 12), &image::Rgba([255, 255, 255, 255]));
    assert_eq!(saved.get_pixel(17, 12), &image::Rgba([0, 0, 255, 255]));
}

/// Checksums a PNG chunk with CRC over `bytes`.
fn crc(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[test]
fn an_rgb_png_without_alpha_is_cut_to_the_background_that_its_bkgd_chunk_names() {
    let image = image::RgbImage::from_pixel(4, 4, image::Rgb([0, 0, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    let mut bytes = bytes.into_inner();
    assert_eq!(background(&bytes), None);
    // The header is the 8 bytes of the signature and the 25 of the IHDR chunk, which bKGD follows.
    let chunk = [&b"bKGD"[..], &[0, 10, 0, 20, 0, 30]].concat();
    let mut put = 6u32.to_be_bytes().to_vec();
    put.extend_from_slice(&chunk);
    put.extend_from_slice(&crc(&chunk).to_be_bytes());
    bytes.splice(33..33, put);
    assert_eq!(background(&bytes), Some(image::Rgba([10, 20, 30, 255])));
    let image = Image::from_bytes(&bytes, 1.0, 1024).unwrap();
    assert_eq!(image.gap, Gap::Fill(image::Rgba([10, 20, 30, 255])));
    let rgba = Image::from_bytes(&png(4, 4), 1.0, 1024).unwrap();
    assert_eq!(rgba.gap, Gap::Clear);
}

#[test]
fn command_k_crops_an_image_to_its_selection_until_command_s_saves_it_cropped() {
    let mut image = blue();
    image.put_pixel(10, 5, image::Rgba([255, 0, 0, 255]));
    let (screen, mut app) = showing("crop", &[], &image);
    assert!(!app.runs(crate::window::Command::CropToSelection, On::Shown));
    let selection = egui::Rect::from_min_size(egui::pos2(10.0, 5.0), egui::vec2(12.0, 8.0));
    tab_selection(&mut app, "a.png").rect = Some(selection);
    assert!(app.runs(crate::window::Command::CropToSelection, On::Shown));
    keyed(&screen, &mut app, &[egui::Key::K], Modifiers::COMMAND);
    draw_until(&screen, &mut app, |shot| shot.has("12 × 8") && !shot.has("selected"));
    // Save stops running as the save starts, and a turn runs again only once it ends.
    save_and_wait(&screen, &mut app);
    let saved = image::open(app.root().join("a.png")).unwrap().to_rgba8();
    assert_eq!(saved.dimensions(), (12, 8));
    assert_eq!(saved.get_pixel(0, 0), &image::Rgba([255, 0, 0, 255]));
}

/// Borrows the image file in the tab of `name`.
fn image_file<'a>(app: &'a mut Root, name: &str) -> &'a mut crate::views::image::file::ImageFile {
    let view = app.window.tabs.tab_mut(app.view(name)).and_then(|tab| tab.content.view_mut());
    view.and_then(|view| (view as &mut dyn std::any::Any).downcast_mut())
        .unwrap_or_else(|| panic!("{name} is not an image"))
}

/// Borrows the image in the tab of `name`.
fn tab_image<'a>(app: &'a mut Root, name: &str) -> &'a mut Image {
    &mut image_file(app, name).image
}

/// Returns what the view of the tab of `name` has selected.
fn tab_selection<'a>(app: &'a mut Root, name: &str) -> &'a mut Marquee {
    &mut image_file(app, name).view.selection
}

/// Returns where the paste that floats on the image of the tab of `name` lies.
fn tab_floating(app: &mut Root, name: &str) -> Option<Rect> {
    let floats = tab_selection(app, name).floats;
    tab_image(app, name).floating(floats)
}

/// Chooses Edit > Paste.
fn paste_from_the_menu(screen: &Screen, app: &mut Root) {
    edit_menu(screen, app, "Paste");
}

#[test]
fn a_paste_on_an_image_floats_the_clipboards_image_until_command_s_saves_it_in() {
    let (screen, mut app) = showing("paste-image", &[], &blue());
    green_on_the_clipboard(&mut app);
    let selection = egui::Rect::from_min_size(egui::pos2(6.0, 4.0), egui::vec2(9.0, 9.0));
    tab_selection(&mut app, "a.png").rect = Some(selection);
    paste_from_the_menu(&screen, &mut app);
    until(&screen, &mut app, |app| tab_floating(app, "a.png").is_some());
    assert_eq!(
        tab_floating(&mut app, "a.png"),
        Some(egui::Rect::from_min_size(egui::pos2(6.0, 4.0), egui::vec2(4.0, 2.0)))
    );
    assert!(app.runs(crate::window::Command::Save, On::Shown));
    // Save stops running as the save starts, and a turn runs again only once it ends.
    save_and_wait(&screen, &mut app);
    let saved = image::open(app.root().join("a.png")).unwrap().to_rgba8();
    assert_eq!(saved.get_pixel(6, 4), &image::Rgba([0, 255, 0, 255]));
    assert_eq!(saved.get_pixel(10, 4), &image::Rgba([0, 0, 255, 255]));
}

#[test]
fn delete_takes_away_the_paste_that_floats_and_leaves_the_image_clean() {
    let (screen, mut app) = showing("paste-delete", &[], &blue());
    green_on_the_clipboard(&mut app);
    paste_from_the_menu(&screen, &mut app);
    until(&screen, &mut app, |app| app.runs(crate::window::Command::Save, On::Shown));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Backspace)]]);
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
}

/// Puts an image of 4 × 2 green pixels on the clipboard of `app`.
fn green_on_the_clipboard(app: &mut Root) {
    let green = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 255, 0, 255]));
    crate::testing::clipboard(app).images.lock().unwrap().push(green.into());
}

/// A clipboard that has no image.
struct GatedClipboard(std::sync::Arc<std::sync::Mutex<()>>);

impl crate::system::clipboard::System for GatedClipboard {
    fn put_image(&self, _: crate::system::Pixels) -> Result<(), String> {
        Ok(())
    }

    fn image(&self) -> Result<crate::system::Pixels, String> {
        let _open = self.0.lock();
        Err(crate::system::clipboard::NO_IMAGE.into())
    }

    fn files(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    fn put_text(&self, ctx: &egui::Context, text: String, _: &[String]) {
        ctx.copy_text(text);
    }
}

/// Presses ⌘Z, or ⇧⌘Z where `redo`, and gives the frame after it.
fn undo(screen: &Screen, app: &mut Root, redo: bool) -> ui::testing::Screenshot {
    let shift = if redo { Modifiers::SHIFT } else { Modifiers::NONE };
    keyed(screen, app, &[egui::Key::Z], Modifiers::COMMAND | shift)
}

#[test]
fn command_z_undoes_a_turn_until_the_image_is_clean_and_shift_command_z_turns_it_again() {
    let (screen, mut app) = showing("undo-turn", &[], &blue());
    keyed(&screen, &mut app, &[egui::Key::R, egui::Key::R], Modifiers::COMMAND);
    let shot = undo(&screen, &mut app, false);
    assert!(shot.has("30 × 40") && app.runs(crate::window::Command::Save, On::Shown));
    let shot = undo(&screen, &mut app, false);
    assert!(shot.has("40 × 30") && !app.runs(crate::window::Command::Save, On::Shown));
    let shot = undo(&screen, &mut app, true);
    assert!(shot.has("30 × 40") && app.runs(crate::window::Command::Save, On::Shown));
}

/// Presses ⌘ with each of `keys` on a blue 40 × 30 PNG, then saves it and paints until the save ends.
fn saved_after(name: &str, keys: &[egui::Key], selection: Option<egui::Rect>) -> (Screen, Root) {
    let (screen, mut app) = showing(name, &[], &blue());
    tab_selection(&mut app, "a.png").rect = selection;
    keyed(&screen, &mut app, keys, Modifiers::COMMAND);
    save_and_wait(&screen, &mut app);
    (screen, app)
}

#[test]
fn an_undo_after_a_save_turns_the_image_back_and_dirty_until_a_redo_returns_it_to_the_saved() {
    let (screen, mut app) = saved_after("undo-turn-saved", &[egui::Key::R], None);
    let shot = undo(&screen, &mut app, false);
    assert!(shot.has("40 × 30") && app.runs(crate::window::Command::Save, On::Shown), "{shot:?}");
    let shot = undo(&screen, &mut app, true);
    assert!(shot.has("30 × 40") && !app.runs(crate::window::Command::Save, On::Shown), "{shot:?}");
}

#[test]
fn a_walk_that_began_before_a_save_keeps_the_history_that_the_save_carried() {
    let (screen, mut app) = window("undo-walk-saved", &[]);
    let path = app.root().join("a.png");
    blue().save(&path).unwrap();
    let before = crate::document::doc::stamp(&path);
    opened(&screen, &mut app, "a.png");
    draw_until(&screen, &mut app, |shot| shot.has("40 × 30"));
    let view = app.view("a.png");
    keyed(&screen, &mut app, &[egui::Key::R], Modifiers::COMMAND);
    save_and_wait(&screen, &mut app);
    until(&screen, &mut app, |app| app.extensions.tree.walk.is_none());
    let saved = Box::new(crate::views::image::file::ImageFile {
        image: Image::read(&path, 4096).unwrap(),
        view: Default::default(),
        markup: Default::default(),
    });
    let saved = crate::window::TabContent::View(saved);
    let views = vec![(view, saved, before, crate::document::doc::stamp(&path))];
    let reread = (Vec::new(), views, Vec::new(), Vec::new(), Vec::new());
    let walked = crate::features::files::tree::Findings::Walk(None, reread);
    let ctx = screen.ctx.clone();
    app.extensions.tree.walk = Some(work::Work::start(&ctx, None, move |job| {
        job.send(walked);
        Ok(())
    }));
    until(&screen, &mut app, |app| app.extensions.tree.walk.is_none());
    let shot = undo(&screen, &mut app, false);
    assert!(shot.has("40 × 30") && app.runs(crate::window::Command::Save, On::Shown), "{shot:?}");
}

#[test]
fn a_saved_crop_ends_the_history_since_the_file_no_longer_has_the_pixels_cropped_away() {
    let selection = egui::Rect::from_min_size(egui::pos2(10.0, 5.0), egui::vec2(12.0, 8.0));
    let (screen, mut app) = saved_after("undo-crop-saved", &[egui::Key::K], Some(selection));
    let shot = undo(&screen, &mut app, false);
    assert!(shot.has("12 × 8") && !app.runs(crate::window::Command::Save, On::Shown), "{shot:?}");
}

#[test]
fn command_z_undoes_a_flip_and_shift_command_z_flips_again() {
    let (screen, mut app) = showing("undo-flip", &[], &blue());
    app.run_command(&screen.ctx, crate::window::Command::FlipVertical, On::Shown);
    undo(&screen, &mut app, false);
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    undo(&screen, &mut app, true);
    assert!(app.runs(crate::window::Command::Save, On::Shown));
    assert_eq!(tab_image(&mut app, "a.png").orientation, STORED.flipped(true));
}

#[test]
fn command_z_undoes_a_crop_and_selects_what_was_cropped_to_and_shift_command_z_crops_again() {
    let (screen, mut app) = showing("undo-crop", &[], &blue());
    let selection = egui::Rect::from_min_size(egui::pos2(10.0, 5.0), egui::vec2(12.0, 8.0));
    tab_selection(&mut app, "a.png").rect = Some(selection);
    keyed(&screen, &mut app, &[egui::Key::K], Modifiers::COMMAND);
    let shot = undo(&screen, &mut app, false);
    assert!(shot.has("40 × 30") && shot.has("12 × 8 selected"), "{shot:?}");
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    let shot = undo(&screen, &mut app, true);
    assert!(shot.has("12 × 8") && !shot.has("selected"), "{shot:?}");
    assert!(app.runs(crate::window::Command::Save, On::Shown));
}

#[test]
fn command_z_takes_away_a_paste_and_shift_command_z_floats_it_again() {
    let (screen, mut app) = showing("undo-paste", &[], &blue());
    green_on_the_clipboard(&mut app);
    paste_from_the_menu(&screen, &mut app);
    until(&screen, &mut app, |app| tab_floating(app, "a.png").is_some());
    undo(&screen, &mut app, false);
    assert!(tab_floating(&mut app, "a.png").is_none());
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    undo(&screen, &mut app, true);
    assert!(tab_floating(&mut app, "a.png").is_some());
    assert!(app.runs(crate::window::Command::Save, On::Shown));
}

/// Chooses the item `title` of the Edit menu's standard items.
fn edit_menu(screen: &Screen, app: &mut Root, title: &str) {
    let at = crate::window::STANDARD.iter().position(|s| s.1 == title).unwrap();
    crate::window::bar::standard(&screen.ctx, at);
    screen.draw(Vec::new(), |ui| app.draw(ui));
}

#[test]
fn the_edit_menus_undo_and_redo_take_back_and_make_again_an_images_turn() {
    let (screen, mut app) = showing("undo-menu", &[], &blue());
    keyed(&screen, &mut app, &[egui::Key::L], Modifiers::COMMAND);
    edit_menu(&screen, &mut app, "Undo");
    draw_until(&screen, &mut app, |shot| shot.has("40 × 30"));
    assert!(!app.runs(crate::window::Command::Save, On::Shown));
    edit_menu(&screen, &mut app, "Redo");
    draw_until(&screen, &mut app, |shot| shot.has("30 × 40"));
    assert!(app.runs(crate::window::Command::Save, On::Shown));
}

#[test]
fn command_z_in_the_filter_while_an_image_shows_leaves_the_image_turned() {
    let (screen, mut app) = showing("undo-filter", &[], &blue());
    keyed(&screen, &mut app, &[egui::Key::L], Modifiers::COMMAND);
    screen.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a text field")));
    undo(&screen, &mut app, false);
    assert!(app.runs(crate::window::Command::Save, On::Shown));
}

#[test]
fn a_paste_into_the_filter_while_an_image_shows_pastes_text_and_not_the_clipboards_image() {
    let (screen, mut app) = showing("paste-filter", &[], &blue());
    // A paste that the image took would wait to read the clipboard until the gate opens.
    let gate = std::sync::Arc::new(std::sync::Mutex::new(()));
    let shut = gate.lock().unwrap();
    let waits = std::sync::Arc::clone(&gate);
    app.shared.platform.clipboard =
        crate::system::Clipboard::new(std::sync::Arc::new(GatedClipboard(waits)));
    screen.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a text field")));
    paste_from_the_menu(&screen, &mut app);
    screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!tab_image(&mut app, "a.png").pasting());
    drop(shut);
}

#[test]
fn a_paste_on_an_image_without_an_image_on_the_clipboard_says_so() {
    let (screen, mut app) = showing("paste-nothing", &[], &blue());
    crate::testing::clipboard(&mut app);
    paste_from_the_menu(&screen, &mut app);
    draw_until(&screen, &mut app, |shot| shot.starts("Could not paste"));
}

#[test]
fn a_turned_image_asks_before_its_tab_closes() {
    let (screen, mut app) = showing("turn-close", &[], &blue());
    keyed(&screen, &mut app, &[egui::Key::L, egui::Key::W], Modifiers::COMMAND);
    draw_until(&screen, &mut app, |shot| shot.has("Discard unsaved changes?"));
}

#[test]
fn an_svg_shows_no_key_to_turn_it() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let (screen, mut app) = opened_in("turn-svg", &[("a.svg", svg)], "a.svg");
    draw_until(&screen, &mut app, |shot| shot.has(ui::icon::MAGNIFYING_GLASS_PLUS));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(!shot.has(ui::icon::ARROW_ARC_LEFT));
    assert!(!app.runs(crate::window::Command::RotateLeft, On::Shown));
    assert!(!app.runs(crate::window::Command::RotateRight, On::Shown));
    assert!(!app.runs(crate::window::Command::FlipHorizontal, On::Shown));
}

#[test]
fn an_svg_opens_as_its_image_and_shows_its_source_from_the_toggle() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let (screen, mut app) = opened_in("svg", &[("a.svg", svg)], "a.svg");
    let file = app.at("a.svg");
    assert_eq!(
        app.tabs.tab(&file).unwrap().preview.map(|v| v.command),
        Some(crate::window::Command::ShowImage)
    );
    draw_until(&screen, &mut app, |shot| shot.has("20 × 10"));
    app.run_command(&screen.ctx, crate::window::Command::ShowCode, On::Shown);
    assert!(app.tabs.tab(&file).unwrap().preview.is_none());
    draw_until(&screen, &mut app, |shot| {
        shot.texts().iter().any(|text| text.contains("xmlns")) && !shot.has("20 × 10")
    });
    app.run_command(&screen.ctx, crate::window::Command::ShowImage, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("20 × 10"));
}

#[test]
fn an_svg_that_cannot_be_drawn_says_why_in_its_page() {
    let (screen, mut app) = opened_in("bad-svg", &[("a.svg", "<svg")], "a.svg");
    draw_until(&screen, &mut app, |shot| shot.starts("Could not draw the image:"));
}

#[test]
#[cfg(target_os = "macos")]
fn a_heic_photo_shows_its_format_and_size_in_the_status_line() {
    let (screen, mut app) = window("heic", &[]);
    std::fs::write(app.root().join("a.heic"), include_bytes!("sample.heic")).unwrap();
    opened(&screen, &mut app, "a.heic");
    draw_until(&screen, &mut app, |shot| shot.has("HEIC") && shot.has("4 × 6"));
}

#[test]
fn an_image_file_is_tagged_with_the_image_glyph_by_its_extension() {
    use ui::tree::Mark;
    let mark = |path| Kind::tag_for(path, Kind::detect(path, "")).map(|tag| tag.mark);
    for path in ["a.png", "b/c.JPG", "d.gif", "e.webp", "f.bmp", "g.ico", "h.tiff", "i.svg"] {
        assert_eq!(mark(path), Some(Mark::Glyph(ui::icon::IMAGE)), "{path}");
    }
    let heic = cfg!(target_os = "macos").then_some(Mark::Glyph(ui::icon::IMAGE));
    assert_eq!(mark("IMG_0001.HEIC"), heic);
    assert_eq!(Kind::detect("a.svg", ""), Some(Kind::Svg));
}

#[test]
fn a_tall_image_meets_the_tab_bar_and_the_status_line() {
    let loose = folder("image-edges", &[]);
    image::RgbaImage::new(400, 4000).save(loose.join("a.png")).unwrap();
    let (screen, mut app) = bare(&loose);
    let path = FilePath::from(&*loose.join("a.png"));
    app.open(&screen.ctx, &path, true);
    let mut bounds = None;
    soon(|| {
        let input = ui::testing::input_at(screen.size, Vec::new());
        let shapes = ui::testing::draw(&screen.ctx, input, |ui| app.draw(ui));
        bounds = shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                Some(mesh.calc_bounds())
            }
            _ => None,
        });
        bounds.is_some()
    });
    let (bounds, theme) = (bounds.unwrap(), ui::Theme::dark());
    assert_eq!(bounds.top(), theme.page_header(), "{bounds:?}");
    assert_eq!(bounds.bottom(), screen.size.y - crate::window::STATUS, "{bounds:?}");
}

/// Polls the pixels of `svg`'s images until one is `expected` or time ends.
///
/// Each poll is a second later on the clock of `ctx`, so that a quick image shows once it is drawn.
fn drawn_until(
    svg: &mut SvgImage,
    doc: &Doc,
    (ctx, scale): (&egui::Context, f32),
    expected: [usize; 2],
) -> Vec<[usize; 2]> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = Vec::new();
    while seen.last() != Some(&expected) {
        assert!(Instant::now() < deadline, "only {seen:?} were drawn");
        let time = Some(ctx.input(|i| i.time) + 1.0);
        ui::testing::draw(ctx, egui::RawInput { time, ..Default::default() }, |_| {});
        let pixels = match svg.page(doc, ctx, scale, None, refresh()) {
            Page::Drawn(Ok(image), _) => image.pixels(),
            Page::Drawn(Err(why), _) => panic!("{why}"),
            Page::Opening(_) => None,
        };
        if let Some(pixels) = pixels.filter(|p| seen.last() != Some(p)) {
            seen.push(pixels);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    seen
}

#[test]
fn an_svg_asked_for_at_another_scale_while_it_is_drawn_is_drawn_at_that_scale_in_the_end() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let (doc, mut svg) = (Doc::new("a.svg", text.into(), None), SvgImage::default());
    let ctx = egui::Context::default();
    assert!(matches!(svg.page(&doc, &ctx, 1.0, None, refresh()), Page::Opening(_)));
    drawn_until(&mut svg, &doc, (&ctx, 4.0), [80, 40]);
}

#[test]
fn an_edited_svg_shows_its_old_image_until_the_new_one_is_drawn_without_a_quick_one() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let (mut doc, mut svg) = (Doc::new("a.svg", text.into(), None), SvgImage::default());
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    // With the refresh time past at each poll and the job waiting after its quick image, any quick image that the job
    // sends shows.
    QUICK_WAITS.set(true);
    let ctx = egui::Context::default();
    drawn_until(&mut svg, &doc, (&ctx, 2.0), [40, 20]);
    let width = text.find(r#"width="20""#).unwrap() + r#"width=""#.len();
    doc.splice(width..width + 2, "30");
    // The page takes what was drawn before it starts the new drawing, so this call always shows the old image.
    let shown = match svg.page(&doc, &ctx, 2.0, None, refresh()) {
        Page::Drawn(Ok(image), _) => image.pixels(),
        _ => None,
    };
    let mut seen = Vec::from_iter(shown);
    seen.extend(drawn_until(&mut svg, &doc, (&ctx, 2.0), [60, 20]));
    seen.dedup();
    assert_eq!(seen, [[40, 20], [60, 20]]);
}

#[test]
fn a_quick_svg_image_drawn_while_the_page_is_blank_never_shows() {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let (doc, mut svg) = (Doc::new("a.svg", text.into(), None), SvgImage::default());
    // The clock of `ctx` stands still, so that the refresh time never passes.
    let (ctx, deadline) = (egui::Context::default(), Instant::now() + Duration::from_secs(60));
    let pixels = loop {
        assert!(Instant::now() < deadline);
        if let Page::Drawn(drawn, _) = svg.page(&doc, &ctx, 2.0, None, refresh()) {
            break drawn.as_ref().ok().and_then(Image::pixels);
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(pixels, Some([40, 20]));
}

#[test]
fn a_mermaid_page_draws_its_diagram_and_draws_it_again_in_another_theme() {
    let text = "flowchart LR\n    a[Start] --> b[End]\n";
    let (doc, mut svg) = (Doc::new("a.mmd", text.into(), None), SvgImage::default());
    let ctx = egui::Context::default();
    // The corner of the image shows the diagram's ground, which tells the theme that it was drawn in.
    let mut drawn_on_ground = |colors: ui::Diagram| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            match svg.page(
                &doc,
                &ctx,
                1.0,
                crate::filetype::Kind::Mermaid.filetype().svg.map(|to_svg| (to_svg, colors)),
                refresh(),
            ) {
                Page::Drawn(Ok(image), _) => {
                    assert_eq!(image.format, "Mermaid");
                    if let Texels::Decoded(pixels) = &image.frames[0].texels
                        && pixels.pixels()[0] == colors.ground
                    {
                        return true;
                    }
                }
                Page::Drawn(Err(why), _) => panic!("{why}"),
                Page::Opening(_) => {}
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    };
    assert!(drawn_on_ground(ui::Theme::dark().diagram()));
    assert!(drawn_on_ground(ui::Theme::light().diagram()));
}

#[test]
fn an_image_that_is_not_ready_says_that_it_is_opening_only_once_its_blank_time_has_passed() {
    let screen = Screen::new(egui::vec2(400.0, 300.0));
    let page = |time| {
        screen.draw_at(time, Vec::new(), |ui| crate::views::image::opening(ui, 10.0, refresh()))
    };
    assert!(!page(10.0).has("Opening…"));
    assert!(page(10.0 + refresh().as_secs_f64()).has("Opening…"));
}

#[test]
fn an_image_and_an_svg_never_say_that_they_are_opening_while_their_page_is_blank() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
    let (screen, mut app) = window("blank-images", &[("a.png", ""), ("b.svg", svg)]);
    image::RgbaImage::new(3, 2).save(app.root().join("a.png")).unwrap();
    // The clock stands still, so that the page stays blank however long the read and the drawing take.
    let time = screen.ctx.input(|i| i.time);
    for file in ["a.png", "b.svg"] {
        let path = app.at(file);
        app.open(&screen.ctx, &path, true);
        soon(|| {
            let shot = screen.draw_at(time, Vec::new(), |ui| app.draw(ui));
            assert!(!shot.has("Opening…"), "{file}");
            let tab = app.tabs.tab(&path).unwrap();
            !matches!(tab.content, crate::window::TabContent::Loading(..))
        });
    }
}

#[test]
fn a_window_that_shows_an_image_stays_idle() {
    let (screen, mut app) = showing("rest-png", &[], &image::RgbaImage::new(30, 20));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_window_that_shows_an_svg_stays_idle() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><circle cx="100" cy="50" r="40" fill="#fc4"/></svg>"##;
    let (screen, mut app) = opened_in("rest-svg", &[("a.svg", svg)], "a.svg");
    draw_until(&screen, &mut app, |shot| shot.has("200 × 100"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

/// Encodes a white PNG of `width` by `height` pixels.
fn white(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([255; 4]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}

/// Draws `shape` on the PNG `bytes` in red and in `fill`, and returns the pixels that a save writes.
fn marked(
    bytes: &[u8],
    edit: impl FnOnce(&mut Image),
    shape: ui::sketch::Shape,
    fill: Option<egui::Color32>,
) -> image::RgbaImage {
    let mut image = decode(bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    edit(&mut image);
    let style = ui::sketch::Style { width: 2.0, stroke: ui::sketch::COLORS[0], fill };
    image.mark(&shape, style, Marquee::default());
    assert!(image.dirty());
    let written = oriented_pixels(bytes, ImageFormat::Png, &image.changes()).unwrap();
    image::load_from_memory(&written).unwrap().to_rgba8()
}

const MARK_RED: [u8; 4] = [0xe5, 0x48, 0x4d, 255];

#[test]
fn a_rectangle_drawn_on_a_png_is_saved_as_its_outline() {
    let rect = egui::Rect::from_min_max(egui::pos2(10.0, 10.0), egui::pos2(30.0, 20.0));
    let saved = marked(&white(40, 30), |_| {}, ui::sketch::Shape::Rect(rect), None);
    assert_eq!(saved.get_pixel(10, 15).0, MARK_RED);
    assert_eq!(saved.get_pixel(20, 15).0, [255; 4]);
}

#[test]
fn a_filled_oval_drawn_on_a_png_is_saved_with_its_fill() {
    let rect = egui::Rect::from_min_max(egui::pos2(10.0, 10.0), egui::pos2(30.0, 20.0));
    let blue = ui::sketch::COLORS[4];
    let saved = marked(&white(40, 30), |_| {}, ui::sketch::Shape::Oval(rect), Some(blue));
    assert_eq!(saved.get_pixel(20, 15).0, blue.to_srgba_unmultiplied());
    assert_eq!(saved.get_pixel(2, 2).0, [255; 4]);
}

#[test]
fn a_mark_drawn_on_a_turned_image_is_saved_where_it_showed() {
    let line = ui::sketch::Shape::Line(egui::pos2(4.0, 6.0), egui::pos2(20.0, 6.0));
    let turn = |image: &mut Image| _ = image.orient(|o| o.turned(false), Marquee::default());
    let saved = marked(&white(40, 30), turn, line, None);
    assert_eq!(saved.dimensions(), (30, 40));
    assert_eq!(saved.get_pixel(12, 6).0, MARK_RED);
    assert_eq!(saved.get_pixel(12, 20).0, [255; 4]);
}

#[test]
fn an_undo_takes_away_a_mark_and_leaves_the_image_as_its_file() {
    let mut image = decode(&white(40, 30), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let line = ui::sketch::Shape::Line(egui::pos2(4.0, 6.0), egui::pos2(20.0, 6.0));
    image.mark(&line, ui::sketch::Style::default(), Marquee::default());
    assert_eq!(image.marks(), 1);
    image.undo(false, Marquee::default());
    assert_eq!(image.marks(), 0);
    assert!(!image.dirty());
}

#[test]
fn a_webp_or_an_animation_takes_no_mark() {
    let webp = decode(&corner(ImageFormat::WebP), 4096, MAX_ANIMATION_PIXELS).unwrap();
    let animated = decode(&gif(4, 3, &[50, 50]), 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert!(!webp.draws() && !animated.draws());
}

#[test]
fn the_keys_of_the_style_of_marks_run_before_draw_and_escape_ends_drawing() {
    use crate::window::Command;
    let (screen, mut app) = showing("draw", &[], &blue());
    assert!(app.runs(Command::Sketch, On::Shown));
    assert!(app.runs(Command::LineColor, On::Shown));
    app.run_command(&screen.ctx, Command::Sketch, On::Shown);
    frames(&screen, &mut app, vec![Vec::new()]);
    assert!(image_file(&mut app, "a.png").markup.draws());
    keyed(&screen, &mut app, &[egui::Key::Escape], Modifiers::NONE);
    assert!(!image_file(&mut app, "a.png").markup.draws());
}

/// Encodes a white JPEG of `width` by `height` pixels whose EXIF turns it a quarter to the right.
fn sideways_jpeg(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([255; 3]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Jpeg).unwrap();
    // The EXIF orientation 6 shows the photo turned a quarter to the right.
    exif::oriented(bytes.get_ref(), ui::Orientation::default().turned(true)).unwrap()
}

#[test]
fn a_mark_on_a_jpeg_encodes_it_upright_with_its_exif_and_a_save_says_so() {
    let bytes = sideways_jpeg(40, 30);
    let mut image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert_eq!(image.size(), Vec2::new(30.0, 40.0));
    assert!(image.draws() && !image.reencodes());
    let line = ui::sketch::Shape::Line(egui::pos2(2.0, 10.0), egui::pos2(28.0, 10.0));
    let style = ui::sketch::Style { width: 4.0, stroke: ui::sketch::COLORS[0], fill: None };
    image.mark(&line, style, Marquee::default());
    assert!(image.reencodes());
    let written = reencoded(&bytes, &image.changes()).unwrap();
    let saved = decode(&written, 4096, MAX_ANIMATION_PIXELS).unwrap();
    assert_eq!(saved.size(), Vec2::new(30.0, 40.0));
    let pixels = image::load_from_memory(&written).unwrap().to_rgb8();
    assert_eq!(pixels.dimensions(), (30, 40));
    let [r, g, _] = pixels.get_pixel(15, 10).0;
    assert!(r > 180 && g < 120, "{r} {g}");
    // The copied EXIF says the stored pixels are upright.
    let turned = exif::oriented(&written, ui::Orientation::default()).unwrap();
    assert_eq!(turned, written);
}

#[test]
fn a_jpeg_that_is_only_turned_keeps_its_pixels_on_a_save() {
    let mut image = decode(&sideways_jpeg(40, 30), 4096, MAX_ANIMATION_PIXELS).unwrap();
    image.orient(|o| o.turned(false), Marquee::default());
    assert!(image.dirty() && !image.reencodes());
}

#[test]
#[cfg(target_os = "macos")]
fn a_mark_on_a_heic_photo_is_encoded_into_it_by_imageio() {
    let photo = include_bytes!("sample.heic");
    let mut image = heic(photo, 4096).unwrap();
    let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(4.0, 6.0));
    let style = ui::sketch::Style {
        width: 1.0,
        stroke: ui::sketch::COLORS[4],
        fill: Some(ui::sketch::COLORS[4]),
    };
    image.mark(&ui::sketch::Shape::Rect(rect), style, Marquee::default());
    assert!(image.reencodes());
    let folder = folder("heic-mark", &[]);
    let path = folder.join("a.heic");
    std::fs::write(&path, photo).unwrap();
    write_oriented(&path, Rewrite::Orientation, &image.changes()).unwrap();
    let saved = heic(&std::fs::read(&path).unwrap(), 4096).unwrap();
    assert_eq!(saved.size(), Vec2::new(4.0, 6.0));
    let Texels::Decoded(pixels) = &saved.frames[0].texels else { panic!("uploaded") };
    let top = pixels.pixels()[0];
    assert!(top.b() > 200 && top.r() < 60, "{top:?}");
}

#[test]
fn a_save_of_a_marked_jpeg_asks_first_and_saves_once_answered() {
    use crate::window::Command;
    let (screen, mut app) = window("reencode", &[]);
    std::fs::write(app.root().join("a.jpg"), sideways_jpeg(40, 30)).unwrap();
    opened(&screen, &mut app, "a.jpg");
    draw_until(&screen, &mut app, |shot| shot.has("30 × 40"));
    let line = ui::sketch::Shape::Line(egui::pos2(2.0, 10.0), egui::pos2(28.0, 10.0));
    tab_image(&mut app, "a.jpg").mark(&line, ui::sketch::Style::default(), Marquee::default());
    app.run_command(&screen.ctx, Command::Save, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("Save a.jpg?"));
    assert!(tab_image(&mut app, "a.jpg").dirty());
    keyed(&screen, &mut app, &[egui::Key::Enter], Modifiers::NONE);
    until(&screen, &mut app, |app| !app.runs(Command::Save, On::Shown));
    draw_until(&screen, &mut app, |_| true);
    until(&screen, &mut app, |app| app.runs(Command::RotateLeft, On::Shown));
    let saved = image::open(app.root().join("a.jpg")).unwrap().to_rgb8();
    let [r, g, _] = saved.get_pixel(15, 10).0;
    assert!(r > 180 && g < 120, "{r} {g}");
}

#[test]
fn a_stroke_drawn_on_an_svg_is_written_into_its_text_and_undone_from_its_image() {
    use crate::window::Command;
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"600\" viewBox=\"0 0 100 100\">\n  <rect width=\"100\" height=\"100\" fill=\"#fff\"/>\n</svg>\n";
    let (screen, mut app) = opened_in("svg-mark", &[("a.svg", svg)], "a.svg");
    draw_until(&screen, &mut app, |shot| shot.has("600 × 600"));
    // The full image is drawn once the window rests, so the press lands on it.
    crate::testing::assert_window_idle(&screen, &mut app);
    app.run_command(&screen.ctx, Command::Sketch, On::Shown);
    let middle = screen.size / 2.0;
    let (from, to) =
        ((middle + Vec2::new(20.0, 0.0)).to_pos2(), (middle + Vec2::new(180.0, 0.0)).to_pos2());
    frames(&screen, &mut app, ui::testing::drag_frames(from, to));
    frames(&screen, &mut app, vec![vec![ui::testing::button(to, false)]]);
    let text = String::from(app.text("a.svg").doc.text());
    assert!(text.contains("  <polyline points=") && text.ends_with("/>\n</svg>\n"), "{text}");
    undo(&screen, &mut app, false);
    assert_eq!(String::from(app.text("a.svg").doc.text()), svg);
}

#[test]
fn a_mermaid_diagram_takes_no_mark() {
    use crate::window::Command;
    let (screen, mut app) =
        opened_in("mermaid-mark", &[("a.mmd", "graph TD\n  A --> B\n")], "a.mmd");
    draw_until(&screen, &mut app, |shot| shot.has(ui::icon::MAGNIFYING_GLASS_PLUS));
    assert!(!app.runs(Command::Sketch, On::Shown));
}

#[test]
fn a_mark_that_is_moved_or_deleted_before_a_save_comes_back_with_an_undo() {
    let bytes = white(40, 30);
    let written = |image: &Image| {
        let written = oriented_pixels(&bytes, ImageFormat::Png, &image.changes()).unwrap();
        image::load_from_memory(&written).unwrap().to_rgba8()
    };
    let mut image = decode(&bytes, 4096, MAX_ANIMATION_PIXELS).unwrap();
    let line = ui::sketch::Shape::Line(egui::pos2(4.0, 6.0), egui::pos2(20.0, 6.0));
    let style = ui::sketch::Style { width: 2.0, stroke: ui::sketch::COLORS[0], fill: None };
    image.mark(&line, style, Marquee::default());
    let moved = ui::sketch::Shape::Line(egui::pos2(4.0, 26.0), egui::pos2(20.0, 26.0));
    image.remark(0, Some(ui::sketch::Mark { shape: moved, style }), Marquee::default());
    let pixels = written(&image);
    assert_eq!((pixels.get_pixel(10, 6).0, pixels.get_pixel(10, 26).0), ([255; 4], MARK_RED));
    image.remark(0, None, Marquee::default());
    assert_eq!(image.marks(), 0);
    image.undo(false, Marquee::default());
    image.undo(false, Marquee::default());
    assert_eq!(image.marks(), 1);
    assert_eq!(written(&image).get_pixel(10, 6).0, MARK_RED);
}

#[test]
fn a_click_on_a_shape_of_an_svg_selects_it_and_backspace_deletes_it_from_the_text() {
    use crate::window::Command;
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"600\" viewBox=\"0 0 100 100\">\n  <circle cx=\"50\" cy=\"50\" r=\"45\" fill=\"#7aa7d8\"/>\n</svg>\n";
    let (screen, mut app) = opened_in("svg-select", &[("a.svg", svg)], "a.svg");
    draw_until(&screen, &mut app, |shot| shot.has("600 × 600"));
    crate::testing::assert_window_idle(&screen, &mut app);
    app.run_command(&screen.ctx, Command::Sketch, On::Shown);
    // The circle covers most of the image, which is centered right of the sidebar.
    let center = (screen.size / 2.0).to_pos2();
    let click = |pressed| ui::testing::button(center, pressed);
    frames(
        &screen,
        &mut app,
        vec![vec![egui::Event::PointerMoved(center)], vec![click(true)], vec![click(false)]],
    );
    keyed(&screen, &mut app, &[egui::Key::Backspace], Modifiers::NONE);
    let text = String::from(app.text("a.svg").doc.text());
    assert_eq!(
        text,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"600\" viewBox=\"0 0 100 100\">\n</svg>\n"
    );
    undo(&screen, &mut app, false);
    assert_eq!(String::from(app.text("a.svg").doc.text()), svg);
}

#[test]
fn an_svg_of_groups_nested_to_the_readers_limit_draws_in_a_job() {
    let groups = |count: usize| {
        let (open, close) = (r#"<g opacity="0.9">"#.repeat(count), "</g>".repeat(count));
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{open}<path d="M0 0L9 9L0 9"/>{close}</svg>"#
        )
    };
    for (count, drawn) in [(1000, true), (100_000, false)] {
        let text = groups(count);
        let mut work = work::Work::start(&egui::Context::default(), None, move |job| {
            job.send(Svg::parse(&text, None).and_then(|svg| svg.draw(1.0, 100)).is_ok());
            Ok(())
        });
        assert_eq!(work.wait(std::time::Duration::from_secs(60)), Some(drawn), "{count}");
    }
}
