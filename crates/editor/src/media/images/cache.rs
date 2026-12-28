//! The cache of a document's images.
//!
//! An image is one pixel to a point, as the tab of an image file shows it at first. A name that ends in `@2x` or `@3x`
//! before its extension is an image for a denser screen, which shows at a half or a third of its pixels. The density
//! that a PNG or a JPEG may give is ignored.
//!
//! An image at a web address is fetched only where the build has the feature `network`, and then only where it is on
//! this machine or its document is trusted. A window trusts a file or a folder only for its session.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ui::code::{CodeFence, ImageState};

use crate::document::doc::{Stamp, stamp};
use crate::system::Limits;
use crate::system::preferences::Trusted;
use crate::system::work::Work;
use crate::workspace::paths;

use super::{Image, Svg, ToSvg};

/// Reads the bytes at a web address, giving up past the size of a message or the time of background work.
pub type Fetch = Arc<dyn Fn(&str, &Limits) -> Result<Vec<u8>, String> + Send + Sync>;

/// The images of one document.
#[derive(Default)]
pub struct Images {
    images: HashMap<Key, Entry>,
    /// The images that failed and are read again after their folder changed.
    retries: HashSet<Key>,
    /// Whether the document names a web address that the cache is not trusted to fetch.
    untrusted: bool,
    /// What the head of each clip that the document names says about it.
    clips: HashMap<Key, Clip>,
}

/// A clip of a document as read.
enum Clip {
    /// The job that reads the head of its file.
    Work(Work<Option<Option<String>>>, PathBuf),
    /// The words that the clip's head gives, and the file that was read.
    Read(Option<std::sync::Arc<str>>, Option<PathBuf>),
    /// Its file cannot be read.
    Missing(PathBuf),
}

/// The key of an image in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(u64);

impl Key {
    fn new(source: impl std::hash::Hash) -> Key {
        Key(egui::util::hash(source))
    }
}

/// An image of a document as read.
struct Entry {
    state: State,
    /// The file that the image is read from, if the source is a file.
    path: Option<PathBuf>,
    /// The file's modification time and length.
    stamp: Stamp,
    /// The number of the frame that last drew it.
    drawn: u64,
    /// The time in seconds at which the animation started.
    start: Option<f64>,
}

enum State {
    /// The job that reads, fetches or draws the image.
    Work(Work<Result<(Image, Stamp), String>>),
    Image(Box<Image>),
    /// It could not be loaded.
    Failed,
}

/// The permission of a document to fetch from the web.
struct Remote<'a> {
    fetch: &'a Fetch,
    limits: Limits,
    /// Whether the window trusts the document to fetch from any address.
    trusted: bool,
}

/// The images of a window.
pub(crate) struct Sources {
    pub(crate) offers: Offers,
    /// Reads the image at a web address that a document names.
    pub(crate) fetch: Fetch,
}

impl Default for Sources {
    fn default() -> Self {
        Sources { offers: Offers::default(), fetch: Arc::new(fetch) }
    }
}

impl Sources {
    /// Opens the images of the document at `document`.
    pub(crate) fn of<'a>(
        &'a self,
        cache: &'a mut Images,
        document: &'a str,
        trusted: bool,
        limits: Limits,
    ) -> DocumentImages<'a> {
        DocumentImages { cache, document, remote: Remote { fetch: &self.fetch, limits, trusted } }
    }

    /// Opens the images of the document at `document`.
    pub(crate) fn untrusted<'a>(
        &'a self,
        cache: &'a mut Images,
        document: &'a str,
        limits: Limits,
    ) -> DocumentImages<'a> {
        let remote = Remote { fetch: &self.fetch, limits, trusted: false };
        DocumentImages { cache, document, remote }
    }
}

/// The images of one document.
pub(crate) struct DocumentImages<'a> {
    cache: &'a mut Images,
    /// The path of the document.
    document: &'a str,
    remote: Remote<'a>,
}

impl DocumentImages<'_> {
    /// The image that `source` names.
    pub(crate) fn image(&mut self, ctx: &egui::Context, source: &str) -> ImageState {
        self.cache.state(ctx, self.document, source, &self.remote)
    }

    /// Starts drawing `fence` where it is new.
    pub(crate) fn fence(
        &mut self,
        ctx: &egui::Context,
        to_svg: ToSvg,
        fence: CodeFence<'_>,
    ) -> ImageState {
        self.cache.fence(ctx, to_svg, fence)
    }

    /// The image whose bytes are in the `data:` address that `source` writes.
    pub(crate) fn data(
        &mut self,
        ctx: &egui::Context,
        hash: u64,
        source: &dyn Fn() -> String,
    ) -> ImageState {
        self.cache.data_state(ctx, hash, source)
    }

    /// Reads the card of the clip that `source` names.
    ///
    /// A clip at a web address is never fetched, so the card of such a clip has only its name.
    pub(crate) fn clip(&mut self, ctx: &egui::Context, source: &str) -> ImageState {
        self.cache.clip(ctx, self.document, source)
    }

    /// Whether the document named a web address that it is not trusted to fetch.
    pub(crate) fn take_untrusted(&mut self) -> bool {
        std::mem::take(&mut self.cache.untrusted)
    }
}

impl Images {
    /// Starts reading a new image `source` of the document at `document`, and returns its state.
    fn state(
        &mut self,
        ctx: &egui::Context,
        document: &str,
        source: &str,
        remote: &Remote<'_>,
    ) -> ImageState {
        // An image whose bytes are in its address is kept by a hash of it.
        if source.starts_with("data:") {
            return self.data_state(ctx, egui::util::hash(source), &|| source.to_string());
        }
        let key = match (web(source), file(source)) {
            (Some(_), _) if !cfg!(feature = "network") => return ImageState::Unshown,
            (Some(host), _) if remote.trusted || on_this_machine(host) => Key::new(source),
            (Some(_), _) => {
                self.untrusted = true;
                return ImageState::Unshown;
            }
            (None, Some(_)) => Key::new((document, source)),
            (None, None) => return ImageState::Unshown,
        };
        if !self.images.contains_key(&key) {
            let fetch = web(source).is_some().then(|| (Arc::clone(remote.fetch), remote.limits));
            let path = local(document, source).filter(|_| fetch.is_none());
            self.start(ctx, key, source.to_string(), fetch, path);
        }
        self.read(ctx, key, density(source))
    }

    /// Starts reading the head of a new clip `source` of the document at `document`, and returns its card.
    fn clip(&mut self, ctx: &egui::Context, document: &str, source: &str) -> ImageState {
        let key = Key::new(("clip", document, source));
        let clip = self.clips.entry(key).or_insert_with(|| {
            if source.starts_with("data:") {
                let about = crate::media::clips::about_data(source);
                return Clip::Read(about.map(Into::into), None);
            }
            let Some(path) = local(document, source).filter(|_| web(source).is_none()) else {
                return Clip::Read(None, None);
            };
            let file = path.clone();
            let work = Work::start(ctx, None, move |job| {
                job.send(crate::media::clips::about_file(&file).ok());
                Ok(())
            });
            Clip::Work(work, path)
        });
        if let Clip::Work(work, path) = clip {
            match work.take().pop() {
                Some(Some(about)) => *clip = Clip::Read(about.map(Into::into), Some(path.clone())),
                Some(None) => *clip = Clip::Missing(path.clone()),
                None if work.outcome().is_some() => *clip = Clip::Missing(path.clone()),
                None => return ImageState::Waiting,
            }
        }
        match clip {
            Clip::Read(about, _) => ImageState::Media(about.clone()),
            Clip::Missing(_) => ImageState::Unshown,
            Clip::Work(..) => ImageState::Waiting,
        }
    }

    /// Starts drawing a new `fence` with `to_svg`, and returns the state of the drawing.
    ///
    /// A drawing is kept by the hash of the fence and the colors, so a change of theme draws it again.
    fn fence(&mut self, ctx: &egui::Context, to_svg: ToSvg, fence: CodeFence<'_>) -> ImageState {
        let key = Key::new((fence.hash, fence.colors));
        if !self.images.contains_key(&key) {
            let (scale, max_side) = (ctx.pixels_per_point(), ctx.input(|i| i.max_texture_side));
            let (text, colors) = (fence.text.to_string(), fence.colors);
            let work = Work::start(ctx, None, move |job| {
                let svg = Svg::convert(&text, None, Some((to_svg, colors)));
                job.send(svg.and_then(|svg| svg.draw(scale, max_side)).map(|image| (image, None)));
                Ok(())
            });
            self.insert(ctx, key, work, None);
        }
        self.read(ctx, key, 1.0)
    }

    /// Starts decoding the `data:` image whose hash is `hash` where it is new, and returns its state.
    fn data_state(
        &mut self,
        ctx: &egui::Context,
        hash: u64,
        source: &dyn Fn() -> String,
    ) -> ImageState {
        let key = Key::new(("data:", hash));
        if !self.images.contains_key(&key) {
            self.start(ctx, key, source(), None, None);
        }
        self.read(ctx, key, 1.0)
    }

    /// Starts to read the image at `address` as `key`.
    fn start(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        address: String,
        fetch: Option<(Fetch, Limits)>,
        path: Option<PathBuf>,
    ) {
        let (scale, max_side) = (ctx.pixels_per_point(), ctx.input(|i| i.max_texture_side));
        let file = path.clone();
        let work = Work::start(ctx, None, move |job| {
            let image = match (data(&address), fetch, file) {
                (Some(bytes), ..) => {
                    bytes.and_then(|b| Image::from_bytes(&b, scale, max_side)).map(|i| (i, None))
                }
                (None, Some((fetch, limits)), _) => (fetch(&address, &limits))
                    .and_then(|b| Image::from_bytes(&b, scale, max_side))
                    .map(|i| (i, None)),
                (None, None, Some(path)) => {
                    // The stamp is taken before the read, so a write during the read is seen as a change later.
                    let stamp = stamp(&path);
                    Image::read_any(&path, scale, max_side).map(|image| (image, stamp))
                }
                (None, None, None) => Err("it is not an image".into()),
            };
            job.send(image);
            Ok(())
        });
        self.insert(ctx, key, work, path);
    }

    /// Keeps the image that `work` reads as `key`.
    fn insert(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        work: Work<Result<(Image, Stamp), String>>,
        path: Option<PathBuf>,
    ) {
        let (state, drawn) = (State::Work(work), ctx.cumulative_frame_nr());
        self.images.insert(key, Entry { state, path, stamp: None, drawn, start: None });
    }

    /// Receives what the job of the image kept as `key` sent, and returns its state at `density` pixels to a point.
    fn read(&mut self, ctx: &egui::Context, key: Key, density: f32) -> ImageState {
        let Some(entry) = self.images.get_mut(&key) else { return ImageState::Waiting };
        if let State::Work(work) = &mut entry.state {
            match work.take().pop() {
                Some(Ok((image, stamp))) => {
                    (entry.state, entry.stamp) = (State::Image(Box::new(image)), stamp)
                }
                Some(Err(_)) => entry.state = State::Failed,
                None if work.outcome().is_some() => entry.state = State::Failed,
                None => {}
            }
        }
        entry.drawn = ctx.cumulative_frame_nr();
        if !matches!(entry.state, State::Work(_)) {
            self.retries.remove(&key);
        }
        match &mut entry.state {
            State::Image(image) => {
                let size = image.size() / density;
                let texture = image.texture(ctx, &mut entry.start);
                texture.map_or(ImageState::Waiting, |t| ImageState::Ready(t.id(), size))
            }
            State::Work(_) if self.retries.contains(&key) => ImageState::Unshown,
            State::Work(_) => ImageState::Waiting,
            State::Failed => ImageState::Unshown,
        }
    }

    /// The decoded images.
    pub fn decoded(&self) -> impl Iterator<Item = (Key, u64, usize)> {
        self.images.iter().filter_map(|(&key, entry)| match &entry.state {
            State::Image(image) => Some((key, entry.drawn, image.bytes())),
            _ => None,
        })
    }

    /// Drops the image kept as `key`.
    pub fn drop_image(&mut self, key: Key) {
        self.images.remove(&key);
        self.retries.remove(&key);
    }

    /// Forgets each image of a file in `folder` that is stale or unreadable.
    pub fn touched(&mut self, folder: &str) {
        let in_folder =
            |path: &Path| path.parent().is_some_and(|parent| parent == Path::new(folder));
        self.clips.retain(|_, clip| match clip {
            Clip::Read(_, Some(path)) | Clip::Missing(path) => !in_folder(path),
            Clip::Read(_, None) | Clip::Work(..) => true,
        });
        let retries = &mut self.retries;
        self.images.retain(|&key, entry| {
            let Some(path) = &entry.path else { return true };
            let in_folder = path.parent().is_some_and(|parent| parent == Path::new(folder));
            let unchanged = || match entry.state {
                State::Failed => false,
                _ => entry.stamp.is_none() || entry.stamp == stamp(path),
            };
            let valid = !in_folder || matches!(entry.state, State::Work(_)) || unchanged();
            if !valid && matches!(entry.state, State::Failed) {
                retries.insert(key);
            }
            valid
        });
    }
}

/// The window's offers to trust in its session.
#[derive(Default)]
pub struct Offers {
    /// The files that a toast offered to trust.
    offered: HashSet<String>,
    /// The files whose documents left out images or scripts from the web.
    blocked: HashSet<String>,
}

impl Offers {
    /// Whether the document of the file at `path` left out images or scripts from the web, while `trust` lacks the file.
    pub fn blocks(&self, path: &str, trust: &Trusted) -> bool {
        !trust.trusts(path) && self.blocked.contains(path)
    }

    /// Whether a toast offers to trust the file at `path` now.
    ///
    /// The file is noted as one that leaves out what it asks for, which the palette then offers to trust.
    /// No toast offers while the offer is `suppressed`.
    pub fn offers(&mut self, path: &str, trust: &Trusted, suppressed: bool) -> bool {
        if trust.trusts(path) {
            return false;
        }
        self.blocked.insert(path.to_string());
        !suppressed && self.offered.insert(path.to_string())
    }
}

/// Reads the image at the web address `address`.
#[cfg(feature = "network")]
pub fn fetch(address: &str, limits: &Limits) -> Result<Vec<u8>, String> {
    use ureq::tls::{TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).build();
    let timeout = Some(limits.background);
    let config = ureq::Agent::config_builder().tls_config(tls).timeout_global(timeout);
    let agent: ureq::Agent = config.build().into();
    let mut response = agent.get(address).call().map_err(|why| why.to_string())?;
    let body = response.body_mut().with_config().limit(limits.message_size as u64);
    body.read_to_vec().map_err(|why| why.to_string())
}

/// Reads nothing because this build does not fetch from the web.
#[cfg(not(feature = "network"))]
pub fn fetch(_: &str, _: &Limits) -> Result<Vec<u8>, String> {
    Err("this build fetches nothing from the web".into())
}

/// Resolves the image `source` of the document at `document` to the path of a file.
pub(crate) fn local(document: &str, source: &str) -> Option<PathBuf> {
    file(source).map(|file| paths::linked(document, file))
}

/// The path that the image `source` names before its query or fragment.
fn file(source: &str) -> Option<&str> {
    let source = source.trim();
    let scheme = source.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if source.is_empty() || scheme {
        return None;
    }
    source.split(['?', '#']).next()
}

/// The bytes that are written in the `data:` address `source`.
///
/// The data is in base64 where the kind ends in `;base64`, and else is text with bytes escaped as `%XX`.
fn data(source: &str) -> Option<Result<Vec<u8>, String>> {
    use base64::Engine as _;
    let (kind, data) = source.strip_prefix("data:")?.split_once(',')?;
    if kind.ends_with(";base64") {
        let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD.decode(data);
        return Some(bytes.map_err(|why| why.to_string()));
    }
    Some(Ok(paths::unescaped(data)))
}

/// Parses the host of the web address `source`.
fn web(source: &str) -> Option<&str> {
    let source = source.trim();
    let rest = (source.strip_prefix("https://")).or_else(|| source.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    // A port follows the last colon, except within the brackets of an IPv6 address.
    let host = match host.rsplit_once(':') {
        Some((name, port)) if !port.contains(']') => name,
        _ => host,
    };
    (!host.is_empty()).then_some(host)
}

/// Whether `host` is this machine.
fn on_this_machine(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

/// Reads the count of pixels of the image `source` that make a point from a name that ends in `@2x` or `@3x`.
fn density(source: &str) -> f32 {
    if source.starts_with("data:") {
        return 1.0;
    }
    let name = source.split(['?', '#']).next().unwrap_or(source);
    let name = paths::name(name);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    match stem.rsplit_once('@').map(|(_, density)| density) {
        Some("2x") => 2.0,
        Some("3x") => 3.0,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use ui::testing::Screen;

    use super::*;
    use crate::media::images::testing::{decoded, png};
    use crate::testing::{draw_until, frames, image_sizes, notice, opened, window};
    use crate::window::{On, Root};

    #[test]
    fn an_image_beside_a_document_is_found_from_its_folder_and_a_web_address_is_not_a_file() {
        let document = "/notes/guide/README.md";
        assert_eq!(local(document, "chart.png"), Some(PathBuf::from("/notes/guide/chart.png")));
        assert_eq!(
            local(document, "../art/my%20logo.svg?v=2"),
            Some(PathBuf::from("/notes/art/my logo.svg"))
        );
        assert_eq!(local(document, "/srv/plot.png#top"), Some(PathBuf::from("/srv/plot.png")));
        for remote in
            ["https://example.com/a.png", "http://localhost:8000/a.png", "data:image/png;base64,AA"]
        {
            assert_eq!(local(document, remote), None, "{remote}");
        }
    }

    #[test]
    fn the_host_of_a_web_address_drops_its_port_and_user() {
        assert_eq!(web("https://img.shields.io/badge/a.svg"), Some("img.shields.io"));
        assert_eq!(web("http://me@localhost:8000/a.png"), Some("localhost"));
        assert_eq!(web("http://[::1]:8000/a.png"), Some("[::1]"));
        assert_eq!(web("http://127.0.0.1/a.png?x=1"), Some("127.0.0.1"));
        assert_eq!((web("ftp://example.com/a.png"), web("chart.png")), (None, None));
    }

    #[test]
    fn only_loopback_hosts_are_this_machine() {
        assert!(["localhost", "LOCALHOST", "127.0.0.1", "[::1]"].into_iter().all(on_this_machine));
        let elsewhere = ["example.com", "localhost.example.com", "10.0.0.1"];
        assert!(!elsewhere.into_iter().any(on_this_machine));
    }

    #[test]
    fn a_data_address_holds_its_bytes_in_base64_or_as_escaped_text() {
        assert_eq!(
            data("data:image/png;base64,iVBO\nRw=="),
            Some(Ok(vec![0x89, 0x50, 0x4e, 0x47]))
        );
        assert_eq!(data("data:image/svg+xml,%3Csvg%3E a"), Some(Ok(b"<svg> a".to_vec())));
        assert_eq!(data("data:text/plain,100%"), Some(Ok(b"100%".to_vec())));
        assert_eq!(data("chart.png"), None);
    }

    #[test]
    fn a_name_that_ends_in_2x_or_3x_shows_its_pixels_at_that_many_to_a_point() {
        assert_eq!(density("shots/window@2x.png"), 2.0);
        assert_eq!(density("icon@3x.jpg"), 3.0);
        assert_eq!(density("https://example.com/logo@2x.png?v=3"), 2.0);
        assert_eq!(density("me@home.png"), 1.0);
        assert_eq!(density("plain.png"), 1.0);
    }

    #[test]
    fn an_offer_of_trust_is_made_once_and_never_for_a_trusted_file() {
        let (mut offers, mut trust) = (Offers::default(), Trusted::default());
        assert!(
            offers.offers("/w/a.md", &trust, false) && !offers.offers("/w/a.md", &trust, false)
        );
        trust.folders.push("/w".into());
        assert!(trust.trusts("/w/docs/b.md") && !trust.trusts("/x/b.md"));
        assert!(!offers.offers("/w/c.md", &trust, false), "a trusted file is not offered");
        assert!(!offers.offers("/x/d.md", &trust, true) && offers.blocks("/x/d.md", &trust));
        trust.files.push("/x/d.md".into());
        assert!(trust.trusts("/x/d.md") && !offers.blocks("/x/d.md", &trust));
    }

    #[test]
    fn past_the_budget_the_image_drawn_longest_ago_is_dropped_and_read_again_when_it_shows() {
        use crate::window::Command;
        let files = [("notes.md", "![a](a.png)\n"), ("other.md", "![b](b.png)\n")];
        let (screen, mut app) = window("budget", &files);
        std::fs::write(app.root().join("a.png"), png(100, 100)).unwrap();
        std::fs::write(app.root().join("b.png"), png(100, 100)).unwrap();
        // A budget of one image and a half, so that the second image shown pushes out the first.
        app.shared.limits.image_budget = 100 * 100 * 4 * 3 / 2;
        for path in ["notes.md", "other.md"] {
            opened(&screen, &mut app, path);
            app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
            draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
        }
        frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
        assert_eq!((decoded(&mut app, "notes.md"), decoded(&mut app, "other.md")), (0, 1));
        opened(&screen, &mut app, "notes.md");
        draw_until(&screen, &mut app, |shot| image_sizes(shot) == [egui::vec2(100.0, 100.0)]);
        frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
        assert_eq!((decoded(&mut app, "notes.md"), decoded(&mut app, "other.md")), (1, 0));
    }

    #[test]
    fn an_image_whose_file_changes_on_disk_is_read_again_and_one_added_later_appears() {
        use crate::window::Command;
        let (screen, mut app) = window("reread", &[("notes.md", "![a](a.png) ![b](b.png)\n")]);
        std::fs::write(app.root().join("a.png"), png(30, 10)).unwrap();
        opened(&screen, &mut app, "notes.md");
        app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
        // A read that is still running when the folder is touched keeps what it reads, so `b` must have failed first.
        draw_until(&screen, &mut app, |shot| {
            image_sizes(shot) == [egui::vec2(30.0, 10.0)] && shot.has("b")
        });
        std::fs::write(app.root().join("a.png"), png(60, 10)).unwrap();
        std::fs::write(app.root().join("b.png"), png(20, 20)).unwrap();
        notice(&app, "a.png");
        draw_until(&screen, &mut app, |shot| {
            image_sizes(shot) == [egui::vec2(60.0, 10.0), egui::vec2(20.0, 20.0)]
        });
    }

    #[test]
    fn a_preview_shows_the_images_beside_its_file_and_one_named_2x_at_half_its_pixels() {
        use crate::window::Command;
        let notes = "Sales ![chart](art/chart.png) ![shot](shot@2x.png) ![gone](gone.png)\n";
        let (screen, mut app) = window("images", &[("notes.md", notes)]);
        std::fs::create_dir_all(app.root().join("art")).unwrap();
        std::fs::write(app.root().join("art/chart.png"), png(30, 10)).unwrap();
        std::fs::write(app.root().join("shot@2x.png"), png(40, 20)).unwrap();
        opened(&screen, &mut app, "notes.md");
        app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
        draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 2 && shot.has("gone"));
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert_eq!(image_sizes(&shot), [egui::vec2(30.0, 10.0), egui::vec2(20.0, 10.0)]);
        assert!(shot.has("gone"), "a missing image is its alt text: {:?}", shot.texts());
    }

    #[test]
    fn a_missing_image_keeps_its_alt_text_while_a_change_in_its_folder_reads_it_again() {
        let (screen, mut app) = window("reread", &[("notes.md", "Sales ![gone](gone.png)\n")]);
        opened(&screen, &mut app, "notes.md");
        app.run_command(
            &screen.ctx,
            crate::window::Command::ShowDocument,
            crate::window::On::Shown,
        );
        draw_until(&screen, &mut app, |shot| shot.has("gone"));
        notice(&app, "notes.md");
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        assert!(shot.has("gone"), "{shot:?}");
    }

    /// Shows the preview of `notes.md` in a window of `files`.
    fn previewed_remotely(
        name: &str,
        files: &[(&str, &str)],
    ) -> (Screen, Root, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let (screen, mut app) = window(name, files);
        let fetched = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let list = std::sync::Arc::clone(&fetched);
        app.shared.images.fetch = std::sync::Arc::new(move |address: &str, _| {
            list.lock().unwrap().push(address.to_string());
            Ok(png(30, 10))
        });
        opened(&screen, &mut app, "notes.md");
        app.run_command(
            &screen.ctx,
            crate::window::Command::ShowDocument,
            crate::window::On::Shown,
        );
        (screen, app, fetched)
    }

    #[cfg(not(feature = "network"))]
    #[test]
    fn a_build_without_the_network_fetches_no_image_and_does_not_offer_to() {
        let notes = "![a](https://example.com/a.png)\n\n![b](http://localhost:8888/b.png)\n";
        let (screen, mut app, fetched) = previewed_remotely("off", &[("notes.md", notes)]);
        let shot = frames(&screen, &mut app, vec![Vec::new(); 3]);
        assert!(!shot.has("Images from the web are hidden"), "{shot:?}");
        crate::testing::assert_window_idle(&screen, &mut app);
        assert!(fetched.lock().unwrap().is_empty());
    }

    #[cfg(feature = "network")]
    #[test]
    fn an_image_on_the_web_waits_for_its_file_to_be_trusted_and_then_is_fetched() {
        let notes = "![badge](https://example.com/badge.png)\n";
        let (screen, mut app, fetched) = previewed_remotely("remote", &[("notes.md", notes)]);
        draw_until(&screen, &mut app, |shot| shot.has("Images from the web are hidden"));
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        let folder = format!("Allow `{}/`", app.root().file_name().unwrap().to_string_lossy());
        assert!(shot.has("badge") && shot.has(&folder) && shot.has("Don't ask"), "{folder}");
        assert!(fetched.lock().unwrap().is_empty(), "nothing is fetched before it is trusted");
        frames(&screen, &mut app, ui::testing::click_frames(shot.at("Allow file")).to_vec());
        draw_until(&screen, &mut app, |shot| image_sizes(shot) == [egui::vec2(30.0, 10.0)]);
        assert_eq!(*fetched.lock().unwrap(), ["https://example.com/badge.png"]);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(!shot.has("Images from the web are hidden"), "the offer closes once taken");
    }

    #[cfg(feature = "network")]
    #[test]
    fn an_img_of_raw_html_on_the_web_waits_for_its_file_to_be_trusted_as_a_markdown_image_does() {
        let notes = "<p align=\"center\">\n  <img src=\"https://example.com/logo.png\" alt=\"logo\" width=\"60\">\n</p>\n";
        let (screen, mut app, fetched) = previewed_remotely("html", &[("notes.md", notes)]);
        draw_until(&screen, &mut app, |shot| shot.has("Images from the web are hidden"));
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(shot.has("logo") && fetched.lock().unwrap().is_empty(), "{shot:?}");
        frames(&screen, &mut app, ui::testing::click_frames(shot.at("Allow file")).to_vec());
        draw_until(&screen, &mut app, |shot| image_sizes(shot) == [egui::vec2(60.0, 20.0)]);
        assert_eq!(*fetched.lock().unwrap(), ["https://example.com/logo.png"]);
    }

    #[cfg(feature = "network")]
    #[test]
    fn an_image_on_this_machine_is_fetched_without_an_offer_to_trust() {
        let notes = "![plot](http://localhost:8888/plot.png)\n";
        let (screen, mut app, fetched) = previewed_remotely("loopback", &[("notes.md", notes)]);
        draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
        assert_eq!(*fetched.lock().unwrap(), ["http://localhost:8888/plot.png"]);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(!shot.has("Images from the web are hidden"), "{shot:?}");
    }

    #[cfg(feature = "network")]
    #[test]
    fn dont_show_again_stops_the_offer_for_every_file_and_trusting_a_folder_trusts_its_files() {
        let files = [
            ("notes.md", "![a](https://example.com/a.png)\n"),
            ("more.md", "![b](https://example.com/b.png)\n"),
        ];
        let (screen, mut app, fetched) = previewed_remotely("quiet", &files);
        draw_until(&screen, &mut app, |shot| shot.has("Don't ask"));
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        frames(&screen, &mut app, ui::testing::click_frames(shot.at("Don't ask")).to_vec());
        opened(&screen, &mut app, "more.md");
        app.run_command(
            &screen.ctx,
            crate::window::Command::ShowDocument,
            crate::window::On::Shown,
        );
        let shot = frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
        assert!(!shot.has("Images from the web are hidden") && shot.has("b"));
        assert!(fetched.lock().unwrap().is_empty());
        let root = crate::workspace::FilePath::from(app.root());
        app.shared.trust_folder(std::path::Path::new(&root));
        draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
        assert_eq!(*fetched.lock().unwrap(), ["https://example.com/b.png"]);
    }

    /// Opens the palette of commands for the file on the page, and collects the words that the palette draws.
    #[cfg(feature = "network")]
    fn palette(screen: &Screen, app: &mut Root) -> Vec<String> {
        app.extensions.palette.start(">", None);
        let shot = frames(screen, app, vec![Vec::new(), Vec::new()]);
        app.extensions.palette.open = false;
        shot.texts.iter().map(|text| text.text.clone()).collect()
    }

    #[cfg(feature = "network")]
    #[test]
    fn after_dont_ask_the_palette_offers_to_trust_the_file_and_then_to_forget_it() {
        let (screen, mut app, fetched) = previewed_remotely(
            "trust-palette",
            &[("notes.md", "![a](https://example.com/a.png)\n")],
        );
        draw_until(&screen, &mut app, |shot| shot.has("Don't ask"));
        let folder = format!("Trust `{}/`", app.root().file_name().unwrap().to_string_lossy());
        let names = palette(&screen, &mut app);
        assert!(!names.iter().any(|name| name.starts_with("Trust")), "{names:?}");
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        frames(&screen, &mut app, ui::testing::click_frames(shot.at("Don't ask")).to_vec());
        let names = palette(&screen, &mut app);
        assert!(
            names.contains(&"Trust notes.md".to_string()) && names.contains(&folder),
            "{names:?}"
        );
        assert!(!names.iter().any(|name| name.starts_with("Forget Trust")), "{names:?}");
        app.run_command(&screen.ctx, crate::window::Command::TrustFile, crate::window::On::Shown);
        draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
        assert_eq!(*fetched.lock().unwrap(), ["https://example.com/a.png"]);
        let state = app.shared.settings.store.state();
        let (suppress, trust) = (&state.suppress, &state.trust);
        assert!(suppress.trust_web && trust.files == [app.at("notes.md")], "{state:?}");
        let names = palette(&screen, &mut app);
        assert!(names.contains(&"Forget Trust in notes.md".to_string()), "{names:?}");
        assert!(!names.iter().any(|name| name.starts_with("Trust")), "{names:?}");
        app.run_command(&screen.ctx, crate::window::Command::ForgetTrust, crate::window::On::Shown);
        assert!(app.shared.settings.store.state().trust.files.is_empty());
        assert!(!app.shared.trust().trusts(&app.at("notes.md")));
    }

    /// The request for the fence of `lang` around `text`, in `colors`.
    fn fenced<'a>(lang: lex::Lang, text: &'a str, colors: ui::Diagram) -> CodeFence<'a> {
        CodeFence { lang, text, hash: egui::util::hash((lang, text)), colors }
    }

    /// How the row of Mermaid turns its text into SVG.
    fn mermaid() -> ToSvg {
        crate::filetype::Kind::svg_for(lex::Lang::Mermaid).unwrap()
    }

    /// Polls `images` for `fence` until its drawing is no longer waiting, and returns the state that it ends in.
    fn drawn(images: &mut Images, ctx: &egui::Context, fence: CodeFence<'_>) -> ImageState {
        let mut state = ImageState::Waiting;
        crate::testing::soon(|| {
            state = images.fence(ctx, mermaid(), fence);
            state != ImageState::Waiting
        });
        state
    }

    #[test]
    fn a_fence_is_drawn_again_in_another_theme_and_one_that_cannot_be_read_or_drawn_is_its_code() {
        use lex::Lang;
        let (ctx, mut images) = (egui::Context::default(), Images::default());
        let (dark, light) = (ui::Theme::dark().diagram(), ui::Theme::light().diagram());
        let text = "flowchart LR\n    a --> b";
        let ImageState::Ready(first, _) =
            drawn(&mut images, &ctx, fenced(Lang::Mermaid, text, dark))
        else {
            panic!("the diagram is not drawn")
        };
        let light_fence = fenced(Lang::Mermaid, text, light);
        assert_eq!(images.fence(&ctx, mermaid(), light_fence), ImageState::Waiting);
        let again = drawn(&mut images, &ctx, fenced(Lang::Mermaid, text, light));
        assert!(matches!(again, ImageState::Ready(texture, _) if texture != first), "{again:?}");
        let broken = fenced(Lang::Mermaid, "flowchart LR\n    a -->", dark);
        assert_eq!(drawn(&mut images, &ctx, broken), ImageState::Unshown);
        let rust = ui::code::Request::Fence(fenced(Lang::Rust, "fn main() {}", dark));
        let sources = Sources::default();
        let state = crate::views::document::answer(
            &mut sources.of(&mut images, "/w/a.md", false, Limits::default()),
            &ctx,
            rust,
        );
        assert_eq!(state, ImageState::Unshown);
        assert_eq!(images.images.len(), 3, "a fence that draws as code keeps nothing");
    }

    #[test]
    fn an_image_whose_address_starts_with_mermaid_is_not_a_diagram() {
        let (ctx, mut images, sources) =
            (egui::Context::default(), Images::default(), Sources::default());
        let source = "mermaid:flowchart%20LR";
        let state =
            sources.of(&mut images, "/w/notes.md", false, Limits::default()).image(&ctx, source);
        assert_eq!(state, ImageState::Unshown);
        assert!(images.images.is_empty());
    }

    #[test]
    fn a_preview_draws_a_mermaid_fence_as_its_diagram_and_then_stays_idle() {
        let notes = "Before\n\n```mermaid\nflowchart LR\n    a[Start] --> b[End]\n```\n\nafter\n";
        let (screen, mut app) = window("fence", &[("notes.md", notes)]);
        opened(&screen, &mut app, "notes.md");
        app.run_command(&screen.ctx, crate::window::Command::ShowDocument, On::Shown);
        draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        assert!(!shot.has("flowchart LR\n    a[Start] --> b[End]"), "{shot:?}");
        crate::testing::assert_window_idle(&screen, &mut app);
    }

    #[cfg(feature = "network")]
    #[test]
    fn a_fetch_reads_an_image_that_a_server_on_this_machine_gives() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = png(4, 2);
        let served = body.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            _ = stream.read(&mut request).unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                served.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&served).unwrap();
        });
        let fetched = fetch(&format!("http://127.0.0.1:{port}/a.png"), &Limits::default()).unwrap();
        server.join().unwrap();
        assert_eq!(fetched, body);
    }
}
