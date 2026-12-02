use std::path::{Path, PathBuf};

use super::serve::{
    SLICE, Span, decode, encode, local_file, mime, on_editor_origin, read_file, slice, span, web,
};
use super::*;

fn site(root: &str) -> Site {
    Site::new(&egui::Context::default(), address(Path::new("/w/a.html")), PathBuf::from(root), &[])
}

#[test]
fn a_file_is_addressed_by_its_path_on_the_editors_origin() {
    let url = address(Path::new("/work/my page.html"));
    assert!(on_editor_origin(&url));
    assert!(url.ends_with("/work/my%20page.html"));
}

#[test]
fn an_address_decodes_back_to_its_file() {
    let file = if cfg!(windows) { "C:/work/naïve #1.html" } else { "/work/naïve #1.html" };
    let url = address(Path::new(file));
    let path = url.split_once("://").map(|(_, rest)| rest).unwrap();
    let path = &path[path.find('/').unwrap()..];
    assert_eq!(local_file(path), Some(PathBuf::from(file)));
}

#[test]
fn an_address_that_climbs_out_of_its_folder_reaches_no_file() {
    assert_eq!(local_file("/work/../etc/passwd"), None);
    assert_eq!(local_file("/work/%2E%2E/etc/passwd"), None);
}

#[test]
fn a_bad_escape_stays_as_it_is() {
    assert_eq!(decode("100%"), Some("100%".into()));
    assert_eq!(decode("%zz"), Some("%zz".into()));
    assert_eq!(decode("%+5"), Some("%+5".into()));
    assert_eq!(encode("a b"), "a%20b");
}

#[test]
fn an_asset_and_a_query_are_encoded_whole() {
    assert!(asset_url("viewer.html").ends_with("/.ded/viewer.html"));
    assert_eq!(encode_query("ded://localhost/a b.pdf"), "ded%3A%2F%2Flocalhost%2Fa%20b.pdf");
}

#[test]
fn the_web_and_mail_open_in_the_browser() {
    assert!(web("https://example.com"));
    assert!(web("MAILTO:someone@example.com"));
    assert!(!web(&address(Path::new("/w/b.html"))));
    assert!(!web("file:///etc/passwd"));
}

#[test]
fn a_page_goes_to_the_web_only_once_trusted() {
    let site = site("/w");
    assert!(navigates(&site, &address(Path::new("/w/b.html"))));
    assert!(navigates(&site, "about:blank"));
    assert!(!navigates(&site, "https://example.com/frame"));
    assert!(!navigates(&site, "file:///etc/passwd"));
    site.trusted.store(true, Ordering::Relaxed);
    assert!(navigates(&site, "https://example.com/frame"));
    assert!(!navigates(&site, "file:///etc/passwd"));
}

#[test]
fn a_file_is_served_as_its_type() {
    assert_eq!(mime("/a/Page.HTML"), "text/html; charset=utf-8");
    assert_eq!(mime("/a/doc.pdf"), "application/pdf");
    assert_eq!(mime("/a/module.mjs"), "text/javascript; charset=utf-8");
    assert_eq!(mime("/a/Makefile"), "application/octet-stream");
    assert_eq!(mime("/a/clip.MOV"), "video/quicktime");
    assert_eq!(mime("/a/song.flac"), "audio/flac");
    assert_eq!(mime("/a/song.m4a"), "audio/mp4");
}

#[test]
fn a_range_asks_for_its_bytes_and_a_bad_header_asks_for_the_whole_file() {
    assert_eq!(span(None, 100), Span::Whole);
    assert_eq!(span(Some("bytes=0-1"), 100), Span::Part(0..2));
    assert_eq!(span(Some("bytes=10-"), 100), Span::Part(10..100));
    assert_eq!(span(Some("bytes=-30"), 100), Span::Part(70..100));
    assert_eq!(span(Some("bytes=-300"), 100), Span::Part(0..100));
    assert_eq!(span(Some("bytes=90-200"), 100), Span::Part(90..100));
    assert_eq!(span(Some("bytes=5-9, 20-30"), 100), Span::Part(5..10));
    assert_eq!(span(Some("bytes=9-5"), 100), Span::Whole);
    assert_eq!(span(Some("items=0-1"), 100), Span::Whole);
    assert_eq!(span(Some("bytes=x-"), 100), Span::Whole);
}

#[test]
fn a_range_past_the_end_cannot_be_satisfied() {
    assert_eq!(span(Some("bytes=100-"), 100), Span::Unsatisfiable);
    assert_eq!(span(Some("bytes=-0"), 100), Span::Unsatisfiable);
    assert_eq!(span(Some("bytes=0-"), 0), Span::Unsatisfiable);
}

#[test]
fn a_range_of_a_large_file_is_cut_to_one_slice() {
    let len = 10 * SLICE;
    assert_eq!(span(Some("bytes=0-"), len), Span::Part(0..SLICE));
    assert_eq!(span(Some("bytes=5-"), len), Span::Part(5..5 + SLICE));
    assert_eq!(span(Some(&format!("bytes=0-{len}")), len), Span::Part(0..SLICE));
}

fn header(response: &wry::http::Response<std::borrow::Cow<'static, [u8]>>, name: &str) -> String {
    let value = response.headers().get(name).map(|value| value.to_str().unwrap());
    value.unwrap_or_default().to_string()
}

#[test]
fn a_file_answers_a_range_with_only_its_bytes() {
    let file = crate::testing::file("a.mp4", b"0123456789");
    let part = read_file(&file, Some("bytes=2-4"), "video/mp4", None);
    assert_eq!(part.status(), wry::http::StatusCode::PARTIAL_CONTENT);
    assert_eq!(&part.body()[..], b"234");
    assert_eq!(header(&part, "content-range"), "bytes 2-4/10");
    assert_eq!(header(&part, "content-length"), "3");
    assert_eq!(header(&part, "accept-ranges"), "bytes");
    let whole = read_file(&file, None, "video/mp4", None);
    assert_eq!(whole.status(), wry::http::StatusCode::OK);
    assert_eq!(&whole.body()[..], b"0123456789");
    assert_eq!(header(&whole, "accept-ranges"), "bytes");
    let past = read_file(&file, Some("bytes=10-"), "video/mp4", None);
    assert_eq!(past.status(), wry::http::StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(header(&past, "content-range"), "bytes */10");
    let missing = read_file(&file.with_file_name("b.mp4"), Some("bytes=0-"), "video/mp4", None);
    assert_eq!(missing.status(), wry::http::StatusCode::NOT_FOUND);
}

#[test]
fn the_overlaid_text_answers_a_range_with_only_its_bytes() {
    let part = slice(b"hello world", Some("bytes=-5"), "text/plain", None);
    assert_eq!(part.status(), wry::http::StatusCode::PARTIAL_CONTENT);
    assert_eq!(&part.body()[..], b"world");
    assert_eq!(header(&part, "content-range"), "bytes 6-10/11");
}

#[test]
fn a_dropped_page_is_closed_on_the_next_frame() {
    let page = Page::new(site("/w"));
    page.reload();
    let id = page.id;
    assert!(HOST.with_borrow(|host| host.pages.contains_key(&id)));
    drop(page);
    assert!(lock(&CLOSED).contains(&id));
}

#[test]
fn closing_the_window_drops_every_page() {
    let page = Page::new(site("/w"));
    page.reload();
    close_all();
    assert!(HOST.with_borrow(|host| host.pages.is_empty()));
}

#[test]
fn a_reload_asked_for_while_the_pages_are_out_of_the_host_is_kept() {
    let page = Page::new(site("/w"));
    page.reload();
    let mut pages = HOST.with_borrow_mut(|host| std::mem::take(&mut host.pages));
    pages.values_mut().for_each(|entry| entry.reload = false);
    page.reload();
    give_back(pages);
    assert!(HOST.with_borrow(|host| host.pages.get(&page.id).is_some_and(|entry| entry.reload)));
}

#[test]
fn a_page_that_crashes_twice_within_its_patience_stops_loading() {
    let ctx = egui::Context::default();
    let site =
        Site::browsing(&ctx, "https://example.com/".into(), std::time::Duration::from_secs(60));
    site.crash();
    assert!(site.crashed.load(Ordering::Relaxed) && !site.gave_up.load(Ordering::Relaxed));
    site.crash();
    assert!(site.gave_up.load(Ordering::Relaxed));
}

#[test]
fn a_page_that_crashes_again_after_its_patience_loads_again() {
    let site = Site::browsing(
        &egui::Context::default(),
        "https://example.com/".into(),
        Default::default(),
    );
    site.crash();
    site.crash();
    assert!(!site.gave_up.load(Ordering::Relaxed));
}

#[test]
fn a_hidden_webview_lies_outside_the_window_at_the_size_it_was_shown() {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(8000.0, 5000.0));
    let shown = pixels(window, 2.0);
    let hidden = outside(shown);
    assert_eq!(hidden.size, shown.size);
    let left = hidden.position.to_physical::<i32>(2.0).x;
    let width = hidden.size.to_physical::<i32>(2.0).width;
    assert!(left + width < 0);
}
