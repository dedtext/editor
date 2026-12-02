//! The webviews of a build without them.

use raw_window_handle::HasWindowHandle;

pub(crate) fn place(_: &egui::Context, _: Option<&impl HasWindowHandle>, _: std::time::Duration) {}

pub(crate) fn close_all() {}

pub(crate) fn close_viewport(_: egui::ViewportId) {}

pub(crate) fn any_visible(_: &egui::Context) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use crate::filetype::Kind;
    use crate::testing::{draw_until, opened_in};

    #[test]
    fn a_pdf_a_sound_and_a_video_show_their_bytes() {
        for name in ["a.pdf", "a.mp3", "a.mp4"] {
            let (screen, mut app) = opened_in("webview-off", &[(name, "%PDF-1.7\n")], name);
            draw_until(&screen, &mut app, |shot| {
                shot.texts.iter().any(|text| text.text.contains("%PDF-1.7"))
            });
        }
    }

    #[test]
    fn an_html_file_has_no_preview() {
        assert!(Kind::Html.filetype().preview.is_none());
    }
}
