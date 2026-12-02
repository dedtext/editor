//! The folders where `ded` keeps its own files, outside every folder that it opens.
//!
//! Each feature asks for a folder of its own under one of two roots:
//!
//!   - [`data`] keeps files that the user would miss, such as a backup or a notebook's outputs, with the person's
//!     [`settings`] in a folder inside;
//!   - [`cache`] keeps files that the editor can make again, such as a server's index or a cell's pickled result.
//!
//! The roots are found only here, and no caller names the home folder, so that no caller can write to the person's
//! own folders by mistake:
//!
//!   - a test build keeps both roots in a folder of its process under the temporary folder;
//!   - a run that [`redirect`]s them, such as `--play`, keeps them in the folder that it names;
//!   - an app keeps them in the home folder, as the platform lays them out.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// The folder of both roots in place of the home folder.
static REDIRECTED: OnceLock<PathBuf> = OnceLock::new();

/// Writes `bytes` to a new file in the folder of `file` and then names it `file`, so that a reader never finds part.
///
/// Where another writer named its file `file` first, that file is kept. Windows refuses to replace a file that is open.
pub fn write_whole(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = file.with_extension(format!("{}-{next}.part", std::process::id()));
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let written = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, file));
    if written.is_err() {
        _ = std::fs::remove_file(&part);
    }
    written.or_else(|why| if file.is_file() { Ok(()) } else { Err(why) })
}

/// Hashes `bytes` with FNV-1a.
pub fn hash(bytes: &[u8]) -> u64 {
    let fold = |hash: u64, &byte: &u8| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, fold)
}

/// Locates the folder for the files that the user would miss, such as backups.
pub fn data() -> PathBuf {
    find(Root::Data)
}

/// Locates the folder where a person's own choices are.
pub fn settings() -> PathBuf {
    data().join("settings")
}

/// Returns the folder for files that `ded` can make again.
///
/// A cache folder may be deleted while the editor is closed, and the editor still starts.
pub fn cache() -> PathBuf {
    find(Root::Cache)
}

/// Returns a folder for the editor's socket that no other person can write to.
///
/// Linux keeps it in `XDG_RUNTIME_DIR`, or in the cache folder where that is not set, because its temporary folder is
/// shared. The temporary folder of macOS is already the person's own. Windows names a pipe instead of a file.
pub fn runtime() -> PathBuf {
    if !cfg!(all(unix, not(target_os = "macos"))) {
        return std::env::temp_dir();
    }
    let set = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    set.filter(|p| p.is_absolute()).unwrap_or_else(cache)
}

/// Keeps both roots in `folder` from now on unless an earlier redirect chose a folder first.
#[cfg(feature = "play")]
pub fn redirect(folder: PathBuf) -> bool {
    REDIRECTED.set(folder).is_ok()
}

/// Finds `root` in the redirected folder, in a test's folder or else in the home folder.
fn find(root: Root) -> PathBuf {
    #[cfg(test)]
    REDIRECTED.get_or_init(crate::testing::process_folder);
    if let Some(folder) = REDIRECTED.get() {
        return folder.join(root.name());
    }
    // Without a home folder, the files go to the temporary folder rather than to the working folder.
    let home = std::env::home_dir().unwrap_or_else(std::env::temp_dir);
    in_home(&home, root)
}

#[derive(Clone, Copy)]
enum Root {
    Data,
    Cache,
}

impl Root {
    /// Names the root inside a redirected folder or a test's folder.
    fn name(self) -> &'static str {
        match self {
            Root::Data => "data",
            Root::Cache => "cache",
        }
    }
}

/// macOS keeps an app's files in `~/Library`.
#[cfg(target_os = "macos")]
fn in_home(home: &Path, root: Root) -> PathBuf {
    match root {
        Root::Data => home.join("Library/Application Support/ded"),
        Root::Cache => home.join("Library/Caches/ded"),
    }
}

/// Linux keeps them in the XDG folders.
#[cfg(all(unix, not(target_os = "macos")))]
fn in_home(home: &Path, root: Root) -> PathBuf {
    let (variable, fallback) = match root {
        Root::Data => ("XDG_DATA_HOME", ".local/share"),
        Root::Cache => ("XDG_CACHE_HOME", ".cache"),
    };
    let set = std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
    set.unwrap_or_else(|| home.join(fallback)).join("ded")
}

/// Windows keeps data that roams in `%APPDATA%` and caches on the machine in `%LOCALAPPDATA%`.
#[cfg(windows)]
fn in_home(home: &Path, root: Root) -> PathBuf {
    let (variable, fallback) = match root {
        Root::Data => ("APPDATA", "AppData/Roaming"),
        Root::Cache => ("LOCALAPPDATA", "AppData/Local"),
    };
    let set = std::env::var_os(variable).map(PathBuf::from);
    set.unwrap_or_else(|| home.join(fallback)).join("ded")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn both_roots_are_named_ded_and_differ() {
        let home = Path::new("/Users/a");
        let (data, cache) = (in_home(home, Root::Data), in_home(home, Root::Cache));
        assert!(data.ends_with("ded") && cache.ends_with("ded"));
        assert_ne!(data, cache);
    }

    #[test]
    fn a_test_keeps_both_roots_in_its_own_folder_under_the_temporary_folder() {
        let test_folder = std::env::temp_dir().join(format!("ded-test-{}", std::process::id()));
        assert!(
            data().starts_with(&test_folder) && cache().starts_with(&test_folder),
            "{:?}",
            data()
        );
        let home = std::env::home_dir().unwrap_or_default();
        assert!(!data().starts_with(in_home(&home, Root::Data)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_keeps_data_in_application_support_and_caches_in_caches() {
        let home = Path::new("/Users/a");
        assert_eq!(
            in_home(home, Root::Data),
            Path::new("/Users/a/Library/Application Support/ded")
        );
        assert_eq!(in_home(home, Root::Cache), Path::new("/Users/a/Library/Caches/ded"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_socket_folder_on_linux_is_not_the_shared_temporary_folder() {
        assert_ne!(runtime(), std::env::temp_dir());
    }
}
