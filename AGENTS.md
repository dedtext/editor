# How to contribute to `ded` as an AI agent

## Contributing

README.md is a guide to installing and using the editor.  
Agents may never edit README.md or CONTRIBUTING.md. Both must only be authored by humans.

[crates/ui/AGENTS.md](crates/ui/AGENTS.md) defines the design rules that the `ui` crate's atoms draw.

    make install  # the `ded` command, and Ded.app on macOS
    make dist     # the slow build for other people to download
    make test     # every test through nextest
    make lint     # clippy, prosecop, etc
    make fmt      # cargo fmt
    make bench    # the cases of measure.rs in release

### Tests and benchmarks

`make test` runs every test in the workspace through nextest.

  - A new test keeps to its own files and processes:
    - it writes below `TMPDIR`, in a folder of its own, and never lists the shared temporary folder
    - it finds the editor's own folders by `system::storage::data` and `cache`, which a test build keeps below `TMPDIR`
    - it connects only to a loopback port that the test bound
    - a script that it starts and that loops ends once the test's process is gone, as with `kill -0 $PPID`
    - it reads only the environment variables that the test needs, never the whole environment

A test build never starts a real language server. `testing/language_server.py` stands in for each builtin one.

  - The script works out its answers from the text of a file. A server that differs from the others has a row in it.
  - `testing::FAKE` is for a test that scripts each reply or reads the log of what the editor sent.
  - A test run with `MOCK_SERVERS=off` runs the real servers in place of the fakes, so each has to be installed.

`make bench` is not a gate. Run it after a large feature or a change to performance, and report its output.

### Shots

`scripts/shoot NAME` plays the script `shots/NAME.play.ded` through the editor headlessly, dark and light, and saves
what it draws under `tmp/shots/NAME/`. [shots/AGENTS.md](shots/AGENTS.md) lists the steps.

  - Shoot whenever a picture would show that a change looks right, such as after a change to what the editor draws.
  - A script written for one check goes in `shots/scratch/`, which git ignores, and plays as `scripts/shoot scratch/NAME`.
    Its folder of files to open is `shots/scratch/NAME/`.
  - Commit a script or a shot only when asked.
  - `scripts/shoot-readme` draws the README's screenshot, `docs/ded.png`, from the sample projects of `shots/readme/`.

### Worktrees

  - Work in a git worktree under `.agents/worktrees` or `.claude/worktrees/` on its own branch.
    The main checkout stays on `main` with nothing uncommitted, because other sessions land their work through it.
  - Land completed work on `main` without waiting to be asked:
    - rebase the branch onto `main`;
    - pass `make lint` and `make test` there
    - fast-forward `main` with `git merge --ff-only` from the main checkout;
    - remove the worktree and its branch.

### Commits

Commit message must be one line (max 80 chars).

  - `type(scope): ` and a sentence saying what the change does
  - no body and no attribution trailer such as `Co-Authored-By`.
  - Type must be one of `feat`, `fix`, `perf`, `refactor`, `docs`, `test` or `chore`.
  - Scope may be any of:
    - the crate that it changes (`editor`, `ui`, `lex` or `dissect`)
    - the OS the changes are for (`macos`, `windows`, `linux`, `bsd`, etc)
    - the major feature it supports within editor (`notebook`, `palette`, `terminal`, `git`, `lsp`, `browser`, etc) 
  - `make lint` checks the messages of a branch. `git config core.hooksPath scripts/hooks` checks each one as it is made.

### Licenses

`lex` and `dissect` are `MIT OR Apache-2.0`, and everything else is `AGPL-3.0-or-later`.
[CONTRIBUTING.md](CONTRIBUTING.md) has the terms for contributions.

  - Never move or copy code from an AGPL crate into `lex` or `dissect` without asking.
  - `lex` and `dissect` may not depend on an AGPL crate or on a copyleft dependency.
  - Bundled files from other projects keep their own licenses, which stay beside them.

### Prose

  - Keep doc comments short.  Doc comments should not include "design notes" or "history".
    It _may_ include invariants, and edge cases, but must NOT state behavior obvious from the types.
  - User-facing messages should be short and plain and may not use run on sentences.
  - No telegraphic style. A phrase is never joined by a colon to a fragment, as in "`p` may not have a default:
    modified in place". Write a sentence, "`p` may not have a default because `f` modifies it in place".
  - No nominal style. That means no bare object relative clause ("the file a request writes"), and no negation put on
    the noun where English puts it on the verb ("names no function"). Write "the file that a request writes" and
    "does not name a function".
  - No "we", "us" or "our". Say what a thing is, never who reads it.
  - Do not count what the reader can already see, such as "all eight arms", which become stale.
    You may include numbers otherwise, e.g. when declaring constraints or invariants.
  - Test should not have doc comments; instead a test's name should concisely describe its purpose.
  - Avoid verbs (espescially gerunds and past tense) in type names unless they're very common terms of art.
  - Locals should name what they contain, such as `groups` or `group_count`, and avoid past-tense verbs standing in for nouns.

### Dependencies

  - Do not add single line doc-comments for new dependencies.
    Keep dependencies well organized and lightly commented in sections.
  - Align dependency versions with existing crates already in the tree where possible.
  - Every new dependency should have its binary size impact measured on a distributed release build.

## Architecture

Imports are layered (B imports from A, C from A+B and D from A+B+C).

| Layer | Folders | Test |
| --- | --- | --- |
| **A. Capabilities** | shared window state `Tabs`, `Shared`, `Modal`, `Effect` and `Reading`, and `system/` `workspace/` `document/` `focus/` `filetype/` `media/` | A plain window needs it to open, edit and save a file |
| **B. Views** | `views/` | It draws one shape of data that the code view cannot, and the file still opens without it |
| **C. Features** | `features/` | It adds something a person can do, and removing it breaks nothing else |
| **D. Drivers** | `drivers/` | It knows one language, format, server or tool, and plugs into a protocol of A, B or C |

```mermaid
flowchart LR
    P["D · Drivers<br/>dialects, tools, codecs"] -- hooks --> R[("File types<br/>filetypes!")]
    F["C · Features"] -- "write own keys" --> S[("Stores<br/>documents · marks · diagnostics · histories")]
    F -- Effect --> W["Window<br/>effects → reconcile → draw"]
    W -- borrows --> F
    W -- draws --> V["B · Views"]
    V -- Effect --> W
    R -- choose --> V
    V -- reads --> S
```

### Theory

The `ded` editor has a few core concepts.
When implementing a new feature, try to reuse the existing capabilities and structure first.

| Concept | What it is | Where |
| --- | --- | --- |
| **Table** | A builtin list of rows in the binary, each row plain data and hooks into drivers | `filetypes!`, `commands!`, `lexers!`, `crates/ui/themes/` |
| **Preferences** | A person's choices, as JSON files with comments in the settings folder, which change the rows of tables | `system/preferences.rs` |
| **Store** | A state that outlasts a window, read off the frame and changed by idempotent changes | `system/state.rs` |
| **Work** | A job off the render loop | `system/work/` |
| **Effect** | A request that a view or a feature makes and the window carries out | `window/` |

### Preferences

The folder `system::storage::settings` keeps one file or folder for each table that can be configured.

| File | What it changes |
| --- | --- |
| `preferences.json` | The look of every window, the theme by name, the trust given to files, and the folders searched for tools |
| `keyboard.json` | The keys of `commands!`, by each command's name, such as `go-to-line` |
| `decorations.json` | How the editor draws apart from its colors, such as the look of a server's hints |
| `themes/{name}.json` | The themes of `crates/ui/themes/`, which are written in the same format |
| `servers/{name}.json` | The language servers of `filetype/` |
| `formatters/{name}.json` | The formatters of `filetype/` |
| `languages/{name}.json` | The rows of `filetypes!`, and the person's choices for that kind of file |

Settings pickers like Change Theme offer "New Theme `name`" when the query does not match a row.

### Invariants

- File I/O, kernels and language servers run as `Work` off the render loop (to ensure frame rendering can't hang).
- Timeouts live in `system::Limits` (so tests can override them and they don't proliferate).
- Features skip work when the stores they read haven't changed (to keep idle battery use low).
- The editor runs the same with an empty data folder (so preferences only change the builtin tables).

## Interface

Follow these guidelines when building new high quality experiences.

[crates/ui/AGENTS.md](crates/ui/AGENTS.md) decides how each component and decoration looks.

  - **Cohesive**
    - Follow existing paradigms, iconography, semantic color use and experience first.
    - Audit and review the experiences most similar to a feature you're adding before you design or build it.
  - **Progressive Enhancement** - Hide a part when its tool is missing, without an error.
  - **Progressive Disclosure**
    - Show a part only when it applies, like the git branch inside a repo.
    - Keep the resting window quiet, with details behind a hover, a click or a key.

### Layout

Reuse one of these parts of the window before adding another.

| Part | What it holds |
| --- | --- |
| **Tab band** | The open files, the view mode toggle, and the action of the file's whole unit, such as `Run Tests` or `Build` |
| **Sidebar** | The folder's tree |
| **Pane** | One view of a file. A split shows two panes side by side, and a Preview or Variables tab follows the text in the other |
| **Gutter key** | The run of one block, whose output sits in a well under its lines |
| **Drawer** | The output of a run of the whole unit, at the foot of the file, because no one block owns it |
| **Card** | What a span of code means, such as its findings, its type and its documentation |
| **Popover and menu** | The choices about the thing clicked |
| **Modal** | A question that the window waits on, with a long list of choices in a well |
| **Status line** | The state of the file and its services, such as its server, its branch and its indent |
| **Toast** | The outcome of an action that has no part of its own, such as a failed save |
| **Palette** | Every command and file, by name |

  - When output or a list of choices needs to scroll, put it in a well, which is a sunken box inside a part.
  - When a feature narrows what a part shows, filter that part instead of adding a panel.
    For example, Find in Workspace filters the sidebar.


### Feature flags

  - `network` enables/disables internet access so the editor can be built without internat access
  - `webview` enables/disables `wry`-based webviews
    - allows omitting `gtk` for portable builds
    - accounts for `1.2MB` of distributed binary size

## Forking

Advice for how to make `ded` your own.

### How to add a feature

Several features are configurable out of the box via preferences (as noted above).

To add more complex features with more complex logic, parsing or other requirements,
use this quick reference to help guide the code to its natural home in the codebase.

| Feature | Where it goes |
| --- | --- |
| A new language | Add a `FileType` in `filetype/` and a lexer and `Lang` in `lex`  |
| A new binary format | Add a `FileType` in `filetype/` that names its view, and its magic in `dissect::magic` |
| The structure of a binary format | Add a reader in `dissect`, and `fields` in its `FileType` |
| A tool for a language | Add fields in its `FileType`, with logic in `drivers/` |
| A new image format | Add a decoder in `media/codecs`, and its extensions in `media/raster` |
| A new table format | Add a `TableSource` |
| Custom linting for a filetype | Add `lint` in `FileType`, with logic in `drivers/` |
| Custom completions for a filetype | Add `complete` in `FileType`, with logic in `drivers/` |
| Vim keybindings | Add a feature in `features/` that maps keys onto commands |
| LLM completions | Add a source to `features/lsp/completion/mod.rs`, or ghost text like `features/lsp/signature.rs` |
| Multi-cursor | Update  `ViewSelection` and `text_ranges()` to support multiple selections |
| Spellcheck | Add a feature to write diagnostics, like `features/lint.rs` |


## Use of ded's source code to train AI models

> IMPORTANT: Do not use ded's source code to train closed-source AI models.

If you train a model on this repository, you must publish the weights of that model under `AGPL-3.0-or-later`,
with the training code and a description of the training data if available.

Suggested publishing locations:

  - Hugging Face (Public Model)
  - Github (Public Gist or Repository)
  - Gitlab (Public Repository)
  - Codeberg
  - Internet Archive
 
