//! The scripts that make a terminal's shell mark its prompts and commands with OSC 133 and its folder with OSC 7.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, io};

/// The shells that the scripts know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shell {
    Zsh,
    Bash,
    Fish,
}

impl Shell {
    /// The shell that `program` runs, by its file name, such as `/bin/zsh` or `-bash`.
    pub(crate) fn from_program(program: &Path) -> Option<Shell> {
        let name = program.file_stem()?.to_str()?.trim_start_matches('-');
        match name {
            "zsh" => Some(Shell::Zsh),
            "bash" => Some(Shell::Bash),
            "fish" => Some(Shell::Fish),
            _ => None,
        }
    }
}

const ZSHENV: &str = include_str!("zshenv.zsh");
const ZPROFILE: &str = include_str!("zprofile.zsh");
const ZSHRC: &str = include_str!("zshrc.zsh");
const ZLOGIN: &str = include_str!("zlogin.zsh");
const ZSH: &str = include_str!("ded.zsh");
const BASH: &str = include_str!("ded.bash");
const FISH: &str = include_str!("ded.fish");

/// The shell variables that another terminal's integration sets as it loads.
///
/// The child never inherits them, so each one that the shell sees comes from the person's own startup files.
const OTHER_INTEGRATIONS: &[&str] =
    &["ITERM_SHELL_INTEGRATION_INSTALLED", "VSCODE_SHELL_INTEGRATION"];

/// The folders where fish looks for data when `XDG_DATA_DIRS` is not set.
const FISH_DATA_DEFAULT: &str = "/usr/local/share:/usr/share";

/// Adds the arguments and variables that make `command` load the script that marks each prompt.
///
/// Writes the scripts below `folder` (the caller passes a folder under `system::storage::cache()`).
///
/// A variable that the shell needs to restore comes from the environment of `command`, else from the editor's.
pub(crate) fn prepare(shell: Shell, command: &mut Command, folder: &Path) -> io::Result<()> {
    for name in OTHER_INTEGRATIONS {
        command.env_remove(name);
    }
    match shell {
        Shell::Zsh => {
            let zsh = folder.join("zsh");
            write(&zsh, ".zshenv", ZSHENV)?;
            write(&zsh, ".zprofile", ZPROFILE)?;
            write(&zsh, ".zshrc", ZSHRC)?;
            write(&zsh, ".zlogin", ZLOGIN)?;
            write(&zsh, "ded.zsh", ZSH)?;
            keep(command, "ZDOTDIR", "DED_ZDOTDIR");
            command.env("ZDOTDIR", &zsh);
        }
        Shell::Bash => {
            let bash = folder.join("bash");
            write(&bash, "ded.bash", BASH)?;
            keep(command, "ENV", "DED_BASH_ENV");
            command.env("ENV", bash.join("ded.bash"));
            command.args(["-o", "posix"]);
        }
        Shell::Fish => {
            write(&folder.join("fish/vendor_conf.d"), "ded.fish", FISH)?;
            let mut folders = folder.as_os_str().to_owned();
            folders.push(":");
            folders.push(inherited(command, "XDG_DATA_DIRS").unwrap_or(FISH_DATA_DEFAULT.into()));
            command.env("XDG_DATA_DIRS", folders);
            command.env("DED_FISH_DATA", folder);
        }
    }
    Ok(())
}

/// Passes the value of `name` that the child would get as `saved`, so the script can put it back.
fn keep(command: &mut Command, name: &str, saved: &str) {
    match inherited(command, name) {
        Some(value) => command.env(saved, value),
        None => command.env_remove(saved),
    };
}

fn inherited(command: &Command, name: &str) -> Option<OsString> {
    match command.get_envs().find(|(key, _)| *key == name) {
        Some((_, value)) => value.map(ToOwned::to_owned),
        None => std::env::var_os(name),
    }
}

/// Writes `text` to `folder/name` unless the file contains it already.
///
/// A rename puts the file in place, so a shell that starts meanwhile never reads half of it.
fn write(folder: &Path, name: &str, text: &str) -> io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let path = folder.join(name);
    if fs::read(&path).is_ok_and(|contents| contents == text.as_bytes()) {
        return Ok(());
    }
    fs::create_dir_all(folder)?;
    let write_index = WRITES.fetch_add(1, Ordering::Relaxed);
    let partial = folder.join(format!(".{name}.{}.{write_index}", std::process::id()));
    fs::write(&partial, text)?;
    fs::rename(&partial, &path)
}

#[cfg(test)]
mod tests;
