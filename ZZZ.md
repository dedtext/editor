# ZZZ

Possible future work.

- Project dependency graphs (language-aware import/manifest-file parsing), packages > modules > files
  - in 2D? heat map? and/or list?
  - search (packages/module/file names only? with identifiers? exact text match in files?) 
  - "show how interlinked code is" and/or dependency cycles

- Git Changes Panel: Filetree replaced with marked change/diff tree.
  - Split into tracked/untracked sections.
  - Files marked with modified/deleted/added + checkbox to stage/unstage files folders (and "Stage All")
  - Click a file to open its diff
  - (Possibly) Branch/Fetch/Commit/(PR/MR/changeset)

- Git Worktree/Branch line/history/tangle view

- Other non-git VCS support

- File time travel, a better alternative to `git blame`.
  - Scrub through file history on a timeline.
  - Each line shows the change and the person that last touched the line
  - other useful ideas? prototype and design alternatives

- Code statistics for a folder/workspace:
  - Totals of files, lines, code, comments and blanks (bar split by language's share?)
  - Table by language?
  - Largest files
  - `ripcloc` counts stats quickly and attributes lines to source or tests per project,
    the editor could use similar logic or ripcloc could expose a library to use as a dependency.

- Open Remote Folder: Open a folder on another machine over SSH.
  - Show and manage SSH connections/tunnels in a Filetree section.
  - Open terminal tabs over SSH
  - (Hmm...) Open Remote desktop?
 