//! The files that Finder asks the editor to open, such as by Open With or a double click.
//!
//! Finder sends the files as an Apple Event, not as arguments. The first run of the bundle that Finder starts becomes the
//! editor and reads the event as it launches. A later run passes the files on to the running editor.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread as _, MainThreadMarker, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSObjectProtocol, NSString, NSURL};

use crate::system::work;

/// The files that Finder sent since the last [`take`].
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Whether the Apple Event that launched the app arrived.
static LAUNCHED: AtomicBool = AtomicBool::new(false);
/// Wakes the app once files arrive.
static ON_OPEN: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

/// Converts the four characters of an Apple Event code.
const fn code(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Handler` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "DedFinderHandler"]
    struct Handler;

    impl Handler {
        #[unsafe(method(openDocuments:withReply:))]
        fn open_documents(&self, event: &AnyObject, _reply: &AnyObject) {
            let files = files(event);
            work::lock(&OPENED).extend(files);
            LAUNCHED.store(true, Ordering::Release);
            if let Some(on_open) = &*work::lock(&ON_OPEN) {
                on_open();
            }
        }

        #[unsafe(method(openApplication:withReply:))]
        fn open_application(&self, _event: &AnyObject, _reply: &AnyObject) {
            LAUNCHED.store(true, Ordering::Release);
        }

        #[unsafe(method(willFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &AnyObject) {
            // AppKit installs its own handlers just before this, so these replace them.
            let manager: Retained<AnyObject> =
                unsafe { msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager] };
            let handlers = [(sel!(openDocuments:withReply:), b"odoc"), (sel!(openApplication:withReply:), b"oapp")];
            for (selector, id) in handlers {
                let () = unsafe {
                    msg_send![&*manager, setEventHandler: self, andSelector: selector,
                        forEventClass: code(b"aevt"), andEventID: code(id)]
                };
            }
        }
    }

    unsafe impl NSObjectProtocol for Handler {}
);

/// Reads the paths of the files in the open-documents `event`.
fn files(event: &AnyObject) -> Vec<PathBuf> {
    let list: Option<Retained<AnyObject>> =
        unsafe { msg_send![event, paramDescriptorForKeyword: code(b"----")] };
    let Some(list) = list else { return Vec::new() };
    let count: isize = unsafe { msg_send![&*list, numberOfItems] };
    // The items of a descriptor list count from 1.
    (1..=count)
        .filter_map(|at| {
            let item: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*list, descriptorAtIndex: at] };
            let url: Option<Retained<NSURL>> = unsafe { msg_send![&*item?, fileURLValue] };
            url?.path().map(|path| PathBuf::from(path.to_string()))
        })
        .collect()
}

/// Installs the handler of Finder's open-documents events once AppKit launches, and calls `on_open` as files arrive.
///
/// The call has to come before the app's event loop starts.
pub(crate) fn listen(on_open: impl Fn() + Send + 'static) {
    *work::lock(&ON_OPEN) = Some(Box::new(on_open));
    let handler: Retained<Handler> = unsafe { msg_send![Handler::alloc(), init] };
    let center: Retained<AnyObject> =
        unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let name = NSString::from_str("NSApplicationWillFinishLaunchingNotification");
    let () = unsafe {
        msg_send![&*center, addObserver: &*handler, selector: sel!(willFinishLaunching:),
            name: &*name, object: std::ptr::null::<AnyObject>()]
    };
    // The center does not retain its observers, and the handler serves for the life of the process.
    std::mem::forget(handler);
}

/// Takes the files that Finder sent since the last call.
pub(crate) fn take() -> Vec<PathBuf> {
    std::mem::take(&mut *work::lock(&OPENED))
}

/// Keeps `files` for the next [`take`].
pub(crate) fn put_back(files: Vec<PathBuf>) {
    work::lock(&OPENED).splice(0..0, files);
}

/// Reads the files that Finder launched this run of the bundle with, and none where Finder sends none by `limit`.
pub(crate) fn launch_files(limit: Duration) -> Vec<PathBuf> {
    let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
    listen(|| {});
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    let mode = NSString::from_str("kCFRunLoopDefaultMode");
    let deadline = Instant::now() + limit;
    while !LAUNCHED.load(Ordering::Acquire) && Instant::now() < deadline {
        let date: Retained<AnyObject> =
            unsafe { msg_send![objc2::class!(NSDate), dateWithTimeIntervalSinceNow: 0.05_f64] };
        let event: Option<Retained<objc2_app_kit::NSEvent>> = unsafe {
            msg_send![&*app, nextEventMatchingMask: u64::MAX, untilDate: &*date, inMode: &*mode, dequeue: true]
        };
        if let Some(event) = event {
            app.sendEvent(&event);
        }
    }
    take()
}

/// Whether this run is the executable inside an app bundle.
pub(crate) fn in_bundle() -> bool {
    std::env::current_exe()
        .is_ok_and(|exe| crate::workspace::paths::native(&exe).contains(".app/Contents/MacOS/"))
}

/// Whether the Dock, Finder or another part of macOS started this run of the bundle.
pub(crate) fn launched_by_system() -> bool {
    // An app that macOS launches is a child of `launchd`, which is always process 1.
    in_bundle() && std::os::unix::process::parent_id() == 1
}

/// Finds the app bundle that has `exe` as its executable.
fn bundle(exe: &Path) -> Option<&Path> {
    let macos = exe.parent().filter(|folder| folder.ends_with("Contents/MacOS"))?;
    macos.ancestors().nth(2).filter(|app| app.extension() == Some(OsStr::new("app")))
}

/// Has macOS launch the bundle of `exe` with `args` and `variables`, and returns whether it did within `limit`.
///
/// macOS gives the permissions of a program to the app that started it. An app that a shell starts has the
/// permissions of the shell's terminal, and an app that macOS launches has its own.
///
/// An `exe` outside a bundle or text that is not Unicode is not launched. A slow launch counts as a success.
/// A missing bundle is not launched either, because macOS would show an alert about it.
pub(crate) fn launch(
    exe: &Path,
    args: &[OsString],
    variables: impl Iterator<Item = (OsString, OsString)>,
    limit: Duration,
) -> bool {
    let Some(app) = bundle(exe).filter(|app| app.is_dir()) else { return false };
    let args: Option<Vec<_>> =
        args.iter().map(|arg| arg.to_str().map(NSString::from_str)).collect();
    let Some(args) = args else { return false };
    // The shell's terminal set these two about itself, and macOS sets them for the app that it launches.
    let (names, values): (Vec<_>, Vec<_>) = variables
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| !matches!(name.as_str(), "__CFBundleIdentifier" | "XPC_SERVICE_NAME"))
        .map(|(name, value)| (NSString::from_str(&name), NSString::from_str(&value)))
        .unzip();
    let names: Vec<&NSString> = names.iter().map(|name| &**name).collect();
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    configuration.setCreatesNewApplicationInstance(true);
    configuration.setArguments(&NSArray::from_retained_slice(&args));
    configuration.setEnvironment(&NSDictionary::from_retained_objects(&names, &values));
    let (sender, launched) = mpsc::channel();
    let done = block2::RcBlock::new(move |app: *mut NSRunningApplication, _: *mut NSError| {
        _ = sender.send(!app.is_null());
    });
    NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
        &NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&crate::native(app)), true),
        &configuration,
        Some(&done),
    );
    launched.recv_timeout(limit).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apple_event_code_reads_its_four_characters_in_order() {
        assert_eq!(code(b"odoc"), 0x6f64_6f63);
    }

    #[test]
    fn only_the_executable_of_a_bundle_has_a_bundle() {
        let app = |exe: &'static str| bundle(Path::new(exe));
        assert_eq!(app("/a/Ded.app/Contents/MacOS/ded"), Some(Path::new("/a/Ded.app")));
        assert_eq!(app("/a/Contents/MacOS/ded"), None);
        assert_eq!(app("/a/Ded.app/Contents/Resources/ded"), None);
        assert_eq!(app("/a/.cargo/bin/ded"), None);
    }

    #[test]
    fn an_executable_outside_a_bundle_is_not_launched() {
        let exe = Path::new("/a/.cargo/bin/ded");
        assert!(!launch(exe, &[], std::iter::empty(), Duration::ZERO));
    }

    #[test]
    fn a_bundle_that_does_not_exist_is_not_launched() {
        let exe = crate::testing::folder("no-bundle", &[]).join("No.app/Contents/MacOS/no");
        assert!(!launch(&exe, &[], std::iter::empty(), Duration::ZERO));
    }

    #[test]
    fn take_empties_the_files_that_arrived() {
        work::lock(&OPENED).push(PathBuf::from("/a"));
        assert_eq!(take(), vec![PathBuf::from("/a")]);
        assert!(take().is_empty());
        put_back(vec![PathBuf::from("/b")]);
        assert_eq!(take(), vec![PathBuf::from("/b")]);
    }
}
