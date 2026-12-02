use super::files::{Filter, hidden, in_repository, list, tree_order, waits, walk};
use crate::testing::folder;

fn matches(filter: &str, path: &str) -> bool {
    Filter::new(filter).matches(path)
}

#[test]
fn a_walk_lists_hidden_files_and_the_ignored_entries_in_what_it_enters_but_not_their_contents() {
    let files = [
        (".gitignore", "target/\n*.log\n"),
        (".env", ""),
        (".git/HEAD", ""),
        ("a.log", ""),
        ("src/main.rs", ""),
        ("src/b.log", ""),
        ("target/debug/x.o", ""),
    ];
    let root = folder("list", &files);
    let listing = list(&root, usize::MAX, &|| false).unwrap();
    let paths =
        [".env", ".git/", ".gitignore", "a.log", "src/", "src/b.log", "src/main.rs", "target/"];
    assert_eq!(listing.paths.iter().map(|p| &**p).collect::<Vec<_>>(), paths);
    let ignored = [".git/", "a.log", "src/b.log", "target/"];
    assert_eq!(listing.ignored.into_iter().collect::<Vec<_>>(), ignored);
}

#[test]
fn a_walk_finds_the_folders_in_which_git_ignores_everything() {
    let files = [
        (".git/HEAD", ""),
        (".gitignore", "*.log\n"),
        (".cache/.gitignore", "*\n"),
        (".cache/a/b.txt", ""),
        ("logs/a.log", ""),
        ("logs/old/b.log", ""),
        ("logs/old/empty/.keep.log", ""),
        ("kept/.gitignore", "*\n!.gitignore\n"),
        ("kept/a.txt", ""),
        ("src/a.log", ""),
        ("src/main.rs", ""),
    ];
    let root = folder("ignored_within", &files);
    std::fs::create_dir(root.join("empty")).unwrap();
    let listing = list(&root, usize::MAX, &|| false).unwrap();
    let within = [".cache/", "logs/", "logs/old/", "logs/old/empty/"];
    assert_eq!(listing.ignored_within.into_iter().collect::<Vec<_>>(), within);
}

#[test]
fn a_walk_hides_a_ds_store_only_where_git_ignores_it() {
    let files = [
        (".git/HEAD", ""),
        (".gitignore", ".DS_Store\n"),
        (".DS_Store", ""),
        ("kept/.gitignore", "!.DS_Store\n"),
        ("kept/.DS_Store", ""),
    ];
    let root = folder("ds_store", &files);
    let listing = list(&root, usize::MAX, &|| false).unwrap();
    let paths: Vec<&str> = listing.paths.iter().map(|p| &**p).collect();
    assert_eq!(paths, [".git/", ".gitignore", "kept/", "kept/.DS_Store", "kept/.gitignore"]);
    assert_eq!(listing.ignored.into_iter().collect::<Vec<_>>(), [".git/"]);
}

#[test]
fn a_walk_hides_every_ds_store_outside_a_repository() {
    let files = [(".DS_Store", ""), ("kept/.gitignore", "!.DS_Store\n"), ("kept/.DS_Store", "")];
    let root = folder("ds_store_outside", &files);
    let listing = walk(&root, (false, true), usize::MAX, &|| false).unwrap();
    let paths: Vec<&str> = listing.paths.iter().map(|p| &**p).collect();
    assert_eq!(paths, ["kept/", "kept/.gitignore"]);
    assert!(listing.ignored.is_empty());
}

#[test]
fn a_cancelled_walk_stops_before_it_visits_every_path() {
    let names: Vec<String> = (0..400).map(|n| format!("f{n}/a.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "")).collect();
    let root = folder("cancelled_walk", &files);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let stop = || calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 10;
    assert!(walk(&root, (false, true), usize::MAX, &stop).is_err());
    assert!(calls.into_inner() < names.len(), "the walk went on");
    assert_eq!(list(&root, usize::MAX, &|| false).unwrap().paths.len(), 2 * names.len());
}

#[test]
fn a_walk_without_room_lists_only_the_top_of_a_folder() {
    let files =
        [(".gitignore", "target/\n"), ("a.txt", ""), ("src/b/c.rs", ""), ("target/x.o", "")];
    let root = folder("glance", &files);
    let listing = list(&root, 0, &|| false).unwrap();
    let paths: Vec<&str> = listing.paths.iter().map(|p| &**p).collect();
    assert_eq!(paths, [".gitignore", "a.txt", "src/", "target/"]);
    assert_eq!(listing.ignored.iter().collect::<Vec<_>>(), ["target/"]);
    assert_eq!(listing.pending.iter().collect::<Vec<_>>(), ["src/"]);
    assert!(!listing.entered("src") && list(&root, usize::MAX, &|| false).unwrap().entered("src"));
}

#[test]
fn a_walk_applies_the_ignore_files_of_the_folders_around_and_in_the_root() {
    let files = [
        (".git/info/exclude", "excluded.txt\n"),
        (".gitignore", "*.log\n/top.txt\n"),
        (".ignore", "!kept.log\n"),
        ("root/top.txt", ""),
        ("root/a.log", ""),
        ("root/kept.log", ""),
        ("root/excluded.txt", ""),
        ("root/in/.gitignore", "!b.log\n/only\n"),
        ("root/in/b.log", ""),
        ("root/in/only/c.txt", ""),
        ("root/in/deep/only/d.txt", ""),
    ];
    let root = folder("ignore_files", &files).join("root");
    let listing = list(&root, usize::MAX, &|| false).unwrap();
    let ignored = ["a.log", "excluded.txt", "in/only/"];
    assert_eq!(listing.ignored.iter().collect::<Vec<_>>(), ignored);
    assert!(listing.entered("in/deep/only") && !listing.entered("in/only"));
}

#[test]
fn a_repository_inside_another_keeps_to_its_own_git_rules_and_every_ignore_file() {
    let files = [
        (".git/info/exclude", "*.ex\n"),
        (".gitignore", "*.log\n"),
        (".ignore", "*.tmp\n"),
        ("a.log", ""),
        ("in/.git/info/exclude", "*.sub\n"),
        ("in/a.ex", ""),
        ("in/a.log", ""),
        ("in/deep/a.log", ""),
        ("in/deep/a.sub", ""),
        ("in/deep/a.tmp", ""),
        ("linked/.git", "gitdir: gone\n"),
        ("linked/a.log", ""),
    ];
    let root = folder("nested_repository", &files);
    let ignored = |root: &std::path::Path| {
        let listing = list(root, usize::MAX, &|| false).unwrap();
        listing.ignored.into_iter().collect::<Vec<_>>()
    };
    let inner = ["in/.git/", "in/deep/a.sub", "in/deep/a.tmp"];
    assert_eq!(ignored(&root), [&[".git/", "a.log"], &inner[..], &["linked/.git"]].concat());
    assert_eq!(ignored(&root.join("in")), inner.map(|path| &path["in/".len()..]));
}

#[test]
fn a_walk_applies_the_exclude_file_that_a_linked_worktree_shares() {
    let files = [
        ("main/.git/info/exclude", "excluded.txt\n"),
        ("main/.git/worktrees/linked/commondir", "../..\n"),
        ("linked/.git", "gitdir: ../main/.git/worktrees/linked\n"),
        ("linked/excluded.txt", ""),
        ("linked/kept.txt", ""),
    ];
    let root = folder("linked_exclude", &files);
    let listing = list(&root.join("linked"), usize::MAX, &|| false).unwrap();
    assert_eq!(listing.ignored.iter().collect::<Vec<_>>(), [".git", "excluded.txt"]);
    let exclude = super::FilePath::from(&root.join("main/.git/info/exclude"));
    assert!(listing.excludes.contains_key(&exclude), "{:?}", listing.excludes);
}

#[test]
fn a_walk_leaves_the_folders_of_a_disk_and_the_program_data_of_home_until_they_are_opened() {
    use std::path::Path;
    let home = std::env::temp_dir().join("me");
    let waits = |root: &Path, name: &str| waits(root, Some(&home), name.as_ref());
    let disk = home.ancestors().last().unwrap();
    assert!(waits(disk, "usr") && waits(&home, ".cache") && !waits(&home, "Developer"));
    assert_eq!(waits(&home, "Library"), cfg!(target_os = "macos"));
    assert_eq!(waits(&home, "AppData"), cfg!(windows));
    assert!(!waits(&home.join("code"), ".github") && !waits(home.parent().unwrap(), "log"));
}

#[test]
fn a_walk_that_runs_out_of_room_enters_the_visible_folders_before_the_hidden_ones() {
    let names: Vec<String> = (0..40).map(|n| format!(".cache/d{n}/a.txt")).collect();
    let mut files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "")).collect();
    files.extend([("src/in/a.rs", ""), ("src/in/deep/b.rs", "")]);
    let root = folder("budget", &files);
    let listing = list(&root, 10, &|| false).unwrap();
    assert!(listing.entered("src/in/deep"));
    assert_eq!(listing.pending.iter().collect::<Vec<_>>(), [".cache/"]);
    let all = list(&root, usize::MAX, &|| false).unwrap();
    assert!(all.pending.is_empty() && all.paths.len() == 86, "{:?}", all.paths);
}

#[cfg(unix)]
#[test]
fn a_walk_says_why_a_folder_is_unread_and_finds_it_changed_once_it_can_be_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = folder("unread", &[("a.txt", "")]);
    // It is empty, so only its permission sets it apart from one that can be read.
    let shut = root.join("shut");
    std::fs::create_dir(&shut).unwrap();
    let allow = |mode| {
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o000);
    let listing = list(&root, usize::MAX, &|| false).unwrap();
    let mut absolute = super::files::Listing::default();
    let since = std::time::SystemTime::now();
    absolute.add(list(&root, usize::MAX, &|| false).unwrap(), &super::FilePath::from(&root));
    let path = super::FilePath::from(&shut);
    let unchanged = |denied| super::files::unchanged(&path, (&absolute.paths, denied), since);
    let while_shut = (unchanged(true), unchanged(false));
    allow(0o755);
    let while_open = (unchanged(true), unchanged(false));
    let unread: Vec<_> = listing.unread.iter().map(|(p, why)| (&**p, why)).collect();
    assert_eq!(unread, [("shut", &super::files::Unread::Denied)]);
    assert_eq!(absolute.unread.keys().collect::<Vec<_>>(), [path.as_str()]);
    assert_eq!((while_shut, while_open), ((true, false), (false, true)));
}

#[test]
fn a_folder_whose_parent_has_a_git_file_is_in_a_repository() {
    let root = folder("worktree", &[(".git", "gitdir: elsewhere\n"), ("src/a.rs", "")]);
    assert!(in_repository(&root.join("src")));
}

#[test]
fn a_star_in_a_search_word_stands_for_any_run_of_characters() {
    assert!(matches("*.rs", "src/app.rs") && matches("*.RS", "src/app.rs"));
    assert!(matches("src*app", "src/app.rs") && matches("s*a*p", "src/app.rs"));
    assert!(!matches("app*src", "src/app.rs") && !matches("*.rs", "README.md"));
    assert!(matches("*", "a.txt") && matches("** app", "src/app.rs"));
    assert!(
        matches("APP.rs", "SRC/App.RS")
            && matches("äb*ç", "x/ÄBcÇ.txt")
            && !matches("äb", "ab.txt")
    );
}

#[test]
fn a_filters_positions_are_the_chars_where_matches_finds_each_piece() {
    let positions = |filter: &str, path: &str| Filter::new(filter).positions(path);
    assert_eq!(positions("edit", "crates/editor/a.rs"), (7..11).collect::<Vec<_>>());
    assert_eq!(positions("src rs", "src/app.rs"), [0, 1, 2, 8, 9]);
    assert_eq!(positions("s*app", "SRC/App.rs"), [0, 4, 5, 6]);
    assert_eq!(positions("äb", "x/ÄBc.txt"), [2, 3]);
    assert_eq!(positions("", "a.txt"), Vec::<usize>::new());
}

#[test]
fn a_filter_places_a_word_in_the_name_over_the_folders_and_then_at_the_start_of_a_part() {
    let positions = |filter: &str, path: &str| Filter::new(filter).positions(path);
    assert_eq!(positions("app", "src/app/app.rs"), [8, 9, 10]);
    assert_eq!(positions("test", "tests/nextest.toml"), [9, 10, 11, 12]);
    assert_eq!(positions("set", "a/reset_settings.rs"), [8, 9, 10]);
}

#[test]
fn a_filter_fits_a_match_in_the_name_and_at_the_start_of_a_part_better() {
    let fit = |filter: &str, path: &str| Filter::new(filter).fit(path);
    assert!(fit("app", "src/app.rs") < fit("app", "app/main.rs"));
    assert!(fit("set", "a/settings.rs") < fit("set", "a/reset.rs"));
}

#[test]
fn the_tree_order_puts_a_folders_folders_before_its_files_each_ignoring_case() {
    let mut paths = vec!["b.txt", "B/x.rs", "a.txt", "A/z.txt", ".cargo/c", "A/b/c.rs", "Z.md"];
    paths.sort_by(|a, b| tree_order(a, b));
    assert_eq!(paths, [".cargo/c", "A/b/c.rs", "A/z.txt", "B/x.rs", "a.txt", "b.txt", "Z.md"]);
    assert!(hidden(".cargo/c") && hidden("a/.env"));
    assert!(!hidden("a.b/c") && !hidden("src/main.rs"));
}
