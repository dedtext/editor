//! What the platform's menu bar offers, and what it queues for the next frame.
//!
//! The bar's items are the commands of [`super::commands::COMMANDS`] by their names and first shortcuts. Each is enabled while the
//! command [`Window::runs`] on the file shown, and runs through [`Window::run_command`] as the command's key would.
//! A click of an item, or the press of its key, which the bar takes from egui while the item is enabled, is queued.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "only AppKit draws the menu bar"))]

use egui::{Event, Key, KeyboardShortcut, Modifiers, ViewportCommand};

use super::{Command, On, Root, primary};
use crate::system::work;

/// The titles of the bar's menus.
pub(crate) const MENUS: [&str; 4] = ["File", "Edit", "View", "Window"];

/// Splits the menu `title` into groups between its rules.
pub(crate) fn groups(title: &str) -> Vec<Vec<Command>> {
    let mut items: Vec<_> = (Command::ALL.iter())
        .filter_map(|&a| a.spec().menu.filter(|m| m.0 == title).map(|m| (m.1, a)))
        .collect();
    items.sort_by_key(|item| item.0);
    items
        .chunk_by(|a, b| a.0 / 10 == b.0 / 10)
        .map(|group| group.iter().map(|i| i.1).collect())
        .collect()
}

/// The commands that only their keys run.
///
/// The keys of a mark's style open a picker under the key in the tab band.
pub(crate) const KEYS_ONLY: [Command; 4] =
    [Command::FocusFileTree, Command::LineWidth, Command::LineColor, Command::FillColor];

/// The commands that only the palette offers.
pub(crate) const PALETTE_ONLY: [Command; 5] = [
    Command::ForgetTrust,
    Command::TrustFile,
    Command::TrustFolder,
    Command::OpenSettings,
    Command::ChangeShortcuts,
];

/// The commands that only a tab's menu offers, because the tab that they act on is never the one with the keys.
pub(crate) const TAB_ONLY: [Command; 1] = [Command::DockTab];

/// The commands that the app's own menu offers on macOS.
pub(crate) const APP: [Command; 1] = [Command::Settings];

/// The commands that only a row's menu offers.
pub(crate) fn rows_only() -> impl Iterator<Item = Command> {
    // The window also offers the commands of the menu's first groups, New File… to Open Diff.
    crate::features::files::explorer::MENU[2..].iter().copied().flatten().copied()
}

/// Describes the item of `command` by its title, place and key.
pub(crate) fn item(command: Command) -> (&'static str, usize, Option<KeyboardShortcut>) {
    (command.spec().name, command as usize, command.keys().first().copied())
}

/// The items of the bar beyond the commands.
///
/// Each item is the command that it sends the window, or else the press of its key, which the frame takes as typed.
/// The last field is the item's group within its menu, and a rule parts two neighbors of different groups.
pub(crate) const STANDARD: [(&str, &str, KeyboardShortcut, Option<ViewportCommand>, u8); 7] = [
    ("Edit", "Undo", primary(Modifiers::NONE, Key::Z), None, 0),
    ("Edit", "Redo", primary(Modifiers::SHIFT, Key::Z), None, 0),
    ("Edit", "Cut", primary(Modifiers::NONE, Key::X), Some(ViewportCommand::RequestCut), 1),
    ("Edit", "Copy", primary(Modifiers::NONE, Key::C), Some(ViewportCommand::RequestCopy), 1),
    ("Edit", "Paste", primary(Modifiers::NONE, Key::V), Some(ViewportCommand::RequestPaste), 1),
    ("Edit", "Select All", primary(Modifiers::NONE, Key::A), None, 1),
    // The window's close, which asks first while a file has unsaved changes.
    ("App", "Quit", primary(Modifiers::NONE, Key::Q), Some(ViewportCommand::Close), 0),
];

/// The requests of the bar for the next frame, and what the last frame enabled in it.
#[derive(Clone, Default)]
pub(crate) struct BarState {
    /// The commands clicked, or pressed by their keys.
    pub(crate) clicks: Vec<Command>,
    /// The presses of the standard items' keys.
    pub(crate) presses: Vec<Event>,
    pub(crate) viewport: Vec<ViewportCommand>,
    pub(crate) enabled: Vec<Command>,
    /// Whether a field waits for a chord.
    pub(crate) listening: bool,
    /// The commands that apply to the file shown.
    pub(crate) visible: Vec<Command>,
    /// The titles of Undo and Redo.
    pub(crate) undo_titles: [String; 2],
    /// The title of Reopen Closed Window.
    pub(crate) reopen_title: String,
    /// The recents of File ▸ Open Recent.
    pub(crate) recents: std::sync::Arc<crate::features::recents::Offered>,
    /// The items of Open Recent clicked.
    pub(crate) recent_clicks: Vec<Option<usize>>,
}

/// The item of a recent in File ▸ Open Recent.
pub(crate) type RecentItem = (String, bool);

/// Lists the items of File ▸ Open Recent in the [`BarState`] of `ctx`.
pub(crate) fn recent_items(ctx: &egui::Context) -> Vec<RecentItem> {
    use crate::features::recents::Recent;
    queue_key(ctx, |queued| {
        let item = |recent: &Recent| (recent.name(), matches!(recent, Recent::Workspace(_)));
        queued.recents.all().map(item).collect()
    })
}

/// Changes the [`BarState`] of the window that draws in `ctx` now.
pub(crate) fn queue<R>(ctx: &egui::Context, change: impl FnOnce(&mut BarState) -> R) -> R {
    let bar = ui::window_id(ctx, "bar");
    ctx.data_mut(|d| change(d.get_temp_mut_or_default(bar)))
}

/// The viewport of the window that last had the keys. The menu bar works on that window.
static KEY_VIEWPORT: std::sync::Mutex<egui::ViewportId> =
    std::sync::Mutex::new(egui::ViewportId::ROOT);

/// Whether the menu's Quit asks every window to close.
pub(crate) static QUIT_ALL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Reads the viewport of the window that the menu bar works on.
pub(crate) fn key_viewport() -> egui::ViewportId {
    *work::lock(&KEY_VIEWPORT)
}

/// Points the menu bar at the window in ROOT after the window of `viewport` has gone.
pub(crate) fn forget_key(viewport: egui::ViewportId) {
    let mut key = work::lock(&KEY_VIEWPORT);
    if *key == viewport {
        *key = egui::ViewportId::ROOT;
    }
}

/// Changes the [`BarState`] of the window that the menu bar works on. The menu calls it between frames.
pub(crate) fn queue_key<R>(ctx: &egui::Context, change: impl FnOnce(&mut BarState) -> R) -> R {
    let bar = ui::window_id_of(ctx, key_viewport(), "bar");
    ctx.data_mut(|d| change(d.get_temp_mut_or_default(bar)))
}

/// Queues the standard item at `at` of [`STANDARD`] for the window that the menu bar works on.
pub(crate) fn standard(ctx: &egui::Context, at: usize) {
    let Some((_, _, key, command, _)) = STANDARD.get(at).cloned() else { return };
    if command == Some(ViewportCommand::Close) {
        // The app closes the windows one after another from ROOT's logic.
        QUIT_ALL.store(true, std::sync::atomic::Ordering::Release);
        return ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    queue_key(ctx, |queued| match command {
        Some(command) => queued.viewport.push(command),
        None => queued.presses.push(press(key)),
    });
}

/// Builds a press of `key`.
fn press(key: KeyboardShortcut) -> Event {
    let (key, modifiers) = (key.logical_key, key.modifiers);
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

impl Root {
    /// Turns the presses of the [`BarState`] into input and commands.
    pub(crate) fn bar(&mut self, ctx: &egui::Context) {
        let queued = queue(ctx, std::mem::take);
        ctx.input_mut(|i| i.events.extend(queued.presses));
        for command in queued.viewport {
            // The part of the window that has keyboard focus takes the menu's Paste before the platform's text arrives, as an image does.
            if matches!(command, ViewportCommand::RequestPaste) && self.paste_from_menu(ctx) {
                continue;
            }
            ctx.send_viewport_cmd(command);
        }
        for command in queued.clicks {
            self.run_command(ctx, command, On::Shown);
        }
        for click in queued.recent_clicks {
            match click.map(|at| queued.recents.all().nth(at)) {
                Some(Some(recent)) => self.open_recent(ctx, recent),
                Some(None) => {}
                None => self.clear_recents(),
            }
        }
    }

    /// Ends a frame by showing the file's commands and enabling each that runs.
    ///
    /// A row's command is not in the bar, and is left out, since Paste reads the system's clipboard to say whether it runs.
    pub(crate) fn enable(&self, ctx: &egui::Context) {
        let visible: Vec<_> = (Command::ALL.iter().copied())
            .filter(|&a| !rows_only().any(|r| r == a) && !KEYS_ONLY.contains(&a))
            .filter(|a| !PALETTE_ONLY.contains(a) && !TAB_ONLY.contains(a))
            .filter(|&a| self.offers(a, On::Shown))
            .collect();
        // A disabled item leaves its key to the field that waits for a chord.
        let listening = ui::shortcut::listening(ctx);
        let enabled = (visible.iter().copied())
            .filter(|&command| !listening && self.runs(command, On::Shown))
            .collect();
        let titles = self.undo_titles(ctx);
        let reopen_title = self.reopen_title();
        // A window for `ded --wait` offers no other place to open.
        let recents = match self.window.waiting {
            true => std::sync::Arc::default(),
            false => self.extensions.recents.offered(),
        };
        if ctx.input(|i| i.focused) {
            *work::lock(&KEY_VIEWPORT) = ctx.viewport_id();
        }
        queue(ctx, |queued| {
            (queued.enabled, queued.visible, queued.undo_titles) = (enabled, visible, titles);
            queued.reopen_title = reopen_title;
            queued.listening = listening;
            queued.recents = recents;
        });
    }
}
