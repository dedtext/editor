//! A web page that the system's webview draws over a view.
//!
//! The webview is a native child of the window rather than something that egui paints, so it is placed once a frame
//! by [`place`], after everything else is drawn. A page that no view drew on a frame is hidden. Under one of egui's
//! popups, a picture of the page stands in for the webview, because a native view would cover the popup.
//!
//! The pages that a view keeps are [`Page`]s, which keep only an id and the [`Site`] that the page serves, so that a
//! view may move between threads. Each webview lives in this thread's host, built on the frame after its page is first
//! drawn and dropped on the frame after its page is dropped.

mod find;
pub(crate) mod html;
mod serve;
mod snapshot;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use egui::Ui;
use raw_window_handle::HasWindowHandle;

use crate::system::work::{self, Work, lock};

pub(crate) use serve::address;
#[cfg(test)]
pub(crate) use serve::{asset, unbrotli};
pub(crate) use serve::{asset_url, encode_query, mime};

/// The most messages that a page keeps for its view to read.
const MESSAGES: usize = 64;

/// The scheme of the pages that the editor serves to its webviews.
const SCHEME: &str = "ded";

/// The seconds that a page waits after the last change to its text before loading the text again.
pub(crate) const SETTLE: f64 = 0.3;

/// The files and the text that one page may load.
pub(crate) struct Site {
    /// The address that the page opens at.
    start: String,
    /// The folder or file whose files the page may load.
    root: PathBuf,
    /// The files built into the editor.
    assets: &'static [(&'static str, &'static [u8])],
    /// The text that the file at a path is served as, in place of the file on disk, such as an unsaved edit.
    text: Mutex<Option<(PathBuf, Arc<str>)>>,
    /// Whether the page may run its scripts and load from the web.
    trusted: AtomicBool,
    /// The addresses on the web that the page requested to open.
    links: Mutex<Vec<String>>,
    /// Whether the process that draws the page ended, so that the page loads again on the next frame.
    crashed: AtomicBool,
    /// The script that the view keeps running on the page, such as one that sets a PDF's zoom.
    script: Mutex<Option<String>>,
    /// Whether the script runs on the next frame.
    script_due: AtomicBool,
    /// The scripts that run once on the next frame.
    once: Mutex<Vec<String>>,
    /// The messages that the page sent, other than a link to open.
    messages: Mutex<Vec<String>>,
    /// Where the keys go on the next frame, into the webview where true and back to the editor where false.
    focus: Mutex<Option<bool>>,
    /// The picture that stands in for the page under one of egui's popups.
    picture: Mutex<Option<Picture>>,
    /// The count of times that the page came out from under a popup.
    uncovered: AtomicU64,
    /// Whether a pinch magnifies the page natively.
    magnifies: bool,
    /// Whether the page browses the web in a tab. Such a page is not served files and follows a link in place.
    browses: bool,
    /// The address on the web that the page goes to on the next frame.
    goto: Mutex<Option<String>>,
    /// The title that the page's document last gave.
    title: Mutex<Option<String>>,
    /// The address of the page that the webview last started to load.
    current: Mutex<String>,
    /// The time within which a second crash of the page's process ends the reloads, if the page is so patient.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only WebKit on macOS reports a crash")
    )]
    patience: Option<std::time::Duration>,
    /// When the page's process last ended.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only WebKit on macOS reports a crash")
    )]
    last_crash: Mutex<Option<std::time::Instant>>,
    /// Whether the page crashed too often to load again.
    gave_up: AtomicBool,
    /// The reads of files that the page requested.
    reads: Mutex<Vec<Work<()>>>,
    waker: work::Waker,
}

impl Site {
    /// The site that opens at `start` and may load the files in `root` and the `assets`.
    pub(crate) fn new(
        ctx: &egui::Context,
        start: String,
        root: PathBuf,
        assets: &'static [(&'static str, &'static [u8])],
    ) -> Site {
        Site {
            root,
            assets,
            text: Mutex::new(None),
            trusted: AtomicBool::new(false),
            crashed: AtomicBool::new(false),
            script: Mutex::new(None),
            script_due: AtomicBool::new(false),
            once: Mutex::new(Vec::new()),
            messages: Mutex::new(Vec::new()),
            focus: Mutex::new(None),
            picture: Mutex::new(None),
            uncovered: AtomicU64::new(0),
            links: Mutex::new(Vec::new()),
            reads: Mutex::new(Vec::new()),
            magnifies: true,
            browses: false,
            goto: Mutex::new(None),
            title: Mutex::new(None),
            current: Mutex::new(start.clone()),
            patience: None,
            last_crash: Mutex::new(None),
            gave_up: AtomicBool::new(false),
            start,
            waker: work::Waker::new(ctx),
        }
    }

    /// The site that browses the web from `url`.
    ///
    /// A page whose process ends twice within `patience` stops loading and offers the system's browser instead.
    pub(crate) fn browsing(
        ctx: &egui::Context,
        url: String,
        patience: std::time::Duration,
    ) -> Site {
        let site = Site::new(ctx, url, PathBuf::new(), &[]);
        let trusted = AtomicBool::new(true);
        Site { trusted, browses: true, patience: Some(patience), ..site }
    }

    /// Notes that the page's process ended, and gives up on the page where it ended twice within its patience.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only WebKit on macOS reports a crash")
    )]
    fn crash(&self) {
        let now = std::time::Instant::now();
        let last = lock(&self.last_crash).replace(now);
        let again = last.zip(self.patience).is_some_and(|(last, patience)| now - last < patience);
        match again {
            true => self.gave_up.store(true, Ordering::Relaxed),
            false => self.crashed.store(true, Ordering::Relaxed),
        }
        self.waker.wake();
    }

    /// Leaves a pinch to the page's script rather than to the webview's magnification.
    ///
    /// It suits a page that zooms its own content, such as the PDF viewer.
    pub(crate) fn zooming_itself(self) -> Site {
        Site { magnifies: false, ..self }
    }
}

/// The state of the picture that stands in for a page under one of egui's popups.
enum Picture {
    /// The webview is taking the picture, and the page stays shown until the picture arrives.
    Taking,
    /// The picture is `None` where the platform took none.
    Taken(Option<Arc<egui::ColorImage>>),
}

/// The pages whose views dropped them.
static CLOSED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The id of the next page.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A view's page, whose webview the host keeps.
pub(crate) struct Page {
    id: u64,
    site: Arc<Site>,
    /// The find in the page.
    find: ui::page_find::PageFind,
    /// The count of matches that the page last gave back for the find's query.
    found: Option<ui::page_find::Found>,
    /// The messages of the page for its view.
    for_view: Vec<String>,
    /// The texture of the picture that stands in for the page under a popup.
    picture: Option<(Arc<egui::ColorImage>, egui::TextureHandle)>,
}

impl Page {
    pub(crate) fn new(site: Site) -> Page {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Page {
            id,
            site: Arc::new(site),
            find: Default::default(),
            found: None,
            for_view: Vec::new(),
            picture: None,
        }
    }

    /// Serves `text` in place of the file at `path` and loads the page again.
    pub(crate) fn set_text(&self, path: &Path, text: String) {
        *lock(&self.site.text) = Some((path.to_path_buf(), Arc::from(text)));
        self.reload();
    }

    /// Lets the page run its scripts and load from the web where `trusted`, and loads it again where that changed.
    pub(crate) fn set_trusted(&self, trusted: bool) {
        if self.site.trusted.swap(trusted, Ordering::Relaxed) != trusted {
            self.reload();
        }
    }

    /// Runs `script` on the page on the next frame, and again after every load of the page.
    pub(crate) fn set_script(&self, script: String) {
        *lock(&self.site.script) = Some(script);
        self.site.script_due.store(true, Ordering::Relaxed);
        self.site.waker.wake();
    }

    /// Runs `script` on the page once on the next frame.
    pub(crate) fn run_once(&self, script: String) {
        lock(&self.site.once).push(script);
        self.site.waker.wake();
    }

    /// Takes the messages that the page sent since the last call.
    ///
    /// The page's own messages, such as the count of a find's matches, never reach the view.
    pub(crate) fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.for_view)
    }

    /// Moves the keyboard into the webview where `to_page`, or else back to the editor.
    fn focus(&self, to_page: bool) {
        *lock(&self.site.focus) = Some(to_page);
        self.site.waker.wake();
    }

    /// Handles the messages that the page sent for itself, and sets the others apart for the view.
    fn receive(&mut self, ui: &Ui, page: egui::Id) {
        let messages = std::mem::take(&mut *lock(&self.site.messages));
        for message in messages {
            match message.as_str() {
                "key find" => {
                    self.find.find();
                    self.focus(false);
                }
                "key escape" if self.find.bar.open => self.close_find(),
                "key escape" => {}
                // A click in the page makes it the part of the window that has the keys, as a click in the code does.
                "focus" => ui.memory_mut(|m| m.request_focus(page)),
                _ => match message.strip_prefix("found ").map(find::read_found) {
                    Some(found) => self.found = found,
                    None => self.for_view.push(message),
                },
            }
        }
    }

    /// Paints the picture that stands in for the page in `rect`.
    ///
    /// The picture is painted from the frame that it arrives, so the page never shows blank once the webview hides.
    fn paint_picture(&mut self, ui: &Ui, rect: egui::Rect, picture: Option<Arc<egui::ColorImage>>) {
        let Some(picture) = picture else {
            self.picture = None;
            return;
        };
        let stale = self.picture.as_ref().is_none_or(|(drawn, _)| !Arc::ptr_eq(drawn, &picture));
        if stale {
            let name = format!("web page {}", self.id);
            let texture =
                ui.ctx().load_texture(name, (*picture).clone(), egui::TextureOptions::LINEAR);
            self.picture = Some((picture, texture));
        }
        if let Some((_, texture)) = &self.picture {
            let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(texture.id(), rect, whole, egui::Color32::WHITE);
        }
    }

    /// Closes the find.
    fn close_find(&mut self) {
        self.find.bar.open = false;
        self.found = None;
        self.run_once("window.dedFind?.(null);".into());
        self.focus(true);
    }

    /// Loads the page again from its start on the next frame.
    pub(crate) fn reload(&self) {
        HOST.with_borrow_mut(|host| {
            host.pages.entry(self.id).or_insert_with(|| Entry::new(&self.site, None)).reload = true;
        });
    }

    /// Reads the title that the page's document last gave.
    ///
    /// A blank title counts as none.
    pub(crate) fn title(&self) -> Option<String> {
        lock(&self.site.title).clone().filter(|title| !title.trim().is_empty())
    }

    /// Reads the address of the page that the webview last started to load.
    pub(crate) fn url(&self) -> String {
        lock(&self.site.current).clone()
    }

    /// Why the webview failed to open.
    pub(crate) fn failure(&self) -> Option<String> {
        HOST.with_borrow(|host| host.pages.get(&self.id)?.webview.as_ref()?.as_ref().err().cloned())
    }

    /// The id that the page takes the editor's keys by.
    fn keys_id(&self) -> egui::Id {
        egui::Id::unique(("web page", self.id))
    }

    /// Reserves the rest of `ui` for the page.
    ///
    /// The page answers ⌘F where it has the editor's keys, or where `page_keys` says that the window gave its tab them.
    pub(crate) fn show(&mut self, ui: &mut Ui, page_keys: bool) {
        let page = self.keys_id();
        self.receive(ui, page);
        // ⌘F reaches the page through its script while the page has the keys, and here while the editor has them.
        let focused = page_keys || ui.memory(|m| m.has_focus(page));
        if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.find.find();
        }
        let picture = match &*lock(&self.site.picture) {
            Some(Picture::Taken(picture)) => picture.clone(),
            _ => None,
        };
        if self.find.bar.open {
            // Over the picture egui can draw, so the card sits in the window, where a popup stacks over the card.
            let floating = picture.is_none();
            let requests =
                ui::page_find::bar(ui, page, &mut self.find, self.found.as_ref(), floating);
            if requests.closed {
                self.close_find();
            } else if requests.search || requests.step.is_some() {
                let step = requests.step.map_or(0, |forward| if forward { 1 } else { -1 });
                // A step after a change searches again, so the page always matches the query in the box.
                let step = if requests.search { 0 } else { step };
                self.run_once(find::script(&self.find, step));
            }
        }
        let rect = ui.available_rect_before_wrap();
        // A page that crashed too often hides its webview, so it no longer loads.
        if self.site.gave_up.load(Ordering::Relaxed) {
            let url = self.url();
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.centered_and_justified(|ui| {
                    if ui::output_tail(ui, "This page keeps crashing.", "Open in Browser") {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                });
            });
            return;
        }
        ui.interact(rect, page, egui::Sense::focusable_noninteractive());
        ui.allocate_rect(rect, egui::Sense::hover());
        self.paint_picture(ui, rect, picture);
        let shown = rect.intersect(ui.clip_rect());
        let viewport = ui.ctx().viewport_id();
        let failure = HOST.with_borrow_mut(|host| {
            let entry = host.pages.entry(self.id).or_insert_with(|| Entry::new(&self.site, None));
            entry.viewport.get_or_insert(viewport);
            entry.rect = Some(shown);
            entry.webview.as_ref()?.as_ref().err().cloned()
        });
        if let Some(why) = failure {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.centered_and_justified(|ui| {
                    ui::hint(ui, &format!("Could not show the page: {why}"))
                });
            });
        }
        let links = std::mem::take(&mut *lock(&self.site.links));
        links.into_iter().for_each(|link| ui.ctx().open_url(egui::OpenUrl::new_tab(link)));
        lock(&self.site.reads).retain_mut(|read| {
            read.take();
            read.outcome().is_none()
        });
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        lock(&CLOSED).push(self.id);
    }
}

thread_local! {
    /// The webviews that only the thread that draws the window touches.
    static HOST: RefCell<Host> = RefCell::default();
}

/// The webviews of the window.
///
/// Whatever is left when the thread ends is leaked rather than dropped. Dropping a webview after its window is gone
/// calls into the platform's toolkit, and a panic in a thread's destructor aborts the process.
#[derive(Default)]
struct Host {
    pages: HashMap<u64, Entry>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.pages.drain().for_each(|(_, entry)| std::mem::forget(entry));
    }
}

/// Drops `entry` and its webview.
fn close(entry: Entry) {
    let closed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(entry)));
    if closed.is_err() {
        eprintln!("ded: a webview panicked as it closed");
    }
}

/// Drops every webview while the windows are still open.
pub(crate) fn close_all() {
    lock(&CLOSED).clear();
    let pages = HOST.with_borrow_mut(|host| std::mem::take(&mut host.pages));
    pages.into_values().for_each(close);
}

/// Drops the webviews in the window of `viewport` while the window is still open.
///
/// A page that the window draws again gets a new webview, in whichever window then draws the page.
pub(crate) fn close_viewport(viewport: egui::ViewportId) {
    let pages = HOST.with_borrow_mut(|host| {
        let ids: Vec<u64> = (host.pages.iter())
            .filter(|(_, entry)| entry.viewport == Some(viewport))
            .map(|(&id, _)| id)
            .collect();
        ids.into_iter().filter_map(|id| host.pages.remove(&id)).collect::<Vec<_>>()
    });
    pages.into_iter().for_each(close);
}

/// The webview of one page.
struct Entry {
    site: Arc<Site>,
    /// The viewport of the window that the webview is a child of. The first window to draw the page sets it.
    viewport: Option<egui::ViewportId>,
    /// The webview, or why it failed to open.
    webview: Option<Result<wry::WebView, String>>,
    /// The context of the webview.
    context: Option<wry::WebContext>,
    /// Where the page was drawn on this frame.
    rect: Option<egui::Rect>,
    /// Where the webview was last put in pixels while it was shown.
    shown: Option<wry::Rect>,
    /// Whether the page loads again from its start on the next frame.
    reload: bool,
}

impl Entry {
    fn new(site: &Arc<Site>, viewport: Option<egui::ViewportId>) -> Entry {
        Entry {
            site: site.clone(),
            viewport,
            webview: None,
            context: None,
            rect: None,
            shown: None,
            reload: false,
        }
    }
}

/// Puts each webview of the window drawing now where its view drew the page and hides the rest.
///
/// A page drawn for the first time gets its webview here, as a child of `window`. Without `window`, as for a window
/// whose native window the platform does not give, the page says that it cannot be shown there. A shown page draws
/// again every `frame` on Linux.
///
/// The pages leave the host and every lock is free before any call into WebKit or GTK, which may call a handler back.
pub(crate) fn place(
    ctx: &egui::Context,
    window: Option<&impl HasWindowHandle>,
    #[cfg_attr(not(target_os = "linux"), expect(unused_variables))] frame: std::time::Duration,
) {
    let closed = std::mem::take(&mut *lock(&CLOSED));
    let all = HOST.with_borrow_mut(|host| std::mem::take(&mut host.pages));
    let viewport = Some(ctx.viewport_id());
    let (mut pages, others): (HashMap<u64, Entry>, HashMap<u64, Entry>) =
        all.into_iter().partition(|(_, entry)| entry.viewport == viewport);
    let (gone, others): (HashMap<u64, Entry>, HashMap<u64, Entry>) =
        others.into_iter().partition(|(id, _)| closed.contains(id));
    HOST.with_borrow_mut(|host| host.pages.extend(others));
    closed.iter().filter_map(|id| pages.remove(id)).chain(gone.into_values()).for_each(close);
    if pages.is_empty() {
        return;
    }
    #[cfg(target_os = "linux")]
    if let Err(why) = pump_gtk(ctx, pages.values().any(|entry| entry.shown.is_some()), frame) {
        pages
            .values_mut()
            .for_each(|entry| _ = entry.webview.get_or_insert_with(|| Err(why.clone())));
        return give_back(pages);
    }
    let pressed =
        ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
    let ppp = ctx.pixels_per_point();
    for entry in pages.values_mut() {
        let rect = entry.rect.take();
        if entry.webview.is_none() && rect.is_some() {
            let Some(window) = window else {
                entry.webview = Some(Err("this window cannot show pages".into()));
                continue;
            };
            let mut context = wry::WebContext::new(data_folder());
            entry.webview = Some(build(&entry.site, &mut context, window));
            entry.context = Some(context);
            // The new webview opens at the start already.
            entry.reload = false;
        }
        let Some(Ok(webview)) = &entry.webview else { continue };
        if std::mem::take(&mut entry.reload) {
            _ = webview.load_url(&entry.site.start);
        }
        // A crash loads again the page that was showing.
        if entry.site.crashed.swap(false, Ordering::Relaxed) {
            _ = webview.load_url(&lock(&entry.site.current));
        }
        if let Some(url) = lock(&entry.site.goto).take() {
            _ = webview.load_url(&url);
        }
        if entry.site.script_due.swap(false, Ordering::Relaxed) {
            let script = lock(&entry.site.script).clone();
            script.inspect(|script| _ = webview.evaluate_script(script));
        }
        let once = std::mem::take(&mut *lock(&entry.site.once));
        once.iter().for_each(|script| _ = webview.evaluate_script(script));
        match lock(&entry.site.focus).take() {
            Some(true) => _ = webview.focus(),
            Some(false) => _ = webview.focus_parent(),
            None => {}
        }
        let rect = rect.filter(|rect| rect.is_positive());
        let under_popup = rect.is_some_and(|rect| covered(ctx, rect));
        let pictured = freeze(&entry.site, webview, under_popup);
        // The webview stays until the picture that stands in for the page is ready, so the page never shows blank.
        let rect = rect.filter(|_| !(under_popup && pictured));
        let bounds = rect.map(|rect| pixels(rect, ppp));
        if bounds != entry.shown {
            if let Some(bounds) = bounds.or_else(|| entry.shown.map(outside)) {
                _ = webview.set_bounds(bounds);
            }
            if bounds.is_some() != entry.shown.is_some() {
                _ = webview.set_visible(bounds.is_some());
            }
            entry.shown = bounds;
        }
        // A click elsewhere in the window takes the keys back from the page, so the editor's shortcuts work again.
        if pressed.is_some_and(|at| rect.is_some_and(|rect| !rect.contains(at))) {
            _ = webview.focus_parent();
        }
    }
    give_back(pages);
}

/// Whether the webview of `site` should hide behind its picture.
///
/// A popup that lies over the page has `webview` take the picture, and the picture goes once no popup does.
fn freeze(site: &Arc<Site>, webview: &wry::WebView, under_popup: bool) -> bool {
    if !under_popup {
        if lock(&site.picture).take().is_some() {
            site.uncovered.fetch_add(1, Ordering::Relaxed);
        }
        return false;
    }
    let mut picture = lock(&site.picture);
    match *picture {
        Some(Picture::Taken(_)) => return true,
        Some(Picture::Taking) => return false,
        None => *picture = Some(Picture::Taking),
    }
    drop(picture);
    let (owner, uncovered) = (site.clone(), site.uncovered.load(Ordering::Relaxed));
    snapshot::take(webview, move |image| {
        // A picture that arrives after the popup closed belongs to no popup, and is dropped.
        if owner.uncovered.load(Ordering::Relaxed) == uncovered {
            *lock(&owner.picture) = Some(Picture::Taken(image.map(Arc::new)));
            owner.waker.wake();
        }
    });
    false
}

/// Returns `pages` to the host.
fn give_back(pages: HashMap<u64, Entry>) {
    HOST.with_borrow_mut(|host| {
        for (id, entry) in pages {
            match host.pages.get_mut(&id) {
                Some(newer) => {
                    let (rect, reload) = (newer.rect.take(), newer.reload || entry.reload);
                    *newer = Entry { rect, reload, ..entry };
                }
                None => _ = host.pages.insert(id, entry),
            }
        }
    });
}

/// Starts GTK on the first call and runs its pending events.
///
/// The pages keep the window drawing while any is `visible`, because GTK only runs when a frame runs it.
#[cfg(target_os = "linux")]
fn pump_gtk(ctx: &egui::Context, visible: bool, frame: std::time::Duration) -> Result<(), String> {
    thread_local! {
        static STARTED: std::cell::OnceCell<Result<(), String>> = const { std::cell::OnceCell::new() };
    }
    let started = STARTED
        .with(|started| started.get_or_init(|| gtk::init().map_err(|e| e.to_string())).clone());
    started.map_err(|why| format!("GTK did not start: {why}"))?;
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    if visible {
        ctx.request_repaint_after(frame);
    }
    Ok(())
}

/// The folder where the webviews keep their data.
fn data_folder() -> Option<PathBuf> {
    Some(crate::system::storage::cache().join("webview"))
}

/// Opens a hidden webview of `site` as a child of `window`.
fn build(
    site: &Arc<Site>,
    context: &mut wry::WebContext,
    window: &impl HasWindowHandle,
) -> Result<wry::WebView, String> {
    let (served, navigated, opened, loaded, titled) =
        (site.clone(), site.clone(), site.clone(), site.clone(), site.clone());
    #[cfg(target_os = "macos")]
    let crashed = site.clone();
    let builder = wry::WebViewBuilder::new_with_web_context(context)
        .with_visible(false)
        .with_url(&site.start)
        .with_asynchronous_custom_protocol(SCHEME.into(), move |_, request, responder| {
            serve::respond(&served, request, responder);
        })
        .with_navigation_handler(move |url| navigates(&navigated, &url))
        // A load starts the page afresh, so the view's script runs on it again.
        .with_on_page_load_handler(move |event, url| match event {
            wry::PageLoadEvent::Started => *lock(&loaded.current) = url,
            wry::PageLoadEvent::Finished => {
                loaded.script_due.store(true, Ordering::Relaxed);
                loaded.waker.wake();
            }
        })
        .with_document_title_changed_handler(move |title| {
            *lock(&titled.title) = Some(title);
            titled.waker.wake();
        })
        .with_initialization_script(PAGE)
        .with_ipc_handler(move |request| {
            let message = request.into_body();
            match message.strip_prefix("open ") {
                Some(url) if serve::web(url) && opened.browses => {
                    *lock(&opened.goto) = Some(url.to_string());
                }
                Some(url) if serve::web(url) => lock(&opened.links).push(url.to_string()),
                Some(_) => return,
                None => {
                    let mut messages = lock(&opened.messages);
                    messages.push(message);
                    // A page whose view never reads its messages, such as an HTML file's, keeps only the latest.
                    let over = messages.len().saturating_sub(MESSAGES);
                    messages.drain(..over);
                }
            }
            opened.waker.wake();
        });
    #[cfg(target_os = "windows")]
    let builder = wry::WebViewBuilderExtWindows::with_https_scheme(builder, false);
    #[cfg(target_os = "macos")]
    let builder = wry::WebViewBuilderExtDarwin::with_on_web_content_process_terminate_handler(
        builder,
        move || {
            crashed.crash();
        },
    );
    // `wry` panics on a window that it cannot hold a webview in, such as one on Wayland.
    let built =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| builder.build_as_child(window)));
    let webview = match built {
        Ok(built) => built.map_err(|e| e.to_string())?,
        Err(_) => return Err("this window cannot hold a webview".into()),
    };
    if site.magnifies {
        magnify_on_pinch(&webview);
    }
    Ok(webview)
}

/// Lets a pinch magnify the page in `webview`.
///
/// WebView2 and WebKitGTK magnify on a pinch already. WebKit on macOS does so only once it is allowed.
fn magnify_on_pinch(webview: &wry::WebView) {
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS;
        // SAFETY: the view is alive, and the setter takes a plain flag.
        unsafe { webview.webview().setAllowsMagnification(true) };
    }
    #[cfg(not(target_os = "macos"))]
    let _ = webview;
}

/// The editor's own script in every page.
const PAGE: &str = include_str!("page.js");

/// Whether the webview of `site` goes to `url`.
///
/// It goes to the site's own files and to the addresses that a page makes itself. It goes to the web only where the
/// page is trusted, as a frame of another site does.
fn navigates(site: &Site, url: &str) -> bool {
    let is_internal = serve::on_editor_origin(url)
        || ["about:", "data:", "blob:"].iter().any(|s| url.starts_with(s));
    is_internal || (serve::web(url) && site.trusted.load(Ordering::Relaxed))
}

/// Whether one of egui's popups or menus lies over any of `rect`.
///
/// Toasts are not among them, because the window draws them in a window of their own while a page is shown.
fn covered(ctx: &egui::Context, rect: egui::Rect) -> bool {
    use egui::Order::{Debug, Foreground, Tooltip};
    ctx.memory(|memory| {
        let layers = memory.areas().visible_layer_ids();
        let above =
            layers.into_iter().filter(|layer| matches!(layer.order, Foreground | Tooltip | Debug));
        above.filter_map(|layer| memory.area_rect(layer.id)).any(|area| area.intersects(rect))
    })
}

/// Whether a webview was shown on the last frame, over which egui cannot draw.
pub(crate) fn any_visible(ctx: &egui::Context) -> bool {
    let viewport = Some(ctx.viewport_id());
    HOST.with_borrow(|host| {
        host.pages.values().any(|entry| entry.viewport == viewport && entry.shown.is_some())
    })
}

/// The rectangle `rect` in points as the webview's bounds in pixels.
fn pixels(rect: egui::Rect, ppp: f32) -> wry::Rect {
    let (min, size) = ((rect.min.to_vec2() * ppp).round(), (rect.size() * ppp).round());
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(min.x as i32, min.y as i32).into(),
        size: wry::dpi::PhysicalSize::new(size.x as u32, size.y as u32).into(),
    }
}

/// Moves `bounds` past the left edge of the window at the same size, so that the page keeps its layout.
///
/// AppKit gives a drag of files to a hidden `WKWebView` that lies under the pointer, so a hidden webview may not stay
/// over the window.
fn outside(bounds: wry::Rect) -> wry::Rect {
    const LEFT: i32 = -100_000;
    wry::Rect { position: wry::dpi::PhysicalPosition::new(LEFT, 0).into(), ..bounds }
}

#[cfg(test)]
mod tests;
