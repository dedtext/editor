//! The helpers that the tests of every feature share, such as a window on a fresh folder.

use std::time::{Duration, Instant};

use egui::Modifiers;
use serde_json::{Value, json};
use ui::testing::{Screen, Screenshot, press};

use crate::features::runner::{Reader, Results, Runnable, Scan, Target};
use crate::filetype::Kind;
use crate::system::work;
use crate::workspace::FilePath;

use crate::features::lsp::Server;

use crate::document::{Syntax, Text};
use crate::system::clipboard::{Memory, System};
use crate::window::{Root, Tab, TabContent, Window};

/// A test reaches the services of a window through its root.
impl std::ops::Deref for Root {
    type Target = Window;
    fn deref(&self) -> &Window {
        &self.window
    }
}

impl std::ops::DerefMut for Root {
    fn deref_mut(&mut self) -> &mut Window {
        &mut self.window
    }
}

/// Answers a panel with `path`.
pub(crate) fn answer_with(
    path: Option<std::path::PathBuf>,
) -> crate::system::desktop::PathReceiver {
    let (sender, answer) = std::sync::mpsc::channel();
    sender.send(path).unwrap();
    answer
}

impl Root {
    /// Identifies the view in the tab of `path`.
    pub(crate) fn view(&self, path: &str) -> crate::focus::ViewId {
        self.tabs.tab(&self.at(path)).unwrap().id()
    }

    /// Borrows the text of the tab of `path` with the state of its view.
    pub(crate) fn text(&mut self, path: &str) -> Text<'_> {
        self.window.tabs.text_mut(self.view(path)).unwrap()
    }

    /// Records the rename of `from` to `to` that is already done on disk.
    pub(crate) fn renamed(&mut self, _: &egui::Context, from: &str, to: &str) {
        let (explorer, mut files) = self.files();
        explorer.renamed(&mut files, from, to);
    }

    /// Closes the window and quits the app.
    pub(crate) fn on_exit(&mut self) {
        self.close();
        self.flush_stores();
        work::end_all(work::limits(&self.window.ctx).quit_grace);
    }

    /// Puts another tab of the text of `path` after the tabs of the focused pane, and gives its view.
    pub(crate) fn another_tab(&mut self, path: &str) -> crate::focus::ViewId {
        let first = self.tabs.tab(&self.at(path)).unwrap();
        let tab =
            Tab::new(first.path().to_string(), None, TabContent::Text(first.doc_id().unwrap()));
        let view = tab.id();
        self.tabs.push(tab);
        view
    }
}

/// Identifies the text widget in the code view of `path` in a tab of `app`.
pub(crate) fn code_text(app: &Root, path: &str) -> egui::Id {
    crate::focus::code_text(app.tabs.tab(path).unwrap().id())
}

/// How the code view of `path` in a tab of `app` shows its file.
pub(crate) fn code_editor(app: &Root, path: &str) -> ui::code::CodeEditor {
    app.code_editor(app.tabs.tab(path).unwrap().id(), app.tabs.doc(path).unwrap())
}

/// Identifies the text widget in cell `k` of the notebook `path`.
pub(crate) fn cell_text(app: &Root, path: &str, k: usize) -> egui::Id {
    crate::features::notebook::cells::cell_id(app.tabs.tab(path).unwrap().id(), k).with("code")
}

/// Names the folder for the files of this process's tests and removes the folder when the process exits.
///
/// A killed process, or a thread that still writes during the exit, may leave the folder behind.
pub(crate) fn process_folder() -> std::path::PathBuf {
    static FOLDER: std::sync::LazyLock<std::path::PathBuf> = std::sync::LazyLock::new(|| {
        extern "C" fn remove() {
            let _ = std::fs::remove_dir_all(&*FOLDER);
        }
        let folder = std::env::temp_dir().join(format!("ded-test-{}", std::process::id()));
        // A killed process that had the same id may have left its folder.
        let _ = std::fs::remove_dir_all(&folder);
        // Exit hooks run in reverse order, so the hook of `work` that a later run registers ends its processes first.
        // SAFETY: `remove` is a function that lives as long as the process and does not unwind.
        let _ = unsafe { libc::atexit(remove) };
        folder
    });
    FOLDER.clone()
}

/// A fresh folder below [`process_folder`] that contains `files`.
///
/// The folder is its own though another test of the process asks for one by the same name.
pub(crate) fn folder(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    static FOLDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = FOLDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = process_folder().join(format!("editor-test-{name}-{serial}"));
    std::fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    dunce::canonicalize(&root).unwrap()
}

/// Writes `bytes` to a file named `name` in a [`folder`] of its own.
pub(crate) fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = folder(name, &[]).join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Returns a backup folder for the test folder `root`, next to it so that a test never touches the user's.
pub(crate) fn stash(root: &std::path::Path) -> std::path::PathBuf {
    let mut stash = root.as_os_str().to_owned();
    stash.push("-backup");
    stash.into()
}

/// The folder that stands for the Trash of the test folder `root`, next to it as its [`stash`] is.
pub(crate) fn trash(root: &std::path::Path) -> std::path::PathBuf {
    let mut trash = root.as_os_str().to_owned();
    trash.push("-trash");
    trash.into()
}

/// A window on the folder `root`.
pub(crate) fn app(ctx: &egui::Context, root: std::path::PathBuf) -> Root {
    app_on(ctx, vec![root.clone()], &root)
}

/// Opens a window without a folder that keeps backups and trashed files next to the test folder `root`.
pub(crate) fn bare(root: &std::path::Path) -> (Screen, Root) {
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let app = app_on(&screen.ctx, Vec::new(), root);
    (screen, app)
}

/// Opens a window on `folders` that keeps backups and trashed files next to the test folder `root`.
fn app_on(ctx: &egui::Context, folders: Vec<std::path::PathBuf>, root: &std::path::Path) -> Root {
    let mut app = Root::new(ctx, folders, stash(root));
    app.shared.platform.reveal = Box::new(|_| {});
    app.shared.platform.trash = crate::system::trash::into_folder(&trash(root));
    app.extensions.containers.engine = Some(None);
    app
}

/// Installs a clipboard in memory of its own in `app`, and returns the clipboard.
pub(crate) fn clipboard(app: &mut Root) -> std::sync::Arc<Memory> {
    let memory = std::sync::Arc::new(crate::system::clipboard::Memory::default());
    let system = std::sync::Arc::clone(&memory) as std::sync::Arc<dyn System>;
    app.shared.platform.clipboard = crate::system::Clipboard::new(system);
    memory
}

/// Opens `path` in `app` and paints until it is read.
pub(crate) fn opened(screen: &ui::testing::Screen, app: &mut crate::window::Root, path: &str) {
    let path = &app.at(path);
    app.open(&screen.ctx, path, true);
    soon(|| {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        !matches!(app.tabs.tab(path).unwrap().content, TabContent::Loading(..))
    });
}

/// Splices the text of `doc` into `text` around the chars that both texts start and end with.
pub(crate) fn retype(doc: &mut Text<'_>, text: &str) {
    let before = doc.text().to_string();
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs.take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum()
    };
    let at = same(&mut before.chars().zip(text.chars()));
    let end = same(&mut before[at..].chars().rev().zip(text[at..].chars().rev()));
    doc.splice(at..before.len() - end, &text[at..text.len() - end]);
}

/// Reads the selection of the view of `path`.
pub(crate) fn selection(app: &Root, path: &str) -> (usize, usize) {
    app.tabs.tab(path).unwrap().views.text.selection
}

/// Measures each image that `shot` draws from a texture of its own, in paint order.
pub(crate) fn image_sizes(shot: &Screenshot) -> Vec<egui::Vec2> {
    let fonts = egui::TextureId::default();
    let meshes = shot.shapes.iter().filter_map(|clipped| match &clipped.shape {
        egui::Shape::Mesh(mesh) if mesh.texture_id != fonts => Some(mesh.calc_bounds().size()),
        _ => None,
    });
    meshes.collect()
}

/// Splits `text` into the colored runs of `syntax`.
pub(crate) fn colors<'t>(syntax: &mut Syntax, text: &'t str) -> Vec<(&'t str, lex::Token)> {
    let rope = ropey::Rope::from(text);
    let runs = ui::code::Runs::runs(&*syntax, &rope, 0..text.len());
    runs.into_iter().map(|(range, token)| (&text[range], token)).collect()
}

/// Stands in for the builtin server `spec` with the fake script `testing/language_server.py`.
///
/// The script runs from the source tree, so a change to it compiles nothing. The real server runs instead where the
/// environment turns `MOCK_SERVERS` off, as `MOCK_SERVERS=off`, `false`, `no` or `0` does, or where a person's file
/// gives the command.
pub(crate) fn fake_server(spec: &crate::filetype::Server) -> Option<Vec<String>> {
    let builtin = matches!(spec.command, crate::filetype::Argv::Builtin(_));
    let mocks = std::env::var("MOCK_SERVERS").unwrap_or_default().to_ascii_lowercase();
    if !builtin || matches!(mocks.as_str(), "off" | "false" | "no" | "0") {
        return None;
    }
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/testing/language_server.py");
    // Python starts sooner where it is isolated and loads no site packages.
    Some([crate::system::PYTHON, "-I", "-S", script, spec.name].map(String::from).to_vec())
}

/// A language server that logs the messages that it reads.
///
///   - It writes every message read as a line to the file of its first argument.
///   - It answers `initialize` with the capabilities of its third argument, if any.
///   - It then never reads again where its second argument is `deaf`.
///   - It exits at every change where its second argument is `quit`.
///   - It gives its version as `0.1.0`.
///   - If its second argument is `progress`, it prints a line on stderr and logs one at `initialized`. The server then
///     begins and reports a task that may be cancelled, and ends the task at a change.
///   - It answers a hover with Markdown, tokens with none, and runnables with a test module on lines 2 through 5.
///   - In any mode, it answers each method of the object of its fourth argument with the reply there.
///   - In any mode, it publishes the diagnostics under `publish` in that object at each opening and change.
pub(crate) const FAKE: &str = "import json, sys, time
log, mode, body = open(sys.argv[1], 'a'), sys.argv[2], json.dumps({'jsonrpc': '2.0', 'id': 1, 'result': {'capabilities': json.loads((sys.argv[3:] or ['{}'])[0]), 'serverInfo': {'version': '0.1.0'}}}).encode()
replies = json.loads((sys.argv[4:] or ['{}'])[0])
def progress(kind, **value): b = json.dumps({'jsonrpc': '2.0', 'method': '$/progress', 'params': {'token': 7, 'value': {'kind': kind, **value}}}).encode(); sys.stdout.buffer.write(b'Content-Length: %d\\r\\n\\r\\n%s' % (len(b), b)); sys.stdout.flush()
while line := sys.stdin.buffer.readline():
    n = int(line.split(b':')[1]); sys.stdin.buffer.readline(); message = json.loads(sys.stdin.buffer.read(n)); method = message.get('method')
    print(json.dumps(message), file=log, flush=True)
    if method == 'initialize': sys.stdout.buffer.write(b'Content-Length: %d\\r\\n\\r\\n%s' % (len(body), body)); sys.stdout.flush(); time.sleep(60 * (mode == 'deaf'))
    if method == 'initialized' and mode == 'progress': print('it began on stderr', file=sys.stderr, flush=True); note = json.dumps({'jsonrpc': '2.0', 'method': 'window/logMessage', 'params': {'type': 3, 'message': 'it logged'}}).encode(); sys.stdout.buffer.write(b'Content-Length: %d\\r\\n\\r\\n%s' % (len(note), note)); progress('begin', title='Indexing', percentage=0, cancellable=True); progress('report', message='5/10', percentage=50)
    if method == 'textDocument/didChange' and mode == 'progress': progress('end')
    if method == 'textDocument/didChange' and mode == 'quit': sys.exit('it quit at a change')
    if method in ('textDocument/didOpen', 'textDocument/didChange') and 'publish' in replies: d = message['params']['textDocument']; b = json.dumps({'jsonrpc': '2.0', 'method': 'textDocument/publishDiagnostics', 'params': {'uri': d['uri'], 'version': d['version'], 'diagnostics': replies['publish']}}).encode(); sys.stdout.buffer.write(b'Content-Length: %d\\r\\n\\r\\n%s' % (len(b), b)); sys.stdout.flush()
    result, formatting = {'textDocument/hover': {'contents': {'kind': 'markdown', 'value': '# double\\n\\nDoubles its argument.'}}, 'textDocument/semanticTokens/full': {'data': []}, 'experimental/runnables': [{'label': 'test-mod tests', 'kind': 'cargo', 'location': {'targetUri': 'file:///a.rs', 'targetRange': {'start': {'line': 1, 'character': 0}, 'end': {'line': 4, 'character': 1}}, 'targetSelectionRange': {'start': {'line': 1, 'character': 4}, 'end': {'line': 1, 'character': 9}}}, 'args': {'cwd': '/tmp', 'cargoArgs': ['test', '--package', 'calc', '--lib'], 'executableArgs': ['tests', '--show-output']}}, {'label': 'doctest add', 'kind': 'cargo', 'location': None, 'args': {}}]}.get(method), method == 'textDocument/formatting'
    reply = replies[method] if method in replies else {'result': [{'range': {'start': {'line': 0, 'character': 0}, 'end': {'line': 0, 'character': 3}}, 'newText': 'x = 1'}]} if formatting and mode == 'format' else {'error': {'code': -32603, 'message': 'it cannot format'}} if formatting and mode == 'refuse' else {'result': result} if result and mode == 'listen' else None
    if reply: reply = json.dumps({'jsonrpc': '2.0', 'id': message['id'], **reply}).encode(); sys.stdout.buffer.write(b'Content-Length: %d\\r\\n\\r\\n%s' % (len(reply), reply)); sys.stdout.flush()";

/// Each message that the fake server logged to `log` with the method `method`.
pub(crate) fn logged(log: &str, method: &str) -> Vec<Value> {
    let lines = std::fs::read_to_string(log).unwrap_or_default();
    let messages = lines.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
    messages.filter(|m| m["method"] == method).collect()
}

/// Calls `done` until it is true, failing the test after 20 s.
///
/// A wait on a server that may be a real one needs longer, and gives its own limit to [`within`].
#[track_caller]
pub(crate) fn soon(done: impl FnMut() -> bool) {
    within(Duration::from_secs(20), done);
}

/// Writes an MPEG-4 movie of one track of `width` by `height` pixels.
pub(crate) fn movie(width: u32, height: u32) -> Vec<u8> {
    let boxed = |kind: &[u8; 4], body: &[u8]| {
        let mut bytes = (8 + body.len() as u32).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(body);
        bytes
    };
    let mut tkhd = vec![0; 40];
    for n in [0x1_0000u32, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000, width << 16, height << 16] {
        tkhd.extend(n.to_be_bytes());
    }
    let moov = boxed(b"moov", &boxed(b"trak", &boxed(b"tkhd", &tkhd)));
    [boxed(b"ftyp", b"isom\0\0\0\0"), moov, boxed(b"mdat", &[0; 16])].concat()
}

/// The sizes that `app` asks the window to take in one frame.
pub(crate) fn frame_sizes(
    screen: &ui::testing::Screen,
    app: &mut crate::window::Root,
) -> Vec<egui::Vec2> {
    let input = ui::testing::input_at(screen.size, Vec::new());
    let mut output = screen.ctx.run_ui(input, |ui| app.draw(ui));
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    let sizes = commands.iter().filter_map(|command| match command {
        egui::ViewportCommand::InnerSize(size) => Some(*size),
        _ => None,
    });
    let sizes = sizes.collect();
    std::mem::take(&mut output.shapes);
    output.drop_without_applying_deltas();
    sizes
}

/// The sizes that `app` asks the window to take while painting `path`'s tab.
pub(crate) fn window_sizes(
    screen: &ui::testing::Screen,
    app: &mut crate::window::Root,
    path: &str,
) -> Vec<egui::Vec2> {
    let (mut sizes, mut frames) = (Vec::new(), 0);
    soon(|| {
        sizes.extend(frame_sizes(screen, app));
        let loaded = app
            .tabs
            .tab(path)
            .is_some_and(|t| !matches!(t.content, crate::window::TabContent::Loading(..)));
        frames += usize::from(loaded);
        frames > 3
    });
    sizes
}

/// Writes empty programs called `names` into the folder `name`.
///
/// Each name ends in the suffix that the platform gives a program, such as `.exe` on Windows.
pub(crate) fn programs(name: &str, names: &[&str]) -> std::path::PathBuf {
    let files: Vec<String> =
        names.iter().map(|n| format!("{n}{}", std::env::consts::EXE_SUFFIX)).collect();
    folder(name, &files.iter().map(|file| (file.as_str(), "")).collect::<Vec<_>>())
}

/// Renames the folder `from` to `to`, trying again while Windows refuses because a process such as git works in it.
#[track_caller]
pub(crate) fn rename(from: impl AsRef<std::path::Path>, to: impl AsRef<std::path::Path>) {
    soon(|| std::fs::rename(&from, &to).is_ok());
}

/// Calls `done` until it is true, failing the test after `limit`.
#[track_caller]
pub(crate) fn within(limit: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "not done within {limit:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Runs `command` as the server of `kind` for the first folder of `app`.
pub(crate) fn serve(screen: &Screen, app: &mut Root, kind: Kind, command: &[&str]) {
    let root = app.root().to_path_buf();
    let server = Server::run(
        kind.servers()[0].clone(),
        kind,
        &root,
        &screen.ctx,
        app.shared.limits,
        command,
    );
    app.extensions.servers.insert_server((root, kind, kind.servers()[0].name), server);
}

/// A window with `a.py` holding `text` open and sent to the fake server in `mode` with `capabilities`, and its log.
pub(crate) fn served(text: &str, mode: &str, capabilities: &str) -> (Screen, Root, String) {
    let name = format!("served-{mode}-{}-{}", capabilities.len(), text.len());
    let root = folder(&name, &[("a.py", text)]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let screen = Screen::new(egui::vec2(800.0, 200.0));
    let app = fake_served(&screen, root, "a.py", &log, &[mode, capabilities]);
    (screen, app, log)
}

/// A window on `root` with `path` open and sent to the fake server.
fn fake_served(
    screen: &Screen,
    root: std::path::PathBuf,
    path: &str,
    log: &str,
    args: &[&str],
) -> Root {
    let mut app = app(&screen.ctx, root.clone());
    let command = [&[crate::system::PYTHON, "-c", FAKE, log], args].concat();
    let (kind, spec) = (Kind::Python, Kind::Python.servers()[0].clone());
    let name = spec.name;
    let server = Server::run(spec, kind, &root, &screen.ctx, app.shared.limits, &command);
    app.extensions.servers.insert_server((app.root().to_path_buf(), kind, name), server);
    app.open(&screen.ctx, &app.at(path), true);
    sent(screen, &mut app, log, "textDocument/didOpen", 1);
    app
}

/// Paints `app` until its fake server has logged `count` messages of `method`, and gives the last.
pub(crate) fn sent(
    screen: &Screen,
    app: &mut Root,
    log: &str,
    method: &str,
    count: usize,
) -> Value {
    draw_until(screen, app, |_| logged(log, method).len() >= count);
    logged(log, method).pop().unwrap()
}

/// Returns where char `at` of the line `line` of the file shown is drawn.
pub(crate) fn char_pos(shot: &Screenshot, line: &str, at: usize) -> egui::Pos2 {
    let shape = shot.text_shape(line);
    shape.pos + shape.galley.pos_from_cursor(egui::text::CCursor::new(at)).center().to_vec2()
}

/// A window on a fresh folder of `files` whose first walk has ended.
pub(crate) fn window(
    name: &str,
    files: &[(&str, &str)],
) -> (ui::testing::Screen, crate::window::Root) {
    let screen = ui::testing::Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = app(&screen.ctx, folder(name, files));
    until(&screen, &mut app, |app| app.extensions.tree.walked.is_some());
    (screen, app)
}

/// Writes the paths and the texts of `files` to the settings, and opens them in `app`.
pub(crate) fn with_settings(screen: &Screen, app: &mut Root, files: &[(&str, &str)]) {
    let root = crate::system::storage::settings();
    for (file, text) in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    app.shared.settings = crate::window::Settings::new(crate::system::state::Store::open(
        &screen.ctx, root, deadline,
    ));
}

pub(crate) fn settings_path(file: &str) -> String {
    FilePath::from(&*crate::system::storage::settings().join(file)).to_string()
}

/// A window on a fresh folder of `files` that has ended its first walk and opened `path`.
pub(crate) fn opened_in(name: &str, files: &[(&str, &str)], path: &str) -> (Screen, Root) {
    let (screen, mut app) = window(name, files);
    opened(&screen, &mut app, path);
    (screen, app)
}

/// Paints `app` until `done` is true of it.
#[track_caller]
pub(crate) fn until(screen: &Screen, app: &mut Root, mut done: impl FnMut(&mut Root) -> bool) {
    soon(|| {
        screen.draw(Vec::new(), |ui| app.draw(ui));
        done(app)
    });
}

/// Paints a frame, then a frame that clicks the text `text` where the first drew it, and gives the second.
pub(crate) fn click_on(screen: &Screen, app: &mut Root, text: &str) -> Screenshot {
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    screen.draw(shot.click(text), |ui| app.draw(ui))
}

/// Finds where the tab band of a pane paints `label`, below the window's top and between `after` and `before`.
pub(crate) fn tab_at(shot: &Screenshot, label: &str, (after, before): (f32, f32)) -> egui::Pos2 {
    let band = |t: &&ui::testing::Text| t.rect.top() < 40.0 && t.pos.x > after && t.pos.x < before;
    let found = shot.texts.iter().filter(band).find(|t| t.text == label);
    found.unwrap_or_else(|| panic!("{label:?} in a band: {:?}", shot.texts())).rect.center()
}

/// Whether the text widget of the code view `view` has keyboard focus.
pub(crate) fn code_text_has_keys(screen: &Screen, view: crate::focus::ViewId) -> bool {
    screen.ctx.memory(|m| m.has_focus(crate::focus::code_text(view)))
}

/// Reads the text of the document at `path`.
pub(crate) fn doc_text(app: &Root, path: &str) -> String {
    app.tabs.doc(&app.at(path)).unwrap().text().to_string()
}

/// Notifies `app` that the file at `path` changed on disk.
///
/// A test that changes a file on disk calls this, because the watcher on macOS drops changes in a new folder. It also
/// stalls for seconds while other tests change many files.
pub(crate) fn notice(app: &Root, path: &str) {
    let path = app.at(path);
    work::lock(&app.extensions.tree.touched)
        .insert(crate::workspace::paths::parent(&path).to_string());
}

/// Paints `app` until the tree has walked again for each watch that started and has no walk running or due.
///
/// A watch that starts touches every folder, so the folder is walked once more after the walk that opened it.
pub(crate) fn walked(screen: &Screen, app: &mut Root) {
    until(screen, app, |app| {
        let tree = &app.extensions.tree;
        tree.watcher.is_idle()
            && work::lock(&tree.touched).is_empty()
            && tree.walk.is_none()
            && !tree.stirred
            && !tree.reread_due
            && tree.folders_to_check.is_empty()
    });
}

/// Paints `app` until `done` is true of a frame, failing the test with the texts of the last frame after 20 seconds.
#[track_caller]
pub(crate) fn draw_until(
    screen: &Screen,
    app: &mut crate::window::Root,
    done: impl Fn(&Screenshot) -> bool,
) {
    let (start, limit) = (Instant::now(), Duration::from_secs(20));
    loop {
        let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
        if done(&shot) {
            return;
        }
        assert!(start.elapsed() < limit, "not done within {limit:?}: {:?}", shot.texts());
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Presses ⌘N, then types `text` in the untitled tab that it opens.
pub(crate) fn untitled(screen: &Screen, app: &mut Root, text: &str) -> Screenshot {
    let new = ui::testing::key(egui::Key::N, Modifiers::COMMAND);
    frames(screen, app, vec![vec![new], vec![egui::Event::Text(text.into())]])
}

/// Paints the frames of `events`, then one more, and gives what it painted.
pub(crate) fn frames(screen: &Screen, app: &mut Root, events: Vec<Vec<egui::Event>>) -> Screenshot {
    events.into_iter().for_each(|events| _ = screen.draw(events, |ui| app.draw(ui)));
    screen.draw(Vec::new(), |ui| app.draw(ui))
}

/// Paints a frame in which the system asks the window to close and then one more frame.
pub(crate) fn request_close(screen: &Screen, app: &mut Root) -> Screenshot {
    let mut input = ui::testing::input_at(screen.size, Vec::new());
    let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    root.events.push(egui::ViewportEvent::Close);
    ui::testing::draw(&screen.ctx, input, |ui| app.draw(ui));
    screen.draw(Vec::new(), |ui| app.draw(ui))
}

/// Opens the menu of the row reading `row` and picks `item` in it.
pub(crate) fn picked(screen: &Screen, app: &mut Root, row: &str, item: &str) -> Screenshot {
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let menu = frames(screen, app, vec![ui::testing::right_click(shot.at(row))]);
    frames(screen, app, vec![menu.click_top(item)])
}

/// Types `text` and presses Enter, giving the frame where a toast that it brings is drawn.
pub(crate) fn entered(screen: &Screen, app: &mut Root, text: &str) -> Screenshot {
    let enter = vec![press(egui::Key::Enter)];
    frames(screen, app, vec![vec![egui::Event::Text(text.into())], enter, Vec::new()])
}

/// Clicks the row reading `row` with `modifiers` down, then lets them go and moves the pointer off the window.
pub(crate) fn clicked_with(
    screen: &Screen,
    app: &mut Root,
    row: &str,
    modifiers: Modifiers,
) -> Screenshot {
    let at = screen.draw(Vec::new(), |ui| app.draw(ui)).at(row);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    let down = vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at)];
    let up = vec![egui::Event::ModifiersChanged(Modifiers::NONE), egui::Event::PointerGone];
    frames(screen, app, vec![down, vec![button(true), button(false)], up])
}

/// The ground painted under the row reading `row`.
pub(crate) fn ground(shot: &Screenshot, row: &str) -> Option<egui::Color32> {
    let at = shot.at(row);
    let band = |r: &&egui::epaint::RectShape| r.rect.contains(at) && r.rect.height() < 40.0;
    shot.rects().filter(band).last().map(|r| r.fill)
}

/// Presses `keys` with `modifiers` down in successive frames.
pub(crate) fn keyed(
    screen: &Screen,
    app: &mut Root,
    keys: &[egui::Key],
    modifiers: Modifiers,
) -> Screenshot {
    let presses = keys.iter().map(|&k| vec![ui::testing::key(k, modifiers)]).collect();
    frames(screen, app, presses)
}

/// Reads the texts of the backups of the files of `app`'s folder.
pub(crate) fn backups(app: &Root) -> Vec<String> {
    let entries = std::fs::read_dir(stash(app.root())).into_iter().flatten().flatten();
    let files = entries.map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json"));
    // A backup that is replaced while it is read is gone, or on Windows denied, until the next look.
    let gone = |e: &std::io::Error| {
        matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied)
    };
    let read = |file| match std::fs::read_to_string(file) {
        Err(e) if gone(&e) => None,
        read => Some(serde_json::from_str::<Value>(&read.unwrap()).unwrap()),
    };
    let text = |backup: Value| backup["text"].as_str().unwrap().to_string();
    let mut texts: Vec<_> = files.filter_map(|f| read(f).map(text)).collect();
    texts.sort();
    texts
}

/// Paints `app` until its backups contain `texts`.
pub(crate) fn backed_up(screen: &Screen, app: &mut Root, texts: &[&str]) {
    soon(|| {
        let time = screen.ctx.input(|i| i.time) + 0.25;
        screen.draw_at(time, Vec::new(), |ui| app.draw(ui));
        backups(app) == texts
    });
}

/// A click on the gutter key of the line `line`.
///
/// The Makefile's glyph in the tree and in its tab is the same play glyph, so the row tells the key apart.
pub(crate) fn key(shot: &Screenshot, line: &str) -> Vec<egui::Event> {
    let line = shot.find(line).rect;
    // The nearest play glyph left of the line, since a file's tag in the tree may share its row.
    let keys = (shot.texts.iter()).filter(|p| {
        p.text == ui::icon::PLAY
            && line.y_range().contains(p.rect.center().y)
            && p.rect.right() <= line.left()
    });
    let key = (keys.max_by(|a, b| a.rect.left().total_cmp(&b.rect.left())))
        .expect("no key was painted by the line");
    ui::testing::click(key.rect.center())
}

/// Builds an edit by a server that replaces the chars from `start` to `end` of `line` with `text`.
pub(crate) fn text_edit(line: usize, start: usize, end: usize, text: &str) -> Value {
    let at = |character| json!({"line": line, "character": character});
    json!({"range": {"start": at(start), "end": at(end)}, "newText": text})
}

/// A window with `path` open and served by the fake.
///
/// The fake completes with an item that imports `math` and an item whose docs it resolves.
pub(crate) fn completing(path: &str, text: &str) -> (Screen, Root, String) {
    let root = folder(&format!("complete-{}", path.len()), &[(path, text)]);
    let log = crate::workspace::paths::native(&root.join("log"));
    let capabilities =
        r#"{"completionProvider": {"triggerCharacters": ["."], "resolveProvider": true}}"#;
    // The line of the last `np`, in the Python text that the editor edits, which a notebook's JSON is read as.
    let python = match crate::filetype::Kind::codec(path) {
        Some(codec) => (codec.decode)(text).unwrap(),
        None => text.to_string(),
    };
    let line = python.lines().count() - 1;
    let sort = json!({
        "label": "sort", "kind": 3, "detail": "(a) -> ndarray", "sortText": "1",
        "labelDetails": {"detail": "(a)", "description": "ndarray"},
        "textEdit": text_edit(line, 3, 3, "sort"),
        "additionalTextEdits": [text_edit(0, 0, 0, "import math\n")],
    });
    let isscalar = json!({"label": "isscalar", "kind": 3, "sortText": "2", "data": 7});
    let resolved = json!({"label": "isscalar", "documentation": {"kind": "markdown", "value": "Returns True if the type of `element` is a scalar type."}});
    let replies = json!({
        "textDocument/completion": {"result": {"isIncomplete": false, "items": [sort, isscalar]}},
        "completionItem/resolve": {"result": resolved},
    })
    .to_string();
    let screen = Screen::new(egui::vec2(900.0, 400.0));
    let app = fake_served(&screen, root, path, &log, &["listen", capabilities, &replies]);
    (screen, app, log)
}

/// Types a dot after the last `np` of `path` in `code` and returns the text after it picks the second completion.
pub(crate) fn dot_and_pick(
    screen: &Screen,
    app: &mut Root,
    log: &str,
    path: &str,
    code: egui::Id,
) -> String {
    let caret = app.tabs.doc(&app.at(path)).unwrap().text().len_chars() - 1;
    app.text(path).set_selection((caret, caret));
    screen.ctx.memory_mut(|m| m.request_focus(code));
    frames(screen, app, vec![]);
    screen.draw(vec![egui::Event::Text(".".into())], |ui| app.draw(ui));
    let request = sent(screen, app, log, "textDocument/completion", 1);
    let line = app.tabs.doc(&app.at(path)).unwrap().text().len_lines() - 2;
    assert_eq!(request["params"]["position"], json!({"line": line, "character": 3}));
    assert_eq!(request["params"]["context"], json!({"triggerKind": 2, "triggerCharacter": "."}));
    // A row is its label, the label's detail and the description at its right.
    draw_until(screen, app, |shot| shot.has("isscalar") && shot.has("sort(a)ndarray"));
    screen.draw(vec![ui::testing::press(egui::Key::ArrowDown)], |ui| app.draw(ui));
    // The first item is resolved too as it is chosen first, so the chosen item's request is the one that goes back.
    let isscalar =
        || logged(log, "completionItem/resolve").iter().any(|m| m["params"]["data"] == 7);
    draw_until(screen, app, |_| isscalar());
    draw_until(screen, app, |shot| shot.starts("Returns True if the type of"));
    screen.draw(vec![ui::testing::press(egui::Key::ArrowUp)], |ui| app.draw(ui));
    screen.draw(vec![ui::testing::press(egui::Key::Enter)], |ui| app.draw(ui));
    frames(screen, app, vec![]);
    app.tabs.doc(&app.at(path)).unwrap().text().to_string()
}

/// The keys that open Go to Line… and type `query` into it.
pub(crate) fn going_to(query: &str) -> Vec<Vec<egui::Event>> {
    let opener = ui::testing::key(egui::Key::Colon, Modifiers::COMMAND);
    vec![vec![opener], vec![egui::Event::Text(query.into())]]
}

/// The line, last line and target of each runnable that `keys` finds in `text`.
pub(crate) fn found(
    keys: fn(&Scan) -> Vec<Runnable>,
    path: &str,
    text: &str,
) -> Vec<(usize, usize, Target)> {
    let lines: Vec<&str> = text.split('\n').collect();
    keys(&Scan { path, lines: &lines }).into_iter().map(|r| (r.line, r.end, r.target)).collect()
}

/// Reads `output` into its results.
pub(crate) fn read_all(reader: Reader, output: &str) -> Results {
    let mut results = Results::new(Some(reader));
    output.lines().for_each(|line| results.read(line));
    results
}

/// Each failure of `results` as the file, the line from 1 and the message.
pub(crate) fn failures(results: &Results) -> Vec<(&str, usize, &str)> {
    results.failures.iter().map(|f| (f.file.as_str(), f.line + 1, f.message.as_str())).collect()
}

/// How long [`idle_activity`] follows a window's requests for frames.
///
/// In this time a window may finish its own work, such as a toast that fades, a walk of the tree or a caret's blink.
const SETTLE: Duration = Duration::from_secs(ui::CARET_BLINK_FOR.as_secs() + 3);

/// The least real time that [`idle_activity`] gives an unsettled window, so that a process it waits on can answer.
const SETTLE_REAL: Duration = Duration::from_secs(3);

/// The most real time that [`idle_activity`] spends on settling a window, however long its work runs.
const MOST_SETTLE: Duration = Duration::from_secs(60);

/// The most real time that [`idle_activity`] waits for the watcher to pass on the changes in one folder.
const MOST_FLUSH: Duration = Duration::from_secs(20);

/// The span of idle time over which [`idle_activity`] counts the frames that the window requests.
const SPAN: f64 = 60.0;

/// The most frames that [`idle_activity`] draws in [`SPAN`] before it judges that the window draws without end.
const MOST_FRAMES: usize = 600;

/// How long a settled window waits for a wake from another thread before it is idle.
const QUIET: Duration = Duration::from_millis(300);

/// The time between frames that a frame requests at once.
const REFRESH: f64 = 1.0 / 60.0;

/// The frames and wakes that [`idle_activity`] counts in a window that is left idle.
#[derive(Debug, Default)]
pub(crate) struct IdleActivity {
    /// Whether a frame did not ask for another frame within [`SETTLE`] and no thread woke the window after it.
    pub(crate) settled: bool,
    /// The frames that a frame requested after a delay, in [`SPAN`] after the window settled or gave up settling.
    pub(crate) timed_frames: usize,
    /// The frames that a frame requested at once, in the same span.
    pub(crate) immediate: usize,
    /// The requests for a frame that came from other threads while the idle window was watched.
    pub(crate) background: usize,
    /// The seconds of the frames' clock that the count of frames covers, less than [`SPAN`] where they ran out.
    pub(crate) span: f64,
    /// The count of each source that requested a frame or woke the window.
    pub(crate) causes: std::collections::BTreeMap<String, usize>,
}

impl IdleActivity {
    /// The frames that the window drew of its own accord in an idle minute.
    #[cfg(unix)]
    pub(crate) fn wakeups_per_minute(&self) -> f64 {
        let frames = (self.timed_frames + self.immediate) as f64;
        if self.span > 0.0 { frames * 60.0 / self.span } else { 0.0 }
    }

    /// Whether the window settled and then neither drew nor was woken.
    pub(crate) fn quiet(&self) -> bool {
        self.settled && self.timed_frames == 0 && self.immediate == 0 && self.background == 0
    }
}

/// The requests for a frame from threads other than the frame's.
struct Wakes {
    /// The thread that draws the frames.
    frame: std::thread::ThreadId,
    /// Whether the window is idle, so that each request is worth the cost of reading its stack.
    counting: bool,
    causes: Vec<String>,
}

/// Reads the stack to find which code on this thread requested a frame.
///
/// It names the first functions of the stack that are in this workspace, past the checker and egui. A function's name
/// is read rather than its line, since a test build may have no table of lines.
fn waker() -> String {
    let stack = std::backtrace::Backtrace::force_capture().to_string();
    let names = stack.lines().filter_map(|line| Some(line.trim().split_once(": ")?.1));
    let ours = names.filter(|name| {
        let crates = ["editor::", "<editor::", "ui::", "<ui::"];
        crates.iter().any(|c| name.starts_with(c)) && !name.contains("editor::testing")
    });
    let names: Vec<&str> = ours.take(3).collect();
    match names.is_empty() {
        // A release build may inline every function of the workspace into the thread's closure.
        true => "another thread, whose stack does not name a function of the workspace".into(),
        false => format!("another thread: {}", names.join(" < ")),
    }
}

/// Settles `app` and counts the frames and wakes of the idle window.
///
/// It draws a frame at each time that the last frame requested, on the frames' clock, so that a minute passes at once.
///
///   - It settles first, drawing frames until one asks for none and no thread wakes the window for a moment.
///     A walk and work that has a deadline are waited for until they end, however slow the machine is.
///     It gives up once both [`SETTLE`] on the clock and [`SETTLE_REAL`] of real time pass without such work, or after
///     [`MOST_SETTLE`].
///     Once the window is quiet, the watcher passes on every earlier change to the folders, and the window settles again.
///   - It then counts the frames that the window asks for in [`SPAN`].
///   - Last it waits `watch` of real time without drawing, and counts each request for a frame from another thread.
pub(crate) fn idle_activity_for(screen: &Screen, app: &mut Root, watch: Duration) -> IdleActivity {
    use std::sync::{Arc, Mutex};
    let (watcher, folders) = (app.extensions.tree.watcher.clone(), app.window.folders.clone());
    let touched = Arc::clone(&app.extensions.tree.touched);
    let flush = || {
        for folder in folders.iter().filter(|folder| watcher.flush(folder, MOST_FLUSH)) {
            // A walk that ran meanwhile may have listed the marker, so the folder is read again.
            work::lock(&touched).insert(FilePath::from(folder).to_string());
        }
    };
    let frame = std::thread::current().id();
    let wakes = Arc::new(Mutex::new(Wakes { frame, counting: false, causes: Vec::new() }));
    let woken = Arc::clone(&wakes);
    screen.ctx.set_request_repaint_callback(move |_| {
        let mut wakes = work::lock(&woken);
        if wakes.frame != std::thread::current().id() {
            let cause = if wakes.counting { waker() } else { String::new() };
            wakes.causes.push(cause);
        }
    });
    let taken = || std::mem::take(&mut work::lock(&wakes).causes);
    let woken = || !work::lock(&wakes).causes.is_empty();
    let running = || work::testing::running(&screen.ctx) > 0;
    let mut time = screen.ctx.input(|i| i.time);
    // A walk has no deadline, so `running` leaves it out, though its end draws a frame. Only a frame starts or ends one.
    let walking = std::cell::Cell::new(false);
    let running = || running() || walking.get();
    // A frame gives the delay that it asks for and what asked for it, which egui keeps until the next frame begins.
    let mut frame = |time: f64| {
        let input =
            egui::RawInput { time: Some(time), ..ui::testing::input_at(screen.size, vec![]) };
        let mut causes = Vec::new();
        let out = screen.ctx.run_ui(input, |ui| {
            causes = ui.ctx().repaint_causes();
            app.draw(ui);
        });
        let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        out.drop_without_applying_deltas();
        let tree = &app.extensions.tree;
        walking.set(tree.walk.is_some() || tree.handle_check.is_some());
        (delay, causes)
    };
    let mut activity = IdleActivity::default();
    let began = Instant::now();
    let (mut start, mut real) = (time, began);
    let mut delay = frame(time).0;
    let mut flushed = false;
    while began.elapsed() < MOST_SETTLE {
        // Work wakes the window before it stops running, so `running` is read before `woken` to not miss its end.
        let busy = running();
        if !busy && time - start >= SETTLE.as_secs_f64() && real.elapsed() >= SETTLE_REAL {
            break;
        }
        let step = if delay == Duration::MAX {
            // A frame that asks for none waits for a wake from another thread, which draws the next frame at once.
            let quiet = Instant::now();
            while (running() || quiet.elapsed() < QUIET)
                && !woken()
                && began.elapsed() < MOST_SETTLE
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            let unfinished = running();
            if !woken() {
                if flushed || unfinished {
                    activity.settled = !unfinished;
                    break;
                }
                flush();
                flushed = true;
                (start, real) = (time, Instant::now());
            }
            REFRESH
        } else {
            // Some of the delay passes in real time too, since a process such as a server works in real time.
            std::thread::sleep(delay.min(Duration::from_millis(20)));
            // A wake cuts the delay short, as it does in a window on a display.
            if woken() { REFRESH } else { delay.as_secs_f64().max(REFRESH) }
        };
        time += step;
        if busy {
            (start, real) = (time, Instant::now());
        }
        // The next frame answers every wake before it, and only a later wake asks for another frame.
        taken();
        delay = frame(time).0;
    }
    taken();
    work::lock(&wakes).counting = true;
    let end = time + SPAN;
    let mut frames = 0;
    while delay != Duration::MAX && frames < MOST_FRAMES {
        // egui takes a frame's time off a delay so that the frame is not late, which a display's refresh gives back.
        let next = time + if delay.is_zero() { REFRESH } else { delay.as_secs_f64() + REFRESH };
        if next > end {
            break;
        }
        time = next;
        match delay {
            Duration::ZERO => activity.immediate += 1,
            _ => activity.timed_frames += 1,
        }
        let causes;
        (delay, causes) = frame(time);
        frames += 1;
        let names = causes.iter().map(|c| format!("{c:?}").trim_end().to_string());
        let names: Vec<String> = names.collect();
        // egui draws once more after a request for a frame at once, and that frame has no cause of its own.
        let names =
            if names.is_empty() { vec!["egui's frame after one at once".into()] } else { names };
        names.into_iter().for_each(|name| *activity.causes.entry(name).or_default() += 1);
    }
    activity.span = match frames {
        MOST_FRAMES => time - (end - SPAN),
        _ => SPAN,
    };
    // The frames above came from this thread, so any wake that they recorded came from another.
    let during = taken();
    std::thread::sleep(watch);
    let after = taken();
    activity.background = during.len() + after.len();
    for cause in during.into_iter().chain(after) {
        *activity.causes.entry(cause).or_default() += 1;
    }
    screen.ctx.set_request_repaint_callback(|_| {});
    activity
}

/// Settles `app` and counts what `app` does while idle, watching other threads for a second.
pub(crate) fn idle_activity(screen: &Screen, app: &mut Root) -> IdleActivity {
    idle_activity_for(screen, app, Duration::from_secs(1))
}

/// Fails the test where `app` is not idle, naming what requested each frame or woke the window.
pub(crate) fn assert_window_idle(screen: &Screen, app: &mut Root) {
    let activity = idle_activity(screen, app);
    assert!(activity.quiet(), "the window is not idle: {activity:#?}");
}

/// Which window of a [`Pair`] has the keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Which {
    First,
    Second,
}

/// Two windows that share one context.
///
/// The first window draws in the ROOT viewport. Its pass shows the second as a deferred child, and the second then
/// draws in a pass of its own, as eframe draws a deferred viewport.
pub(crate) struct Pair {
    pub(crate) screen: Screen,
    pub(crate) first: Root,
    pub(crate) second: Root,
    /// The window that the system says has the keyboard.
    pub(crate) focused: Which,
    /// The widget that takes the keyboard in the next pass of its window.
    focusing: Option<(Which, egui::Id)>,
}

/// The viewport that the second window of a [`Pair`] draws in.
pub(crate) fn second_viewport() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("the second window")
}

impl Pair {
    /// Opens a window on a fresh folder of `first` and one on a fresh folder of `second`.
    ///
    /// It draws both until their first walks have ended.
    pub(crate) fn new(name: &str, first: &[(&str, &str)], second: &[(&str, &str)]) -> Pair {
        let screen = Screen::new(egui::vec2(1280.0, 840.0));
        screen.ctx.set_embed_viewports(false);
        let (first, second) = (
            app(&screen.ctx, folder(&format!("{name}-first"), first)),
            app(&screen.ctx, folder(&format!("{name}-second"), second)),
        );
        let mut pair = Pair { screen, first, second, focused: Which::First, focusing: None };
        soon(|| {
            pair.draw();
            [&pair.first, &pair.second].iter().all(|app| app.extensions.tree.walked.is_some())
        });
        pair
    }

    /// The window `which`.
    pub(crate) fn window(&mut self, which: Which) -> &mut Root {
        match which {
            Which::First => &mut self.first,
            Which::Second => &mut self.second,
        }
    }

    /// Focuses the window `which` and the code of its tab of `path`.
    ///
    /// egui keeps a focus for each viewport, so the request waits for the next pass of that window.
    pub(crate) fn focus_code(&mut self, which: Which, path: &str) {
        let app = self.window(which);
        let id = code_text(app, &app.at(path));
        (self.focused, self.focusing) = (which, Some((which, id)));
        self.draw();
    }

    /// Draws a frame of both windows and returns what they painted. Only the window `to` gets `events`.
    pub(crate) fn draw_to(
        &mut self,
        to: Which,
        events: Vec<egui::Event>,
    ) -> (Screenshot, Screenshot) {
        let (mut first, mut second) = (Vec::new(), Vec::new());
        match to {
            Which::First => first = events,
            Which::Second => second = events,
        }
        let first = self.pass(Which::First, first);
        let second = self.pass(Which::Second, second);
        (first, second)
    }

    /// Draws a frame of both windows without input.
    pub(crate) fn draw(&mut self) -> (Screenshot, Screenshot) {
        self.draw_to(Which::First, Vec::new())
    }

    /// Draws one pass of the window `which` with `events`.
    pub(crate) fn pass(&mut self, which: Which, events: Vec<egui::Event>) -> Screenshot {
        let viewport = match which {
            Which::First => egui::ViewportId::ROOT,
            Which::Second => second_viewport(),
        };
        let mut input = ui::testing::input_at(self.screen.size, events);
        input.viewport_id = viewport;
        input.focused = self.focused == which;
        for (id, owner) in
            [(egui::ViewportId::ROOT, Which::First), (second_viewport(), Which::Second)]
        {
            let focused = Some(self.focused == owner);
            input.viewports.insert(id, egui::ViewportInfo { focused, ..Default::default() });
        }
        let ctx = self.screen.ctx.clone();
        let focusing = self.focusing.take_if(|(owner, _)| *owner == which);
        let app = self.window(which);
        Screenshot::new(ui::testing::draw(&ctx, input, |ui| {
            if let Some((_, id)) = focusing {
                ui.memory_mut(|m| m.request_focus(id));
            }
            app.draw(ui);
            if which == Which::First {
                let builder = egui::ViewportBuilder::default().with_title("second");
                ui.ctx().show_viewport_deferred(second_viewport(), builder, |_, _| {});
            }
        }))
    }
}
