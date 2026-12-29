//! Formatting on save and by Format Code, of Rust, Go and Python files.
//!
//! A save of such a file waits while the editor requests formatting edits from the file's server. Where the server
//! does not format or could not, the formatter of its kind runs over the text on stdin. Either way the file is saved
//! within [`Limits::save`], which is shorter than a request's limit because a person waits on the save.
//!
//! - It is formatted where the formatting ended in time on the text that is still there.
//! - Otherwise it is saved unformatted. A toast says why, except where no formatter for the file is installed.
//!
//! Format Code formats the text without a save, within [`Limits::interactive`], and its toast gives any reason.
//!
//! The status line's item of the file's indent turns formatting on save on or off for the kind in the file's folder.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::document::{Doc, DocId, Text, doc};
use crate::features::lsp::{LanguageServers, Replacement, Server};
use crate::filetype::{Formatter, FormatterSpec, Formatting, Kind};
use crate::focus::ViewId;
use crate::system::work::{self, Outcome, Stdin, Work};
use crate::window::{InContext, Scope, Settings, Window};
use crate::workspace::{folders, paths};

/// The formatting of a text on save or by Format Code.
pub(crate) struct FormatJob {
    since: Instant,
    limit: Duration,
    /// Whether Format Code requested it.
    explicit: bool,
    progress: Progress,
}

impl FormatJob {
    fn new(limit: Duration, explicit: bool) -> FormatJob {
        FormatJob { since: Instant::now(), limit, explicit, progress: Progress::Pending }
    }

    fn left(&self) -> Duration {
        self.limit.saturating_sub(self.since.elapsed())
    }
}

enum Progress {
    /// The formatting starts once the file's server has the text.
    Pending,
    /// The server formats this version of the text.
    Server(i32),
    /// The formatter of this name formats this version of the text.
    Command(i32, Work<String>, &'static str),
}

/// Why a text was not formatted.
enum Failure {
    /// No formatter for the text is installed. A save does not report this reason.
    Unavailable(String),
    Failed(String),
}

impl Failure {
    fn new(why: String) -> Failure {
        if super::missing(&why) { Failure::Unavailable(why) } else { Failure::Failed(why) }
    }
}

/// The result of formatting.
type FormatResult = Result<Option<(i32, String)>, Failure>;

impl LanguageServers {
    /// Defers the save of a file with a formatter until its formatting ends or runs out of time.
    pub(crate) fn formats(&mut self, ctx: &mut Window) {
        let egui = ctx.ctx.clone();
        let mut results = Vec::new();
        for (doc_id, mut doc) in ctx.tabs.texts_by_id_mut() {
            let (settings, scope) = (&ctx.shared.settings, Scope::from_doc(&ctx.folders, &doc));
            if settings.format_on_save(&scope) && doc.defer_save() {
                let explicit = self.formatting.get(&doc_id).is_some_and(|job| job.explicit);
                let job = FormatJob::new(ctx.shared.limits.save, explicit);
                self.formatting.insert(doc_id, job);
            }
            let Some(mut formatting) = self.formatting.remove(&doc_id) else { continue };
            let (left, limit) = (formatting.left(), formatting.limit);
            let kind = doc.kind().filter(|k| k.formats());
            let ended = match (&mut formatting.progress, kind) {
                // An edit of its first line made it a kind that is not formatted.
                (_, None) => Some(Ok(None)),
                (Progress::Pending, Some(_)) => {
                    let root = folders::run_folder(&ctx.folders, doc.path(), doc.project());
                    let file = (doc_id, &*doc, &*root);
                    match self.start_formatting(&egui, file, (&ctx.folders, settings), left) {
                        Ok(progress) => {
                            egui.request_repaint_after(left);
                            formatting.progress = progress;
                            None
                        }
                        Err(why) => Some(Err(Failure::Unavailable(why))),
                    }
                }
                (Progress::Server(_), Some(_)) if left.is_zero() => {
                    let name = name(settings, &scope);
                    Some(Err(Failure::Failed(format!("{name} took over {limit:?}"))))
                }
                (Progress::Server(_), Some(_)) => None,
                (Progress::Command(version, work, name), Some(_)) => {
                    let (version, name) = (*version, *name);
                    match (work.take().pop(), work.outcome()) {
                        (Some(text), _) => Some(Ok(Some((version, text)))),
                        (None, None) => None,
                        (None, Some(Outcome::TimedOut)) => {
                            Some(Err(Failure::Failed(format!("`{name}` took over {limit:?}"))))
                        }
                        (None, Some(Outcome::Failed(why))) => Some(Err(Failure::new(why.clone()))),
                        (None, Some(outcome)) => {
                            Some(Err(Failure::Failed(format!("`{name}` ended: {outcome:?}"))))
                        }
                    }
                }
            };
            match ended {
                Some(ended) => {
                    let why = release(&mut doc, ended);
                    results.push((kind, doc.path().clone(), formatting.explicit, why));
                }
                None => _ = self.formatting.insert(doc_id, formatting),
            }
        }
        for (kind, path, explicit, why) in results {
            self.unformatted(&mut ctx.shared.toasts, kind, (&path, explicit), why);
        }
    }

    /// Formats the text of `view` without a save, and gives whether a formatter has to be picked first.
    pub(crate) fn format_code(&mut self, window: &mut Window, view: ViewId) -> bool {
        let Some(path) = window.tabs.path(view).cloned() else { return false };
        let Some(id) = window.tabs.documents.id(&path) else { return false };
        let formatter = window.shared.settings.formatter(&window.scope(&path));
        if formatter.is_some_and(|f| matches!(f.formatting, Formatting::Off)) {
            return true;
        }
        let limit = window.shared.limits.interactive;
        // A save may already wait on the formatting, which then also reports as Format Code does.
        self.formatting.entry(id).or_insert_with(|| FormatJob::new(limit, true)).explicit = true;
        window.tabs.typed(view);
        window.ctx.request_repaint();
        false
    }

    /// Starts to format `doc` within `left` by the formatter picked for it, or says why nothing can.
    ///
    /// Automatic falls back to the kind's command where the server does not format.
    fn start_formatting(
        &mut self,
        ctx: &egui::Context,
        (doc_id, doc, root): (DocId, &Doc, &Path),
        (folders, settings): (&[PathBuf], &Settings),
        left: Duration,
    ) -> Result<Progress, String> {
        let scope = Scope::from_doc(folders, doc);
        let kind = scope.kind.ok_or("The file has no language")?;
        let context = settings.context(&scope, doc.path());
        let root = (root, context.as_ref().and_then(InContext::path));
        let formatter = settings.formatter(&scope);
        if let Some(formatter) = &formatter
            && matches!(formatter.formatting, Formatting::Command(_))
        {
            return Ok(command(ctx, root, doc, kind, formatter, left));
        }
        let sent = self.sent(doc_id, doc) == Some(doc.version());
        // A server has the text of a file that a codec reads as the codec serves it, which its edits would spoil.
        let coded = Kind::codec(doc.path()).is_some();
        let id = settings.serving(folders, (doc.path(), doc.kind(), doc.project()));
        let mut server = id.and_then(|(_, id)| self.server_mut(&id));
        match server.as_mut().filter(|s| !coded && s.formats()) {
            Some(server) if sent => {
                let (path, version) = (doc.path(), doc.version());
                server.format(
                    path,
                    version,
                    left,
                    doc.rules(settings.indent(&scope)),
                    doc.config(),
                );
                Ok(Progress::Server(version))
            }
            // The server gets the text on the next frame.
            Some(_) if !left.is_zero() => Ok(Progress::Pending),
            _ => {
                let automatic = is_automatic(formatter.as_ref());
                match kind.fallback_formatter().filter(|_| automatic) {
                    Some(fallback) => Ok(command(ctx, root, doc, kind, &fallback, left)),
                    None => Err(unavailable(server.as_deref())),
                }
            }
        }
    }

    /// Applies a server's formatting edits to `path` at `version` or reports its failure.
    ///
    /// Where Automatic asked the server and the server failed, the kind's own command formats instead.
    pub(super) fn formatted(
        &mut self,
        ctx: &mut Window,
        path: &str,
        version: i32,
        edits: Result<Vec<Replacement>, String>,
    ) {
        let egui = ctx.ctx.clone();
        let (root, scope) = (ctx.folder_of(path), ctx.scope(path));
        let context = ctx.context(path).and_then(|context| context.path().map(Path::to_path_buf));
        let utf16 = self.utf16(ctx, path);
        let Some(id) = ctx.tabs.documents.id(path) else { return };
        let Some(mut doc) = ctx.tabs.text(path) else { return };
        let Some(job) = self.formatting.get_mut(&id) else { return };
        let Progress::Server(target) = job.progress else { return };
        let Some(kind) = doc.kind().filter(|_| target == version) else { return };
        let explicit = job.explicit;
        let ended = match edits {
            // The text changed since, so the edits no longer apply and it is saved as it is now.
            Ok(_) if doc.version() != version => Ok(None),
            Ok(edits) if edits.is_empty() => Ok(None),
            Ok(edits) => match doc::edited(doc.text(), &edits, utf16) {
                Some(text) => Ok(Some((version, text))),
                None => {
                    let name = name(&ctx.shared.settings, &scope);
                    Err(Failure::Failed(format!("{name} sent edits that overlap")))
                }
            },
            Err(why) => {
                let automatic = is_automatic(ctx.shared.settings.formatter(&scope).as_ref());
                match kind.fallback_formatter().filter(|_| automatic) {
                    Some(fallback) => {
                        let root = (root.as_path(), context.as_deref());
                        job.progress = command(&egui, root, &doc, kind, &fallback, job.left());
                        return;
                    }
                    None => Err(Failure::Failed(why)),
                }
            }
        };
        self.formatting.remove(&id);
        let why = release(&mut doc, ended);
        self.unformatted(&mut ctx.shared.toasts, Some(kind), (path, explicit), why);
    }

    /// Reports why `path` was not formatted.
    ///
    /// Format Code, which is `explicit`, reports every failure. A save reports a failure once for each kind.
    fn unformatted(
        &mut self,
        toasts: &mut ui::Toasts,
        kind: Option<Kind>,
        (path, explicit): (&str, bool),
        why: Option<Failure>,
    ) {
        let Some(kind) = kind else { return };
        let title = paths::title(path);
        match why {
            Some(Failure::Unavailable(why) | Failure::Failed(why)) if explicit => {
                toasts.push(Err(format!("Could not format `{title}`\n{why}")));
            }
            None | Some(Failure::Unavailable(_)) => _ = self.unformatted.remove(&kind),
            Some(Failure::Failed(why)) if self.unformatted.get(&kind) == Some(&why) => {}
            Some(Failure::Failed(why)) => {
                toasts.push(Err(format!("Saved `{title}` without formatting\n{why}")));
                self.unformatted.insert(kind, why);
            }
        }
    }
}

impl LanguageServers {
    /// Draws the indent item of the file `path` in the status line.
    ///
    /// - A pick of an indent applies to the open file at once, and is kept for the file's kind in its folder.
    /// - The switch of formatting on save applies to the file's kind in its folder, and a kind without formatters has none.
    /// - The switch turned on without a formatter asks for one, for which the result is true.
    pub(crate) fn indent_item(&self, ui: &mut egui::Ui, window: &mut Window, path: &str) -> bool {
        let Some(doc) = window.tabs.doc(path) else { return false };
        let scope = window.scope(path);
        let kind = scope.kind.filter(|k| k.formats());
        let settings = &window.shared.settings;
        let formatter = settings.formatter(&scope);
        let format_on_save = kind.map(|_| settings.format_on_save(&scope));
        let saved = window.saved_indent(doc);
        match ui::status::indent::indent(ui, doc.indentation(saved), format_on_save) {
            Some(ui::status::indent::Pick::Indent(indent)) => {
                window.shared.settings.set_indent(&scope, indent);
                if let Some(doc) = window.tabs.doc_mut(path) {
                    doc.choose_indent(indent);
                }
                false
            }
            // Without a formatter, the switch asks for one, since formatting on save would do nothing.
            Some(ui::status::indent::Pick::FormatOnSave(true))
                if formatter.as_ref().is_some_and(|f| matches!(f.formatting, Formatting::Off)) =>
            {
                true
            }
            Some(ui::status::indent::Pick::FormatOnSave(on)) => {
                window.shared.settings.set_format_on_save(&scope, on);
                false
            }
            None => false,
        }
    }
}

fn name(settings: &Settings, scope: &Scope) -> &'static str {
    settings.server(scope).map_or("The language server", |server| server.name)
}

/// Explains why a file that only `server` may format stays unformatted.
fn unavailable(server: Option<&Server>) -> String {
    let Some(server) = server else { return "The file has no language server to format it".into() };
    let name = server.spec().name;
    match server.missing() {
        Some(why) => why.to_string(),
        None if server.ready => format!("`{name}` does not format this file"),
        None => format!("`{name}` is not ready"),
    }
}

fn is_automatic(formatter: Option<&Formatter>) -> bool {
    formatter.is_some_and(|formatter| matches!(formatter.formatting, Formatting::Automatic))
}

/// Formats `doc` of `kind` as it is now by `formatter`, within `wait`.
fn command(
    ctx: &egui::Context,
    (root, context): (&Path, Option<&Path>),
    doc: &Doc,
    kind: Kind,
    formatter: &FormatterSpec,
    wait: Duration,
) -> Progress {
    let command = kind.format_command(formatter, (root, context), doc.path()).unwrap_or_default();
    let own_program = match &formatter.formatting {
        Formatting::Command(command) => command.first().map(str::to_string),
        _ => None,
    };
    let (root, text) = (root.to_path_buf(), String::from(doc.text()));
    let work = Work::start(ctx, Some(wait), move |job| {
        let (program, args) = command.split_first().ok_or("no formatter")?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let blank = text.trim().is_empty();
        // A launcher such as `uvx` that is missing is reported as the formatter's own program.
        let own_message = |why: String| match &own_program {
            Some(program) if super::missing(&why) => format!("`{program}` is not installed"),
            _ => why,
        };
        let mut process = job
            .spawn(work::command(program, &args, &root), Stdin::Bytes(text.into_bytes()))
            .map_err(own_message)?;
        let mut out = String::new();
        let read = std::io::Read::read_to_string(&mut process.stdout()?, &mut out);
        process.wait().map_err(own_message)?;
        let program = paths::name(program);
        read.map_err(|e| format!("`{program}` wrote output that is not text: {e}"))?;
        // A formatter that wrote nothing for a text is never taken to mean that the text is empty.
        if out.trim().is_empty() && !blank {
            return Err(format!("`{program}` wrote no text"));
        }
        job.send(out);
        Ok(())
    });
    Progress::Command(doc.version(), work, formatter.name)
}

/// Applies the formatted text to `doc` and lets a save that waits on it write.
fn release(doc: &mut Text<'_>, ended: FormatResult) -> Option<Failure> {
    let why = match ended {
        Ok(Some((version, text))) if version == doc.version() => (doc.reformat(&text), None).1,
        Ok(_) => None,
        Err(why) => Some(why),
    };
    doc.release_save();
    why
}
