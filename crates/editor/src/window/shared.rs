//! The services that a window lends to its features and views along with a tab, and the hooks into the system.

use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;

use crate::focus::ViewId;
use crate::system::clipboard::{self, Content};
use crate::system::desktop::PathReceiver;
use crate::system::{Clipboard, Limits};

/// Shows the files at full paths in the platform's file manager.
type Reveal = dyn Fn(&[PathBuf]) + Send;
/// Asks for a file or folder.
type PickPath = dyn Fn(&egui::Context, &std::path::Path) -> PathReceiver + Send;
/// Asks for the file to save.
type PickSave = dyn Fn(&egui::Context, &std::path::Path, &str) -> PathReceiver + Send;
/// Opens a window of this process on the folders and then the files, and returns the new window's id.
///
/// A window of no folder opens when both are empty. The window can take requests before it first draws.
type NewWindow = dyn Fn(&[PathBuf], &[PathBuf]) -> Result<crate::window::WindowId, String> + Send;

/// The use of the path that a panel of the platform answers.
pub(crate) enum Purpose {
    /// Opens the file or adds the folder.
    Open,
    /// Saves the untitled tab of the view there.
    Save(ViewId),
    /// Runs the tools of the scope's files from there.
    Context(super::Scope),
}

/// A panel of the platform that is open over the window.
pub(crate) struct Panel {
    pub(crate) purpose: Purpose,
    pub(crate) answer: PathReceiver,
}

/// The services that a feature or a view borrows apart from its tab.
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) toasts: ui::Toasts,
    pub(crate) limits: Limits,
    /// The images that views show by their source.
    pub(crate) images: crate::media::images::Sources,
    /// The parts of the system that the window uses.
    pub(crate) platform: Platform,
    /// The platform's panel that the window waits on.
    pub(crate) panel: Option<Panel>,
    /// The file whose picture the window fits itself to when the file's view first draws.
    ///
    /// It is the file of the first tab opened in a window of no folders while no other tab is open. A tab dragged out
    /// into a new window opens that way.
    pub(crate) fitting: Option<String>,
    /// The token of the word last clicked in a code view.
    pub(crate) clicked_token: Option<lex::Token>,
    /// The choices that a person picked.
    pub(crate) settings: super::Settings,
}

impl Shared {
    /// Asks for a file or folder for `purpose` in the open panel, starting in the folder `start`.
    pub(crate) fn ask_path(
        &mut self,
        ctx: &egui::Context,
        purpose: Purpose,
        start: &std::path::Path,
    ) {
        let answer = (self.platform.pick_path)(ctx, start);
        self.panel = Some(Panel { purpose, answer });
    }

    /// Takes the path that the panel answered.
    pub(crate) fn take_picked(&mut self) -> Option<(Purpose, PathBuf)> {
        let path = match self.panel.as_ref()?.answer.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
            Ok(path) => path,
        };
        let panel = self.panel.take()?;
        Some((panel.purpose, path?))
    }

    /// Puts `content` on the clipboard, and says in a toast that `note` was copied or why it could not be.
    pub(crate) fn copy(&mut self, ctx: &egui::Context, content: Content, note: String) {
        if let Content::Text(text) = &content
            && text.len() > self.limits.copy_size
        {
            let megabytes = self.limits.copy_size >> 20;
            let why = format!("A copy takes at most {megabytes} MB");
            return self.toasts.push(clipboard::copied(Err(why)));
        }
        let put = self.platform.clipboard.put(ctx, content);
        self.toasts.push(clipboard::copied(put.map(|()| note)));
    }
}

/// The parts of the system that a window uses.
pub(crate) struct Platform {
    /// Asks for a folder to add, starting in the folder that it is given.
    pub(crate) pick_path: Box<PickPath>,
    /// Asks where to save an untitled tab of a window of no folder.
    pub(crate) pick_save: Box<PickSave>,
    /// Opens a window for New Window, for Reopen Closed Window or for a tab dropped outside every window.
    pub(crate) new_window: Box<NewWindow>,
    /// The command that moves the paths after it to the Trash and prints a line for where each went there.
    pub(crate) trash: Vec<String>,
    /// The system's clipboard, for text, an image or files.
    pub(crate) clipboard: Clipboard,
    /// Shows the files at the full paths in Finder.
    pub(crate) reveal: Box<Reveal>,
    /// Measures the radius of the window's corners in points, or none where they are square.
    pub(crate) corner_radius: fn(&egui::Context) -> Option<f32>,
    /// Whether a terminal can start here.
    pub(crate) terminals: bool,
    /// Whether the shells go on running through a restart.
    pub(crate) shells_outlive_restart: bool,
}

/// The real hooks, except that a window asks for no path, opens no other window and keeps its clipboard in memory.
impl Default for Platform {
    fn default() -> Self {
        Platform {
            pick_path: Box::new(|_, _| std::sync::mpsc::channel().1),
            pick_save: Box::new(|_, _, _| std::sync::mpsc::channel().1),
            new_window: Box::new(|_, _| Err("a test opens no other window".into())),
            trash: crate::system::trash::FINDER.map(String::from).to_vec(),
            clipboard: crate::system::Clipboard::default(),
            reveal: Box::new(crate::system::desktop::reveal),
            corner_radius: crate::system::desktop::corner_radius,
            terminals: crate::system::pty::available(),
            shells_outlive_restart: crate::system::pty::OUTLIVES_RESTART,
        }
    }
}
