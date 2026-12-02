//! An audio or video file played in its tab by the system's webview.
//!
//! A file that the platform cannot play shows its bytes instead, as Show as Hex does, because the page asks for them.

use std::path::Path;

use dissect::magic;
use egui::Ui;

use crate::views::file::dot;
use crate::views::web::{Page, Site, address, asset_url, encode_query, mime};
use crate::views::{FileCtx, FileView, Opener, View};
use crate::window::fit::{Fit, fit};
use crate::window::{Command, Effect};

pub(crate) static OPENER: Opener = Opener { open, verb: "play" };

/// Opens a player of the file at `file`, reading only the head of the file.
fn open(file: &Path, ctx: &crate::window::OpenCtx) -> crate::views::file::FileOpen {
    let metadata = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("it is not a file".into());
    }
    let head = head(file).unwrap_or_default();
    let format = magic::name(&head, metadata.len());
    let path = crate::workspace::FilePath::from(file).to_string();
    let mime = mime(&path);
    let frame = mime.starts_with("video/").then(|| crate::media::frame::size(file)).flatten();
    let start = start(&address(file), mime, frame);
    let site = Site::new(ctx.ctx, start, file.to_path_buf(), ASSETS);
    let room = match mime.starts_with("audio/") {
        true => Some(Fit::Page(AUDIO_PAGE)),
        false => frame.map(|[w, h]| Fit::Picture(egui::Vec2::new(w as f32, h as f32))),
    };
    Ok(Box::new(Player { page: Page::new(site), format, room, applied: String::new() }))
}

/// The page of a sound's waveform and controls, in points.
const AUDIO_PAGE: egui::Vec2 = egui::Vec2::new(512.0, 144.0);

/// Reads up to the first [`magic::HEAD`] bytes of `file`.
fn head(file: &Path) -> std::io::Result<Vec<u8>> {
    let mut head = vec![0; magic::HEAD];
    let read = crate::document::doc::read_up_to(&mut std::fs::File::open(file)?, &mut head)?;
    head.truncate(read);
    Ok(head)
}

/// Addresses a player of the `mime` file at `url`.
///
/// The size of a video's picture lets the page give the player its shape before the video loads.
fn start(url: &str, mime: &str, frame: Option<[u32; 2]>) -> String {
    let kind = if mime.starts_with("audio/") { "audio" } else { "video" };
    let frame = frame.map(|[w, h]| format!("&width={w}&height={h}")).unwrap_or_default();
    format!(
        "{}?file={}&type={}&kind={kind}{frame}",
        asset_url("player.html"),
        encode_query(url),
        encode_query(mime)
    )
}

/// The page that plays a file.
struct Player {
    page: Page,
    /// The format that the head of the file names, such as "MPEG-4".
    format: Option<String>,
    /// The room that the player needs in a window that it opens alone in.
    room: Option<Fit>,
    /// The script that the page ran last.
    applied: String,
}

impl Player {
    /// Hands the page the colors of the window's theme, now and after every load.
    fn look(&mut self, ui: &Ui) {
        let theme = ui::theme(ui);
        let scheme = if ui.visuals().dark_mode { "dark" } else { "light" };
        let script = format!(
            "window.dedLook = {{ scheme: \"{scheme}\", ground: \"{}\", text: \"{}\", accent: \"{}\" }}; \
             window.dedApply?.();",
            css(theme.bg),
            css(ui.visuals().text_color()),
            css(theme.accent)
        );
        if script != self.applied {
            self.page.set_script(script.clone());
            self.applied = script;
        }
    }
}

/// Writes `color` as a CSS color.
fn css(color: egui::Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

impl FileView for Player {
    /// Shows the bytes of the file in place of the player where the page cannot play the file.
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect> {
        self.look(ui);
        let page = ui.available_rect_before_wrap().size();
        fit(ctx.shared, ui, ctx.path, page, self.room);
        self.page.show(ui, ctx.page_keys);
        let messages = self.page.take_messages();
        let unplayable = messages.iter().any(|message| message == "unplayable");
        unplayable.then_some(Effect::Command(Command::ShowHex)).into_iter().collect()
    }

    fn format(&self) -> Option<&str> {
        self.format.as_deref()
    }
}

impl View for Player {
    fn status(&mut self, ui: &mut Ui) {
        if let Some(why) = self.page.failure() {
            dot(ui);
            ui::danger(ui, &format!("Could not show it: {why}"));
        }
    }
}

/// The files of the player.
const ASSETS: &[(&str, &[u8])] = &[("player.html", include_bytes!("player.html"))];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{bare, folder, movie, window_sizes};
    use crate::window::OpenCtx;
    use crate::workspace::FilePath;

    /// Opens `name` as the only tab of a window of no folders, and gives the sizes that the window asks for.
    fn sizes_alone(test: &str, name: &str, bytes: &[u8]) -> Vec<egui::Vec2> {
        let loose = folder(test, &[]);
        std::fs::write(loose.join(name), bytes).unwrap();
        let (screen, mut app) = bare(&loose);
        let path = FilePath::from(&*loose.join(name));
        app.open(&screen.ctx, &path, true);
        window_sizes(&screen, &mut app, &path)
    }

    #[test]
    fn a_video_opened_in_a_window_of_no_folders_fits_the_window_to_it_once() {
        let sizes = sizes_alone("fit-video", "a.mp4", &movie(640, 360));
        assert_eq!(sizes.len(), 1, "{sizes:?}");
        assert!(sizes[0].x >= 640.0 && sizes[0].x < 680.0 && sizes[0].y > 360.0, "{sizes:?}");
    }

    #[test]
    fn an_audio_file_opened_in_a_window_of_no_folders_fits_a_small_window_around_its_player() {
        let sizes = sizes_alone("fit-audio", "a.wav", b"RIFF\x24\0\0\0WAVEfmt ");
        assert_eq!(sizes.len(), 1, "{sizes:?}");
        assert!(sizes[0].x >= AUDIO_PAGE.x && sizes[0].x < AUDIO_PAGE.x + 40.0, "{sizes:?}");
        assert!(sizes[0].y > AUDIO_PAGE.y && sizes[0].y < AUDIO_PAGE.y + 120.0, "{sizes:?}");
    }

    #[test]
    fn an_audio_file_plays_in_an_audio_player_and_the_rest_in_a_video_player() {
        let url = "ded://localhost/w/a b.mp3";
        let audio = start(url, "audio/mpeg", None);
        assert!(audio.contains("/.ded/player.html?file=ded%3A%2F%2Flocalhost%2Fw%2Fa%20b.mp3"));
        assert!(audio.ends_with("&type=audio%2Fmpeg&kind=audio"));
        assert!(start(url, "video/quicktime", None).ends_with("&kind=video"));
    }

    #[test]
    fn a_video_of_a_known_size_hands_the_page_its_size() {
        let video = start("ded://localhost/a.mp4", "video/mp4", Some([1920, 1080]));
        assert!(video.ends_with("&kind=video&width=1920&height=1080"));
    }

    #[test]
    fn a_media_file_opens_and_names_its_format_and_a_folder_does_not() {
        let ctx = egui::Context::default();
        let mut flac = b"fLaC\x80\x00\x00\x22".to_vec();
        flac.extend([0; 34]);
        let file = crate::testing::file("a.flac", &flac);
        let open_ctx = OpenCtx { label: "a.flac", max_side: 1024, ctx: &ctx };
        let view = open(&file, &open_ctx).unwrap();
        assert!(view.format().is_some_and(|format| format.contains("FLAC")), "{:?}", view.format());
        assert!(open(file.parent().unwrap(), &open_ctx).is_err());
    }

    #[test]
    fn audio_and_video_files_open_in_the_player() {
        use crate::filetype::Kind;
        for name in ["a.mp3", "a.FLAC", "a.opus", "a.m4a", "a.mp4", "a.mov", "a.webm"] {
            let kind = Kind::detect(&crate::workspace::FilePath::from(name), "");
            let opener = kind.and_then(|kind| kind.filetype().opener);
            assert!(opener.is_some_and(|opener| std::ptr::eq(opener, &OPENER)), "{name}");
        }
    }

    #[test]
    fn the_player_page_is_served_whole() {
        let (bytes, compressed) = crate::views::web::asset(ASSETS, "player.html").unwrap();
        assert!(!compressed && bytes.starts_with(b"<!DOCTYPE html>"));
    }
}
