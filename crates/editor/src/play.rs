//! Plays a script through the whole editor headlessly and saves what it draws.
//!
//! The editor runs in egui_kittest's harness, rendered by wgpu at twice its points in one theme. The script
//! `NAME.play.ded` opens a copy of the folder `NAME` next to it. The copy is below `TMPDIR` and is removed at the end,
//! so that a run never touches a real file, session or window. A file that a step deletes goes to a folder next to the
//! copy, never to the Trash. The steps are listed in `shots/AGENTS.md`, and [`crate::drivers::ded::play`] reads them.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;

use crate::drivers::ded::play::{Press, Step, parse};
use crate::system::state::Store;
use crate::system::storage;
use crate::window::{Root, Settings};
use crate::workspace::FilePath;

/// The longest time that `wait settled` runs frames for.
const PATIENCE: Duration = Duration::from_secs(3);

/// The time that the editor must ask for no frame before it counts as settled.
const QUIET: Duration = Duration::from_millis(250);

/// The ending of a script's file name.
const EXTENSION: &str = ".play.ded";

/// The window's size in points, which `size` changes.
const SIZE: Vec2 = egui::vec2(1100.0, 760.0);

/// The radius in points of the corners of a macOS window that has no toolbar.
const CORNER_RADIUS: f32 = 16.0;

/// Plays the script at `script` in `theme`, saving its shots and their captions in `out`.
pub(crate) fn run(script: &Path, theme: &str, out: &Path) -> Result<()> {
    let text = std::fs::read_to_string(script)
        .with_context(|| format!("reading {}", FilePath::from(script)))?;
    let theme = match theme {
        "light" => egui::Theme::Light,
        "dark" => egui::Theme::Dark,
        other => bail!("the theme is light or dark, not {other:?}"),
    };
    let file_name = script.file_name().context("a script's file name")?.to_string_lossy();
    let name = file_name.strip_suffix(EXTENSION).unwrap_or(&file_name).to_owned();
    let fixture = script.with_file_name(&name);
    // The copy is named as its fixture is, inside a folder of the run's own, since the tree shows its name.
    let run_folder = std::env::temp_dir()
        .join(format!("ded-play-{name}-{theme:?}-{}", std::process::id()).to_lowercase());
    let (folder, stash) = (run_folder.join(&*name), run_folder.join("backup"));
    let _ = std::fs::remove_dir_all(&run_folder);
    // The editor's own files of the run go to the run's folder too, so that a script never touches the person's.
    crate::system::storage::redirect(run_folder.join("app"));
    copy(&fixture, &folder)?;
    let folder = dunce::canonicalize(&folder)?;
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", FilePath::from(out)))?;
    let played = drive(&text, &name, theme, &folder, &stash, out, &fixture);
    let _ = std::fs::remove_dir_all(&run_folder);
    played
}

/// Copies the folder `from` to `to`.
fn copy(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let Ok(entries) = std::fs::read_dir(from) else { return Ok(()) };
    for entry in entries {
        let entry = entry?;
        let target = to.join(entry.file_name());
        match entry.file_type()?.is_dir() {
            true => copy(&entry.path(), &target)?,
            false => _ = std::fs::copy(entry.path(), &target)?,
        }
    }
    Ok(())
}

fn drive(
    text: &str,
    name: &str,
    theme: egui::Theme,
    folder: &Path,
    stash: &Path,
    out: &Path,
    fixture: &Path,
) -> Result<()> {
    let builder = Harness::<Root>::builder()
        .with_size(SIZE)
        .with_pixels_per_point(2.0)
        .with_os(egui::os::OperatingSystem::Mac)
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(10_000)
        // A file can hold any character, so one that no font has draws a box, as it does in the window.
        .allow_missing_glyphs()
        .wgpu();
    let (opened, backups) = (folder.to_path_buf(), stash.to_path_buf());
    let trash = crate::system::trash::into_folder(
        &folder.parent().context("the run's folder")?.join(".trash"),
    );
    let mut harness = builder.build_eframe(move |cc| {
        // eframe gives the window this provider, which the harness does not.
        let fonts = egui_system_font_provider::SystemFontProvider::new();
        cc.egui_ctx.add_font_provider(std::sync::Arc::new(fonts));
        let mut app = Root::new(&cc.egui_ctx, vec![opened], backups);
        app.window.shared.platform.reveal = Box::new(|_| {});
        // The harness has no window to measure, so the corners are round once `window windowed` asks for one.
        app.window.shared.platform.corner_radius =
            |ctx| ctx.input(|i| i.viewport().fullscreen == Some(false)).then_some(CORNER_RADIUS);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let store = Store::open(&cc.egui_ctx, storage::settings(), deadline);
        app.window.shared.settings = Settings::new(store);
        app.window.shared.platform.trash = trash;
        app.extensions.containers.engine = Some(None);
        app
    });
    let pointer = Pos2::new(SIZE.x / 2.0, SIZE.y / 2.0);
    let mut player = Player {
        pointer,
        hovering: false,
        size: SIZE,
        quick: false,
        fixture: fixture.to_path_buf(),
    };
    let mut shots = format!("# {name}\n\n");
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // The app sets the system's theme as it starts, so the theme of the run is set again before each step.
        harness.ctx.set_theme(theme);
        let step = player.step(&mut harness, line, folder, out, &mut shots);
        if let Err(error) = step {
            if let Ok(image) = harness.render() {
                let _ = save(&image, &out.join("stopped.png"));
            }
            return Err(error.context(format!("line {}: {line}", number + 1)));
        }
    }
    std::fs::write(out.join("shots.md"), shots).context("writing shots.md")?;
    Ok(())
}

/// The pointer, the size of the window and the pace of the steps.
struct Player {
    pointer: Pos2,
    /// Whether the last `at` only moved the pointer.
    hovering: bool,
    size: Vec2,
    /// Whether a step that acts runs one frame rather than waiting for the editor to settle.
    quick: bool,
    /// The script's folder of files.
    fixture: PathBuf,
}

impl Player {
    /// Runs one frame when the player is quick, and otherwise runs frames until the editor settles.
    fn settle(&self, harness: &mut Harness<'_, Root>) {
        if self.quick { harness.step() } else { settle(harness) }
    }

    fn step(
        &mut self,
        harness: &mut Harness<'_, Root>,
        line: &str,
        folder: &Path,
        out: &Path,
        shots: &mut String,
    ) -> Result<()> {
        let step = parse(line).map_err(|fault| anyhow::anyhow!(fault.message))?;
        let Some(step) = step else { return Ok(()) };
        match step {
            Step::Size([w, h]) => {
                self.size = egui::vec2(w, h);
                harness.set_size(self.size);
                self.settle(harness);
            }
            Step::Window { fullscreen } => {
                let root = harness.input_mut().viewports.entry(egui::ViewportId::ROOT);
                root.or_default().fullscreen = Some(fullscreen);
                self.settle(harness);
            }
            Step::Open(rest) => {
                let path = folder.join(rest);
                let path = FilePath::from(path);
                let ctx = harness.ctx.clone();
                harness.state_mut().open(&ctx, &path, true);
                self.settle(harness);
            }
            Step::Wait(time) => match time {
                None => settle(harness),
                Some(time) => {
                    let start = Instant::now();
                    while start.elapsed() < time {
                        harness.step();
                        std::thread::sleep(Duration::from_millis(16));
                    }
                }
            },
            Step::Type(text) => {
                harness.event(Event::Text(text));
                self.settle(harness);
            }
            Step::Key(modifiers, key) => {
                // The platform sends ⌘X and ⌘C as the clipboard's events in place of their presses, and ⌘Q as a
                // request to close the window.
                match (modifiers.command, key) {
                    (true, Key::X) => harness.event(Event::Cut),
                    (true, Key::C) => harness.event(Event::Copy),
                    (true, Key::Q) => {
                        let root = harness.input_mut().viewports.entry(egui::ViewportId::ROOT);
                        root.or_default().events.push(egui::ViewportEvent::Close);
                    }
                    _ => harness.key_press_modifiers(modifiers, key),
                }
                self.settle(harness);
            }
            Step::At([x, y], press) => {
                self.pointer = Pos2::new(x, y);
                self.hovering = press.is_none();
                harness.hover_at(self.pointer);
                if let Some(press) = press {
                    // `at <x> <y> right` clicks the right button, as a menu of the place opens on.
                    let button = match press {
                        Press::Secondary => PointerButton::Secondary,
                        Press::Primary => PointerButton::Primary,
                    };
                    let press = |pressed| Event::PointerButton {
                        pos: self.pointer,
                        button,
                        pressed,
                        modifiers: Modifiers::NONE,
                    };
                    harness.event(press(true));
                    harness.step();
                    harness.event(press(false));
                }
                self.settle(harness);
            }
            Step::Drag([x, y, to_x, to_y]) => {
                // A frame for each step, so that egui sees the press, the move past its threshold and the release.
                let (from, to) = (Pos2::new(x, y), Pos2::new(to_x, to_y));
                let press = |pos, pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                harness.hover_at(from);
                harness.event(press(from, true));
                harness.step();
                for pos in [from + (to - from) / 2.0, to] {
                    harness.hover_at(pos);
                    harness.step();
                }
                harness.event(press(to, false));
                (self.pointer, self.hovering) = (to, true);
                self.settle(harness);
            }
            Step::Scroll(dy) => {
                harness.hover_at(self.pointer);
                harness.event(Event::MouseWheel {
                    source: egui::MouseWheelSource::Unknown,
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -dy),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                });
                self.settle(harness);
            }
            Step::Shot { name, caption } => {
                if !self.hovering {
                    harness.remove_cursor();
                }
                self.settle(harness);
                let image = harness.render().map_err(|e| anyhow::anyhow!("rendering: {e}"))?;
                save(&image, &out.join(format!("{name}.png")))?;
                writeln!(shots, "- `{name}.png`: {caption}")?;
            }
            Step::Quick(quick) => self.quick = quick,
            Step::Add(rest) => {
                let to = folder.parent().context("the run's folder")?.join(&rest);
                copy(&self.fixture.parent().context("the scripts' folder")?.join(&rest), &to)?;
                let ctx = harness.ctx.clone();
                harness.state_mut().add_folder(&ctx, &to);
                self.settle(harness);
            }
        }
        Ok(())
    }
}

/// Runs frames until the editor stays quiet for [`QUIET`] or [`PATIENCE`] runs out.
///
/// Work off the frame, such as reading a file, ends on its own thread, so time passes between the frames.
fn settle(harness: &mut Harness<'_, Root>) {
    let (start, mut quiet) = (Instant::now(), None::<Instant>);
    while start.elapsed() < PATIENCE {
        harness.step();
        let delay =
            harness.output().viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay);
        let asks = delay.is_some_and(|delay| delay < QUIET);
        match (asks, quiet) {
            (true, _) => quiet = None,
            (false, None) => quiet = Some(Instant::now()),
            (false, Some(since)) if since.elapsed() >= QUIET => return,
            (false, Some(_)) => {}
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// Writes `image` as a PNG at `path`.
fn save(image: &image::RgbaImage, path: &Path) -> Result<()> {
    image.save(path).with_context(|| format!("writing {}", FilePath::from(path)))
}

impl eframe::App for Root {
    /// Clears to nothing like the editor's own windows.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.frame(ui, Some(frame));
    }
}
