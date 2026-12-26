//! The platform's menu bar on macOS.
//!
//! An enabled item's key equivalent takes its keypress ahead of egui, so both a click and a keypress queue the
//! item for the next frame. The frame's own shortcuts never see that press. A disabled item leaves its keypress to
//! egui, where the command cannot run either. Edit leads with the standard items, which are always enabled and reach
//! egui as clipboard commands or as the keys that they name. Undo and Redo stand apart from the clipboard's items,
//! and each standard item shows the system's symbol for it. Undo and Redo are retitled as the menu opens, to name the
//! action that each takes back or makes again. Window has the platform's own items, which go to the key
//! window through the responder chain.
//!
//! File has Open Recent after Open File/Folder…, whose items are built again from the window's history each time
//! that it opens. Each item sends `recent:` with its place in the history, and Clear History sends
//! [`CLEAR_HISTORY_TAG`].
//!
//! An item that does not apply to the file shown is hidden, such as zoom while the file is not an image. A hidden item
//! does not take its keypress, so egui zooms the whole window by the keys of zoom instead.

use egui::{Key, KeyboardShortcut};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags as Flags, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
};
use objc2_foundation::{NSObjectProtocol, NSString};

use crate::window::bar::{self, MENUS};
use crate::window::{Command, STANDARD, primary};

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Target` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = egui::Context]
    struct Target;

    impl Target {
        #[unsafe(method(run:))]
        fn run(&self, item: &NSMenuItem) {
            let (ctx, tag) = (self.ivars(), item.tag());
            match usize::try_from(tag) {
                Ok(at) => bar::queue_key(ctx, |queued| queued.clicks.extend(Command::ALL.get(at).copied())),
                Err(_) => bar::standard(ctx, !tag as usize),
            }
            ctx.request_repaint_of(bar::key_viewport());
        }

        #[unsafe(method(recent:))]
        fn recent(&self, item: &NSMenuItem) {
            let ctx = self.ivars();
            let click = usize::try_from(item.tag()).ok();
            bar::queue_key(ctx, |queued| queued.recent_clicks.push(click));
            ctx.request_repaint_of(bar::key_viewport());
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            let command = usize::try_from(item.tag()).map(|at| Command::ALL.get(at).copied());
            let recent = item.action() == Some(sel!(recent:));
            // A panel over the window takes its own keys.
            let key_window = NSApplication::sharedApplication(self.mtm()).keyWindow();
            let in_panel = key_window.is_some_and(|window| window.isSheet());
            !in_panel
                && (recent
                    || bar::queue_key(self.ivars(), |q| match command {
                        Ok(command) => command.is_some_and(|a| q.enabled.contains(&a)),
                        Err(_) => !q.listening,
                    }))
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    // AppKit asks before it shows a menu and before it looks for the item of a keypress in it.
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            if menu.title().to_string() == OPEN_RECENT {
                return recents(menu, self, &bar::recent_items(self.ivars()));
            }
            let (visible, titles, reopen_title) = bar::queue_key(self.ivars(), |q| {
                (q.visible.clone(), q.undo_titles.clone(), q.reopen_title.clone())
            });
            show(menu, &visible);
            rekey(menu);
            retitle(menu, &titles, &reopen_title);
        }
    }
);

/// Shows in `menu` only the commands in `visible` and the other items.
fn show(menu: &NSMenu, visible: &[Command]) {
    let items: Vec<_> = menu.itemArray().iter().collect();
    let mut seen = false;
    let mut separator: Option<&Retained<NSMenuItem>> = None;
    for item in &items {
        if item.isSeparatorItem() {
            item.setHidden(true);
            separator = seen.then_some(item);
            continue;
        }
        // Window's own items send other selectors, and their tag of 0 does not name a command.
        let ours = item.action() == Some(sel!(run:));
        let command =
            usize::try_from(item.tag()).ok().and_then(|at| Command::ALL.get(at)).filter(|_| ours);
        let hidden = command.is_some_and(|a| !visible.contains(a));
        item.setHidden(hidden);
        if !hidden {
            separator.take().inspect(|s| s.setHidden(false));
            seen = true;
        }
    }
}

/// The title of File's submenu of recent places.
const OPEN_RECENT: &str = "Open Recent";

/// The tags of Open Recent and of its Clear History.
///
/// A standard item is found by its tag, so a tag that it shares would take the standard item's title.
const OPEN_RECENT_TAG: isize = isize::MIN;
const CLEAR_HISTORY_TAG: isize = isize::MIN + 1;

/// Fills `menu` with an item for each of `items`.
fn recents(menu: &NSMenu, target: &Target, items: &[bar::RecentItem]) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    menu.removeAllItems();
    let mut last = None;
    for (at, (title, workspace)) in items.iter().enumerate() {
        if last.is_some_and(|last| last != *workspace) {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        last = Some(*workspace);
        let item = add(menu, Some(target), sel!(recent:), (title, at as isize, None));
        let glyph = if *workspace { "folder" } else { "doc" };
        item.setImage(system_symbol(&[glyph]).as_deref());
    }
    if !items.is_empty() {
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    let clear = add(menu, Some(target), sel!(recent:), ("Clear History", CLEAR_HISTORY_TAG, None));
    clear.setImage(system_symbol(&["xmark"]).as_deref());
    if items.is_empty() {
        menu.setAutoenablesItems(false);
        clear.setEnabled(false);
    } else {
        menu.setAutoenablesItems(true);
    }
}

/// Names the action that Undo and Redo of `menu` take back or make again, and the windows that would reopen.
///
/// A title is empty before the first frame, which leaves the item's own title.
fn retitle(menu: &NSMenu, undo_titles: &[String; 2], reopen_title: &str) {
    let set = |tag: isize, title: &str| {
        let item = menu.itemWithTag(tag).filter(|item| item.action() == Some(sel!(run:)));
        if let Some(item) = item.filter(|_| !title.is_empty()) {
            item.setTitle(&NSString::from_str(title));
        }
    };
    set(Command::ReopenClosedWindow as isize, reopen_title);
    for (title, standard) in undo_titles.iter().zip(["Undo", "Redo"]) {
        let Some(at) = STANDARD.iter().position(|s| s.0 == "Edit" && s.1 == standard) else {
            continue;
        };
        set(!(at as isize), title);
    }
}

/// The system's symbol for the standard item titled `title`.
///
/// Copy and Paste fall back to the older names of their symbols, which macOS before 15 knows them by.
fn symbol(title: &str) -> Option<Retained<NSImage>> {
    let names: &[&str] = match title {
        "Undo" => &["arrow.uturn.backward"],
        "Redo" => &["arrow.uturn.forward"],
        "Cut" => &["scissors"],
        "Copy" => &["document.on.document", "doc.on.doc"],
        "Paste" => &["document.on.clipboard", "doc.on.clipboard"],
        "Select All" => &["character.textbox"],
        _ => &[],
    };
    system_symbol(names)
}

/// Loads the first symbol among `names` that the system has.
fn system_symbol(names: &[&str]) -> Option<Retained<NSImage>> {
    names.iter().find_map(|name| {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
    })
}

/// Lists the Window menu's items.
fn window_items() -> [(&'static str, Sel, Option<KeyboardShortcut>); 3] {
    [
        ("Minimize", sel!(performMiniaturize:), Some(primary(egui::Modifiers::NONE, Key::M))),
        ("Zoom", sel!(performZoom:), None),
        ("Bring All to Front", sel!(arrangeInFront:), None),
    ]
}

/// Appends the menus to the app menu that winit installs.
///
/// The target lives as long as the process, since a menu item keeps only a weak reference to it. A test build leaves
/// the menu bar alone.
pub fn install(ctx: &egui::Context) {
    if cfg!(test) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let Some(menus) = app.mainMenu() else { return };
    let target: Retained<Target> =
        unsafe { msg_send![super(Target::alloc(mtm).set_ivars(ctx.clone())), init] };
    if let Some(app_menu) = menus.itemAtIndex(0).and_then(|item| item.submenu()) {
        name(&app_menu, &target);
    }
    let standard = STANDARD
        .iter()
        .zip(0..)
        .map(|(&(menu, title, key, _, group), at)| (menu, group, (title, !at, Some(key))));
    let standard: Vec<_> = standard.collect();
    for title in MENUS {
        let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        let item = |(title, at, key)| (title, isize::try_from(at).unwrap_or(isize::MAX), key);
        let lead: Vec<_> = standard.iter().filter(|s| s.0 == title).collect();
        let lead = lead
            .chunk_by(|a, b| a.1 == b.1)
            .map(|group| group.iter().map(|s| (item(s.2), symbol(s.2.0))).collect::<Vec<_>>());
        let commands = bar::groups(title)
            .into_iter()
            .map(|group| group.into_iter().map(|a| (item(bar::item(a)), None)).collect());
        for (at, group) in lead.chain(commands).enumerate() {
            if at > 0 {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            for (item, image) in group {
                let tag = item.1;
                add(&menu, Some(&target), sel!(run:), item).setImage(image.as_deref());
                if title == "File" && tag == Command::Open as isize {
                    let recent =
                        NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(OPEN_RECENT));
                    recent.setDelegate(Some(ProtocolObject::from_ref(&*target)));
                    let head = add(
                        &menu,
                        None,
                        sel!(submenuAction:),
                        (OPEN_RECENT, OPEN_RECENT_TAG, None),
                    );
                    head.setSubmenu(Some(&recent));
                }
            }
        }
        if title == "Window" {
            for (title, action, key) in window_items() {
                add(&menu, None, action, (title, 0, key));
            }
            app.setWindowsMenu(Some(&menu));
        }
        let head = NSMenuItem::new(mtm);
        head.setSubmenu(Some(&menu));
        menus.addItem(&head);
    }
    std::mem::forget(target);
}

/// Names the app in its menu and adds the commands of [`bar::APP`].
///
/// Quit goes through the window's close, so that the window first asks about unsaved changes.
fn name(app_menu: &NSMenu, target: &Target) {
    let quit = STANDARD.iter().position(|s| s.0 == "App" && s.1 == "Quit");
    for at in 0..app_menu.numberOfItems() {
        let Some(item) = app_menu.itemAtIndex(at) else { continue };
        let action = item.action();
        let titled = [
            (sel!(orderFrontStandardAboutPanel:), "About"),
            (sel!(hide:), "Hide"),
            (sel!(terminate:), "Quit"),
        ];
        let Some((_, verb)) = titled.into_iter().find(|t| Some(t.0) == action) else { continue };
        item.setTitle(&NSString::from_str(&format!("{verb} {}", crate::NAME)));
        if let (Some(quit), "Quit") = (quit, verb) {
            unsafe { item.setTarget(Some(target)) };
            unsafe { item.setAction(Some(sel!(run:))) };
            item.setTag(!(quit as isize));
        }
    }
    for (at, command) in bar::APP.into_iter().enumerate() {
        let (title, tag, key) = bar::item(command);
        let item = add(app_menu, Some(target), sel!(run:), (title, tag as isize, key));
        app_menu.removeItem(&item);
        // About and the rule under it come first.
        app_menu.insertItem_atIndex(&item, 2 + at as isize);
    }
    if let Some(mtm) = MainThreadMarker::new() {
        app_menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 2 + bar::APP.len() as isize);
    }
    app_menu.setDelegate(Some(ProtocolObject::from_ref(target)));
}

/// Writes the key equivalent of `key` in a menu item.
///
/// A letter is lowercase, since its uppercase adds Shift. A function key is the char that AppKit reserves for it,
/// from `NSF1FunctionKey` on.
fn equivalent(key: Key) -> String {
    // egui draws Minus as the minus sign, which no key types.
    let name = if key == Key::Minus { "-" } else { key.symbol_or_name() };
    let function = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok());
    match function.filter(|n| (1..=35).contains(n)).and_then(|n| char::from_u32(0xF703 + n)) {
        Some(c) => c.to_string(),
        None => name.to_lowercase(),
    }
}

/// Adds the item `title` to `menu`.
fn add(
    menu: &NSMenu,
    target: Option<&Target>,
    action: Sel,
    (title, tag, key): (&str, isize, Option<KeyboardShortcut>),
) -> Retained<NSMenuItem> {
    let empty = NSString::from_str("");
    let title = NSString::from_str(title);
    let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&title, Some(action), &empty) };
    press(&item, key);
    if let Some(target) = target {
        unsafe { item.setTarget(Some(target)) };
    }
    item.setTag(tag);
    item
}

fn press(item: &NSMenuItem, key: Option<KeyboardShortcut>) {
    let keys = key.map_or(String::new(), |key| equivalent(key.logical_key));
    item.setKeyEquivalent(&NSString::from_str(&keys));
    item.setKeyEquivalentModifierMask(mask(key.map(|key| key.modifiers).unwrap_or_default()));
}

/// Converts `modifiers` to the flags of an item.
fn mask(modifiers: egui::Modifiers) -> Flags {
    let flags = [
        (modifiers.command, Flags::Command),
        (modifiers.shift, Flags::Shift),
        (modifiers.alt, Flags::Option),
        (modifiers.ctrl, Flags::Control),
    ];
    flags.into_iter().filter(|f| f.0).map(|f| f.1).collect()
}

/// Updates the keys of `menu` after a change of `keyboard.json`.
fn rekey(menu: &NSMenu) {
    for item in menu.itemArray().iter().filter(|item| item.action() == Some(sel!(run:))) {
        let Some(&command) = usize::try_from(item.tag()).ok().and_then(|at| Command::ALL.get(at))
        else {
            continue;
        };
        press(&item, command.keys().first().copied());
    }
}

/// The system setting that names what a double click on a window's title bar does.
pub fn double_click() -> Option<String> {
    let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
    defaults.stringForKey(&NSString::from_str("AppleActionOnDoubleClick")).map(|s| s.to_string())
}

/// Leaves moving the window to the page's title bar.
///
/// AppKit would otherwise move the window by a press anywhere in its own title bar's height, a tab's included.
pub fn unmovable() {
    if cfg!(test) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(mtm).windows().iter().for_each(|w| w.setMovable(false));
}

#[cfg(test)]
mod tests {
    use super::{equivalent, mask};
    use crate::window::Command;

    #[test]
    fn no_two_items_of_the_menu_bar_have_the_same_key_in_appkit() {
        let mut seen = Vec::new();
        for command in Command::ALL.iter().filter(|command| !command.spec().image) {
            let Some(key) = command.spec().keys.first() else { continue };
            let press = (equivalent(key.logical_key), mask(key.modifiers));
            assert!(!seen.contains(&press), "{command:?}");
            seen.push(press);
        }
    }
}
