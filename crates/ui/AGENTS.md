# ui

This crate holds the editor's design rules and the egui atoms that draw them. It depends on `egui`, `regex`,
`pulldown-cmark` and `ropey`, on `lex` for coloring and on `dissect` for the fields of a binary file, but not on the
app. It starts no thread. A find gives its caller the searches to run off the frame, as `code::FindRequests`.

## Atoms

Write an atom as a free function over `&mut Ui` and the value it edits. A public atom takes what a thing means and
never how it looks. Let it read `Theme` through `theme(ui)` instead of taking a color, a size or a font. Where one look
differs by meaning, such as a ring next to the work and the same ring echoed elsewhere, take the meaning as an enum
like `RunState`. When you need a new visual meaning, add an atom or a variant for it rather than a style parameter.

- A `pub(crate)` primitive such as `spinner::ring` or `glyph::glyph` may take a color, so that each public atom picks
  its token in one place.
- A color that is content may pass anywhere, such as a terminal cell's color, a swatch, or a color that a person picked.
- Search the index below before adding an atom, and put the atom in the module named for what it draws. Let atoms that
  differ by one token share a private body, as `hint` and `danger` do.
- Draw each popover frame through its own function (`popover::show`, `alert` or `card::show`).
- Reach for the crate's own popovers, pickers and menus over egui's tooltip, `ComboBox` or `menu_button`.

## Conventions

- Show `key_cursor` over buttons and keys (the arrow on macOS, the hand elsewhere).
- Give every key that shows only a glyph a note that names what it does. Add the shortcut where the key's command has one.
  A note waits for a long rest and is drawn as a tight label, so that it never looks like a card or a popover.
  Show the hand over links and keep the arrow over list and menu rows.

## Index

Popovers

- `popover::note` names a control's action under the pointer, and `popover::note_with_key` adds its shortcut.
- `popover::disabled` says why a control is disabled and what enables it.
- `card::show` frames findings, hovers and docs, scrolling past 360 points.

Tables

- `table::show` fills a pane, scrolling both ways under pinned headings.
- `table::codemap` colors the slices of a table's rows in a strip down its right edge, which scrolls the table and shows
  a card of the slice under the pointer. A `hex::view` has the same strip.
- `table::inline` sits among content, such as a notebook's output.
- `table::editable` fills a pane with rows that a person edits, under a `table::filter`, whose cells draw a
  `table::value`, a `table::swatch` or a `table::typed` text. `Row::heading` starts a group of rows,
  `Row::text_with_note` names a row with a note of what it means, and `table::link` and `table::muted_link` draw a click.
- `table::rich` sets a Markdown table among prose, with links.
- `hex::view` reads the bytes selected as values of each type in the margin at its right, where the margin is wide enough.
- `table::sample` sets a value's first rows in a sunken band across its part, as a card's value sets them too, with an
  action such as `Open as Tab` after the count of the rows left out.
  The items of a list run on across the band in even columns, after the offset of each line in brackets.

Buttons

- `button::primary` marks the one action that the screen exists for.
- `button::destructive` marks an irreversible action or a stop.
- `button::run_or_stop` turns from Run into Stop while a run goes.
- `button::glyphed` draws an ordinary button with a glyph before its text.
- `button::square_key` draws a square key that shows only a glyph.
- `button::key_group` joins related square keys in one frame.
- `button::bare` draws a glyph key without an outline, with a note.
- `button::sidebar` shows or hides the pane at the window's left, as a bare key with a larger glyph.
- `button::sidebar_menu` is that key with a caret while a diff is open, and its menu picks the tree of the pane.
- `ui.button` draws any other action.
- `button::segmented_with_names` switches between glyphs that may show their names.
- `button::segmented_words` switches between short words across the full width.
- `button::tool_switch` switches between tools, whose segments may open a menu.
  Every segmented switch draws through one body, which reads only the theme, so each draws the same track and thumb wherever it stands.
- `button::toggle` turns a plain choice on or off, as a knob on a sunken track. Keep checkboxes for lists.

Pages

- `title` sets a heading that wraps.
- `scrolled` makes a vertical scroll area with a gap at the right.
- `pane_line` draws the line between two panes side by side. A drag moves the line, which fades in under the
  pointer as a panel's edge does.
- `split::sections` splits a sidebar's height among sections, each with a header and a body that scrolls on its own.
  Closed headers rest at the top or the foot. The line between two bodies lights up as `pane_line` does, and a drag
  on it resizes them.
- `drawer` shows a run's output in a drawer under the page.
- `inset_column` insets a column from each side by its top margin.
- `Toasts` stacks a window's toasts at its bottom right.
- `status::line` lays out the status line, the server under the sidebar and the branch under the editor's left side.
  It rounds the outermost controls into the window's corners.
- `status::indent::indent` names a file's indent in the status line and opens the card of indents and formatting.
- `welcome::welcome` draws the welcome page's commands, with the recent places under them in dense rows that a right click
  opens a menu of.

Controls

- `modal::confirm` asks before a destructive action, with Cancel below.
- `modal::choice` offers two actions, optionally over a list of checks.
- `modal::parent` shows the folder that a form creates its entry in.
- `menu::context` shows a right-click menu and returns the action.
- `button::choice` picks one label from a menu behind a caret.
- `tree::check` draws a checkbox row, flat or in a tree.
- `band::tabs_with_leading` draws a draggable tab band behind fixed controls. A key at each end of an overflowing
  strip counts the tabs out of sight there and lists them in a menu, with each tab's glyph and a terminal's folder.
- `band::band_filter` puts a filter at the top of a pane next to the tab band, with actions at the strip's right.
- `band::band_row` puts a file's path and runner actions under the band.
- `tree::entry` draws a file tree's row with its marks and counts.
- `tree::tab_row` draws an open tab's row in the sidebar, with its folder at the right and its unsaved dot.
- `tree::entry_note` says under a folder's files what the tree leaves out, such as a count or why it cannot be read.
- `tree::section` draws a workspace folder's header in a tree, and `tree::section_naming` edits its name in place.
- `tree::changed` draws a row of the tree of changed files under a `tree::changed_section`, with a box that stages it.
- `tree::branch` draws a row of a tree of values in columns under `tree::branch_heads`.
- `tree::branch_more` counts the members of a `tree::branch` row that the tree leaves out.
- `tree::branch_loading` and `tree::placeholder_loading` show a load in a tree's row once it has gone on for a delay.
- `hex::tree::tree` lists a file's fields in a tree, marked in the look that `Decorations::structure` sets.
- `button::tally` counts findings, or the slices of an array worth a look, and opens their list by file.
- `button::status` draws clickable muted words in the status line.
- `button::status_glyphed` adds a glyph after the words of a `button::status`.
- `status::session` shows a session such as a notebook's Python as a server's item, with a semibold name. A collapsed
  session or server shows only its mark.
- `status::server` shows a language server's state or its newest task, with how much of the task is done, and its menu.
- `code::section_toggle` folds a notebook section and sums its runs.
- `filter` narrows the list under it, with a funnel.
- `input::palette` opens a command palette at the top of the page, with the names of its sections in hairlines.
- `input::palette_under` opens a palette of a list under another, with the name of the list above before the query.
- `modal::form` shows a titled form whose action stays disabled while a reason blocks the action.
- `modal::name` edits a name in a box as wide as the form, and `modal::command` edits a command in the code's font.
- `modal::note` draws a note or a warning under the box above it.
- `modal::choices` scrolls a choice list in a well under the form's fields.
- `input::name` edits a notebook cell's title in place, as large as a heading.
- `page_find::bar` finds in a page that egui cannot draw over, in a strip across the page's top.

Text

- `code::CodeEditor` edits and draws code, in place of egui's `TextEdit`.
- `code::document` renders a docstring as CommonMark.
- `specimen` shows a font's chars in a grid, and a click copies one.
- `equation` draws a typeset equation in the text color.
- `media_card` stands for a sound or a video among a document's images or a notebook's outputs. The card shows the
  clip's name and the words that the caller gives, and a click on the card opens the clip.
- `multifile::Multifile` lays out a page of many files, such as a diff or Find in Workspace, and draws only the parts in
  view. A new page of that kind lists the parts of each file and draws them, and wraps `heading::draw` for its headings.
- `diff::heading` heads a file of a diff with its counts, on the thin line that Find in Workspace uses too.
- `diff::lines` draws the lines of a diff. A filled mark in the gutter is an unstaged change and an outlined one is staged.
- `skip::row` stands for hidden lines as a `⋮` in the gutter and a count, with its buttons only under the pointer.
  `terminal::hidden` draws it in a terminal, `skip::mark` draws only the `⋮`, and `skip::hide` hides the lines again.
- `status::git::file` shows the counts and the state in git of a file after its `status::git::branch`.
- `hint` sets muted help text under a control.
- `link` sets an accent link that underlines under the pointer.
- `danger` sets text in the danger color.
- `hex::tree::trail` names the fields down to the cursor's field in the status line.
- `mono` sets monospaced text for ids and numbers in columns.
- `output` shows a program's output in a sunken, scrolling area.
- `output_close` draws the close key of an output with images.
- `output_tail` notes that an output shows only its last lines.
- `output_text` draws a block of text between an output's images.
- `failure` shows a failure's message in danger, selectable.
- `rendered` draws rendered text that a click turns back into source.
- `spinner` shows that work is underway, as a muted ring that turns. `atom::ring` fills instead where a percentage is
  known, and `icon::CIRCLE_NOTCH` draws as a turning ring wherever a glyph is drawn.
- `loading` shows a muted ring and words in the middle of a pane once a load has gone on for a delay.
