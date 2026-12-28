//! The platform's clipboard as one service, for text, an image or files.
//!
//! Text goes through egui, which hands the text to the platform at the end of the frame. An image and files go through
//! a [`System`], which a test replaces with a [`Memory`], and so does the text of the files.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::focus::Focused;
use crate::system::desktop::put_files;
use crate::workspace::FilePath;

/// The content that a copy puts on the clipboard, in one of the formats that the platform's clipboard keeps.
pub(crate) enum Content {
    Text(String),
    /// Text with the full paths of the files that it names.
    Files(String, Vec<String>),
    Image(Pixels),
}

/// An image as the clipboard keeps it.
#[derive(Clone)]
pub(crate) struct Pixels {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) bytes: Vec<u8>,
}

/// The parts of the platform's clipboard that egui does not reach.
pub(crate) trait System: Send + Sync {
    /// Puts `image` on the clipboard.
    fn put_image(&self, image: Pixels) -> Result<(), String>;

    /// The image on the clipboard, such as one that an app copied or a screenshot taken to the clipboard.
    fn image(&self) -> Result<Pixels, String>;

    /// Reads the full paths of the files on the clipboard.
    fn files(&self) -> Vec<PathBuf>;

    /// Puts `text` on the clipboard with the files at the full `paths`, or alone where `paths` is empty.
    fn put_text(&self, ctx: &egui::Context, text: String, paths: &[String]);
}

/// The desktop's own clipboard, which `main` installs.
pub(crate) struct Desktop;

impl System for Desktop {
    fn put_image(&self, image: Pixels) -> Result<(), String> {
        let Pixels { width, height, bytes } = image;
        let mut clipboard = arboard::Clipboard::new().map_err(|why| why.to_string())?;
        let image = arboard::ImageData { width, height, bytes: bytes.into() };
        clipboard.set_image(image).map_err(|why| why.to_string())
    }

    fn image(&self) -> Result<Pixels, String> {
        let mut clipboard = arboard::Clipboard::new().map_err(|why| why.to_string())?;
        let image = clipboard.get_image().map_err(|why| match why {
            arboard::Error::ContentNotAvailable => NO_IMAGE.to_string(),
            why => why.to_string(),
        })?;
        Ok(Pixels { width: image.width, height: image.height, bytes: image.bytes.into_owned() })
    }

    fn files(&self) -> Vec<PathBuf> {
        crate::system::desktop::copied()
    }

    fn put_text(&self, ctx: &egui::Context, text: String, paths: &[String]) {
        if paths.is_empty() || !put_files(paths, &text) {
            ctx.copy_text(text);
        }
    }
}

/// Why a paste of an image found none.
pub(crate) const NO_IMAGE: &str = "the clipboard has no image";

/// A clipboard in memory.
#[derive(Default)]
pub(crate) struct Memory {
    /// The images put on it.
    pub(crate) images: Mutex<Vec<Pixels>>,
    /// The files on it.
    pub(crate) files: Mutex<Vec<PathBuf>>,
}

impl System for Memory {
    fn put_image(&self, image: Pixels) -> Result<(), String> {
        self.images.lock().map_err(|why| why.to_string())?.push(image);
        Ok(())
    }

    fn image(&self) -> Result<Pixels, String> {
        let images = self.images.lock().map_err(|why| why.to_string())?;
        images.last().cloned().ok_or_else(|| NO_IMAGE.to_string())
    }

    fn files(&self) -> Vec<PathBuf> {
        self.files.lock().map(|files| files.clone()).unwrap_or_default()
    }

    /// Puts `text` through egui, and `paths` in place of the files.
    fn put_text(&self, ctx: &egui::Context, text: String, paths: &[String]) {
        ctx.copy_text(text);
        if let Ok(mut files) = self.files.lock() {
            *files = paths.iter().map(PathBuf::from).collect();
        }
    }
}

/// Turns a copy's note into a toast that says "Copied" and what was copied, or why it could not copy.
pub(crate) fn copied(note: Result<String, String>) -> Result<String, String> {
    note.map(|note| format!("Copied {note}")).map_err(|why| format!("Could not copy: {why}"))
}

/// The note of a copy of a run's output, or of its selection.
pub(crate) const OUTPUT: &str = "the output";

/// Builds the toast that says why a paste failed.
pub(crate) fn not_pasted(why: &str) -> Result<String, String> {
    Err(format!("Could not paste: {why}"))
}

/// The one service that reaches the platform's clipboard.
#[derive(Clone)]
pub(crate) struct Clipboard(Arc<dyn System>);

impl Clipboard {
    pub(crate) fn new(system: Arc<dyn System>) -> Clipboard {
        Clipboard(system)
    }

    /// Puts `content` on the clipboard, in place of what was there.
    pub(crate) fn put(&self, ctx: &egui::Context, content: Content) -> Result<(), String> {
        let (text, paths) = match content {
            Content::Text(text) => (text, Vec::new()),
            Content::Files(text, paths) => (text, paths),
            Content::Image(image) => return self.0.put_image(image),
        };
        self.0.put_text(ctx, text, &paths);
        Ok(())
    }

    /// The image on the clipboard, or why there is none.
    pub(crate) fn image(&self) -> Result<Pixels, String> {
        self.0.image()
    }

    /// Reads the full paths of the files on the clipboard.
    pub(crate) fn files(&self) -> Vec<PathBuf> {
        self.0.files()
    }
}

impl Default for Clipboard {
    fn default() -> Clipboard {
        Clipboard::new(Arc::new(Memory::default()))
    }
}

/// The result of a copy, a cut or a paste that a [`Selection`](crate::focus::Selection) handled.
pub(crate) enum ClipboardResult {
    /// The selection gives `content` to put on the clipboard, and the `note` of its toast.
    Copied { content: Content, note: Option<String> },
    /// Nothing goes on the clipboard yet.
    Handled,
    /// The selection could not do the action, for this reason.
    Failed(String),
}

/// The state of the window that a copy, a cut or a paste of the focused [`Selection`](crate::focus::Selection) reads.
pub(crate) struct Clipping<'a> {
    pub(crate) ctx: &'a egui::Context,
    /// The part of the window that has the keys.
    pub(crate) focused: Focused,
    /// The path of the file shown.
    pub(crate) path: FilePath,
    pub(crate) clipboard: Clipboard,
    /// The window's [`Limits::copy_size`](crate::system::Limits::copy_size).
    pub(crate) copy_size: usize,
}
