use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::*;
use crate::testing::folder;

const ZSH_PATHS: &[&str] =
    &["/bin/zsh", "/usr/bin/zsh", "/opt/homebrew/bin/zsh", "/usr/local/bin/zsh"];
const BASH_PATHS: &[&str] =
    &["/opt/homebrew/bin/bash", "/usr/local/bin/bash", "/usr/bin/bash", "/bin/bash"];
const FISH_PATHS: &[&str] = &["/opt/homebrew/bin/fish", "/usr/local/bin/fish", "/usr/bin/fish"];

/// The marks of a prompt, then `echo`, `false`, an empty line and `true`.
const MARKS: &[&str] =
    &["A", "B", "C", "D;0", "A", "B", "C", "D;1", "A", "B", "A", "B", "C", "D;0", "A", "B"];

fn installed(paths: &[&str]) -> Option<PathBuf> {
    paths.iter().map(PathBuf::from).find(|path| path.is_file())
}

fn modern_bash() -> Option<PathBuf> {
    BASH_PATHS.iter().map(PathBuf::from).filter(|path| path.is_file()).find(|path| {
        let output = Command::new(path)
            .env_clear()
            .args(["-c", "echo $(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] ))"])
            .output();
        output.is_ok_and(|output| {
            String::from_utf8_lossy(&output.stdout).trim().parse::<u32>().is_ok_and(|v| v >= 404)
        })
    })
}

/// Runs `program` as an interactive login shell in the folder `ded é` below `root`.
///
/// Gives back the output of stdout and stderr together, and the folder.
fn run(shell: Shell, program: &Path, root: &Path, input: &str) -> (String, PathBuf) {
    run_with(&["-l", "-i"], shell, program, root, input)
}

/// Runs `program` with `args` in the folder `ded é` below `root`.
fn run_with(
    args: &[&str],
    shell: Shell,
    program: &Path,
    root: &Path,
    input: &str,
) -> (String, PathBuf) {
    let home = root.join("home");
    let folder = root.join("ded é");
    fs::create_dir_all(&folder).unwrap();
    let input_path = root.join("input");
    fs::write(&input_path, input).unwrap();
    let output_path = root.join("output");
    let output = File::create(&output_path).unwrap();

    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "xterm-256color")
        .env("LANG", "en_US.UTF-8")
        .env_remove("ZDOTDIR")
        .env_remove("ENV")
        .env_remove("XDG_DATA_DIRS")
        .current_dir(&folder)
        .stdin(File::open(&input_path).unwrap())
        .stdout(Stdio::from(output.try_clone().unwrap()))
        .stderr(Stdio::from(output));
    prepare(shell, &mut command, &root.join("integration")).unwrap();
    command.status().unwrap();
    (fs::read_to_string(&output_path).unwrap(), folder)
}

/// Lists the marks of OSC 133 in `output`, such as `A` or `D;1`.
fn marks(output: &str) -> Vec<&str> {
    output.split("\x1b]133;").skip(1).map(|rest| rest.split('\x07').next().unwrap()).collect()
}

fn url_path(path: &Path) -> String {
    let mut encoded = String::new();
    for byte in crate::workspace::paths::native(path).as_str().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'~' | b'-' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn assert_marked(output: &str, folder: &Path) {
    assert_eq!(marks(output), MARKS, "{output:?}");
    let folder_mark = format!("{}\x07", url_path(folder));
    let folder_marks = output.split("\x1b]7;file://").skip(1);
    assert!(
        folder_marks.into_iter().any(|rest| rest
            .split_once('/')
            .is_some_and(|(_, path)| { format!("/{path}").starts_with(&folder_mark) })),
        "{output:?}"
    );
}

#[test]
fn shell_from_program_names_the_shell() {
    assert_eq!(Shell::from_program(Path::new("/bin/zsh")), Some(Shell::Zsh));
    assert_eq!(Shell::from_program(Path::new("-bash")), Some(Shell::Bash));
    assert_eq!(Shell::from_program(Path::new("/opt/homebrew/bin/fish")), Some(Shell::Fish));
    assert_eq!(Shell::from_program(Path::new("/bin/sh")), None);
}

#[test]
fn zsh_marks_prompts_after_the_persons_files() {
    let Some(zsh) = installed(ZSH_PATHS) else { return };
    let zshrc =
        "ded_test_rc=zshrc\nded_test_theme() { PS1='%# ' }\nprecmd_functions+=(ded_test_theme)\n";
    let files = [("home/.zshenv", "ded_test_env=zshenv\n"), ("home/.zshrc", zshrc)];
    let root = folder("zsh-marks", &files);
    let input = "echo \"marker=$ded_test_env,$ded_test_rc,${ZDOTDIR-unset}\"\nfalse\n\ntrue\n";
    let (output, folder) = run(Shell::Zsh, &zsh, &root, input);
    assert!(output.contains("marker=zshenv,zshrc,unset"), "{output:?}");
    assert_marked(&output, &folder);
}

#[test]
fn zsh_restores_the_persons_zdotdir() {
    let Some(zsh) = installed(ZSH_PATHS) else { return };
    let files = [("own/.zshrc", "ded_test_rc=own\n"), ("own/.zlogin", "ded_test_login=$ZDOTDIR\n")];
    let root = folder("zsh-zdotdir", &files);
    let zdotdir = root.join("own");
    let home = root.join("home");
    let input = "echo \"marker=$ded_test_rc,$ded_test_login,$ZDOTDIR\"\n";
    let mut command = Command::new(&zsh);
    command
        .args(["-l", "-i"])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("ZDOTDIR", &zdotdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    prepare(Shell::Zsh, &mut command, &root.join("integration")).unwrap();
    let mut child = command.spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("marker=own,{0},{0}", crate::workspace::paths::native(&zdotdir))),
        "{stdout:?}"
    );
}

#[test]
fn zsh_leaves_marks_to_an_integration_already_loaded() {
    let Some(zsh) = installed(ZSH_PATHS) else { return };
    let zshrc = "ITERM_SHELL_INTEGRATION_INSTALLED=Yes\n";
    let root = folder("zsh-elsewhere", &[("home/.zshrc", zshrc)]);
    let (output, _) = run(Shell::Zsh, &zsh, &root, "false\ntrue\n");
    assert!(!output.contains("\x1b]133;"), "{output:?}");
    assert!(!output.contains("\x1b]7;"), "{output:?}");
}

#[test]
fn bash_marks_prompts_after_the_persons_files() {
    let Some(bash) = modern_bash() else { return };
    let files = [
        ("home/.bash_profile", "ded_test_profile=profile\n. ~/.bashrc\n"),
        ("home/.bashrc", "ded_test_rc=bashrc\nPS1='$ '\n"),
    ];
    let root = folder("bash-marks", &files);
    let input = "echo \"marker=$ded_test_profile,$ded_test_rc,${ENV-unset},$(shopt -oq posix && echo posix)\"\nfalse\n\ntrue\n";
    let (output, folder) = run(Shell::Bash, &bash, &root, input);
    assert!(output.contains("marker=profile,bashrc,unset,\n"), "{output:?}");
    assert_marked(&output, &folder);
}

#[test]
fn bash_reads_only_bashrc_where_it_is_not_a_login_shell() {
    let Some(bash) = modern_bash() else { return };
    let files = [
        ("home/.bash_profile", "ded_test_profile=profile\n"),
        ("home/.bashrc", "ded_test_rc=bashrc\nPS1='$ '\n"),
    ];
    let root = folder("bash-not-login", &files);
    let input = "echo \"marker=$ded_test_profile,$ded_test_rc,${ENV-unset}\"\nfalse\n\ntrue\n";
    let (output, folder) = run_with(&["-i"], Shell::Bash, &bash, &root, input);
    assert!(output.contains("marker=,bashrc,unset\n"), "{output:?}");
    assert_marked(&output, &folder);
}

#[test]
fn zsh_marks_prompts_where_it_is_not_a_login_shell() {
    let Some(zsh) = installed(ZSH_PATHS) else { return };
    let files =
        [("home/.zprofile", "ded_test_profile=1\n"), ("home/.zshrc", "ded_test_rc=zshrc\n")];
    let root = folder("zsh-not-login", &files);
    let input = "echo \"marker=$ded_test_profile,$ded_test_rc,${ZDOTDIR-unset}\"\nfalse\n\ntrue\n";
    let (output, folder) = run_with(&["-i"], Shell::Zsh, &zsh, &root, input);
    assert!(output.contains("marker=,zshrc,unset"), "{output:?}");
    assert_marked(&output, &folder);
}

#[test]
fn bash_leaves_marks_to_an_integration_already_loaded() {
    let Some(bash) = modern_bash() else { return };
    let root = folder("bash-elsewhere", &[("home/.bash_profile", "__vsc_precmd() { :; }\n")]);
    let (output, _) = run(Shell::Bash, &bash, &root, "false\ntrue\n");
    assert!(!output.contains("\x1b]133;"), "{output:?}");
}

#[test]
fn fish_marks_prompts_after_the_persons_files() {
    let Some(fish) = installed(FISH_PATHS) else { return };
    let config = "set -g ded_test_rc config\n";
    let root = folder("fish-marks", &[("home/.config/fish/config.fish", config)]);
    let input = "echo \"marker=$ded_test_rc\"\nfalse\n\ntrue\n";
    let (output, folder) = run(Shell::Fish, &fish, &root, input);
    assert!(output.contains("marker=config"), "{output:?}");
    assert_marked(&output, &folder);
}
