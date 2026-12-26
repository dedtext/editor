//! The app's icon in the Dock.
//!
//! The badge counts the terminals whose bell rang while their tab was not seen, over every window. A new bell bounces
//! the icon once while another app is active. Off the main thread, as in a test, the icon does not change.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::system::work;

/// The count of each window, and the sum that the badge shows.
static COUNTS: Mutex<(BTreeMap<u64, usize>, usize)> = Mutex::new((BTreeMap::new(), 0));

/// Reports how many terminals of `window` are `ringing`, and bounces the icon where one `rang` just now.
pub fn attend(window: egui::Id, ringing: usize, rang: bool) {
    let mut counts = work::lock(&COUNTS);
    let (each, shown) = &mut *counts;
    match ringing {
        0 => each.remove(&window.value()),
        _ => each.insert(window.value(), ringing),
    };
    let total: usize = each.values().sum();
    let changed = std::mem::replace(shown, total) != total;
    drop(counts);
    show(changed.then_some(total), rang);
}

#[cfg(target_os = "macos")]
fn show(total: Option<usize>, rang: bool) {
    use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
    use objc2_foundation::NSString;
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    if let Some(total) = total {
        let label = (total > 0).then(|| NSString::from_str(&total.to_string()));
        app.dockTile().setBadgeLabel(label.as_deref());
    }
    if rang && !app.isActive() {
        app.requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
    }
}

#[cfg(not(target_os = "macos"))]
fn show(_: Option<usize>, _: bool) {}
