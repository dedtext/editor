//! A picture of a webview as the webview draws the page.
//!
//! The system's webview takes the picture off the frame, and hands it back on the main thread. A platform without a
//! way to take one hands back nothing, and the page is hidden under the popup instead.

use egui::ColorImage;

/// Takes a picture of `webview` and hands it to `done` on the main thread.
#[cfg(target_os = "macos")]
pub(super) fn take(webview: &wry::WebView, done: impl FnOnce(Option<ColorImage>) + 'static) {
    use std::cell::Cell;

    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use wry::WebViewExtMacOS;

    let done = Cell::new(Some(done));
    let handler = block2::RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
        // SAFETY: WebKit passes the picture, or null where it failed, for the length of this call.
        let pixels = unsafe { image.as_ref() }.and_then(pixels);
        if let Some(done) = done.take() {
            done(pixels);
        }
    });
    // SAFETY: the view is alive, no configuration asks for the visible part at its own scale, and WebKit retains the
    // handler until the handler runs.
    unsafe { webview.webview().takeSnapshotWithConfiguration_completionHandler(None, &handler) };
}

/// Reads the pixels of `image` at its own size.
#[cfg(target_os = "macos")]
fn pixels(image: &objc2_app_kit::NSImage) -> Option<ColorImage> {
    use objc2_core_graphics::CGImage;

    // SAFETY: a null rectangle asks for the image at its own size, with no context and no hints.
    let image =
        unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    let size = [CGImage::width(Some(&image)), CGImage::height(Some(&image))];
    crate::media::codecs::imageio::pixels(&image, size).ok()
}

/// Takes a picture of `webview` and hands it to `done` on the main thread.
#[cfg(target_os = "linux")]
pub(super) fn take(webview: &wry::WebView, done: impl FnOnce(Option<ColorImage>) + 'static) {
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    use wry::WebViewExtUnix;

    let none = None::<&webkit2gtk::gio::Cancellable>;
    webkit2gtk::WebView::snapshot(
        &webview.webview(),
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        none,
        move |surface| done(surface.ok().and_then(pixels)),
    );
}

/// Reads the pixels of a picture that WebKitGTK took.
#[cfg(target_os = "linux")]
fn pixels(surface: gtk::cairo::Surface) -> Option<ColorImage> {
    let mut image = gtk::cairo::ImageSurface::try_from(surface).ok()?;
    let (width, height, stride) = (image.width(), image.height(), image.stride());
    let [width, height, stride] = [width, height, stride].map(|n| usize::try_from(n).unwrap_or(0));
    if width == 0 || height == 0 {
        return None;
    }
    let data = image.data().ok()?;
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in data.chunks(stride).take(height) {
        for pixel in row.as_chunks::<4>().0.iter().take(width) {
            let argb = u32::from_ne_bytes(*pixel);
            let [a, r, g, b] = argb.to_be_bytes();
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some(ColorImage::from_rgba_premultiplied([width, height], &rgba))
}

/// Hands `done` nothing.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn take(_: &wry::WebView, done: impl FnOnce(Option<ColorImage>) + 'static) {
    done(None);
}
