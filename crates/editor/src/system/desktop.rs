//! Copies and drags of files between the tree and the desktop's file manager.
//!
//! A drag from another app does not move the window's pointer, and winit does not pass a position on with its drop.
//! So the frame asks the platform where the pointer is and whether the key that copies is down. Winit cannot start a
//! drag out of the window either, so the platform starts it.
//!
//! A tab dragged out of the window carries a private type, which other apps ignore. The window then finds the window
//! under the drop itself.
//!
//! Each helper that takes a context acts on the native window of the viewport that draws now. Each drag keeps the
//! viewport that started it, and only that viewport takes what the drag did.
//!
//! Only macOS has these, through AppKit. Elsewhere, and off the main thread as in a test, each reads as unknown and a
//! drag stays inside the window, where egui draws it. A port to another platform fills in these functions:
//!
//!   - [`copied`] and [`put_files`], through the clipboard's list of files;
//!   - [`pointer`], [`from_screen`], [`copy_modifier`], [`window_owner`] and [`window_number`], from its own state;
//!   - [`attach_overlays`], through the platform's owned windows;
//!   - [`drag_out`], [`moved_out`] and [`thrown_away`], through the platform's drag and drop;
//!   - [`drag_tab_out`] and [`tab_dropped`], also through drag and drop;
//!   - [`reveal`], through the platform's file manager;
//!   - [`reduces_motion`], from the platform's settings of accessibility;
//!   - [`pick_path`] and [`pick_save`], through the platform's open and save panels.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use ui::drag::Picture;

/// The title that a viewport's native window has when it opens.
///
/// The title of ROOT is the editor's name, which `lib.rs` gives the first window. Another viewport's title is unique
/// until the window's first frame retitles it, by which time the window carries an identifier.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "only AppKit finds a window by its title")
)]
pub fn title(viewport: egui::ViewportId) -> String {
    if viewport == egui::ViewportId::ROOT { crate::NAME.to_owned() } else { identifier(viewport) }
}

/// Makes the hidden tag that marks the native window of `viewport`.
fn identifier(viewport: egui::ViewportId) -> String {
    format!("{}.viewport.{:016x}", crate::NAME, viewport.0.value())
}

/// Looks up the native window that the current viewport draws in, or ROOT's outside a pass.
#[cfg(target_os = "macos")]
fn ns_window(ctx: &egui::Context) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    let mtm = objc2::MainThreadMarker::new()?;
    let viewport = ctx.viewport_id();
    let cached = NS_WINDOWS.with_borrow(|windows| windows.get(&viewport).cloned());
    if let Some(window) = cached.filter(|w| w.isVisible() || w.isMiniaturized()) {
        return Some(window);
    }
    let windows = objc2_app_kit::NSApplication::sharedApplication(mtm).windows();
    let window = find_ns_window(&windows, viewport)?;
    NS_WINDOWS.with_borrow_mut(|windows| windows.insert(viewport, window.clone()));
    Some(window)
}

#[cfg(target_os = "macos")]
thread_local! {
    /// The native window of each viewport.
    static NS_WINDOWS: RefCell<std::collections::HashMap<egui::ViewportId, objc2::rc::Retained<objc2_app_kit::NSWindow>>> =
        RefCell::default();
}

/// Lets go of the native window of `viewport` once its window has closed.
pub fn forget_native_window(viewport: egui::ViewportId) {
    #[cfg(target_os = "macos")]
    NS_WINDOWS.with_borrow_mut(|windows| windows.remove(&viewport));
    #[cfg(not(target_os = "macos"))]
    let _ = viewport;
}

/// Searches `windows` for the native window of `viewport`.
///
/// A window without an identifier is found by its [`title`] and tagged. So the first search comes before the first
/// frame retitles the window.
#[cfg(target_os = "macos")]
fn find_ns_window(
    windows: &objc2_foundation::NSArray<objc2_app_kit::NSWindow>,
    viewport: egui::ViewportId,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use objc2_app_kit::NSUserInterfaceItemIdentification as _;
    use objc2_foundation::NSString;
    let identifier = NSString::from_str(&identifier(viewport));
    let tagged = |w: &objc2_app_kit::NSWindow| {
        w.identifier().is_some_and(|i| i.isEqualToString(&identifier))
    };
    if let Some(window) = windows.iter().find(|w| tagged(w)) {
        return Some(window);
    }
    let title = NSString::from_str(&title(viewport));
    let window =
        windows.iter().find(|w| w.identifier().is_none() && w.title().isEqualToString(&title))?;
    window.setIdentifier(Some(&identifier));
    Some(window)
}

/// Whether the person asked the system for less motion.
#[cfg(target_os = "macos")]
pub fn reduces_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(target_os = "macos"))]
pub fn reduces_motion() -> bool {
    false
}

/// Shows or hides the app's tile in the Dock and its menu bar.
///
/// The windows stay open. An app in front takes the focus back, which macOS moves to another app as the tile goes.
#[cfg(target_os = "macos")]
pub fn show_in_dock(shown: bool) {
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let policy = match shown {
        true => NSApplicationActivationPolicy::Regular,
        false => NSApplicationActivationPolicy::Accessory,
    };
    let app = NSApplication::sharedApplication(mtm);
    let active = app.isActive();
    app.setActivationPolicy(policy);
    if active {
        #[expect(
            deprecated,
            reason = "`activate` leaves the focus with the app that macOS gave it to"
        )]
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn show_in_dock(_: bool) {}

/// Makes each overlay over the viewport that draws now a child of the viewport's native window.
///
/// AppKit moves, hides and shows a child with its parent, even while the parent draws no frame.
#[cfg(target_os = "macos")]
pub fn attach_overlays(ctx: &egui::Context) {
    use objc2::MainThreadOnly as _;
    let Some(parent) = ns_window(ctx) else { return };
    let title = objc2_foundation::NSString::from_str(&ui::overlay::title(ctx.viewport_id()));
    let windows = objc2_app_kit::NSApplication::sharedApplication(parent.mtm()).windows();
    for overlay in windows.iter().filter(|w| w.title().isEqualToString(&title)) {
        if overlay.parentWindow().is_none() {
            // SAFETY: the overlay is another window than its parent, and leaves its parent as it closes.
            unsafe {
                parent.addChildWindow_ordered(&overlay, objc2_app_kit::NSWindowOrderingMode::Above)
            };
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn attach_overlays(_: &egui::Context) {}

/// The native window of a viewport. The webviews of a page are its children.
#[cfg(target_os = "macos")]
pub struct NativeWindow(objc2::rc::Retained<objc2_app_kit::NSView>);

#[cfg(target_os = "macos")]
impl raw_window_handle::HasWindowHandle for NativeWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let view = std::ptr::NonNull::from(&*self.0).cast();
        let handle = raw_window_handle::AppKitWindowHandle::new(view);
        // SAFETY: the view is retained for as long as the handle borrows it.
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

/// Wraps the content view of the viewport that draws now.
#[cfg(target_os = "macos")]
pub fn native_window(ctx: &egui::Context) -> Option<NativeWindow> {
    ns_window(ctx)?.contentView().map(NativeWindow)
}

/// The native window of a viewport. Only macOS gives one yet.
#[cfg(not(target_os = "macos"))]
pub struct NativeWindow;

#[cfg(not(target_os = "macos"))]
impl raw_window_handle::HasWindowHandle for NativeWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

/// Finds no native window, so that only the first window shows the webviews of a page.
#[cfg(not(target_os = "macos"))]
pub fn native_window(_: &egui::Context) -> Option<NativeWindow> {
    None
}

/// Reads the full paths of the files on the system's clipboard.
#[cfg(target_os = "macos")]
pub fn copied() -> Vec<PathBuf> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
    let Some(items) = NSPasteboard::generalPasteboard().pasteboardItems() else {
        return Vec::new();
    };
    // SAFETY: the type is a constant string that AppKit defines.
    let kind = unsafe { NSPasteboardTypeFileURL };
    // Finder puts a file reference such as `file:///.file/id=6571367.465477`, which names the file by its number
    // rather than its path, so the URL is resolved to its path.
    let url = |item: objc2::rc::Retained<objc2_app_kit::NSPasteboardItem>| {
        let string = item.stringForType(kind)?;
        let url = objc2_foundation::NSURL::URLWithString(&string)?;
        let path = PathBuf::from(url.filePathURL()?.path()?.to_string());
        // The path of a folder may end in a `/`, which the components leave out.
        Some(path.components().collect())
    };
    items.iter().filter_map(url).collect()
}

#[cfg(not(target_os = "macos"))]
pub fn copied() -> Vec<PathBuf> {
    Vec::new()
}

/// Puts the files at `paths` on the clipboard as Finder copies them.
#[cfg(target_os = "macos")]
pub fn put_files(paths: &[String], text: &str) -> bool {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardTypeString,
    };
    use objc2_foundation::{NSArray, NSString, NSURL};
    // SAFETY: the types are constant strings that AppKit defines.
    let (file, string) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeString) };
    let item = |(n, path): (usize, &String)| {
        let (item, url) =
            (NSPasteboardItem::new(), NSURL::fileURLWithPath(&NSString::from_str(path)));
        let text = n > 0 || item.setString_forType(&NSString::from_str(text), string);
        let put = text && item.setString_forType(&*url.absoluteString()?, file);
        put.then(|| ProtocolObject::from_retained(item))
    };
    let items: Vec<_> = paths.iter().enumerate().filter_map(item).collect();
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    pasteboard.writeObjects(&NSArray::from_retained_slice(&items))
}

#[cfg(not(target_os = "macos"))]
pub fn put_files(_: &[String], _: &str) -> bool {
    false
}

/// A point on the screen in AppKit's coordinates.
pub type ScreenPoint = (f64, f64);

/// The width of the band along the window's edges where a drag passes from egui to the platform, in points.
const EDGE: f32 = 4.0;

/// Returns where the pointer is in the window in the points of `ctx`.
#[cfg(target_os = "macos")]
pub fn pointer(ctx: &egui::Context) -> Option<egui::Pos2> {
    let at = objc2_app_kit::NSEvent::mouseLocation();
    from_screen(ctx, (at.x, at.y))
}

#[cfg(not(target_os = "macos"))]
pub fn pointer(_: &egui::Context) -> Option<egui::Pos2> {
    None
}

/// Whether a drag passes to the platform because the pointer is at the window's edge or outside the window.
///
/// The drag first waits for its picture.
pub fn leaving(ctx: &egui::Context) -> bool {
    let out = pointer(ctx).is_some_and(|at| !ctx.content_rect().shrink(EDGE).contains(at));
    out && !ui::drag::awaits_picture(ctx)
}

/// Converts the screen point `at` to a point in the window.
#[cfg(target_os = "macos")]
pub fn from_screen(ctx: &egui::Context, at: ScreenPoint) -> Option<egui::Pos2> {
    let window = ns_window(ctx)?;
    let height = window.contentView()?.frame().size.height;
    // The window counts up from its bottom edge, and egui counts down from its top edge.
    let at = window.convertPointFromScreen(objc2_foundation::NSPoint::new(at.0, at.1));
    let zoom = f64::from(ctx.zoom_factor());
    Some(egui::pos2((at.x / zoom) as f32, ((height - at.y) / zoom) as f32))
}

#[cfg(not(target_os = "macos"))]
pub fn from_screen(_: &egui::Context, _: ScreenPoint) -> Option<egui::Pos2> {
    None
}

/// An app window of this process or of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowOwner {
    /// The process that owns the window.
    pub pid: u32,
    /// The platform's number for the window. No two open windows share a number.
    pub window: isize,
}

impl WindowOwner {
    /// Whether this is the window `number`. Any window of this process counts where `number` is unknown.
    pub fn is_own(self, number: Option<isize>) -> bool {
        number.map_or(self.pid == std::process::id(), |number| self.window == number)
    }
}

/// Reads the platform's number for the native window of the viewport that draws now.
#[cfg(target_os = "macos")]
pub fn window_number(ctx: &egui::Context) -> Option<isize> {
    Some(ns_window(ctx)?.windowNumber())
}

#[cfg(not(target_os = "macos"))]
pub fn window_number(_: &egui::Context) -> Option<isize> {
    None
}

/// Identifies the app in front by its process where that app is not the editor, such as the terminal that ran `ded`.
#[cfg(all(target_os = "macos", not(test)))]
pub fn front_app() -> Option<i32> {
    let front = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = front.processIdentifier();
    (u32::try_from(pid).ok() != Some(std::process::id())).then_some(pid)
}

/// A test does not look at the apps of the machine.
#[cfg(any(not(target_os = "macos"), test))]
pub fn front_app() -> Option<i32> {
    None
}

/// Brings the app of the process `pid` to the front while the editor is in front.
///
/// macOS would otherwise bring another window of the editor to the front once the editor's window closes.
#[cfg(target_os = "macos")]
pub fn return_to(pid: i32) {
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication};
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    if !NSApplication::sharedApplication(mtm).isActive() {
        return;
    }
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

#[cfg(not(target_os = "macos"))]
pub fn return_to(_: i32) {}

/// Finds the frontmost app window at the screen point `at`.
#[cfg(target_os = "macos")]
pub fn window_owner(at: ScreenPoint) -> Option<WindowOwner> {
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString};
    use objc2_core_graphics::{
        CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowLayer, kCGWindowOwnerPID,
    };
    let mtm = objc2::MainThreadMarker::new()?;
    let point = objc2_foundation::NSPoint::new(at.0, at.1);
    let window =
        objc2_app_kit::NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, mtm);
    let id = u32::try_from(window).ok().filter(|&id| id > 0)?;
    let windows = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)?;
    if windows.count() < 1 {
        return None;
    }
    // SAFETY: each entry of the list is a dictionary, and these keys map to numbers.
    let number = |key: &CFString| unsafe {
        let info = windows.value_at_index(0).cast::<CFDictionary>().as_ref()?;
        info.value((key as *const CFString).cast()).cast::<CFNumber>().as_ref()?.as_i64()
    };
    // SAFETY: the keys are constant strings that CoreGraphics defines.
    let (layer, owner) = unsafe { (kCGWindowLayer, kCGWindowOwnerPID) };
    // App windows are on layer 0.
    (number(layer)? == 0).then_some(())?;
    Some(WindowOwner { pid: u32::try_from(number(owner)?).ok()?, window })
}

#[cfg(not(target_os = "macos"))]
pub fn window_owner(_: ScreenPoint) -> Option<WindowOwner> {
    None
}

/// Measures the radius of the window's corners in the points of `ctx`.
///
/// The radius is larger when the window has a toolbar and zero in full screen.
/// AppKit reports the radius only through the private `_cornerRadius`, which is checked for before the message is sent.
#[cfg(target_os = "macos")]
pub fn corner_radius(ctx: &egui::Context) -> Option<f32> {
    use objc2::{msg_send, sel};
    use objc2_foundation::NSObjectProtocol as _;
    let window = ns_window(ctx)?;
    if !window.respondsToSelector(sel!(_cornerRadius)) {
        return None;
    }
    // SAFETY: The window answers `_cornerRadius`, which takes nothing and returns a `CGFloat`.
    let radius: f64 = unsafe { msg_send![&*window, _cornerRadius] };
    Some((radius / f64::from(ctx.zoom_factor())) as f32)
}

#[cfg(not(target_os = "macos"))]
pub fn corner_radius(_: &egui::Context) -> Option<f32> {
    None
}

/// Whether the key that makes a drop copy is down.
#[cfg(target_os = "macos")]
pub fn copy_modifier() -> Option<bool> {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags};
    objc2::MainThreadMarker::new()?;
    Some(NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option))
}

#[cfg(not(target_os = "macos"))]
pub fn copy_modifier() -> Option<bool> {
    None
}

/// Starts a drag of the files at the full `paths` that the platform carries.
///
/// The drag shows `picture`. The icons of the files stand in for one that is none.
///
/// Another app may move the files or copy them, as Finder chooses by its volume and the key that copies. A drop on
/// the window comes back as a drop from another app, which the tree takes or a tab opens. The platform takes the
/// pointer until the drop, so the drag that egui started is stopped.
#[cfg(target_os = "macos")]
pub fn drag_out(ctx: &egui::Context, paths: &[PathBuf], picture: Option<&Picture>) -> bool {
    drag::start(ctx, paths, picture).is_some()
}

#[cfg(not(target_os = "macos"))]
pub fn drag_out(_: &egui::Context, _: &[PathBuf], _: Option<&Picture>) -> bool {
    false
}

/// The pictures of a tab in a native drag.
#[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "only AppKit draws a drag"))]
pub struct TabPictures {
    /// The tab alone. The icon of its file stands in for one that is none.
    pub tab: Option<Picture>,
    /// The tab in a window of its own.
    pub window: Option<Picture>,
    /// Whether a drop over the window of this owner puts the tab in a window of its own.
    pub opens_window: Box<dyn Fn(Option<WindowOwner>) -> bool>,
}

/// Starts a native drag of the tab of the file at `path`.
///
/// The platform takes over the pointer, so the egui drag stops. [`tab_dropped`] reports where the drag ended.
#[cfg(target_os = "macos")]
pub fn drag_tab_out(ctx: &egui::Context, path: &std::path::Path, pictures: TabPictures) -> bool {
    drag::start_tab(ctx, path, pictures).is_some()
}

#[cfg(not(target_os = "macos"))]
pub fn drag_tab_out(_: &egui::Context, _: &std::path::Path, _: TabPictures) -> bool {
    false
}

/// Draws the ghost of a drag inside the window over the window's edge.
///
/// Call it once a frame, after the drag may have left through [`drag_out`] or [`drag_tab_out`].
#[cfg(target_os = "macos")]
pub fn update_overhang(ctx: &egui::Context) {
    ui::drag::hide_overhanging_ghost(ctx, drag::update_overhang(ctx).is_some());
}

#[cfg(not(target_os = "macos"))]
pub fn update_overhang(_: &egui::Context) {}

/// The outcome of a drag out of a window.
#[derive(Debug, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "only AppKit ends a drag"))]
enum DragEnd {
    /// Another app moved the files at these full paths away.
    Moved(Vec<PathBuf>),
    /// The files at these full paths were dropped on the Trash.
    Thrown(Vec<PathBuf>),
    /// A tab was dropped at this point of the screen.
    Tab(ScreenPoint),
}

thread_local! {
    /// The ends of drags that their viewports have not taken yet. Each end is paired with the viewport that started the drag.
    static DRAG_ENDS: RefCell<Vec<(egui::ViewportId, DragEnd)>> = const { RefCell::new(Vec::new()) };
}

/// Keeps the outcome of a drag that `viewport` started. Only that viewport takes it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "only AppKit ends a drag"))]
fn end(viewport: egui::ViewportId, end: DragEnd) {
    DRAG_ENDS.with_borrow_mut(|ends| ends.push((viewport, end)));
}

/// Removes and returns the ends of drags by `viewport` for which `pick` gives a value.
fn take<T>(viewport: egui::ViewportId, pick: impl Fn(DragEnd) -> Result<T, DragEnd>) -> Vec<T> {
    DRAG_ENDS.with_borrow_mut(|ends| {
        let mut taken = Vec::new();
        for (started, end) in std::mem::take(ends) {
            match if started == viewport { pick(end) } else { Err(end) } {
                Ok(value) => taken.push(value),
                Err(end) => ends.push((started, end)),
            }
        }
        taken
    })
}

/// Drains the screen point where the last tab drag of the viewport that draws now ended.
pub fn tab_dropped(ctx: &egui::Context) -> Option<ScreenPoint> {
    let at = |end| if let DragEnd::Tab(at) = end { Ok(at) } else { Err(end) };
    take(ctx.viewport_id(), at).pop()
}

/// Drains the full paths of the files that drags out of the viewport that draws now moved away.
pub fn moved_out(ctx: &egui::Context) -> Vec<PathBuf> {
    let paths = |end| if let DragEnd::Moved(paths) = end { Ok(paths) } else { Err(end) };
    take(ctx.viewport_id(), paths).concat()
}

/// Drains the paths of files that drags out of the viewport that draws now dropped on the Trash.
///
/// The Trash in the Dock answers a drop with a deletion and leaves the files where they are, so the editor must
/// move them to the Trash itself.
pub fn thrown_away(ctx: &egui::Context) -> Vec<PathBuf> {
    let paths = |end| if let DragEnd::Thrown(paths) = end { Ok(paths) } else { Err(end) };
    take(ctx.viewport_id(), paths).concat()
}

/// Opens a window of Finder on the folders of the full `paths`.
#[cfg(target_os = "macos")]
pub fn reveal(paths: &[PathBuf]) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSString, NSURL};
    let url = |path: &PathBuf| {
        NSURL::fileURLWithPath(&NSString::from_str(&crate::workspace::paths::native(path)))
    };
    let urls = NSArray::from_retained_slice(&paths.iter().map(url).collect::<Vec<_>>());
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
}

#[cfg(not(target_os = "macos"))]
pub fn reveal(_: &[PathBuf]) {}

/// The path that a panel answers, or none where the person cancels.
pub type PathReceiver = Receiver<Option<PathBuf>>;

/// Opens the platform's open panel for a file or folder.
#[cfg(target_os = "macos")]
pub fn pick_path(ctx: &egui::Context, start: &std::path::Path) -> PathReceiver {
    use objc2_app_kit::NSOpenPanel;
    use objc2_foundation::NSString;
    let Some(mtm) = objc2::MainThreadMarker::new() else { return no_answer() };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setPrompt(Some(&NSString::from_str("Open")));
    open_sheet(ctx, panel.into_super(), start)
}

#[cfg(not(target_os = "macos"))]
pub fn pick_path(_: &egui::Context, _: &std::path::Path) -> PathReceiver {
    no_answer()
}

/// Opens the platform's save panel with `name` filled in.
///
/// The panel asks before an existing file is picked.
#[cfg(target_os = "macos")]
pub fn pick_save(ctx: &egui::Context, start: &std::path::Path, name: &str) -> PathReceiver {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return no_answer() };
    let panel = objc2_app_kit::NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&objc2_foundation::NSString::from_str(name));
    open_sheet(ctx, panel, start)
}

#[cfg(not(target_os = "macos"))]
pub fn pick_save(_: &egui::Context, _: &std::path::Path, _: &str) -> PathReceiver {
    no_answer()
}

/// The answer where no panel opens.
fn no_answer() -> PathReceiver {
    std::sync::mpsc::channel().1
}

/// Opens `panel` on the folder `start` as a sheet of the viewport that draws now.
///
/// A frame may never wait on a panel through `runModal`. A drag of a file runs the main run loop in its default mode,
/// where winit delivers its queued events. It panics if a frame is still on the stack.
#[cfg(target_os = "macos")]
fn open_sheet(
    ctx: &egui::Context,
    panel: objc2::rc::Retained<objc2_app_kit::NSSavePanel>,
    start: &std::path::Path,
) -> PathReceiver {
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK};
    use objc2_foundation::{NSString, NSURL};
    let Some(window) = ns_window(ctx) else { return no_answer() };
    let start =
        NSURL::fileURLWithPath(&NSString::from_str(&crate::workspace::paths::native(start)));
    panel.setDirectoryURL(Some(&start));
    let (sender, answer) = std::sync::mpsc::channel();
    let (waker, sheet) = (crate::system::work::Waker::new(ctx), panel.clone());
    let done = block2::RcBlock::new(move |response: NSModalResponse| {
        let url = if response == NSModalResponseOK { sheet.URL() } else { None };
        let path = url.and_then(|url| url.path()).map(|path| PathBuf::from(path.to_string()));
        // The window that asked may have closed.
        _ = sender.send(path);
        waker.wake();
    });
    panel.beginSheetModalForWindow_completionHandler(&window, &done);
    answer
}

/// Copies RGBA `colors` into a native image of `size` points.
#[cfg(target_os = "macos")]
pub(super) fn ns_image(
    colors: &[u8],
    [width, height]: [usize; 2],
    format: objc2_app_kit::NSBitmapFormat,
    size: objc2_foundation::NSSize,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread as _;
    use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage};
    if width == 0 || height == 0 || colors.len() != width * height * 4 {
        return None;
    }
    // SAFETY: Without planes, the image keeps a buffer of its own of the size that the arguments give, which takes
    // the colors through `bitmapData`.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            format,
            (width * 4) as isize,
            32,
        )
    }?;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: The image's buffer holds `width * height * 4` bytes, as many as `colors`.
    unsafe { std::ptr::copy_nonoverlapping(colors.as_ptr(), data, colors.len()) };
    rep.setSize(size);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.addRepresentation(&rep);
    Some(image)
}

#[cfg(target_os = "macos")]
mod drag {
    use std::cell::{Cell, RefCell};
    use std::path::{Path, PathBuf};
    use std::ptr::NonNull;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSBitmapFormat, NSColor, NSDragOperation,
        NSDraggingContext, NSDraggingItem, NSDraggingItemEnumerationOptions, NSDraggingSession,
        NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSImageView,
        NSPasteboardItem, NSPasteboardWriting, NSView, NSWindow, NSWindowOrderingMode,
        NSWindowStyleMask, NSWorkspace,
    };
    use objc2_foundation::{NSArray, NSDictionary, NSPoint, NSRect, NSSize, NSString, NSURL};
    use ui::drag::Picture;

    use super::{DragEnd, TabPictures, WindowOwner};

    /// The side of the icon of each file that follows the pointer, in points.
    const ICON: f64 = 32.0;

    /// The pasteboard type of a dragged tab, private to the editor.
    const TAB: &str = "org.dedtext.editor.tab";

    /// A drag out of a window that is in progress.
    struct NativeDrag {
        payload: Payload,
        /// The viewport that started the drag. Only that viewport takes the outcome.
        viewport: egui::ViewportId,
        /// The native window of that viewport.
        window: Retained<NSWindow>,
    }

    /// The payload of a drag out of the window.
    enum Payload {
        /// Files, which another app may move or copy.
        Files(Vec<PathBuf>),
        /// A tab, which other apps ignore.
        Tab(TabImages),
    }

    /// The images of a dragged tab.
    struct TabImages {
        tab: DragImage,
        /// The tab in a window of its own.
        window: Option<DragImage>,
        opens_window: Box<dyn Fn(Option<WindowOwner>) -> bool>,
        /// Whether the drag shows the image `window`.
        in_window: bool,
    }

    impl TabImages {
        /// Picks the image for a drop over the window of `owner`, or none where the drag already shows it.
        fn turn(&mut self, owner: Option<WindowOwner>) -> Option<DragImage> {
            let window = self.window.as_ref()?;
            let in_window = (self.opens_window)(owner);
            let turned = std::mem::replace(&mut self.in_window, in_window) != in_window;
            turned.then(|| if in_window { window.clone() } else { self.tab.clone() })
        }
    }

    /// An image under the pointer.
    #[derive(Clone)]
    struct DragImage {
        image: Retained<NSImage>,
        size: NSSize,
        /// The offset of the pointer from the top left of the image.
        grab: NSPoint,
    }

    impl DragImage {
        /// Converts `picture` at `zoom` points of the screen for each of its points.
        fn new(picture: &Picture, zoom: f32) -> Option<DragImage> {
            let pixels = picture.image.resolution();
            let points = |pixels: usize| pixels as f64 * f64::from(zoom / picture.scale);
            let size = NSSize::new(points(pixels[0]), points(pixels[1]));
            let grab = picture.grab * zoom;
            let colors: Vec<u8> =
                picture.image.pixels().iter().flat_map(|color| color.to_array()).collect();
            let image = super::ns_image(&colors, pixels, NSBitmapFormat::empty(), size)?;
            Some(DragImage { image, size, grab: NSPoint::new(grab.x.into(), grab.y.into()) })
        }

        /// Shows the file at `path` as its icon in Finder.
        fn icon(path: &Path) -> DragImage {
            let path = NSString::from_str(&crate::workspace::paths::native(path));
            DragImage {
                image: NSWorkspace::sharedWorkspace().iconForFile(&path),
                size: NSSize::new(ICON, ICON),
                grab: NSPoint::new(ICON / 2.0, ICON / 2.0),
            }
        }

        /// Shows the image as `item` with the pointer at `at` in `view`.
        fn show(&self, item: &NSDraggingItem, view: &NSView, at: NSPoint) {
            let below = if view.isFlipped() { self.grab.y } else { self.size.height - self.grab.y };
            let origin = NSPoint::new(at.x - self.grab.x, at.y - below);
            // SAFETY: the contents of a dragging frame are an image.
            unsafe {
                item.setDraggingFrame_contents(NSRect::new(origin, self.size), Some(&self.image))
            };
        }
    }

    /// The ghost of a drag that is still inside its window.
    struct Overhang {
        viewport: egui::ViewportId,
        panel: Retained<NSWindow>,
        image: DragImage,
    }

    impl Overhang {
        /// Opens a panel over `parent` that no click lands on.
        fn open(viewport: egui::ViewportId, parent: &NSWindow, image: DragImage) -> Overhang {
            let mtm = parent.mtm();
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), image.size);
            // SAFETY: closing the panel does not release it, so only `Retained` does.
            let panel = unsafe {
                let panel = NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc(),
                    frame,
                    NSWindowStyleMask::Borderless,
                    NSBackingStoreType::Buffered,
                    false,
                );
                panel.setReleasedWhenClosed(false);
                panel
            };
            panel.setOpaque(false);
            panel.setBackgroundColor(Some(&NSColor::clearColor()));
            panel.setHasShadow(false);
            panel.setIgnoresMouseEvents(true);
            panel.setContentView(Some(&NSImageView::imageViewWithImage(&image.image, mtm)));
            let overhang = Overhang { viewport, panel, image };
            overhang.follow();
            // SAFETY: the panel is another window than its parent, and leaves its parent as it closes.
            unsafe {
                parent.addChildWindow_ordered(&overhang.panel, NSWindowOrderingMode::Above);
            }
            overhang
        }

        /// Moves the panel under the pointer.
        fn follow(&self) {
            let (at, DragImage { size, grab, .. }) = (NSEvent::mouseLocation(), &self.image);
            // The screen counts up from its bottom edge.
            let origin = NSPoint::new(at.x - grab.x, at.y + grab.y - size.height);
            self.panel.setFrameOrigin(origin);
        }
    }

    impl Drop for Overhang {
        fn drop(&mut self) {
            if let Some(parent) = self.panel.parentWindow() {
                parent.removeChildWindow(&self.panel);
            }
            self.panel.close();
        }
    }

    /// Shows the ghost of the viewport that draws now in a panel while it overhangs the window's edge.
    pub(super) fn update_overhang(ctx: &egui::Context) -> Option<()> {
        let viewport = ctx.viewport_id();
        let last = OVERHANG.take();
        let dragging = egui::DragAndDrop::has_any_payload(ctx);
        if dragging && last.as_ref().is_some_and(|last| last.viewport != viewport) {
            OVERHANG.set(last);
            return None;
        }
        // The panel closes here unless the ghost still overhangs.
        let last = last.filter(|_| ui::drag::overhangs(ctx));
        let overhang = match last {
            Some(last) => {
                last.follow();
                last
            }
            None if ui::drag::overhangs(ctx) => {
                let image = DragImage::new(&ui::drag::ghost_picture(ctx)?, ctx.zoom_factor())?;
                Overhang::open(viewport, &*super::ns_window(ctx)?, image)
            }
            None => return None,
        };
        OVERHANG.set(Some(overhang));
        Some(())
    }

    /// Finds the pointer in `view` from its point `at` of the screen.
    fn pointer_in(view: &NSView, window: &NSWindow, at: NSPoint) -> NSPoint {
        view.convertPoint_fromView(window.convertPointFromScreen(at), None)
    }

    /// Changes the picture of the tab that `session` drags once a drop at `at` would do something else.
    fn turn(session: &NSDraggingSession, at: NSPoint) {
        let turned = NATIVE_DRAG.with_borrow_mut(|drag| {
            let NativeDrag { payload: Payload::Tab(images), window, .. } = drag.as_mut()? else {
                return None;
            };
            Some((images.turn(super::window_owner((at.x, at.y)))?, window.clone()))
        });
        let Some((image, window)) = turned else { return };
        let Some(view) = window.contentView() else { return };
        let at = pointer_in(&view, &window, at);
        let show = block2::RcBlock::new(|item: NonNull<NSDraggingItem>, _, _: NonNull<Bool>| {
            // SAFETY: AppKit passes an item that lives for the call.
            image.show(unsafe { item.as_ref() }, &view, at);
        });
        let classes = NSArray::from_slice(&[NSPasteboardItem::class()]);
        let options = NSDictionary::<NSString, AnyObject>::new();
        // SAFETY: a tab is dragged as an `NSPasteboardItem`, and no search option is given.
        unsafe {
            session.enumerateDraggingItemsWithOptions_forView_classes_searchOptions_usingBlock(
                NSDraggingItemEnumerationOptions::empty(),
                Some(&view),
                &classes,
                &options,
                &show,
            );
        }
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and `Source` does not implement `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        struct Source;

        unsafe impl NSObjectProtocol for Source {}

        unsafe impl NSDraggingSource for Source {
            #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
            fn operations(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
                // Finder moves on one volume and copies across volumes or with Option, given both. The Trash in the
                // Dock asks the source to delete. Winit's window takes any drop as a copy, and the tree decides
                // whether it moves. Other apps ignore a tab's private type.
                NSDragOperation::Copy
                    | NSDragOperation::Move
                    | NSDragOperation::Generic
                    | NSDragOperation::Delete
            }

            #[unsafe(method(draggingSession:movedToPoint:))]
            fn moved(&self, session: &NSDraggingSession, at: NSPoint) {
                turn(session, at);
            }

            #[unsafe(method(draggingSession:endedAtPoint:operation:))]
            fn ended(&self, _: &NSDraggingSession, at: NSPoint, operation: NSDragOperation) {
                let Some(NativeDrag { payload, viewport, window }) = NATIVE_DRAG.take() else {
                    return;
                };
                let end = match payload {
                    Payload::Files(dragged) if operation.contains(NSDragOperation::Delete) => {
                        Some(DragEnd::Thrown(dragged))
                    }
                    Payload::Files(dragged)
                        if operation
                            .intersects(NSDragOperation::Move | NSDragOperation::Generic) =>
                    {
                        Some(DragEnd::Moved(dragged))
                    }
                    Payload::Tab(_) => Some(DragEnd::Tab((at.x, at.y))),
                    Payload::Files(_) => None,
                };
                if let Some(end) = end {
                    super::end(viewport, end);
                }
                release(&window, at);
            }
        }
    );

    thread_local! {
        /// The source of every drag.
        static SOURCE: std::cell::OnceCell<Retained<Source>> = const { std::cell::OnceCell::new() };
        /// The ghost shown over the edge of a window.
        static OVERHANG: Cell<Option<Overhang>> = const { Cell::new(None) };
        /// The payload of the drag in progress.
        static NATIVE_DRAG: RefCell<Option<NativeDrag>> = const { RefCell::new(None) };
    }

    /// Builds a press of the left button.
    fn mouse(window: &NSWindow, kind: NSEventType, at: NSPoint) -> Option<Retained<NSEvent>> {
        let time = NSApplication::sharedApplication(window.mtm())
            .currentEvent()
            .map_or(0.0, |e| e.timestamp());
        let flags = NSEventModifierFlags::empty();
        let number = window.windowNumber();
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, at, flags, time, number, None, 0, 1, 1.0,
        )
    }

    pub(super) fn start(
        ctx: &egui::Context,
        paths: &[PathBuf],
        picture: Option<&Picture>,
    ) -> Option<()> {
        let shared = picture.and_then(|picture| DragImage::new(picture, ctx.zoom_factor()));
        let item = |(n, path): (usize, &PathBuf)| {
            let url =
                NSURL::fileURLWithPath(&NSString::from_str(&crate::workspace::paths::native(path)));
            let image = match &shared {
                // One image stands for every file.
                Some(shared) => (n == 0).then(|| shared.clone()),
                None => {
                    // Each icon after the first sits a little lower and to the right, as Finder stacks them.
                    let mut icon = DragImage::icon(path);
                    icon.grab.x -= 4.0 * n as f64;
                    icon.grab.y -= 4.0 * n as f64;
                    Some(icon)
                }
            };
            (ProtocolObject::from_retained(url), image)
        };
        let items = paths.iter().enumerate().map(item).collect();
        begin(ctx, items, Payload::Files(paths.to_vec()))
    }

    pub(super) fn start_tab(ctx: &egui::Context, path: &Path, pictures: TabPictures) -> Option<()> {
        let item = NSPasteboardItem::new();
        let path_string = NSString::from_str(&crate::workspace::paths::native(path));
        item.setString_forType(&path_string, &NSString::from_str(TAB)).then_some(())?;
        let image = |picture: Option<Picture>| DragImage::new(&picture?, ctx.zoom_factor());
        let tab = image(pictures.tab).unwrap_or_else(|| DragImage::icon(path));
        let items = vec![(ProtocolObject::from_retained(item), Some(tab.clone()))];
        let (window, opens_window) = (image(pictures.window), pictures.opens_window);
        begin(ctx, items, Payload::Tab(TabImages { tab, window, opens_window, in_window: false }))
    }

    /// A dragged item and its image, if it shows one.
    type Item = (Retained<ProtocolObject<dyn NSPasteboardWriting>>, Option<DragImage>);

    /// Starts a drag of `items` under the pointer, out of the window of the viewport that draws now.
    fn begin(ctx: &egui::Context, items: Vec<Item>, payload: Payload) -> Option<()> {
        let mtm = MainThreadMarker::new()?;
        let window = super::ns_window(ctx)?;
        let view = window.contentView()?;
        let at = window.convertPointFromScreen(NSEvent::mouseLocation());
        let event = mouse(&window, NSEventType::LeftMouseDragged, at)?;
        let at = view.convertPoint_fromView(at, None);
        let item = |(writer, image): Item| {
            let item = NSDraggingItem::initWithPasteboardWriter(mtm.alloc(), &writer);
            match image {
                Some(image) => image.show(&item, &view, at),
                // AppKit requires a frame that is not empty.
                // SAFETY: an item may have no contents.
                None => unsafe {
                    item.setDraggingFrame_contents(NSRect::new(at, NSSize::new(1.0, 1.0)), None)
                },
            }
            item
        };
        let tab = matches!(payload, Payload::Tab(_));
        let items: Vec<_> = items.into_iter().map(item).collect();
        let items = NSArray::from_retained_slice(&items);
        let source = SOURCE
            .with(|s| s.get_or_init(|| unsafe { msg_send![Source::alloc(mtm), init] }).clone());
        let viewport = ctx.viewport_id();
        NATIVE_DRAG.replace(Some(NativeDrag { payload, viewport, window: window.clone() }));
        let session = view.beginDraggingSessionWithItems_event_source(
            &items,
            &event,
            ProtocolObject::from_ref(&*source),
        );
        // A dropped tab always moves somewhere, so its picture does not slide back.
        session.setAnimatesToStartingPositionsOnCancelOrFail(!tab);
        Some(())
    }

    /// Lets the left button go over `window` at the point `at` of the screen.
    fn release(window: &NSWindow, at: NSPoint) {
        let mtm = window.mtm();
        let at = window.convertPointFromScreen(at);
        if let Some(up) = mouse(window, NSEventType::LeftMouseUp, at) {
            NSApplication::sharedApplication(mtm).postEvent_atStart(&up, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use egui::ViewportId;

    use super::{DragEnd, WindowOwner, end, moved_out, tab_dropped, thrown_away, title};

    #[test]
    fn each_viewport_takes_only_the_ends_of_its_own_drags() {
        let root = egui::Context::default();
        let other = ViewportId::from_hash_of("other");
        end(other, DragEnd::Moved(vec![PathBuf::from("/other/a")]));
        end(ViewportId::ROOT, DragEnd::Moved(vec![PathBuf::from("/root/a")]));
        end(other, DragEnd::Tab((1.0, 2.0)));
        end(ViewportId::ROOT, DragEnd::Thrown(vec![PathBuf::from("/root/b")]));
        assert_eq!(moved_out(&root), [PathBuf::from("/root/a")]);
        assert_eq!(moved_out(&root), Vec::<PathBuf>::new());
        assert_eq!(tab_dropped(&root), None);
        assert_eq!(thrown_away(&root), [PathBuf::from("/root/b")]);
        let left = super::take(other, Ok);
        assert_eq!(
            left,
            [DragEnd::Moved(vec![PathBuf::from("/other/a")]), DragEnd::Tab((1.0, 2.0))]
        );
    }

    #[test]
    fn the_last_tab_drop_of_a_viewport_wins() {
        let root = egui::Context::default();
        end(ViewportId::ROOT, DragEnd::Tab((1.0, 1.0)));
        end(ViewportId::ROOT, DragEnd::Tab((2.0, 2.0)));
        assert_eq!(tab_dropped(&root), Some((2.0, 2.0)));
        assert_eq!(tab_dropped(&root), None);
    }

    #[test]
    fn a_drop_on_another_window_of_this_process_is_not_a_drop_on_its_own() {
        let pid = std::process::id();
        let owner = WindowOwner { pid, window: 7 };
        assert!(owner.is_own(Some(7)));
        assert!(!owner.is_own(Some(8)));
        assert!(owner.is_own(None));
        assert!(!WindowOwner { pid: pid + 1, window: 9 }.is_own(None));
    }

    #[test]
    fn each_viewport_opens_with_a_title_of_its_own() {
        let (a, b) = (ViewportId::from_hash_of("a"), ViewportId::from_hash_of("b"));
        assert_eq!(title(ViewportId::ROOT), crate::NAME);
        assert_ne!(title(a), title(b));
        assert_ne!(title(a), title(ViewportId::ROOT));
    }
}
