use std::process::Command;

/// Writes the start of the error that names `path` in the platform's own form.
fn error(path: &str) -> String {
    format!("ded: {}", path.replace('/', std::path::MAIN_SEPARATOR_STR))
}

#[test]
fn a_missing_folder_is_an_error_in_the_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_ded")).arg("no/such/folder").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with(&error("no/such/folder")));
}

#[test]
fn waiting_without_a_file_is_an_error_in_the_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_ded")).arg("--wait").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("<PATH>"));
}

#[test]
fn waiting_on_a_missing_file_is_an_error_in_the_terminal() {
    let output =
        Command::new(env!("CARGO_BIN_EXE_ded")).args(["--wait", "no/such/file"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with(&error("no/such/file")));
}

#[test]
fn a_missing_path_among_several_is_an_error_in_the_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_ded"))
        .args([env!("CARGO_MANIFEST_DIR"), "no/such/file"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with(&error("no/such/file")));
}

#[test]
fn waiting_on_several_files_is_an_error_in_the_terminal() {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_ded"))
        .args(["--wait", manifest, manifest])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("exactly one file"));
}
