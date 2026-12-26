# ZZZ

Possible future work.

- Open Remote Folder: Open a folder on another machine over SSH.
  - Show and manage SSH connections/tunnels in a Filetree section.
  - Open terminal tabs over SSH
  - (Hmm...) Open Remote desktop?

- Project dependency graphs (language-aware import/manifest-file parsing), packages > modules > files
  - in 2D? heat map? and/or list?
  - search (packages/module/file names only? with identifiers? exact text match in files?) 
  - "show how interlinked code is" and/or dependency cycles

- Git Branch line/history/tangle view

- Non-git VCS support

- Code statistics for a folder/workspace:
  - Totals of files, lines, code, comments and blanks (bar split by language's share?)
  - Table by language?
  - Largest files
  - `ripcloc` counts stats quickly and attributes lines to source or tests per project,
    the editor could use similar logic or ripcloc could expose a library to use as a dependency.
