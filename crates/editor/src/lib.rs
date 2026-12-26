//! The editor `ded`.

mod app;
mod document;
mod drivers;
mod features;
mod filetype;
mod focus;
mod media;
#[cfg(feature = "play")]
mod play;
mod system;
mod views;
mod window;
mod workspace;

#[cfg(test)]
mod measure;
#[cfg(test)]
mod testing;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The name that the window and the operating system know the app by.
pub(crate) const NAME: &str = "Ded";

pub use app::{NewWindow, Relaunch};
pub use system::restart::start_new_build;
pub use system::work::{command, spawn};
pub use workspace::paths::native;

/// The soft limit of open files that the editor asks for.
///
/// Each window watches up to 64 files with descriptors of its own, and the default soft limit of macOS is 256.
#[cfg(unix)]
const FILE_LIMIT: libc::rlim_t = 4096;

/// Raises the soft limit of open files to [`FILE_LIMIT`], or to the hard limit where that is lower.
#[cfg(unix)]
fn raise_file_limit() {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is a valid rlimit that the calls read and write.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            limit.rlim_cur = limit.rlim_cur.max(limit.rlim_max.min(FILE_LIMIT));
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

#[cfg(not(unix))]
fn raise_file_limit() {}

/// Builds this person's address in the folder of [`system::storage::runtime`].
pub(crate) fn address() -> system::instance::Address {
    system::instance::Address::for_person(&system::storage::runtime())
}

/// Whether the Dock or Finder launched this run of the app bundle while no editor runs.
///
/// Such a run becomes the editor. The Dock would show an editor that it started as a second app.
pub fn is_first_launch() -> bool {
    #[cfg(target_os = "macos")]
    return system::finder::launched_by_system() && !address().answers();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Reads the files that Finder launched this run of the app bundle with, and none for any other run.
pub fn finder_files() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    if system::finder::in_bundle() {
        return system::finder::launch_files(std::time::Duration::from_secs(1));
    }
    Vec::new()
}

/// Has macOS launch the app bundle of `exe` with `args` and `variables`, and returns whether it did.
///
/// Other systems and an `exe` outside a bundle always give false.
pub fn launch(
    exe: &Path,
    args: &[std::ffi::OsString],
    variables: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> bool {
    #[cfg(target_os = "macos")]
    return system::finder::launch(exe, args, variables, system::Limits::default().background);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (exe, args, variables);
        false
    }
}

/// Sends the absolute `paths` to the running editor, and returns whether an editor took them.
///
/// The editor warns that `marks` were trimmed from the end of a lone path. A new window starts its terminals in `here`.
pub fn send(paths: &[PathBuf], marks: &str, here: Option<&Path>) -> bool {
    let (paths, marks, here) = (paths.to_vec(), marks.into(), here.map(Path::to_path_buf));
    let request = system::instance::Request::Open { paths, marks, here };
    system::instance::send(&address(), &request).is_some()
}

/// Opens the absolute path `target` and waits until the file's tab closes.
///
/// Where no editor runs, `start` starts one.
pub fn wait(target: &Path, marks: &str, start: impl FnOnce() -> Result<()>) -> Result<()> {
    let sent = system::instance::Sent { path: target.to_path_buf(), marks: marks.to_string() };
    let request = system::instance::Request::Wait(sent);
    let stream = match system::instance::send(&address(), &request) {
        Some(stream) => stream,
        None => {
            start()?;
            let patience = system::Limits::default().interactive;
            let stream =
                system::instance::within(patience, || system::instance::send(&address(), &request));
            stream.context("the editor did not start")?
        }
    };
    system::instance::waited(stream)
}

/// The path that exists once trailing punctuation is trimmed from `typed`.
pub fn trimmed(typed: &Path) -> Option<(PathBuf, String)> {
    system::pasted::trimmed(typed)
}

/// Plays the script of `shots/` at `script` headlessly in `theme`, and saves its shots in `out`.
#[cfg(feature = "play")]
pub fn play(script: &Path, theme: &str, out: &Path) -> Result<()> {
    play::run(script, theme, out)
}

/// Runs the editor with a window for each of `windows`. `relaunch` starts the new build at a restart.
///
/// Where another editor already runs, as when two runs of `ded` start at once, the windows go to that editor.
pub fn app(mut windows: Vec<NewWindow>, relaunch: std::sync::Arc<Relaunch>) -> Result<()> {
    // The ptys of a restart close in every program that this editor starts, so they are claimed before any starts.
    features::terminal::resume::inherit(
        windows.iter_mut().flat_map(|window| &mut window.terminals),
    );
    raise_file_limit();
    let listener = match system::instance::Listener::listen(address(), app::wake) {
        Ok(listener) => Some(listener),
        Err(_) if address().answers() => {
            // The run of `ded --wait` that started this editor sends its own request to the other editor.
            for NewWindow { target, open, marks, here, .. } in
                windows.into_iter().filter(|window| !window.wait)
            {
                send(&target.into_iter().chain(open).collect::<Vec<_>>(), &marks, here.as_deref());
            }
            return Ok(());
        }
        // An editor that cannot listen still works, and a run of `ded` then starts another editor.
        Err(_) => None,
    };
    if listener.is_some() {
        features::recents::recover();
    }
    let first = windows.first();
    let size =
        first.and_then(|first| first.size).map_or(window::WINDOW.into(), window::popout::points);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(size)
        .with_title(system::desktop::title(egui::ViewportId::ROOT))
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false)
        // eframe makes a window's surface transparent only where the first window's is, and the toasts' own window
        // needs a transparent surface. The editor's panels cover all of this one.
        .with_transparent(true)
        .with_icon(icon());
    if let Some(at) = first.and_then(|first| first.at) {
        viewport = viewport.with_position(window::popout::points(at).to_pos2());
    }
    #[cfg(target_os = "macos")]
    system::finder::listen(app::wake);
    eframe::run_native(
        NAME,
        eframe::NativeOptions { viewport, ..Default::default() },
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            let windows = with_finder_files(windows, system::finder::take());
            let app = app::App::new(&cc.egui_ctx, windows, listener, relaunch);
            system::restart::report_open();
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

/// Opens the `files` that Finder launched the app with in an empty first window.
///
/// AppKit hands the files over before the app starts. After a restart, the files open as later ones do.
#[cfg(target_os = "macos")]
fn with_finder_files(windows: Vec<NewWindow>, files: Vec<PathBuf>) -> Vec<NewWindow> {
    if files.is_empty() {
        return windows;
    }
    if windows == [NewWindow::default()] {
        return vec![NewWindow::showing(files)];
    }
    system::finder::put_back(files);
    windows
}

/// Has `command` alone inherit the ptys of the running shells that `windows` carry.
pub fn hand_down(command: &mut std::process::Command, windows: &[NewWindow]) {
    #[cfg(unix)]
    {
        let terminals = windows.iter().flat_map(|window| &window.terminals);
        let ptys = terminals.filter_map(|terminal| terminal.live.map(|live| live.pty)).collect();
        system::pty::hand_down(command, ptys);
    }
    #[cfg(not(unix))]
    let _ = (command, windows);
}

/// Opens the window `id` that `new` describes in the viewport that draws in `ctx` now.
pub(crate) fn start_window(
    ctx: &egui::Context,
    id: window::WindowId,
    new: NewWindow,
) -> window::Root {
    let NewWindow { target, open, marks, wait, terminals, pages, popouts, here, resumes, .. } = new;
    features::terminal::resume::arrive(id, terminals);
    features::browser::arrive(id, pages);
    window::popout::arrive(id, popouts);
    if resumes {
        features::recents::arrive(id, system::state::Opened::default());
    }
    let folders: Vec<PathBuf> = target.iter().filter(|t| t.is_dir() && !wait).cloned().collect();
    let mut root = window::Root::new_as(ctx, id, folders, features::backup::folder());
    root.window.waiting = wait;
    let data = system::storage::data();
    let deadline = std::time::Instant::now() + root.window.shared.limits.frame;
    let preferences = system::state::Store::open(ctx, system::storage::settings(), deadline);
    root.window.shared.settings = window::Settings::new(preferences);
    let history = system::state::Store::open(ctx, data.join(system::state::HISTORY), deadline);
    root.extensions.recents = features::recents::Recents::new(history);
    let usage = system::state::Store::open(ctx, data.join(system::state::USAGE), deadline);
    root.extensions.tree.skeleton = features::files::skeleton::Skeleton::new(usage);
    ctx.set_theme(root.window.shared.settings.opening_mode());
    let notebook = &mut root.extensions.notebook;
    notebook.outputs = Some(system::storage::data().join("notebook/outputs"));
    notebook.results = Some(system::storage::cache().join("notebook/results"));
    notebook.results.iter().cloned().for_each(system::caches::shelve);
    notebook.tidy(ctx);
    let servers = filetype::Kind::ALL.iter().flat_map(|kind| kind.filetype().servers);
    servers.filter_map(|server| server.dialect.caches()).for_each(system::caches::shelve);
    root.caches = system::caches::sweep_once(ctx, root.window.shared.limits.disk_budget);
    root.home = std::env::home_dir();
    root.extensions.terminals.here = here;
    let platform = &mut root.window.shared.platform;
    platform.pick_path = Box::new(system::desktop::pick_path);
    platform.pick_save = Box::new(system::desktop::pick_save);
    platform.new_window = Box::new(app::request_window);
    platform.clipboard =
        system::clipboard::Clipboard::new(std::sync::Arc::new(system::clipboard::Desktop));
    if let Some(file) = target.as_ref().filter(|t| !t.is_dir()) {
        root.open_sent(ctx, file);
        // A run of `ded --wait` is there to edit its file, so the caret starts in its text.
        if wait {
            root.window.focus.move_to(root.window.tabs.active());
        }
    }
    if let Some(target) = &target {
        root.window.warn_trimmed(target, &marks);
    }
    for path in &open {
        root.open_sent(ctx, path);
    }
    root
}

/// Decodes the icon of the Dock and the app switcher for today.
fn icon() -> egui::IconData {
    let (today, _) = system::season::day_at(system::season::now());
    let suppressed = system::preferences::mascot_suppressed(&system::storage::settings());
    system::season::icon(today.is_hallowtide() && !suppressed)
}
