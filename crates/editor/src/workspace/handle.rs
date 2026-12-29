//! Handles that find a folder of the workspace again after another program renames or moves the folder.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(unix)]
use crate::workspace::FilePath;

/// An open folder that the system keeps track of through a rename of the folder or of a folder around it.
pub(crate) struct FolderHandle(#[cfg_attr(not(unix), expect(dead_code))] File);

/// The state of a folder whose path no longer leads to its handle.
#[cfg_attr(not(unix), expect(dead_code))]
pub(crate) enum Change {
    /// The folder is at another path.
    Moved(PathBuf),
    /// Another folder is at the path.
    Replaced(Arc<FolderHandle>),
}

impl FolderHandle {
    /// Opens `folder` without keeping its disk from being ejected on macOS.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn open(folder: &Path) -> Option<FolderHandle> {
        use std::os::unix::fs::OpenOptionsExt as _;
        File::options().read(true).custom_flags(TRACK).open(folder).ok().map(FolderHandle)
    }

    /// Opens nothing, because only macOS and Linux find a folder again.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(crate) fn open(_: &Path) -> Option<FolderHandle> {
        None
    }

    /// Checks whether `folder` is still the folder of the handle.
    ///
    /// It gives none where the folder is unchanged, deleted or in the Trash. A folder that was renamed while another
    /// took its path counts as replaced, as when a program swaps in a new copy.
    #[cfg(unix)]
    pub(crate) fn check(&self, folder: &Path) -> Option<Change> {
        let tracked = node(&self.0.metadata().ok()?);
        let found = std::fs::metadata(folder).ok().filter(std::fs::Metadata::is_dir);
        let moved = || {
            let path = self.path()?;
            let is_same = std::fs::metadata(&path).is_ok_and(|at| node(&at) == tracked);
            (is_same && path != folder && !in_trash(&path)).then_some(path)
        };
        match found {
            None => moved().map(Change::Moved),
            // A disk that ignores case finds the folder by its old name after only the case of the name changed.
            Some(found) if node(&found) == tracked => {
                let lower = |path: &Path| FilePath::from(path).to_lowercase();
                moved().filter(|path| lower(path) == lower(folder)).map(Change::Moved)
            }
            Some(_) => FolderHandle::open(folder).map(|new| Change::Replaced(Arc::new(new))),
        }
    }

    #[cfg(not(unix))]
    pub(crate) fn check(&self, _: &Path) -> Option<Change> {
        None
    }

    /// Reads the path of the folder from the system.
    ///
    /// A deleted folder may still have its last path.
    #[cfg(target_os = "macos")]
    fn path(&self) -> Option<PathBuf> {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::ffi::OsStringExt as _;
        let mut path = vec![0_u8; libc::PATH_MAX as usize];
        // SAFETY: the descriptor is open, and `path` is writable for the `PATH_MAX` bytes that the call may write.
        let code = unsafe { libc::fcntl(self.0.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) };
        if code < 0 {
            return None;
        }
        path.truncate(path.iter().position(|&byte| byte == 0)?);
        Some(std::ffi::OsString::from_vec(path).into())
    }

    #[cfg(target_os = "linux")]
    fn path(&self) -> Option<PathBuf> {
        use std::os::fd::AsRawFd as _;
        std::fs::read_link(format!("/proc/self/fd/{}", self.0.as_raw_fd())).ok()
    }

    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    fn path(&self) -> Option<PathBuf> {
        None
    }
}

/// The flag that opens a folder only to keep track of it.
#[cfg(target_os = "macos")]
const TRACK: i32 = libc::O_EVTONLY;
#[cfg(target_os = "linux")]
const TRACK: i32 = libc::O_PATH;

/// Reads the device and the inode that identify a folder.
#[cfg(unix)]
fn node(meta: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    (meta.dev(), meta.ino())
}

/// Whether `path` is in the Trash of macOS or of a Linux desktop.
#[cfg(unix)]
fn in_trash(path: &Path) -> bool {
    let names: Vec<_> = path.iter().map(|name| name.to_string_lossy()).collect();
    names.iter().any(|name| name.starts_with(".Trash"))
        || names.windows(2).any(|pair| pair[0] == "Trash" && pair[1] == "files")
}
