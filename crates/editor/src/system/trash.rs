//! Moves files to the Trash.

use std::process::{Child, Stdio};

use crate::system::work;
use crate::workspace::paths;

/// Moves the paths after the script to the Trash, and prints where each went.
pub(crate) const FINDER: [&str; 3] = ["osascript", "-e", SCRIPT];
/// The script that trashes every path through Finder in one request.
///
/// Finder fails with -1743 when the editor lacks Automation access, and then the script uses `NSFileManager`.
/// Put Back does not work for those files.
///
/// Finder gets aliases because it cannot find a folder from a plain path. The script prints one Trash path per line
/// in the order given. Either way, an item is renamed if the Trash already has its name.
const SCRIPT: &str = "use framework \"Foundation\"
use scripting additions

on run paths
    if paths is {} then return \"\"
    try
        return by_finder(paths)
    on error why number code
        if code is not -1743 then error why number code
        return by_file_manager(paths)
    end try
end run

on by_finder(paths)
    set items_ to {}
    repeat with p in paths
        set end of items_ to POSIX file (p as text) as alias
    end repeat
    tell application \"Finder\" to set trashed to delete items_
    if class of trashed is not list then set trashed to {trashed}
    set out to \"\"
    repeat with t in trashed
        set out to out & POSIX path of (t as alias) & linefeed
    end repeat
    return out
end by_finder

on by_file_manager(paths)
    set manager to current application's NSFileManager's defaultManager()
    set out to \"\"
    repeat with p in paths
        set url_ to current application's NSURL's fileURLWithPath:(p as text)
        set {done, trashed, failure} to manager's trashItemAtURL:url_ resultingItemURL:(reference) |error|:(reference)
        if not done then error (failure's localizedDescription() as text)
        set out to out & (trashed's |path|() as text) & linefeed
    end repeat
    return out
end by_file_manager";

/// The command that moves the paths after it into `folder` instead of the Trash.
///
/// It renames a path whose name the folder already has, as the Trash does.
#[cfg(any(test, feature = "play"))]
pub(crate) fn into_folder(folder: &std::path::Path) -> Vec<String> {
    let script = "d=$1; shift; mkdir -p \"$d\" && for p; do t=\"$d/${p##*/}\"; \
        while [ -e \"$t\" ]; do t=\"$t 2\"; done; mv -- \"$p\" \"$t\" && echo \"$t\" || exit 1; done";
    ["sh", "-c", script, "trash", &crate::workspace::paths::native(folder)]
        .map(String::from)
        .to_vec()
}

/// Moves `path` to the Trash by the command `trash`, and gives where it went there.
pub(crate) fn run(trash: &[String], path: &str) -> Result<String, String> {
    let failed = |why: String| format!("`{}` did not go to the Trash: {why}", paths::name(path));
    let (program, args) = trash.split_first().ok_or_else(|| failed("no command".into()))?;
    let mut command = std::process::Command::new(program);
    command.args(args).arg(path).current_dir(paths::parent(path)).stdin(Stdio::null());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = work::spawn(&mut command).and_then(Child::wait_with_output);
    let output = output.map_err(|e| failed(e.to_string()))?;
    let printed = String::from_utf8_lossy(&output.stdout);
    match printed.lines().find(|line| !line.is_empty()) {
        Some(at) if output.status.success() => Ok(at.trim_end_matches('/').to_string()),
        _ => Err(failed(String::from_utf8_lossy(&output.stderr).trim().to_string())),
    }
}
