# Shots

A shot is a picture of the whole editor that a short script drives, such as a TeX file with its equations typeset.
The shots are a reference to look at, such as in a review of a change, and not a visual test.

    scripts/shoot tex-math   # at the checkout's root

`shoot` plays one script, `shots/NAME.play.ded`, through the editor headlessly in the light and the dark theme at once.
It saves the shots under `tmp/shots/NAME/<theme>/` with a `shots.md` of their captions. The editor is built with its
`play` feature, so the editor that is installed has none of this.

The script opens a copy of the folder `shots/NAME/` next to it. The copy is below `TMPDIR` and is removed at the end,
so a run never touches a real file, session or window. A failed step leaves `stopped.png` with the shots.

A script has one step per line, and `#` starts a comment. The editor lints a script that it opens, marking each line
that a run would stop at. Each step that acts then waits up to 3 s for the editor to settle. `shot` also waits
before it saves. So `wait settled` is needed only at the start, after `quick` or after a timed `wait`. The editor
marks one that does nothing. Work that takes longer than 3 s needs a timed `wait`. A point is in the window's points,
from its top left, and the window starts at 1100 by 760.

| Step | What it does |
| --- | --- |
| `size <w> <h>` | Sets the size of the window in points. |
| `window fullscreen`, `window windowed` | Tells the editor whether the window is fullscreen. A windowed one on macOS leaves room for the traffic lights and has controls that follow its round corners. The shot draws neither the lights nor the corners. |
| `open <path>` | Opens the file at the path within the copy, as a click in the tree does. |
| `add <name>` | Adds a copy of the folder `<name>` next to the script to the window, as a second folder. |
| `wait settled`, `wait <duration>` | Runs frames until the editor settles, or for a duration such as `300ms` or `1.5s`. |
| `quick on`, `quick off` | Makes each later step that acts run one frame rather than wait for the editor to settle, or wait again. |
| `type "<text>"` | Types the text, where `\"` is a quote, `\\` a backslash and `\n` a new line. |
| `key <chord>` | Presses a chord such as `cmd+p`, `cmd+shift+p` or `escape`. |
| `at <x> <y> [hover]`, `at <x> <y> right` | Clicks a point of the window or moves the pointer there, or right-clicks it. |
| `drag <x> <y> <to-x> <to-y>` | Presses at a point, moves the pointer to the other and lets go there. |
| `scroll <dy>` | Turns the wheel under the pointer by that many points, down where it is positive. |
| `shot <name> "<caption>"` | Saves the window as `<name>.png` and notes its caption. The pointer and its hover show only after `at … hover`. |
