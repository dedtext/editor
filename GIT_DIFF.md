# Git state and the Diff tab

This is the plan for showing the git state of the active file and for reading a diff inside the editor.
The mockups are on the design canvas [Git state of open tabs](https://claude.ai/artifact/Gk8QL4uPSn4Wc3uFuA14T6).

## Goals

- A person can tell at a glance whether the active file has changes and whether they are staged.
- A person can read a diff without opening a terminal to run `git diff`.
- A diff shows which of its changes are staged when a file has both kinds.
- File headings and hidden lines look the same in a diff, in Find in Workspace and in the terminal.

## Already on `main`

- [x] The `⋮` row of Find in Workspace is one line of code tall.
- [x] The `X` button of Find in Workspace has no border.

## Status line

- [x] The counts of the active file follow the branch, after a dot, as in `feat/changes ↑1 · +5−2 Staged 1/2`.
- [x] The counts are as dense as the arrows of the branch. A bar that fills does not go with them.
- [x] The state after the counts is one of these.
  - Nothing, when no change is staged.
  - `Staged 1/2`, when some of the changes are staged.
  - `Staged`, when every change is staged.
  - `Untracked`, in the subtle color.
  - `Conflict` (using the conflict color)
- [x] A click on the counts opens the diff of the file.

## Gutter

- [x] A filled mark is an unstaged change, and an outlined mark is a staged one.
- [x] Both kinds use the same color at the same strength, which is the 48% of `change_mark`.
- [x] The marks look the same in the code view and in a diff.

## Opening a diff

- [x] The action is always called `Open Diff`. It is in the context menu of the code and of a folder in the tree.
- [x] The tab is always called `Diff: <file>` or `Diff: <folder>`. Neither the tab nor the action is called "Changes".
- [x] A diff that opens from code is a linked tab in the other pane, and it can move to its own window.
- [x] A diff of a file opens at the place of the caret, and it swaps to the next file that the person views.
- [x] A diff of a folder holds every changed file below it in one scroll, and scrolls to the file that the person views.

## The Diff tab

- [x] The tab band has one toggle, `Inline` or `Side by side`, with icons. It shows for every file.
- [x] Staged and unstaged changes share one tab. They do not have a toggle, or labels above the chunks.
- [x] A diff shows the lines near each change and hides the rest behind a `⋮` row.
- [x] A file heading is the thin line heading of Find in Workspace with the counts of the file. It has no filled bar.
- [x] A heading stays at the top while its file scrolls.
- [x] A click on a heading hides or shows the file. A click on its folder widens the diff to that folder, and the funnel
      narrows the diff to that file.
- [x] A heading says `Untracked` in the subtle color for a file that git does not track.
- [x] Nothing sits on the code. A diff has no checkbox and no button on a chunk.

## Hidden lines

- [x] One row stands for hidden lines in a diff and in the terminal. It shows `⋮` in the gutter and then `N lines`.
- [x] The row is one line of text tall, about 16 pt, in a diff, in the terminal and in Find in Workspace.
- [x] Find in Workspace shows only the `⋮`, without the count.
- [x] The row has no caret and no sunken chip.
- [x] Icon buttons appear at the right of the row only under the pointer, in the order show 20 more, show all, hide.
  - Show 20 more appears only when more than 40 lines are hidden.
  - Hide appears only once some of the lines show, and it hides all of them again.
  - Each button gives its name in a note.
- [x] A click on the row itself shows all of the lines, or hides them once they all show.
- [x] In a diff, 20 more lines are the ones nearest the changes.
- [x] A hidden output leaves the same row under the command.
- [x] A hidden file leaves only its heading, with the caret that Find in Workspace shows and the counts of the file.

### Terminal

- [x] The `⋮` row replaces `ui::terminal::fold_chip`.
- [x] A command shows the hide button under the pointer, which hides its output.
- [x] 20 more lines come from the end of the output, because the result is there.
- [x] `Fold Output` and `Unfold Output` in the menu become `Hide Output` and `Show Output`.

## Sidebar

- [x] Opening any diff switches the sidebar to the tree of changed files, whether or not the tab is linked to code.
- [x] Closing the last diff brings the files back.
- [x] A person who picks `Files` keeps it until the next diff opens.
- [x] The tree has a `TRACKED` section and a subtle `UNTRACKED` one. Each file has counts and a box.
- [x] The ordinary file tree does not mark a file as untracked.
- [x] The sidebar does not have a segmented control of `Files` and `Changes`.

### The sidebar button

- [x] While no diff is open, the button hides or shows the sidebar in one click, as it does today.
- [x] While a diff is open, the button has a caret at its bottom right and opens a menu.
  - `Files` and `Diff` pick the tree.
  - `Hide Sidebar` or `Show Sidebar` has the shortcut ⌘B, which works at once without the menu.
- [x] The button keeps the caret and the menu in the tab band while the sidebar is hidden.
- [x] When the sidebar switches, the caret pops in and flashes once.
  - Only the caret moves. The gap that is cut out of the icon around it stays still.
  - The flash is in the color of the line over the shown tab, which is the color of the workspace or else the accent.
  - With reduced motion on, the caret appears without motion. The editor reads that setting on macOS.
- [x] Flash, pop-in and bounce stay on the canvas in case this looks wrong. A bounce moves the whole button.

## Staging

- [x] The context menu of a diff has `Stage Chunk` on an unstaged chunk and `Unstage Chunk` on a staged one.
- [x] The menu on an unchanged line has neither of them.
- [x] The box of a file or a folder in the sidebar stages or unstages all of its changes.
- [x] A dash in the box means that only some of the changes are staged.
- [x] The diff, the gutter, the boxes and the status line change together.
- [x] A new file moves from `UNTRACKED` to `TRACKED` once it is staged.
- [x] Staging single lines is left out for now.

## Requirements for the code

- Git runs as `Work` off the render loop, and it does not run again while its files are unchanged.
- Without git, or outside a repository, none of this shows and no error appears.
- The heading and the `⋮` row are atoms of the `ui` crate that every view shares.
- The icon font subset gains the glyphs of the new buttons.

## Order of work

1. The `⋮` row in the terminal
2. The status line and the gutter
3. The Diff tab for a file and for a folder, inline and side by side
4. The sidebar tree, and its button with the menu and the motion
5. Staging from the menu and from the boxes

## Open questions

- Whether the caret alone is large enough for its motion to be noticed at actual size.
