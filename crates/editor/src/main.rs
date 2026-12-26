//! The command line of `ded`.

use std::ffi::OsString;
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result};
use clap::Parser;

#[derive(Parser)]
#[command(name = "ded")]
struct Args {
    /// The folders and files to open, and none for a window of no folder.
    #[arg(value_name = "PATH")]
    paths: Vec<PathBuf>,
    /// Waits until the file's tab closes so that git can use it as core.editor.
    #[arg(long, requires = "paths")]
    wait: bool,
    /// Another folder or file to open.
    #[arg(long, hide = true)]
    open: Vec<PathBuf>,
    /// The punctuation marks that the run at a terminal trimmed from the end of the path that it was given.
    #[arg(long, hide = true, default_value = "")]
    trimmed: String,
    /// The folder of the shell that ran `ded`.
    #[arg(long, hide = true)]
    here: Option<PathBuf>,
    /// The windows in JSON that a restart carries to the new build.
    #[arg(long, hide = true)]
    windows: Option<String>,
    /// A script of `shots/` to play headlessly, saving its shots in `--out` rather than window a window.
    #[cfg(feature = "play")]
    #[arg(long, hide = true, requires = "out")]
    play: Option<PathBuf>,
    /// The theme that `--play` plays its script in, light or dark.
    #[cfg(feature = "play")]
    #[arg(long, hide = true, default_value = "light")]
    theme: String,
    /// The folder that `--play` saves its shots in.
    #[cfg(feature = "play")]
    #[arg(long, hide = true)]
    out: Option<PathBuf>,
}

/// The variable that marks the child that `detach` starts, so that it runs the editor instead of starting another.
const DETACHED: &str = "DED_DETACHED";

fn main() -> ExitCode {
    let args = Args::parse();
    #[cfg(feature = "play")]
    if let (Some(script), Some(out)) = (&args.play, &args.out) {
        return match editor::play(script, &args.theme, out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("ded: {}: {error:#}", editor::native(script));
                ExitCode::FAILURE
            }
        };
    }
    let result = match std::env::var_os(DETACHED) {
        Some(_) => window(args),
        None if args.wait => wait(args),
        None => detach(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ded: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// The absolute paths to open.
fn targets(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let canonical =
        |path: PathBuf| dunce::canonicalize(&path).with_context(|| editor::native(&path));
    paths.into_iter().map(canonical).collect()
}

/// Picks the folder that a window opens for `target`.
fn root(target: &std::path::Path) -> PathBuf {
    match target.is_dir() {
        true => target.to_path_buf(),
        false => target.parent().unwrap_or(target).to_path_buf(),
    }
}

/// Runs the editor in the detached child on the paths of `args`, or the windows that a restart carried.
fn window(args: Args) -> Result<()> {
    let relaunch = |windows: &[editor::NewWindow]| relaunch(windows).map_err(|e| format!("{e:#}"));
    let windows = match &args.windows {
        Some(json) => serde_json::from_str(json).context("reading the windows to restore")?,
        None => {
            let mut paths = targets(args.paths)?.into_iter();
            let target = paths.next();
            let open = paths.chain(args.open).collect();
            let (marks, here) = (args.trimmed, args.here);
            vec![editor::NewWindow { target, open, marks, here, ..Default::default() }]
        }
    };
    editor::app(windows, std::sync::Arc::new(relaunch))
}

/// The paths to open and the marks at the end of a lone path.
///
/// Only a run at a terminal with a single path trims it. A path that ends in punctuation is trimmed only where the
/// path as typed does not exist, as with a path copied with the full stop of a sentence. A script passes the path
/// that the script means, so a run without a terminal never trims a path.
fn trim_paths(mut paths: Vec<PathBuf>) -> (Vec<PathBuf>, String) {
    let lone = match paths.as_slice() {
        [path] if std::io::stdin().is_terminal() => editor::trimmed(path),
        _ => None,
    };
    match lone {
        Some((path, marks)) => {
            paths[0] = path;
            (paths, marks)
        }
        None => (paths, String::new()),
    }
}

/// Sends the absolute paths to the running editor, or starts the editor on them without a terminal.
///
/// The first launch from the Dock or Finder runs the editor in this process instead.
///
/// The editor runs in a new session without a controlling terminal, so the `SIGHUP` sent when the terminal closes
/// does not reach it.
fn detach(mut args: Args) -> Result<()> {
    let at_terminal = std::io::stdin().is_terminal();
    if args.paths.is_empty() && !at_terminal && editor::is_first_launch() {
        return window(args);
    }
    if args.paths.is_empty() && !at_terminal {
        args.paths = editor::finder_files();
    }
    // A launch from the Dock or Finder runs in `/`, so only a run at a terminal names a folder.
    let here = at_terminal.then(std::env::current_dir).and_then(Result::ok);
    let (paths, marks) = trim_paths(args.paths);
    let targets = targets(paths)?;
    if editor::send(&targets, &marks, here.as_deref()) {
        return Ok(());
    }
    open(&targets, &marks, here.as_deref())
}

/// Opens the file of `args` as [`detach`] does, and returns once the file's tab or its window closes.
fn wait(args: Args) -> Result<()> {
    anyhow::ensure!(args.paths.len() == 1, "`--wait` needs exactly one file to open");
    let (paths, marks) = trim_paths(args.paths);
    let targets = targets(paths)?;
    editor::wait(&targets[0], &marks, || open_waiting(&targets[0], &marks))
}

/// Starts this executable again as the editor with one window for the run of `ded --wait` on `file`.
fn open_waiting(file: &Path, marks: &str) -> Result<()> {
    let target = Some(file.to_path_buf());
    let window =
        editor::NewWindow { target, marks: marks.to_string(), wait: true, ..Default::default() };
    let json = serde_json::to_string(&[window]).context("writing the window to open")?;
    start(&own_exe()?, &[format!("--windows={json}").into()], &root(file))
}

/// Starts this executable again as the editor on `targets`.
///
/// The window is on the first folder of `targets`, or else on the first file, and the other targets open in it.
fn open(targets: &[PathBuf], marks: &str, here: Option<&Path>) -> Result<()> {
    let home = std::env::home_dir().context("finding the home folder")?;
    let first = targets.iter().position(|t| t.is_dir()).unwrap_or(0);
    let target = targets.get(first);
    let mut child: Vec<OsString> = target.iter().map(|t| t.as_os_str().to_owned()).collect();
    let others = targets.iter().enumerate().filter(|(at, _)| *at != first);
    for (_, other) in others {
        child.extend(["--open".into(), other.as_os_str().to_owned()]);
    }
    if !marks.is_empty() {
        child.push(format!("--trimmed={marks}").into());
    }
    if let Some(here) = here {
        child.extend(["--here".into(), here.as_os_str().to_owned()]);
    }
    start(&own_exe()?, &child, &target.map_or(home, |t| root(t)))
}

/// Resolves this executable through its links.
///
/// The editor runs from the executable's real path, so that a link to `Ded.app/Contents/MacOS/ded` still runs the
/// editor as the bundle with its name and identifier.
fn own_exe() -> Result<PathBuf> {
    std::env::current_exe().and_then(dunce::canonicalize).context("finding this executable")
}

/// Starts the executable on disk as the editor with `windows`, and returns once it has opened.
///
/// A restart calls this function once this editor has let go of its socket, so the new build can listen there.
/// The new editor inherits the ptys of the running shells that `windows` carry.
fn relaunch(windows: &[editor::NewWindow]) -> Result<()> {
    let exe = own_exe()?;
    let home = std::env::home_dir().context("finding the home folder")?;
    let first = windows.iter().find_map(|window| window.target.clone());
    let dir = first.map_or(home, |first| root(&first));
    let json = serde_json::to_string(windows).context("writing the windows to restore")?;
    let mut command = detached(&exe, &[format!("--windows={json}").into()], &dir);
    editor::hand_down(&mut command, windows);
    editor::start_new_build(&mut command).map_err(anyhow::Error::msg)
}

/// Starts `exe` with `args` as the detached editor.
///
/// macOS launches an app bundle. Any other executable starts in `dir`.
fn start(exe: &Path, args: &[OsString], dir: &Path) -> Result<()> {
    let variables = std::env::vars_os().chain([(DETACHED.into(), "1".into())]);
    if editor::launch(exe, args, variables) {
        return Ok(());
    }
    editor::spawn(&mut detached(exe, args, dir)).context("starting the window")?;
    Ok(())
}

/// Builds the command that runs `exe` with `args` in `dir` as the detached editor.
fn detached(exe: &Path, args: &[OsString], dir: &Path) -> Command {
    let mut command = editor::command(exe, args, dir);
    command.env(DETACHED, "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command
}
