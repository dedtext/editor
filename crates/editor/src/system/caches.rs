//! The caches that the editor builds again when they are gone, within [`Limits::disk_budget`].
//!
//! A shelf is a folder of the cache. Each entry in a shelf is a unit that goes whole, such as a cell's result or the
//! folder of a language server's project. A sweep removes the units used least recently until the units of each
//! shelf fit in the budget, so that one language does not push out another. A sweep keeps every leased unit.
//!
//! [`Limits::disk_budget`]: crate::system::Limits::disk_budget

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::system::work::{self, Work};

/// The file whose time says when the editor last used a unit that is a folder.
pub(crate) const USED: &str = ".ded-used";

static SHELVES: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static LEASES: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());
static SWEEPING: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

/// Adds the folder `shelf` to the folders that a sweep trims.
pub(crate) fn shelve(shelf: PathBuf) {
    work::lock(&SHELVES).insert(shelf);
}

/// A unit that stays through every sweep while the lease lives.
pub(crate) struct Lease {
    unit: PathBuf,
    /// The sweep that makes room for the unit.
    _sweep: Work<()>,
}

/// Leases the folder `unit` and marks it as used now.
///
/// The lease sweeps the shelves off the frame within `budget` bytes, and its end marks the unit as used again.
pub(crate) fn lease(ctx: &egui::Context, unit: &Path, budget: u64) -> Lease {
    *work::lock(&LEASES).entry(unit.to_path_buf()).or_default() += 1;
    let marked = unit.to_path_buf();
    let sweep = Work::start(ctx, None, move |job| {
        _ = std::fs::create_dir_all(&marked).and_then(|()| mark_used(&marked));
        sweep_now(budget, || job.cancelled());
        Ok(())
    });
    Lease { unit: unit.to_path_buf(), _sweep: sweep }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut leases = work::lock(&LEASES);
        if let Some(count) = leases.get_mut(&self.unit) {
            *count -= 1;
            if *count == 0 {
                leases.remove(&self.unit);
                // A write does not make the folder, so a unit that a sweep removed meanwhile stays gone.
                let unit = self.unit.clone();
                std::thread::spawn(move || _ = mark_used(&unit));
            }
        }
    }
}

/// Sets the time of the [`USED`] file of the folder `unit` to now, and makes the file but never the folder.
///
/// An empty write does not change the time of an empty file on Windows, so the time is set outright.
pub(crate) fn mark_used(unit: &Path) -> std::io::Result<()> {
    let file =
        std::fs::File::options().create(true).truncate(false).write(true).open(unit.join(USED))?;
    file.set_modified(SystemTime::now())
}

/// Sweeps the shelves off the frame within `budget` bytes.
pub(crate) fn sweep(ctx: &egui::Context, budget: u64) -> Work<()> {
    Work::start(ctx, None, move |job| {
        sweep_now(budget, || job.cancelled());
        Ok(())
    })
}

/// Sweeps the shelves as [`sweep`] does where no call in the process has yet.
pub(crate) fn sweep_once(ctx: &egui::Context, budget: u64) -> Option<Work<()>> {
    (!STARTED.swap(true, Ordering::Relaxed)).then(|| sweep(ctx, budget))
}

/// Removes the units of each shelf used least recently until the rest take at most `budget` bytes, or `cancelled`.
///
/// A sweep that starts while another runs does nothing, since the other one sees the same units.
fn sweep_now(budget: u64, cancelled: impl Fn() -> bool) {
    if SWEEPING.swap(true, Ordering::AcqRel) {
        return;
    }
    let shelves = work::lock(&SHELVES).clone();
    for shelf in shelves {
        let mut units = units(&shelf);
        units.sort_by_key(|unit| unit.used);
        let mut total: u64 = units.iter().map(|unit| unit.bytes).sum();
        for unit in units {
            if total <= budget || cancelled() {
                break;
            }
            if work::lock(&LEASES).contains_key(&unit.path) {
                continue;
            }
            let removed = match unit.folder {
                true => std::fs::remove_dir_all(&unit.path),
                false => std::fs::remove_file(&unit.path),
            };
            if removed.is_ok() {
                total -= unit.bytes;
            }
        }
    }
    SWEEPING.store(false, Ordering::Release);
}

/// An entry of a shelf.
struct Unit {
    path: PathBuf,
    folder: bool,
    used: SystemTime,
    bytes: u64,
}

/// Lists the units of `shelf`.
///
/// A folder counts the bytes of every file below it, and was used when its [`USED`] file was last written.
fn units(shelf: &Path) -> Vec<Unit> {
    let Ok(entries) = std::fs::read_dir(shelf) else { return Vec::new() };
    let unit = |entry: std::fs::DirEntry| {
        let (path, kind) = (entry.path(), entry.file_type().ok()?);
        let found = std::fs::symlink_metadata(&path).ok()?;
        let unit = match kind.is_dir() {
            true => {
                let used = std::fs::metadata(path.join(USED)).and_then(|m| m.modified());
                let used = used.or_else(|_| found.modified()).ok()?;
                Unit { bytes: bytes(&path), path, folder: true, used }
            }
            false => Unit { used: found.modified().ok()?, bytes: found.len(), path, folder: false },
        };
        Some(unit)
    };
    entries.flatten().filter_map(unit).collect()
}

/// Counts the bytes of the files below the folder `folder`, without following links.
fn bytes(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    let size = |entry: std::fs::DirEntry| match entry.file_type() {
        Ok(kind) if kind.is_dir() => bytes(&entry.path()),
        Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |found| found.len()),
        _ => 0,
    };
    entries.flatten().map(size).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    fn aged(path: &Path, seconds: u64) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(seconds)).unwrap();
    }

    #[test]
    fn a_sweep_trims_each_shelf_to_the_budget_by_least_recent_use_and_keeps_a_leased_unit() {
        let root = crate::testing::folder("caches-sweep", &[]);
        let (results, servers) = (root.join("results"), root.join("servers"));
        for (name, seconds) in [("old", 300), ("new", 10)] {
            std::fs::create_dir_all(&results).unwrap();
            std::fs::write(results.join(name), [0; 100]).unwrap();
            aged(&results.join(name), seconds);
        }
        for (name, seconds) in [("leased", 600), ("idle", 200)] {
            let project = servers.join(name);
            std::fs::create_dir_all(project.join("index")).unwrap();
            std::fs::write(project.join("index/a"), [0; 100]).unwrap();
            std::fs::write(project.join(USED), b"").unwrap();
            aged(&project.join(USED), seconds);
        }
        shelve(results.clone());
        shelve(servers.clone());
        *work::lock(&LEASES).entry(servers.join("leased")).or_default() += 1;
        sweep_now(100, || false);
        assert!(servers.join("leased").exists(), "a leased unit stays though it is the oldest");
        assert!(!results.join("old").exists());
        assert!(!servers.join("idle").exists());
        assert!(results.join("new").exists());
    }

    #[test]
    fn the_end_of_a_lease_marks_its_unit_as_used_then() {
        let unit = crate::testing::folder("caches-lease", &[]).join("project");
        let ctx = egui::Context::default();
        let lease = lease(&ctx, &unit, u64::MAX);
        crate::testing::soon(|| unit.join(USED).exists());
        aged(&unit.join(USED), 3600);
        drop(lease);
        let recent = || {
            let used = std::fs::metadata(unit.join(USED)).and_then(|m| m.modified()).unwrap();
            used.elapsed().is_ok_and(|age| age < Duration::from_secs(60))
        };
        crate::testing::soon(recent);
    }
}
