//! Reads what git prints and keeps in its folder into the facts that the editor shows.

use crate::workspace::FilePath;
use std::collections::HashMap;
use std::io::BufRead;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// The state of a repository's work tree that `git status --porcelain=v2 --branch -z` prints.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Status {
    /// The branch, or the first 8 characters of the commit where the head is detached.
    pub(crate) head: String,
    /// The full hash of the commit that the head is at.
    pub(crate) commit: String,
    /// The short name of the branch's upstream, such as `origin/main`.
    pub(crate) upstream: Option<String>,
    /// The commits of the upstream that the branch does not have, and those of the branch that the upstream does not.
    pub(crate) behind: usize,
    pub(crate) ahead: usize,
    /// The paths from the top of the work tree of the files that a merge left in conflict.
    pub(crate) conflicted: Vec<String>,
    /// The tracked files that differ from the last commit or the index, those in conflict among them.
    pub(crate) entries: Vec<Entry>,
}

/// A tracked file that differs from the last commit or the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The path from the top of the work tree.
    pub(crate) path: String,
    /// The path in the last commit of a file that was renamed or copied in the index.
    pub(crate) from: Option<String>,
    /// Whether the index differs from the last commit, and whether the file differs from the index.
    pub(crate) staged: bool,
    pub(crate) unstaged: bool,
    /// The object of the file in the last commit and in the index, or none where the file is not there.
    pub(crate) head: Option<String>,
    pub(crate) index: Option<String>,
    pub(crate) submodule: bool,
    pub(crate) conflicted: bool,
}

impl Entry {
    /// Reads the entry of a file that changed. The old path of a rename is in the next field.
    fn parse(field: &str) -> Option<Entry> {
        let conflicted = field.starts_with("u ");
        // An unmerged entry has ten fields before its path, a renamed one nine and any other eight. A path may hold
        // spaces.
        let count = match field.get(..2)? {
            "1 " => 8,
            "2 " => 9,
            "u " => 10,
            _ => return None,
        };
        let fields: Vec<&str> = field.splitn(count + 1, ' ').collect();
        let path = (*fields.get(count)?).to_string();
        let (states, submodule) = (fields[1].as_bytes(), fields[2] != "N...");
        let object = |at: usize| {
            Some(fields[at]).filter(|hash| hash.bytes().any(|b| b != b'0')).map(str::to_string)
        };
        // A file in conflict has no one text in the index, so it is compared with the branch's own side.
        let [head, index] = if conflicted { [8, 8] } else { [6, 7] }.map(object);
        let staged = !conflicted && states[0] != b'.';
        let unstaged = conflicted || states.get(1).is_some_and(|state| *state != b'.');
        Some(Entry { path, from: None, staged, unstaged, head, index, submodule, conflicted })
    }
}

/// Reads the percentage of a line of git's progress in writing files.
pub(crate) fn progress(line: &str) -> Option<Option<u8>> {
    let (percentage, rest) = line.strip_prefix("Updating files:")?.trim_start().split_once('%')?;
    let percentage = percentage.parse().ok()?;
    Some((!rest.ends_with("done.")).then_some(percentage))
}

/// Reads the porcelain of `git status --porcelain=v2 --branch -z`.
pub(crate) fn status(printed: &str) -> Status {
    let mut status = Status::default();
    let mut fields = printed.split('\0');
    while let Some(field) = fields.next() {
        if let Some(head) = field.strip_prefix("# branch.head ") {
            status.head = head.to_string();
        } else if let Some(commit) = field.strip_prefix("# branch.oid ") {
            status.commit = commit.to_string();
        } else if let Some(upstream) = field.strip_prefix("# branch.upstream ") {
            status.upstream = Some(upstream.to_string());
        } else if let Some(counts) = field.strip_prefix("# branch.ab ") {
            let count = |c: &str| c.get(1..).and_then(|n| n.parse().ok()).unwrap_or(0);
            let mut counts = counts.split(' ').map(count);
            (status.ahead, status.behind) =
                (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
        } else if let Some(mut entry) = Entry::parse(field) {
            if field.starts_with("2 ") {
                // A rename names the path that it came from in the next field.
                entry.from = fields.next().map(str::to_string);
            }
            if entry.conflicted {
                status.conflicted.push(entry.path.clone());
            }
            status.entries.push(entry);
        }
    }
    if status.head == "(detached)" {
        status.head = status.commit.chars().take(8).collect();
    }
    status
}

/// What git is in the middle of in the git folder `git_dir`.
pub(crate) fn operation(git_dir: &Path) -> Option<String> {
    let read = |name: &str| std::fs::read_to_string(git_dir.join(name)).ok();
    let number = |name: &str| read(name)?.trim().parse::<usize>().ok();
    for (folder, done, total) in
        [("rebase-merge", "msgnum", "end"), ("rebase-apply", "next", "last")]
    {
        if git_dir.join(folder).is_dir() {
            let steps =
                number(&format!("{folder}/{done}")).zip(number(&format!("{folder}/{total}")));
            return Some(match steps {
                Some((done, total)) => format!("Rebasing {done}/{total}"),
                None => "Rebasing".to_string(),
            });
        }
    }
    let heads = [
        ("MERGE_HEAD", "Merging"),
        ("CHERRY_PICK_HEAD", "Cherry-picking"),
        ("REVERT_HEAD", "Reverting"),
    ];
    heads
        .into_iter()
        .find(|(head, _)| git_dir.join(head).is_file())
        .map(|(_, words)| words.to_string())
}

/// A branch that the picker lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BranchRow {
    /// The branch's name, such as `main` or `origin/main`.
    pub(crate) name: String,
    pub(crate) remote: bool,
    /// Whether the work tree has it checked out.
    pub(crate) current: bool,
    pub(crate) behind: usize,
    pub(crate) ahead: usize,
    /// The folder of another worktree that has the branch checked out, relative to the work tree when that folder is inside the work tree.
    pub(crate) worktree: Option<String>,
}

/// The format that `git for-each-ref` is given.
pub(crate) const BRANCHES: &str =
    "--format=%(refname)%00%(HEAD)%00%(upstream:track,nobracket)%00%(worktreepath)";

/// Reads the branches that `git for-each-ref` printed in the format [`BRANCHES`].
///
/// A remote's `HEAD` is left out, since it only points at one of the remote's branches. The worktree of the
/// current branch is the work tree at `top`, so only the other branches name their worktree.
pub(crate) fn branches(printed: &str, top: &Path) -> Vec<BranchRow> {
    let mut rows: Vec<BranchRow> = (printed.lines())
        .filter_map(|line| {
            let mut fields = line.split('\0');
            let (reference, head, track) = (fields.next()?, fields.next()?, fields.next()?);
            let (name, remote) = match reference.strip_prefix("refs/heads/") {
                Some(name) => (name, false),
                None => (reference.strip_prefix("refs/remotes/")?, true),
            };
            if remote && name.ends_with("/HEAD") {
                return None;
            }
            let current = head == "*";
            let folder = Path::new(fields.next().unwrap_or_default());
            let worktree = (!current && !folder.as_os_str().is_empty()).then(|| {
                let shown = folder.strip_prefix(top).unwrap_or(folder);
                FilePath::from(shown).to_string()
            });
            let count = |word: &str| {
                let found = track.split(", ").find_map(|part| part.strip_prefix(word));
                found.and_then(|n| n.trim().parse().ok()).unwrap_or(0)
            };
            Some(BranchRow {
                name: name.to_string(),
                remote,
                current,
                behind: count("behind "),
                ahead: count("ahead "),
                worktree,
            })
        })
        .collect();
    rows.sort_by_key(|row| !row.current);
    rows
}

/// The commit that `git blame` says last changed a line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Blame {
    pub(crate) hash: String,
    pub(crate) author: String,
    /// The seconds since the epoch when the author wrote it.
    pub(crate) time: i64,
}

/// The commits that last changed the lines of a text.
#[derive(Debug, Default)]
pub(crate) struct Blames {
    /// The lines from 0 of each run and the place in `commits` of the run's commit, in the order of the lines.
    runs: Vec<(Range<usize>, usize)>,
    commits: Vec<Arc<Blame>>,
}

impl Blames {
    /// Looks up the commit that last changed line `line`.
    pub(crate) fn at(&self, line: usize) -> Option<&Arc<Blame>> {
        let after = self.runs.partition_point(|(lines, _)| lines.start <= line);
        let (lines, commit) = self.runs.get(after.checked_sub(1)?)?;
        lines.contains(&line).then(|| &self.commits[*commit])
    }
}

/// Reads what `git blame --incremental` prints, as git prints it.
///
/// Git names a commit's author only in the first of its runs, and gives the runs in no order.
pub(crate) fn blames(printed: impl BufRead) -> std::io::Result<Blames> {
    let (mut runs, mut commits) = (Vec::new(), Vec::<Blame>::new());
    let mut places: HashMap<String, usize> = HashMap::new();
    // The place of the commit whose run is being read, none between two runs.
    let mut open: Option<usize> = None;
    for line in printed.split(b'\n') {
        let line = line?;
        let line = String::from_utf8_lossy(&line);
        let Some(place) = open else {
            let mut fields = line.split(' ');
            let hash = fields.next().unwrap_or_default();
            let mut number = || fields.next().and_then(|n| n.parse::<usize>().ok());
            let (_, Some(first), Some(count)) = (number(), number(), number()) else { continue };
            let place = *places.entry(hash.to_string()).or_insert_with(|| {
                commits.push(Blame { hash: hash.to_string(), ..Blame::default() });
                commits.len() - 1
            });
            // The lines that are not committed yet have a hash of zeros.
            if hash.bytes().any(|b| b != b'0') {
                let start = first.saturating_sub(1);
                runs.push((start..start + count, place));
            }
            open = Some(place);
            continue;
        };
        if let Some(author) = line.strip_prefix("author ") {
            commits[place].author = author.to_string();
        } else if let Some(time) = line.strip_prefix("author-time ") {
            commits[place].time = time.parse().unwrap_or(0);
        } else if line.starts_with("filename ") {
            open = None;
        }
    }
    runs.sort_unstable_by_key(|(lines, _)| lines.start);
    Ok(Blames { runs, commits: commits.into_iter().map(Arc::new).collect() })
}

/// A commit's subject and the counts of the files and lines that the commit changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) subject: String,
    pub(crate) files: usize,
    pub(crate) added: usize,
    pub(crate) removed: usize,
}

/// Reads the subject and file counts that `git show --numstat --format=%s` printed.
pub(crate) fn detail(printed: &str) -> Detail {
    let mut lines = printed.lines();
    let mut detail =
        Detail { subject: lines.next().unwrap_or_default().to_string(), ..Detail::default() };
    for line in lines.filter(|line| !line.is_empty()) {
        let mut fields = line.split('\t');
        let mut count = || fields.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        (detail.added, detail.removed) = (detail.added + count(), detail.removed + count());
        detail.files += 1;
    }
    detail
}

/// The pattern of the keys that [`remote_name`] reads from `git config -z --get-regexp`.
pub(crate) const REMOTES: &str =
    r"^(branch\..*\.remote|remote\..*\.url|checkout\.defaultremote|remote\.pushdefault)$";

/// Chooses the remote of `branch` from the `config` that git prints for [`REMOTES`].
///
/// A branch that does not follow a remote takes the default that the config sets, then `origin`, then the first remote.
pub(crate) fn remote_name<'a>(config: &'a str, branch: &str) -> Option<&'a str> {
    let entries: Vec<(&str, &str)> =
        config.split('\0').filter_map(|entry| entry.split_once('\n')).collect();
    let remotes: Vec<&str> = (entries.iter())
        .filter_map(|(key, _)| key.strip_prefix("remote.")?.strip_suffix(".url"))
        .collect();
    // The last value of a key wins. A branch that follows a local one has `.` as its remote.
    let value = |wanted: &str| {
        let (_, name) = entries.iter().rfind(|(key, _)| *key == wanted)?;
        remotes.contains(name).then_some(*name)
    };
    value(&format!("branch.{branch}.remote"))
        .or_else(|| value("checkout.defaultremote"))
        .or_else(|| value("remote.pushdefault"))
        .or_else(|| remotes.iter().find(|name| **name == "origin").copied())
        .or_else(|| remotes.first().copied())
}

/// Links to commit `hash` on the host of the remote `url`.
///
/// - GitHub, GitLab and Forgejo are known by name, also within a host such as `gitlab.example.com`.
/// - Codeberg runs Forgejo, and Gitea links as Forgejo does.
/// - Bitbucket and SourceHut are known by their hosts.
pub(crate) fn commit_link(url: &str, hash: &str) -> Option<String> {
    let (host, path) = remote(url)?;
    let path = path.trim_matches('/').trim_end_matches(".git");
    let base = format!("https://{host}/{path}");
    let has = |name: &str| host == name || host.split('.').any(|part| part == name);
    if has("github") || host == "github.com" {
        Some(format!("{base}/commit/{hash}"))
    } else if has("gitlab") {
        Some(format!("{base}/-/commit/{hash}"))
    } else if host == "codeberg.org" || has("forgejo") || has("gitea") {
        Some(format!("{base}/commit/{hash}"))
    } else if host == "bitbucket.org" {
        Some(format!("{base}/commits/{hash}"))
    } else if host == "git.sr.ht" {
        Some(format!("{base}/commit/{hash}"))
    } else {
        None
    }
}

/// The host and the path of the remote `url`.
fn remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?.split(':').next()?;
        return Some((host.to_lowercase(), path.to_string()));
    }
    let (authority, path) = url.split_once(':')?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty() && !host.contains('/')).then(|| (host.to_lowercase(), path.to_string()))
}

/// Words how long ago `then` was at `now`.
pub(crate) fn age(then: i64, now: i64) -> String {
    let seconds = (now - then).max(0);
    let units = [
        (365 * 86_400, "year"),
        (30 * 86_400, "month"),
        (7 * 86_400, "week"),
        (86_400, "day"),
        (3_600, "hour"),
        (60, "minute"),
    ];
    match units.into_iter().find(|(length, _)| seconds >= *length) {
        Some((length, unit)) => {
            let count = seconds / length;
            if count == 1 { format!("1 {unit} ago") } else { format!("{count} {unit}s ago") }
        }
        None => "just now".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_gives_the_percentage_of_a_switchs_files_until_they_are_done() {
        assert_eq!(progress("Updating files:  42% (3/7)"), Some(Some(42)));
        assert_eq!(progress("Updating files: 100% (7/7)"), Some(Some(100)));
        assert_eq!(progress("Updating files: 100% (7/7), done."), Some(None));
        assert_eq!(progress("Switched to branch 'spike'"), None);
    }

    #[test]
    fn status_reads_the_branch_its_counts_and_the_conflicted_files() {
        let printed = "# branch.oid 7965ad04c0ffee\0# branch.head feat/git\0# branch.upstream origin/feat/git\0\
            # branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 aa aa src/a.rs\0\
            1 A. N... 000000 100644 100644 00 bb b.rs\0\
            2 R. N... 100644 100644 100644 aa bb R100 new name.rs\0old name.rs\0\
            u UU N... 100644 100644 100644 100644 aa bb cc Cargo lock.toml\0";
        let status = status(printed);
        assert_eq!(status.head, "feat/git");
        assert_eq!((status.behind, status.ahead), (1, 2));
        assert_eq!(status.conflicted, ["Cargo lock.toml"]);
        let entries: Vec<_> =
            status.entries.iter().map(|e| (e.path.as_str(), e.staged, e.unstaged)).collect();
        let want = [
            ("src/a.rs", false, true),
            ("b.rs", true, false),
            ("new name.rs", true, false),
            ("Cargo lock.toml", false, true),
        ];
        assert_eq!(entries, want);
        assert_eq!(status.entries[1].head, None);
        assert_eq!(status.entries[2].from.as_deref(), Some("old name.rs"));
        assert_eq!(status.entries[3].index.as_deref(), Some("bb"), "the branch's own side");
    }

    #[test]
    fn a_detached_head_is_named_by_its_commit() {
        let printed = "# branch.oid 7965ad04c0ffee\0# branch.head (detached)\0";
        assert_eq!(status(printed).head, "7965ad04");
    }

    #[test]
    fn a_rebase_counts_its_steps_and_a_merge_is_named() {
        let dir = crate::testing::folder("git-operation", &[]);
        assert_eq!(operation(&dir), None);
        std::fs::create_dir(dir.join("rebase-merge")).unwrap();
        std::fs::write(dir.join("rebase-merge/msgnum"), "3\n").unwrap();
        std::fs::write(dir.join("rebase-merge/end"), "7\n").unwrap();
        assert_eq!(operation(&dir).as_deref(), Some("Rebasing 3/7"));
        std::fs::remove_dir_all(dir.join("rebase-merge")).unwrap();
        std::fs::write(dir.join("MERGE_HEAD"), "7965ad04\n").unwrap();
        assert_eq!(operation(&dir).as_deref(), Some("Merging"));
    }

    #[test]
    fn branches_list_the_current_first_with_their_counts_and_leave_out_a_remotes_head() {
        let printed = "refs/heads/main\0 \0\nrefs/heads/feat\0*\0ahead 2, behind 1\n\
            refs/remotes/origin/HEAD\0 \0\nrefs/remotes/origin/spike\0 \0gone\n";
        let rows = branches(printed, Path::new("/r"));
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["feat", "main", "origin/spike"]);
        assert_eq!((rows[0].current, rows[0].behind, rows[0].ahead), (true, 1, 2));
        assert!(rows[2].remote && !rows[1].remote);
    }

    #[test]
    fn branches_name_the_folder_of_another_worktree_but_not_of_the_work_tree_itself() {
        let printed = "refs/heads/main\0*\0\0/r\nrefs/heads/feat\0 \0\0/r/.wt/feat\n\
            refs/heads/spike\0 \0\0/elsewhere/spike\nrefs/heads/old\0 \0\0\n";
        let rows = branches(printed, Path::new("/r"));
        let worktrees: Vec<Option<&str>> = rows.iter().map(|row| row.worktree.as_deref()).collect();
        assert_eq!(worktrees, [None, Some(".wt/feat"), Some("/elsewhere/spike"), None]);
    }

    #[test]
    fn blames_find_each_lines_commit_from_runs_in_any_order_and_none_for_an_uncommitted_line() {
        let printed = "7965ad04c0ffee 4 5 2\nauthor Mira Chen\nauthor-mail <m@x>\nauthor-time 1700000000\n\
            summary Draw the band\nfilename a.rs\n\
            0000000000000000000000000000000000000000 3 3 1\nauthor Not Committed Yet\nfilename a.rs\n\
            7965ad04c0ffee 1 1 2\nprevious aa a.rs\nfilename a.rs\n";
        let blames = blames(printed.as_bytes()).unwrap();
        let blame = blames.at(0).unwrap();
        assert_eq!(
            (blame.hash.as_str(), blame.author.as_str(), blame.time),
            ("7965ad04c0ffee", "Mira Chen", 1_700_000_000)
        );
        let known: Vec<bool> = (0..7).map(|line| blames.at(line).is_some()).collect();
        assert_eq!(known, [true, true, false, false, true, true, false]);
    }

    #[test]
    fn a_commits_detail_sums_its_files_and_lines() {
        let printed =
            "Draw the band's foot\n\n200\t2\tcrates/ui/src/a.rs\n21\t1\tb.rs\n-\t-\tlogo.png\n";
        let detail = detail(printed);
        assert_eq!(detail.subject, "Draw the band's foot");
        assert_eq!((detail.files, detail.added, detail.removed), (3, 221, 3));
    }

    #[test]
    fn a_branchs_remote_comes_before_the_set_default_then_origin_then_the_first() {
        let config = |keys: &[&str]| keys.iter().map(|key| format!("{key}\0")).collect::<String>();
        let private = "remote.private.url\ngit@github.com:o/private.git";
        let github = "remote.github.url\ngit@github.com:o/r.git";
        let origin = "remote.origin.url\ngit@github.com:o/origin.git";
        let follows = "branch.fix/a.b.remote\ngithub";
        let chosen = |keys: &[&str], branch| remote_name(&config(keys), branch).map(str::to_owned);
        assert_eq!(chosen(&[], "main"), None);
        assert_eq!(chosen(&[private, github], "main").as_deref(), Some("private"));
        assert_eq!(chosen(&[private, github, origin], "main").as_deref(), Some("origin"));
        assert_eq!(
            chosen(&[private, origin, github, follows], "fix/a.b").as_deref(),
            Some("github")
        );
        for key in ["checkout.defaultremote", "remote.pushdefault"] {
            let default = format!("{key}\ngithub");
            let keys = [private, origin, github, &default];
            assert_eq!(chosen(&keys, "main").as_deref(), Some("github"), "{key}");
        }
        for unknown in [".", "gone"] {
            let follows = format!("branch.main.remote\n{unknown}");
            assert_eq!(chosen(&[private, &follows], "main").as_deref(), Some("private"));
        }
    }

    #[test]
    fn a_commit_links_to_the_page_of_each_known_host() {
        let link = |url| commit_link(url, "abc");
        assert_eq!(
            link("git@github.com:o/r.git").as_deref(),
            Some("https://github.com/o/r/commit/abc")
        );
        assert_eq!(
            link("https://gitlab.com/g/s/r.git").as_deref(),
            Some("https://gitlab.com/g/s/r/-/commit/abc")
        );
        assert_eq!(
            link("ssh://git@codeberg.org:22/o/r").as_deref(),
            Some("https://codeberg.org/o/r/commit/abc")
        );
        assert_eq!(
            link("https://forgejo.example.org/o/r").as_deref(),
            Some("https://forgejo.example.org/o/r/commit/abc")
        );
        assert_eq!(
            link("git@bitbucket.org:o/r.git").as_deref(),
            Some("https://bitbucket.org/o/r/commits/abc")
        );
        assert_eq!(
            link("https://git.sr.ht/~o/r").as_deref(),
            Some("https://git.sr.ht/~o/r/commit/abc")
        );
        assert_eq!(link("https://example.com/o/r.git"), None);
        assert_eq!(link("/srv/git/r.git"), None);
    }

    #[test]
    fn an_age_is_said_in_its_largest_whole_unit() {
        let now = 1_000_000_000;
        assert_eq!(age(now - 30, now), "just now");
        assert_eq!(age(now - 60, now), "1 minute ago");
        assert_eq!(age(now - 2 * 86_400 - 5, now), "2 days ago");
        assert_eq!(age(now - 400 * 86_400, now), "1 year ago");
    }
}
