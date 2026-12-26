//! The editor's mascot that now and then climbs onto the top of the tree.
//!
//! - The mascot never comes out on the first day, and only after [`crate::system::state::READY_USE`] of use.
//! - The mascot is then due once between one and ten days later, and about once a week after each showing.
//! - At Hallowtide, from 31 October to 2 November, the mascot is due daily once the use is enough.
//! - On a day that the mascot is due, the mascot comes out some minutes into the use of a window in front.

use std::f32::consts::TAU;
use std::hash::{BuildHasher, Hasher};

use egui::{Rect, Sense, TextureHandle, TextureOptions, Ui, pos2, vec2};

use crate::features::files::mark::{self, Place, Pose};
use crate::system::season::{self, Day, now};
use crate::system::state::{Store, Usage, Use};

const MINUTE: u64 = 60;
const DAY: u64 = 24 * 60 * MINUTE;

/// The longest gap between two inputs that counts as use, so that an idle window counts for no more than this.
const GAP: f64 = 5.0 * 60.0;

/// The seconds of use between the notes of the use to the file.
const NOTE_EVERY: f64 = 60.0;

/// The range of the seconds after the use is first enough until the mascot comes out the first time.
const FIRST: (u64, u64) = (DAY, 10 * DAY);

/// The range of the seconds after the mascot comes out until it comes out again.
const AGAIN: (u64, u64) = (5 * DAY, 9 * DAY);

/// The range of the seconds of use of a window before a due mascot comes out.
const WAIT: (u64, u64) = (5 * MINUTE, 20 * MINUTE);

/// The seconds that the mascot stays out without a click.
const STAY: f64 = 60.0 * 60.0;

/// The rapid clicks in a row that make the mascot vanish in a puff of smoke.
const POOF_CLICKS: u32 = 4;

/// The longest gap in seconds between two clicks that count as rapid.
const RAPID: f64 = 0.5;

/// The words that call the mascot out at once where they are typed into the filter or the palette.
pub(crate) const CALL: &str = "boo!";

/// The seconds that the filter takes to make room for the mascot.
const ROOM: f32 = 0.25;

/// An act of the mascot.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Climb,
    Sit,
    Wave,
    Leave,
    /// The mascot is gone at once, and a puff of smoke clears where it was.
    Poof,
}

impl Act {
    fn seconds(self) -> f64 {
        match self {
            Act::Climb => 1.9,
            Act::Sit => f64::INFINITY,
            Act::Wave => 2.3,
            Act::Leave => 1.4,
            Act::Poof => 0.55,
        }
    }
}

/// The mascot while it is out.
#[derive(Clone, Copy, Debug)]
struct Out {
    act: Act,
    /// When on egui's clock the act started.
    since: f64,
    /// When on egui's clock the mascot came out.
    from: f64,
    waved: bool,
    /// The rapid clicks in a row up to the last click.
    clicks: u32,
    /// When on egui's clock the last click came.
    clicked: f64,
}

impl Out {
    /// Starts the act that a click at `time` calls for.
    ///
    /// A first click on the mascot as it sits makes the mascot wave, and the next makes the mascot climb down. The last
    /// of [`POOF_CLICKS`] rapid clicks makes the mascot vanish during any act.
    fn click(&mut self, time: f64) {
        self.clicks = if time - self.clicked <= RAPID { self.clicks + 1 } else { 1 };
        self.clicked = time;
        let act = match self.act {
            Act::Poof => return,
            _ if self.clicks >= POOF_CLICKS => Act::Poof,
            Act::Sit if self.waved => Act::Leave,
            Act::Sit => Act::Wave,
            Act::Climb | Act::Wave | Act::Leave => return,
        };
        (self.act, self.since, self.waved) = (act, time, true);
    }
}

/// The time between inputs that a window counts while it is in front.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    /// The seconds of use of this run.
    pub(crate) seconds: f64,
    /// When on egui's clock the last input came, while the window was in front.
    last: Option<f64>,
}

impl Tally {
    /// Counts the time since the last input up to `time`, at most [`GAP`], where an input came or the window left.
    pub(crate) fn step(&mut self, time: f64, front: bool, input: bool) {
        if front && !input {
            return;
        }
        if let Some(last) = self.last.take() {
            self.seconds += (time - last).clamp(0.0, GAP);
        }
        self.last = front.then_some(time);
    }
}

/// What a picture of the mascot is drawn from.
type Drawn = (f32, f32, Pose, Option<f32>);

/// The mascot and the use that decides when it comes out.
pub(crate) struct Skeleton {
    usage: Store<Usage>,
    /// The id of this run in the usage.
    run: u64,
    tally: Tally,
    /// The seconds of use that were last noted to the file.
    noted: f64,
    /// The seconds of use of this run once the mascot was found due, and that it waits for after.
    due: Option<(f64, f64)>,
    random: Random,
    out: Option<Out>,
    /// The local day and its end and start in seconds since the Unix epoch.
    today: Option<(Day, u64, u64)>,
    /// The picture of the last pose drawn.
    picture: Option<(Drawn, TextureHandle)>,
    front: bool,
    /// Whether the preference `suppress.mascot` keeps the mascot away.
    suppressed: bool,
}

impl Default for Skeleton {
    fn default() -> Skeleton {
        Skeleton::new(Store::default())
    }
}

impl Skeleton {
    /// Notes this run in `usage` as the first where none is noted, and draws an id for the run.
    pub(crate) fn new(mut usage: Store<Usage>) -> Skeleton {
        if usage.state().first.is_none() {
            usage.change(Use::Launched(now()));
        }
        let mut random = Random::new();
        let run = random.next();
        let (tally, noted, due, out, picture, front) =
            (Tally::default(), 0.0, None, None, None, true);
        let suppressed = false;
        Skeleton {
            usage,
            run,
            tally,
            noted,
            due,
            random,
            out,
            today: None,
            picture,
            front,
            suppressed,
        }
    }

    /// Counts the use of the window this frame, and notes the use to the file after each minute of use.
    ///
    /// A mascot that is out goes at once where it is `suppressed`.
    pub(crate) fn reconcile(&mut self, ctx: &egui::Context, suppressed: bool) {
        self.suppressed = suppressed;
        if suppressed {
            (self.out, self.due) = (None, None);
        }
        let (time, front, input) = ctx.input(|i| {
            let front = i.viewport().focused.unwrap_or(true);
            (i.time, front, i.events.iter().any(is_input))
        });
        self.usage.poll();
        // The usage is read again as the window comes to the front, since another window may have shown the mascot.
        if front && !self.front {
            self.usage.refresh();
        }
        self.front = front;
        self.tally.step(time, front, input);
        if self.tally.seconds - self.noted >= NOTE_EVERY {
            self.note();
        }
    }

    /// Notes the use of this run to the file.
    fn note(&mut self) {
        self.noted = self.tally.seconds;
        let delay = self.random.between(FIRST);
        let (run, seconds, at) = (self.run, self.tally.seconds as u64, now());
        self.usage.change(Use::Used { run, seconds, at, delay });
    }

    /// Notes the last of the use and writes it.
    pub(crate) fn flush(&mut self, deadline: std::time::Instant) {
        if self.tally.seconds > self.noted && self.usage.state().ready.is_none() {
            self.note();
        }
        self.usage.flush(deadline);
    }

    pub(crate) fn suppressed(&self) -> bool {
        self.suppressed
    }

    #[cfg(test)]
    pub(crate) fn is_out(&self) -> bool {
        self.out.is_some()
    }

    /// Calls the mascot out now unless it is out.
    pub(crate) fn call(&mut self, time: f64) {
        if self.out.is_none() && !self.suppressed {
            self.out = Some(Out {
                act: Act::Climb,
                since: time + f64::from(ROOM),
                from: time,
                waved: false,
                clicks: 0,
                clicked: time,
            });
        }
    }

    /// Brings the mascot out once the front window has been used long enough.
    ///
    /// The mascot moves on to its next act where the act is over.
    pub(crate) fn update(&mut self, ui: &Ui) {
        if self.suppressed {
            return;
        }
        let (time, front) = ui.input(|i| (i.time, i.viewport().focused.unwrap_or(true)));
        let at = now();
        if self.today.is_none_or(|(_, ends, _)| at >= ends) {
            let (day, left) = season::day_at(at);
            self.today = Some((day, at + left, at + left - DAY));
        }
        let reason =
            self.today.and_then(|(day, _, starts)| reason(self.usage.state(), at, day, starts));
        if reason.is_none() {
            self.due = None;
        } else if self.out.is_none() {
            let seconds = self.tally.seconds;
            let (since, wait) =
                *self.due.get_or_insert_with(|| (seconds, self.random.between(WAIT) as f64));
            if front && seconds - since >= wait {
                let next = at + self.random.between(AGAIN);
                self.usage.change(match reason {
                    Some(Reason::Hallowtide) => Use::Haunted(at),
                    _ => Use::Shown { at, next },
                });
                self.call(time);
            }
        }
        let Some(out) = &mut self.out else { return };
        if time - out.since >= out.act.seconds() {
            match out.act {
                Act::Climb | Act::Wave => *out = Out { act: Act::Sit, since: time, ..*out },
                Act::Leave | Act::Poof => self.out = None,
                Act::Sit => {}
            }
        }
        if let Some(out) = &mut self.out
            && out.act == Act::Sit
            && time - out.from >= STAY
        {
            *out = Out { act: Act::Leave, since: time, ..*out };
        }
    }

    /// Measures the width of the mascot at rest, for a filter that is `clear` of the window's buttons.
    pub(crate) fn width(ui: &Ui, clear: bool) -> f32 {
        mark::width(mark::height(ui, clear))
    }

    /// Measures the room that the mascot takes before the sidebar toggle.
    ///
    /// The room opens before the mascot climbs up, and closes after the mascot climbs down.
    pub(crate) fn room(&self, ui: &Ui) -> f32 {
        // A gap before the mascot and two after it, which part it from the toggle.
        let width = Skeleton::width(ui, false).ceil() + ui::theme(ui).gap * 3.0;
        let open = self.out.is_some();
        ui.ctx().animate_value_with_time(
            ui::window_id(ui.ctx(), "skeleton-room"),
            if open { width } else { 0.0 },
            ROOM,
        )
    }

    /// Draws the mascot standing on the band's floor at `middle`.
    ///
    /// The floor is that of a filter at the pane's `top` that is `clear` of the window's buttons.
    pub(crate) fn draw(&mut self, ui: &Ui, middle: f32, top: f32, clear: bool) {
        let Some(out) = &mut self.out else { return };
        let time = ui.input(|i| i.time);
        let height = mark::height(ui, clear);
        let width = mark::width(height);
        let ledge = top + ui::band::band_floor(ui, clear);
        let rest = Rect::from_min_size(
            pos2(middle - width / 2.0, mark::top(height, ledge)),
            vec2(width, height),
        );
        let click = ui.interact(rest, egui::Id::unique("skeleton"), Sense::click());
        if click.clicked() {
            out.click(time);
        }
        let out = *out;
        // A light ground takes the subtle grey, because the near black of its text makes the mascot too heavy.
        let visuals = ui.visuals();
        let tint =
            if visuals.dark_mode { visuals.strong_text_color() } else { ui::theme(ui).subtle };
        if out.act == Act::Poof {
            let share = ((time - out.since) / out.act.seconds()) as f32;
            for (center, radius) in puffs(share) {
                let center = rest.center() + center * height;
                ui.painter().circle_filled(center, radius * height, tint);
            }
            ui.ctx().request_repaint();
            return;
        }
        let pose = pose(out.act, (time - out.since) as f32);
        let scale = ui.ctx().pixels_per_point();
        // The picture lies on whole pixels, so that the cut at the top of the hairline falls on a row of pixels.
        let (_, offset) = mark::frame(height);
        let min = ((rest.min - offset).to_vec2() * scale).round() / scale;
        // The skull goes behind the line only as the mascot climbs and leaves, so that the teeth of a wave stay whole.
        let tucked = matches!(out.act, Act::Climb | Act::Leave);
        let line = tucked.then(|| ((ledge - 0.5 - min.y) * scale).round());
        let drawn = (height, scale, pose, line);
        let picture = match self.picture.take() {
            Some((at, texture)) if at == drawn => texture,
            Some((_, mut texture)) => {
                texture.set(mark::raster(height, scale, &pose, line), TextureOptions::LINEAR);
                texture
            }
            None => ui.ctx().load_texture(
                "skeleton",
                mark::raster(height, scale, &pose, line),
                TextureOptions::LINEAR,
            ),
        };
        let size = vec2(picture.resolution()[0] as f32, picture.resolution()[1] as f32) / scale;
        let rect = Rect::from_min_size(min.to_pos2(), size);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(picture.id(), rect, uv, tint);
        self.picture = Some((drawn, picture));
        match out.act {
            Act::Sit => {
                ui.ctx().request_repaint_after_secs((STAY - (time - out.from)).max(0.0) as f32)
            }
            _ => ui.ctx().request_repaint(),
        }
    }
}

/// The reason that the mascot is due.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reason {
    /// The time that the usage drew for the mascot has come.
    Drawn,
    /// The day is in Hallowtide, and the mascot has not come out that day.
    Hallowtide,
}

/// Decides why the mascot is due at `at`.
fn reason(usage: &Usage, at: u64, today: Day, starts: u64) -> Option<Reason> {
    if usage.due.is_some_and(|due| due <= at) {
        return Some(Reason::Drawn);
    }
    let seen = usage.shown.is_some_and(|last| last >= starts);
    (usage.ready.is_some() && today.is_hallowtide() && !seen).then_some(Reason::Hallowtide)
}

/// Whether `event` comes from the person at the window.
fn is_input(event: &egui::Event) -> bool {
    use egui::Event::*;
    matches!(
        event,
        Key { .. }
            | Text(_)
            | Paste(_)
            | Copy
            | Cut
            | PointerMoved(_)
            | PointerButton { .. }
            | MouseWheel { .. }
            | Zoom(_)
    )
}

/// Poses the mascot `t` seconds into `act`.
fn pose(act: Act, t: f32) -> Pose {
    // A part out of sight is moved down behind the line, or past the foot of the picture, which cuts it off.
    const PAW_DOWN: f32 = 170.0;
    const PAW_HOP: f32 = 45.0;
    const SKULL_DOWN: f32 = 600.0;
    let along = |start: f32, length: f32| ((t - start) / length).clamp(0.0, 1.0);
    let down = |share: f32, depth: f32| Place { shift: vec2(0.0, share * depth), turn: 0.0 };
    match act {
        Act::Sit | Act::Poof => Pose::default(),
        // The mascot is shy, so the paws creep up one at a time and the skull peeks over the line with a tilt before it
        // rises the rest of the way.
        Act::Climb => {
            let (peek, rise) = (smooth(along(0.6, 0.55)), smooth(along(1.35, 0.45)));
            Pose {
                paws: [
                    down(1.0 - cubic_out(along(0.0, 0.45)), PAW_DOWN),
                    down(1.0 - cubic_out(along(0.25, 0.45)), PAW_DOWN),
                ],
                skull: Place {
                    shift: vec2(0.0, (1.0 - 0.75 * peek - 0.25 * rise) * SKULL_DOWN),
                    turn: -0.06 * (peek - rise),
                },
            }
        }
        // The left paw gives a small wave low at the side, since the filter leaves room there, and the skull dips
        // and leans after it.
        Act::Wave => {
            let lift = smooth(along(0.0, 0.35)) - smooth(along(1.9, 0.4));
            let swing = (TAU * 1.4 * (t - 0.35).max(0.0)).sin();
            let paw =
                Place { shift: vec2(-70.0, -100.0) * lift, turn: lift * (-0.15 + 0.16 * swing) };
            let skull = Place { shift: vec2(0.0, 12.0) * lift, turn: -0.08 * lift };
            Pose { paws: [paw, Place::default()], skull }
        }
        // The skull sinks out of sight slowly, and then each paw lifts a little before it lets go and drops.
        Act::Leave => {
            let hop = |start: f32| {
                let (lift, drop) =
                    (cubic_out(along(start, 0.18)), smooth(along(start + 0.18, 0.3)));
                Place { shift: vec2(0.0, (PAW_HOP + PAW_DOWN) * drop - PAW_HOP * lift), turn: 0.0 }
            };
            Pose { skull: down(smooth(along(0.0, 0.7)), SKULL_DOWN), paws: [hop(0.9), hop(0.72)] }
        }
    }
}

/// Scatters the puffs of smoke for the `share` of the poof that is over.
///
/// A puff is a center and a radius in heights of the mascot, and the center is relative to the mascot's middle.
fn puffs(share: f32) -> impl Iterator<Item = (egui::Vec2, f32)> {
    const COUNT: usize = 9;
    let share = share.clamp(0.0, 1.0);
    let spread = cubic_out(share);
    (0..COUNT).map(move |k| {
        // Every third puff is large and stays near the middle, and the others fly farther and clear sooner.
        let (reach, size, life) = [(0.4, 0.34, 1.0), (0.75, 0.24, 0.8), (0.95, 0.17, 0.65)][k % 3];
        let away = egui::Vec2::angled(TAU * k as f32 / COUNT as f32 - 0.4);
        let center = away * vec2(1.15, 0.8) * reach * (0.35 + 0.65 * spread);
        let rise = vec2(0.0, -0.15 * share);
        (center + rise, size * (1.0 - smooth((share / life).min(1.0))))
    })
}

/// Eases `x` in and out.
fn smooth(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// Eases `x` out, slow at the end.
fn cubic_out(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}

/// A small generator of random numbers.
struct Random(u64);

impl Random {
    fn new() -> Random {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(now());
        Random(hasher.finish())
    }

    /// Draws the next number, by SplitMix64.
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Draws a number from `low` up to and including `high`.
    fn between(&mut self, (low, high): (u64, u64)) -> u64 {
        low + self.next() % (high - low + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_between_inputs_counts_at_most_five_minutes_and_a_window_behind_counts_none() {
        let mut tally = Tally::default();
        tally.step(0.0, true, true);
        tally.step(100.0, true, true);
        tally.step(100.0 + 3600.0, true, true);
        assert_eq!(tally.seconds, 100.0 + GAP);
        tally.step(4000.0, false, false);
        assert_eq!(tally.seconds, 400.0 + GAP);
        tally.step(9000.0, false, true);
        tally.step(9010.0, true, false);
        assert_eq!(tally.seconds, 400.0 + GAP);
        tally.step(9020.0, true, true);
        tally.step(9030.0, true, true);
        assert_eq!(tally.seconds, 410.0 + GAP);
    }

    #[test]
    fn a_suppressed_mascot_leaves_at_once_and_ignores_a_call() {
        let (mut skeleton, ctx) = (Skeleton::default(), egui::Context::default());
        skeleton.call(0.0);
        assert!(skeleton.out.is_some());
        skeleton.reconcile(&ctx, true);
        assert!(skeleton.out.is_none());
        skeleton.call(1.0);
        assert!(skeleton.out.is_none());
        skeleton.reconcile(&ctx, false);
        skeleton.call(2.0);
        assert!(skeleton.out.is_some());
    }

    #[test]
    fn four_rapid_clicks_make_the_mascot_vanish_during_any_act() {
        for act in [Act::Climb, Act::Sit, Act::Wave, Act::Leave] {
            for waved in [false, true] {
                let mut out = Out { act, since: 0.0, from: 0.0, waved, clicks: 0, clicked: 0.0 };
                (1..4).for_each(|k| out.click(f64::from(k) * 0.2));
                assert_ne!(out.act, Act::Poof);
                out.click(1.0);
                assert_eq!((out.act, out.since), (Act::Poof, 1.0));
                out.click(1.2);
                assert_eq!((out.act, out.since), (Act::Poof, 1.0));
            }
        }
    }

    #[test]
    fn slow_clicks_make_the_mascot_wave_and_then_leave() {
        let (from, waved) = (0.0, false);
        let mut out = Out { act: Act::Sit, since: 0.0, from, waved, clicks: 0, clicked: 0.0 };
        (1..=5).for_each(|k| out.click(f64::from(k)));
        assert_eq!((out.act, out.since), (Act::Wave, 1.0));
        out.act = Act::Sit;
        out.click(6.0);
        assert_eq!(out.act, Act::Leave);
    }

    #[test]
    fn the_smoke_has_cleared_at_the_end_of_a_poof() {
        assert!(puffs(0.0).all(|(_, radius)| radius > 0.0));
        assert!(puffs(1.0).all(|(_, radius)| radius == 0.0));
    }

    #[test]
    fn the_mascot_is_due_daily_at_hallowtide_once_the_use_is_enough() {
        let (eve, spring) =
            (Day { year: 2026, month: 10, day: 31 }, Day { year: 2026, month: 4, day: 1 });
        let (starts, at) = (100 * DAY, 100 * DAY + 3600);
        let ready = Usage {
            ready: Some(starts - 30 * DAY),
            due: Some(starts + 5 * DAY),
            ..Usage::default()
        };
        assert_eq!(reason(&Usage::default(), at, eve, starts), None);
        assert_eq!(reason(&ready, at, eve, starts), Some(Reason::Hallowtide));
        assert_eq!(reason(&ready, at, spring, starts), None);
        let yesterday = Usage { shown: Some(starts - 60), ..ready.clone() };
        assert_eq!(reason(&yesterday, at, eve, starts), Some(Reason::Hallowtide));
        let today = Usage { shown: Some(starts + 60), ..ready.clone() };
        assert_eq!(reason(&today, at, eve, starts), None);
        let drawn = Usage { due: Some(at), ..today };
        assert_eq!(reason(&drawn, at, spring, starts), Some(Reason::Drawn));
    }

    #[test]
    fn each_draw_falls_within_its_range() {
        let mut random = Random(7);
        for _ in 0..10_000 {
            assert!((FIRST.0..=FIRST.1).contains(&random.between(FIRST)));
            assert!((AGAIN.0..=AGAIN.1).contains(&random.between(AGAIN)));
        }
    }

    #[test]
    fn the_mascot_rests_at_the_end_of_each_act_and_is_out_of_sight_before_it_climbs() {
        assert_eq!(pose(Act::Climb, Act::Climb.seconds() as f32), Pose::default());
        assert_eq!(pose(Act::Wave, Act::Wave.seconds() as f32), Pose::default());
        let hidden = pose(Act::Climb, 0.0);
        assert!(
            hidden.skull.shift.y >= 566.0 && hidden.paws.iter().all(|paw| paw.shift.y >= 101.0)
        );
        let gone = pose(Act::Leave, Act::Leave.seconds() as f32);
        assert_eq!(gone, hidden);
    }
}
