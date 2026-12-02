//! Reloading the open files that changed on disk.

use std::collections::HashSet;
use std::io::{Read as _, Seek as _};
use std::path::PathBuf;
use std::time::SystemTime;

use ropey::Rope;

use crate::document::doc::DiskChange;
use crate::document::file::decode;
use crate::document::{BOM, Config, DocId, doc};
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::window::{OpenCtx, Shared, Tab, TabContent, Tabs, binary, read_view, shows_bytes};
use crate::workspace::FilePath;
use crate::workspace::{folders, paths};

/// The prefix of the id of the link that keeps the typed text of a dirty file that changed on disk.
const KEEP: &str = "keep-typed:";
/// The prefix of the id of the link that asks to reload a dirty file that changed on disk.
const RELOAD: &str = "reload-disk:";

/// A link of the toast about a dirty file that changed on disk.
pub(crate) enum DiskPick {
    Keep(FilePath),
    Reload(FilePath),
}

/// Reads the id of a link of the toast about a dirty file that changed on disk.
pub(crate) fn disk_pick(id: &str) -> Option<DiskPick> {
    match (id.strip_prefix(KEEP), id.strip_prefix(RELOAD)) {
        (Some(path), _) => Some(DiskPick::Keep(FilePath::from(path))),
        (_, Some(path)) => Some(DiskPick::Reload(FilePath::from(path))),
        _ => None,
    }
}

/// Takes back each toast about a file whose text no longer differs from the file on disk.
pub(crate) fn take_back_settled(shared: &mut Shared, tabs: &Tabs) {
    shared.toasts.take_back_actions(|id| match disk_pick(id) {
        Some(DiskPick::Keep(path) | DiskPick::Reload(path)) => {
            tabs.doc(&path).is_none_or(|doc| doc.disk_text().is_none())
        }
        None => false,
    });
}

/// What a walk read again of the open files whose stamps changed.
///
/// Each changed text comes with these, in order:
///
///   - the change of the file on disk, none where the file has the same text;
///   - the file's path;
///   - the document that the read compared against, and the count of the replacements of its saved text;
///   - the new stamp.
///
/// Then come these, in order:
///
///   - the views of the tabs whose stamps changed, each read again, with the stamp that it began from and its new one;
///   - the views of the texts whose files are no longer text, each as bytes with the new stamp;
///   - the open files that are no longer on disk;
///   - the `.editorconfig` settings of every open file.
pub(crate) type Reread = (
    Vec<(Option<DiskChange>, FilePath, (DocId, u64), doc::Stamp)>,
    Vec<(ViewId, TabContent, doc::Stamp, doc::Stamp)>,
    Vec<(ViewId, TabContent, doc::Stamp)>,
    Vec<FilePath>,
    Vec<(FilePath, Config)>,
);

/// Starts the read of the open files of `tabs` that are on disk.
pub(crate) fn rereading(
    ctx: &egui::Context,
    tabs: &Tabs,
    folders: &[PathBuf],
) -> impl FnOnce() -> Reread + Send + 'static {
    let open: Vec<_> = tabs
        .docs()
        .filter(|d| paths::on_disk(d.path()))
        .map(|d| {
            (d.path().clone(), d.saved().clone(), (d.id(), d.saved_changes()), d.bom(), d.stamp())
        })
        .collect();
    let text_views: Vec<_> = (tabs.iter())
        .filter_map(|t| Some((t.id(), tabs.doc_of(t).filter(|d| paths::on_disk(d.path()))?)))
        .map(|(view, d)| (view, d.path().clone(), d.stamp()))
        .collect();
    let views: Vec<_> = (tabs.iter())
        .filter(|t| t.rereads() && paths::on_disk(t.path()))
        .map(|t| (t.id(), t.path().clone(), folders::label(folders, t.path()), t.stamp, t.bytes))
        .collect();
    let (max_side, later, folders) =
        (ctx.input(|i| i.max_texture_side), ctx.clone(), folders.to_vec());
    move || {
        // A file that was never on disk, such as a new theme, is not gone from it.
        let read = open.iter().filter(|(.., stamp)| stamp.is_some()).map(|(path, ..)| path);
        let paths = read.chain(views.iter().map(|(_, path, ..)| path));
        let gone = |path: &&FilePath| path.as_path().symlink_metadata().is_err();
        let missing = paths.filter(gone).cloned().collect();
        // A file that only grew is read from its old end, and any other is read whole and compared with its text.
        let mut grown = HashSet::new();
        let read = |(path, saved, changes, bom, stamp): (
            FilePath,
            Rope,
            (DocId, u64),
            bool,
            doc::Stamp,
        )| {
            let now = doc::stamp(path.as_ref()).filter(|&now| Some(now) != stamp)?;
            let end = saved.len_bytes();
            let change = match appended(&path, &saved, bom, stamp, now) {
                Some(inserted) => {
                    grown.insert(path.clone());
                    Some(DiskChange { bytes: end..end, inserted })
                }
                None => {
                    let (text, ..) = decode(path.as_ref(), &path).ok()?;
                    DiskChange::between(&String::from(&saved), &text)
                }
            };
            Some((change, path, changes, Some(now)))
        };
        let texts = open.iter().cloned().filter_map(read).collect();
        // A view that cannot be read now keeps what it shows, as a text that cannot be read does.
        let reread =
            |(view, path, label, stamp, bytes): (ViewId, FilePath, String, doc::Stamp, bool)| {
                let now = doc::stamp(path.as_ref()).filter(|&now| Some(now) != stamp)?;
                let kind = Kind::detect(&path, "");
                let open_ctx = OpenCtx { label: &label, max_side, ctx: &later };
                let content = match bytes {
                    true => binary(std::path::Path::new(&path), &open_ctx),
                    false => read_view(&path, kind, &open_ctx)?,
                };
                let content = content.ok()?;
                Some((view, content, stamp, Some(now)))
            };
        // A text whose file is no longer text shows its bytes instead, as opening the file would show them.
        // What was added to a file that only grew is text, so only the start of that file is read again.
        let turn = |(view, path, stamp): (ViewId, FilePath, doc::Stamp)| {
            let now = doc::stamp(path.as_ref()).filter(|&now| Some(now) != stamp)?;
            let file = std::path::Path::new(&path);
            let is_binary = match grown.contains(&path) {
                true => doc::binary(file),
                false => shows_bytes(file, &path),
            };
            let label = is_binary.then(|| folders::label(&folders, &path))?;
            let open_ctx = OpenCtx { label: &label, max_side, ctx: &later };
            Some((view, binary(file, &open_ctx).ok()?, Some(now)))
        };
        // An open file's settings are read again.
        let configs = (open.iter())
            .map(|(path, ..)| (path.clone(), Config::from_file(path.as_ref())))
            .collect();
        let turned = text_views.into_iter().filter_map(turn).collect();
        (texts, views.into_iter().filter_map(reread).collect(), turned, missing, configs)
    }
}

/// Applies the reads of the last walk to the tabs.
pub(crate) fn reload(tabs: &mut Tabs, folders: &[PathBuf], shared: &mut Shared) {
    let Some(reread) = tabs.documents.reread.take() else { return };
    let (texts, views, turned, missing, configs) = reread;
    for (path, config) in configs {
        if let Some(doc) = tabs.doc_mut(&path) {
            doc.set_config(config);
        }
    }
    let opened = |t: &&mut Tab| (t.doc_id().is_some() || t.rereads()) && paths::on_disk(t.path());
    for tab in tabs.iter_mut().filter(opened) {
        tab.gone = missing.iter().any(|path| path == tab.path());
    }
    for (change, path, changes, stamp) in texts {
        // A file saved, or closed and opened again, since the walk started may have been read before the write.
        let same = |d: &&doc::Doc| (d.id(), d.saved_changes()) == changes;
        let Some(doc) = tabs.doc(&path).filter(same) else { continue };
        // Each view that showed the end of the text keeps showing it, as `tail -f` follows a file.
        let version = doc.version();
        let showing = |t: &&Tab| t.path() == path && t.views.text.shows_end(doc.text());
        let ending: Vec<ViewId> = tabs.iter().filter(showing).map(Tab::id).collect();
        if tabs.text(&path).is_some_and(|mut d| d.disk(change, stamp)) {
            let label = folders::label(folders, &path);
            let action = |label: &str, prefix: &str| ui::Action {
                label: label.into(),
                id: format!("{prefix}{path}"),
            };
            let actions = vec![action("Keep Typed Text", KEEP), action("Reload…", RELOAD)];
            shared.toasts.push_warning(format!("`{label}` changed on disk"), actions);
        }
        let Some((now, chars)) = tabs.doc(&path).map(|d| (d.version(), d.text().len_chars()))
        else {
            continue;
        };
        if now == version {
            continue;
        }
        // Every view keeps its chars where they still fit the text, as the view that took the change does, so a view
        // scrolled away from its caret stays where it is.
        for tab in tabs.iter_mut().filter(|t| t.path() == path) {
            let view = &mut tab.views.text;
            view.selection = (view.selection.0.min(chars), view.selection.1.min(chars));
            // A view that is not drawn keeps following until it is, though its lines on screen are those of an older text.
            view.version = now;
            view.to_end |= ending.contains(&view.id);
        }
    }
    for (view, content, stamp) in turned {
        // A text with unsaved edits keeps them, which a save writes over the file.
        let clean = |old: &&Tab| tabs.doc_of(old).is_some_and(|d| !d.dirty());
        let Some(old) = tabs.tab_by_id(view).filter(clean) else { continue };
        let mut tab = Tab::new(old.path().to_string(), None, content);
        (tab.transient, tab.folder, tab.stamp) = (old.transient, old.folder.clone(), stamp);
        // The tab keeps the id of its view, and so what egui keeps of the view.
        tab.views.text.id = view;
        let label = folders::label(folders, tab.path());
        tabs.replace(view, tab);
        shared.toasts.push(Ok(format!("`{label}` changed on disk")));
    }
    for (view, content, before, stamp) in views {
        // An image turned or saved since the walk started keeps what it shows.
        if let Some(tab) = tabs.tab_mut(view).filter(|t| t.rereads() && t.stamp == before) {
            let mut content = content;
            // The view read again keeps its place, such as the place and the find of a file's bytes.
            if let (TabContent::View(new), Some(old)) = (&mut content, tab.content.view()) {
                new.keep(old);
            }
            (tab.content, tab.stamp) = (content, stamp);
        }
    }
}

/// The most bytes before a file's old end that are compared with its text, to tell that the file only grew.
const OVERLAP: usize = 4096;

/// Reads the text added to the end of the file `path` since `before`.
///
/// It returns none where the file must be read whole, in these cases.
///
/// - The file did not grow, or its old length was not that of `saved`.
/// - A codec decodes the file, so its bytes are not its text.
/// - The bytes before the old end differ from the end of `saved`.
/// - The added bytes end inside a char, as a write in flight may leave them.
fn appended(
    path: &str,
    saved: &Rope,
    bom: bool,
    before: doc::Stamp,
    (_, now): (SystemTime, u64),
) -> Option<String> {
    let (_, old) = before?;
    let start = saved.len_bytes() + if bom { BOM.len_utf8() } else { 0 };
    if now <= old || old != start as u64 || Kind::codec(path).is_some() {
        return None;
    }
    let overlap = OVERLAP.min(saved.len_bytes());
    let length = now - old + overlap as u64;
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(std::io::SeekFrom::Start(old - overlap as u64)).ok()?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes).ok()?;
    let end = saved.byte_slice(saved.len_bytes() - overlap..);
    if bytes.len() as u64 != length || !end.bytes().eq(bytes[..overlap].iter().copied()) {
        return None;
    }
    bytes.drain(..overlap);
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads what [`appended`] finds of the file `name` below `root`.
    fn added(root: &std::path::Path, name: &str, saved: &str, now: &[u8]) -> Option<String> {
        let path = root.join(name);
        std::fs::write(&path, saved).unwrap();
        let before = doc::stamp(&path);
        std::fs::write(&path, now).unwrap();
        let now = doc::stamp(&path).unwrap();
        appended(&FilePath::from(&*path), &Rope::from(saved), false, before, now)
    }

    #[test]
    fn only_the_bytes_added_after_the_old_end_are_read_as_an_append() {
        let root = crate::testing::folder("appended", &[]);
        assert_eq!(added(&root, "grew.log", "one\n", b"one\ntwo\n").as_deref(), Some("two\n"));
        assert_eq!(added(&root, "rewritten.log", "one\n", b"ONE\ntwo\n"), None);
        assert_eq!(added(&root, "shrank.log", "one\n", b"on"), None);
        assert_eq!(added(&root, "split.log", "one\n", "one\né".as_bytes()[..5].as_ref()), None);
    }
}
