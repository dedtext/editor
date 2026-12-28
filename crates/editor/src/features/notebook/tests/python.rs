use std::os::unix::fs::PermissionsExt;

use super::*;

/// Imports the modules that the kernel does, so that only the kernel lacks a name deleted later.
const IMPORTED: &str = "import ast, base64, codecs, io, json, linecache, pickle, pprint, queue, re, reprlib, \
                        signal, subprocess, symtable, sys, threading, tokenize, traceback, types";

/// Writes a shell script that runs `first` in Python and then the code that the editor passes.
fn python_after(first: &str) -> String {
    // The arguments are `-u -c CODE FILE`, and `CODE` finds `FILE` where `-c` alone would have put it.
    format!("#!/bin/sh\nexec python3 -u -c '{first}\nexec(sys.argv.pop(1))' \"$3\" \"$4\"\n")
}

/// Writes `script` as the Python of the virtual environment of `root`.
fn install(root: &Path, script: &str) {
    let python = root.join(".venv/bin/python3");
    std::fs::create_dir_all(python.parent().unwrap()).unwrap();
    std::fs::write(&python, script).unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs every cell of `doc` from `root` on the Python of its virtual environment.
fn rerun(notebook: &mut NotebookSessions, root: &Path, doc: &Doc) {
    started(notebook, root, doc, (None, Mode::All));
    notebook.sessions.get_mut(&doc.id()).unwrap().kind = doc.kind();
    finished(notebook, doc);
}

/// Runs every cell of `text` on the Python `script`.
fn ran_on(name: &str, script: &str, text: &str) -> (std::path::PathBuf, NotebookSessions, Doc) {
    let (root, mut notebook, doc) = fresh(name, text);
    install(&root, script);
    rerun(&mut notebook, &root, &doc);
    (root, notebook, doc)
}

/// Reads the line and the message of the failure of cell `k`.
fn failure(notebook: &NotebookSessions, doc: &Doc, k: usize) -> (Option<usize>, String) {
    notebook.overlay(doc, doc.cells()).unwrap().failures[k].clone().unwrap()
}

/// Reads what the status line says of Python.
fn status_words(notebook: &NotebookSessions, doc: &Doc) -> String {
    notebook.python_status(doc).unwrap().words.0
}

#[test]
fn a_python_without_union_types_runs_cells() {
    let script = python_after(&format!("{IMPORTED}\nvars(types).pop(\"UnionType\", None)"));
    let (_, notebook, doc) = ran_on("python-3.9", &script, "# %%\nprint(1)\n");
    assert_eq!(printed(&notebook, &doc), [(0, "1".to_string())]);
}

#[test]
fn a_python_that_is_too_old_is_named_with_its_version_and_the_oldest_that_runs() {
    let script = python_after("import sys; sys.version_info = (3, 7, 17)");
    let (root, notebook, doc) = ran_on("python-3.7", &script, "# %%\nprint(1)\n");
    let python = root.join(".venv/bin/python3");
    let why = format!(
        "Notebooks need Python 3.8 or later, but `{}` is Python 3.7.17",
        crate::workspace::paths::native(&python)
    );
    assert_eq!(failure(&notebook, &doc, 0), (None, why));
    assert_eq!(printed(&notebook, &doc), []);
    assert_eq!(status_words(&notebook, &doc), "Python did not start");
}

#[test]
fn a_missing_python_is_said_to_be_missing_with_the_oldest_that_runs() {
    let stub = |line: &str| format!("#!/bin/sh\necho '{line}' >&2\nexit 1\n");
    let scripts = [
        "#!/no/such/python\n".to_string(),
        stub("xcode-select: note: No developer tools were found, requesting install."),
        stub("Python was not found; run without arguments to install from the Microsoft Store"),
    ];
    for script in scripts {
        let (_, notebook, doc) = ran_on("python-missing", &script, "# %%\nprint(1)\n");
        let why =
            "Python was not found on the editor's `PATH`. Notebooks need Python 3.8 or later.";
        assert_eq!(failure(&notebook, &doc, 0), (None, why.to_string()), "{script}");
        assert_eq!(status_words(&notebook, &doc), "Python did not start");
    }
}

#[test]
fn a_kernel_that_fails_as_it_starts_shows_its_traceback() {
    let script = python_after(&format!("{IMPORTED}\ndel sys.addaudithook"));
    let (_, notebook, doc) = ran_on("python-crash", &script, "# %%\nprint(1)\n");
    let (line, why) = failure(&notebook, &doc, 0);
    assert_eq!(line, None);
    assert!(why.starts_with("`python3` exited with 1: AttributeError: "), "{why}");
    let printed = printed(&notebook, &doc);
    assert!(printed[0].1.starts_with("Traceback (most recent call last):"), "{printed:?}");
    assert!(!printed[0].1.contains("AttributeError"), "{printed:?}");
}

#[test]
fn a_cell_whose_python_exits_is_failed_without_a_line() {
    let (_, notebook, doc) = ran_all("python-exit", "# %%\nimport os\nos._exit(3)\n");
    assert_eq!(state(&notebook, &doc, 0), RunState::Failed);
    assert_eq!(failure(&notebook, &doc, 0), (None, "`python3` exited with 3".to_string()));
    assert_eq!(notebook.diagnostics(&doc), []);
    let mark = notebook.overlay(&doc, doc.cells()).unwrap().marks[0].clone().unwrap();
    assert!(!mark.status().contains("stopped"), "{}", mark.status());
    assert_eq!(status_words(&notebook, &doc), "Python exited");
}

#[test]
fn a_python_that_exits_once_stopped_leaves_its_cell_stopped() {
    let text = "# %%\nimport os, signal, time\nsignal.signal(signal.SIGINT, lambda *_: os._exit(3))\nprint('started')\ntime.sleep(100)\n";
    let (root, mut notebook, doc) = fresh("python-stopped", text);
    started(&mut notebook, &root, &doc, (None, Mode::All));
    pumped(&mut notebook, &doc, |n, d| !printed(n, d).is_empty());
    notebook.stop(doc.id());
    finished(&mut notebook, &doc);
    assert_eq!(state(&notebook, &doc, 0), RunState::Stopped);
    assert!(notebook.overlay(&doc, doc.cells()).unwrap().failures[0].is_none());
}

#[test]
fn a_run_after_python_is_fixed_traces_what_each_cell_reads() {
    let text = "# %%\nx = 1\n# %%\nprint(x)\n";
    let (root, mut notebook, doc) = ran_on("python-fixed", "#!/bin/sh\nexit 1\n", text);
    install(&root, &python_after("import sys"));
    rerun(&mut notebook, &root, &doc);
    ran(&mut notebook, &root, &doc, (0, Mode::Only));
    assert_eq!(statuses(&notebook, &doc)[1], "[3] stale");
}
