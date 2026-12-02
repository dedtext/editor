//! The day of the local calendar.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// The app's icon on the macOS grid.
const EDITOR: &[u8] = include_bytes!("../../icon/editor.png");

/// The app's icon at Hallowtide.
const CUTE: &[u8] = include_bytes!("../../icon/cute.png");

/// A day of the local calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Day {
    /// Whether the day falls in Hallowtide.
    pub fn is_hallowtide(self) -> bool {
        matches!((self.month, self.day), (10, 31) | (11, 1 | 2))
    }
}

/// Reads the system clock in seconds since the Unix epoch.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Reads the local day at `secs` since the Unix epoch.
///
/// A change of the clock for daylight saving makes the seconds left an hour off. A caller that waits for the next day
/// therefore reads the day again once the wait is over.
pub fn day_at(secs: u64) -> (Day, u64) {
    let tm = local_time(secs);
    let day =
        Day { year: tm.tm_year + 1900, month: (tm.tm_mon + 1) as u32, day: tm.tm_mday as u32 };
    let past = (tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec).clamp(0, 86_399) as u64;
    (day, 86_400 - past)
}

/// Converts `secs` since the Unix epoch to the local calendar time.
pub fn local_time(secs: u64) -> libc::tm {
    let secs = secs as libc::time_t;
    // SAFETY: a zeroed `tm` is a valid value of its plain integer fields and its null zone pointer.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: the call reads `secs` and writes only `tm`, both live for the call.
    #[cfg(unix)]
    unsafe {
        libc::localtime_r(&secs, &mut tm)
    };
    // SAFETY: the call reads `secs` and writes only `tm`, both live for the call.
    #[cfg(windows)]
    unsafe {
        libc::localtime_s(&mut tm, &secs)
    };
    tm
}

/// Decodes the app's icon for a day that is in Hallowtide or not.
///
/// The icon of a macOS bundle outside Hallowtide is empty, so that the Dock draws the bundle's own icon.
///
/// An icon that does not decode is empty, so that the system's icon of a bare executable shows and not egui's.
pub fn icon(hallowtide: bool) -> egui::IconData {
    #[cfg(target_os = "macos")]
    if !hallowtide && super::finder::in_bundle() {
        return egui::IconData::default();
    }
    let png = if hallowtide { CUTE } else { EDITOR };
    eframe::icon_data::from_png_bytes(png).unwrap_or_default()
}

/// Changes the icon of the running app.
pub fn show_icon(ctx: &egui::Context, icon: egui::IconData) {
    #[cfg(target_os = "macos")]
    dock_icon(&icon);
    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(icon))));
}

/// Puts `icon` in the Dock, or the bundle's own icon where `icon` is empty.
#[cfg(target_os = "macos")]
fn dock_icon(icon: &egui::IconData) {
    use objc2_app_kit::{NSApplication, NSBitmapFormat};
    use objc2_foundation::NSSize;
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    if icon.is_empty() {
        // SAFETY: AppKit takes no image as a request for the bundle's icon.
        return unsafe { app.setApplicationIconImage(None) };
    }
    let size = NSSize::new(icon.width.into(), icon.height.into());
    let pixels = [icon.width as usize, icon.height as usize];
    let format = NSBitmapFormat::AlphaNonpremultiplied;
    let Some(image) = super::desktop::ns_image(&icon.rgba, pixels, format, size) else { return };
    // SAFETY: The image is a whole picture that the app keeps for its icon.
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(month: u32, day: u32) -> Day {
        Day { year: 2026, month, day }
    }

    #[test]
    fn hallowtide_runs_from_all_hallows_eve_to_all_souls_day() {
        let days =
            [day(10, 30), day(10, 31), day(11, 1), day(11, 2), day(11, 3), day(12, 31), day(1, 1)];
        let hallowtide: Vec<bool> = days.iter().map(|d| d.is_hallowtide()).collect();
        assert_eq!(hallowtide, [false, true, true, true, false, false, false]);
    }

    #[test]
    fn a_local_day_ends_within_a_day() {
        let (_, left) = day_at(now());
        assert!((1..=86_400).contains(&left));
    }

    #[test]
    fn both_icons_decode() {
        assert!(icon(true).width > 0 && icon(false).width > 0);
        assert_ne!(icon(true).rgba, icon(false).rgba);
    }
}
