//! The scripts that the editor plays to take its shots.
//!
//! [`parse`] reads a line as a step, and the player in `crate::play` runs the step. [`lint`] marks the lines that
//! would stop a run. The lint also marks a `wait settled` that does nothing because a neighboring step already waits.

use std::ops::Range;
use std::time::Duration;

use egui::{Key, Modifiers};
use ropey::Rope;
use ui::code::{Completion, CompletionKind, Explanation, Severity};

use super::{completion, nearest, value_completions};
use crate::document::diagnostics::Diagnostic;
use crate::workspace::files::list_left_out;

/// The steps of a script.
pub(crate) const STEPS: &[&str] = &[
    "size", "window", "open", "add", "wait", "quick", "type", "key", "at", "drag", "scroll", "shot",
];

/// The name, the arguments and the effect of each step, for its completion.
const USAGE: &[(&str, &str, &str)] = &[
    ("size", "<w> <h>", "Sets the size of the window in points"),
    ("window", "fullscreen|windowed", "Turns full screen on or off"),
    ("open", "<path>", "Opens a file of the script’s folder"),
    ("add", "<folder>", "Adds a folder next to the script to the window"),
    ("wait", "settled|<time>", "Waits for the editor to settle, or for a time"),
    ("quick", "on|off", "Plays the steps without waiting after each"),
    ("type", "\"<text>\"", "Types a text"),
    ("key", "<chord>", "Presses a key with its modifiers"),
    ("at", "<x> <y> [right|hover]", "Clicks at a point"),
    ("drag", "<x> <y> <x> <y>", "Drags from a point to another"),
    ("scroll", "<points>", "Turns the wheel under the pointer"),
    ("shot", "<name> [\"<caption>\"]", "Saves what the window shows"),
];

/// One step of a script.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    /// Sets the size of the window in points.
    Size([f32; 2]),
    Window {
        fullscreen: bool,
    },
    /// Opens the file at the path within the copy of the script's folder.
    Open(String),
    /// Adds a copy of the folder of this name next to the script to the window.
    Add(String),
    /// Runs frames until the editor settles, or for a time where it is some.
    Wait(Option<Duration>),
    Quick(bool),
    /// Types the text, with its escapes already read.
    Type(String),
    Key(Modifiers, Key),
    /// Moves the pointer to a point and then presses there.
    At([f32; 2], Option<Press>),
    /// Drags from the first point to the second.
    Drag([f32; 4]),
    /// Turns the wheel under the pointer by that many points, down where it is positive.
    Scroll(f32),
    Shot {
        name: String,
        caption: String,
    },
}

/// The button that `at` clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    Primary,
    Secondary,
}

/// The reason that a line is not a step.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fault {
    pub message: String,
    /// The bytes of the line that the fault is about.
    pub span: Range<usize>,
    /// The step that a misspelled step most likely means.
    pub suggestion: Option<&'static str>,
}

/// Reads `line` as a step unless it is blank or a `#` comment.
pub(crate) fn parse(line: &str) -> Result<Option<Step>, Fault> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }
    let (verb, rest) = trimmed.split_once(char::is_whitespace).unwrap_or((trimmed, ""));
    let rest = rest.trim();
    // The arguments stand for the end of the line where there are none, so that a fault about them is still visible.
    let place = if rest.is_empty() { span(line, verb) } else { span(line, rest) };
    let fault = |message: String| Fault { message, span: place.clone(), suggestion: None };
    let step = match verb {
        "size" => Step::Size(numbers(line, rest, "size")?),
        "window" => match rest {
            "fullscreen" => Step::Window { fullscreen: true },
            "windowed" => Step::Window { fullscreen: false },
            _ => return Err(fault("Expected `fullscreen` or `windowed` after `window`".into())),
        },
        "open" | "add" if rest.is_empty() => {
            return Err(fault(format!("Missing path after `{verb}`")));
        }
        "open" => Step::Open(rest.into()),
        "add" => Step::Add(rest.into()),
        "wait" => match rest {
            "settled" => Step::Wait(None),
            text => Step::Wait(Some(duration(text).map_err(fault)?)),
        },
        "quick" => match rest {
            "on" => Step::Quick(true),
            "off" => Step::Quick(false),
            _ => return Err(fault("Expected `on` or `off` after `quick`".into())),
        },
        "type" => Step::Type(quoted(rest).map_err(fault)?),
        "key" => {
            let (modifiers, key) = chord(rest).map_err(fault)?;
            Step::Key(modifiers, key)
        }
        "at" => {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let press = match words.get(2) {
                None => Some(Press::Primary),
                Some(&"right") => Some(Press::Secondary),
                Some(&"hover") => None,
                Some(other) => {
                    let message = format!("Unknown option `{other}` after `at`");
                    return Err(Fault { message, span: span(line, other), suggestion: None });
                }
            };
            // The points are the arguments up to the end of the second word, as a slice of the line.
            let points = words.get(1).map_or(rest, |second| &rest[..span(rest, second).end]);
            Step::At(numbers(line, points, "at")?, press)
        }
        "drag" => Step::Drag(numbers(line, rest, "drag")?),
        "scroll" => {
            let [dy] = numbers(line, rest, "scroll")?;
            Step::Scroll(dy)
        }
        "shot" => {
            let (name, caption) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if name.is_empty() {
                return Err(fault("Missing name after `shot`".into()));
            }
            let caption = caption.trim();
            let caption = match caption.is_empty() {
                true => String::new(),
                false => quoted(caption)
                    .map_err(|message| Fault { span: span(line, caption), ..fault(message) })?,
            };
            Step::Shot { name: name.into(), caption }
        }
        _ => {
            let message = format!("Unknown step `{verb}`");
            return Err(Fault {
                message,
                span: span(line, verb),
                suggestion: nearest(verb, STEPS.iter().copied()),
            });
        }
    };
    Ok(Some(step))
}

/// Marks the lines that would stop a run and the `wait settled` steps that do nothing.
pub(crate) fn lint(_path: &str, lines: &[&str]) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    let mut steps = Vec::new();
    for (k, line) in lines.iter().enumerate() {
        match parse(line) {
            Ok(Some(step)) => steps.push((k, step)),
            Ok(None) => {}
            Err(fault) => {
                let help = fault.suggestion.map(|step| format!("Did you mean `{step}`?"));
                let why = Explanation {
                    headline: fault.message,
                    help,
                    chip: true,
                    ..Explanation::default()
                };
                found.push(mark(k, line, fault.span, Severity::Error, why));
            }
        }
    }
    let mut quick = false;
    for (i, (k, step)) in steps.iter().enumerate() {
        match step {
            Step::Quick(on) => quick = *on,
            Step::Wait(None) if !quick => {
                let before = i.checked_sub(1).and_then(|i| steps.get(i));
                let after = steps.get(i + 1).map(|(_, step)| step);
                let headline = if matches!(after, Some(Step::Shot { .. })) {
                    "Redundant `wait settled` before `shot`".to_string()
                } else if let Some((b, step)) = before.filter(|(_, step)| settles(step)) {
                    let verb = match step {
                        Step::Wait(_) => "wait settled",
                        _ => lines[*b].split_whitespace().next().unwrap_or_default(),
                    };
                    format!("Redundant `wait settled` after `{verb}`")
                } else {
                    continue;
                };
                let line = lines[*k];
                let help = "Use `wait 5s` when the editor needs more than 3 s";
                let why = Explanation {
                    headline,
                    help: Some(help.into()),
                    unused: true,
                    chip: true,
                    ..Explanation::default()
                };
                found.push(mark(*k, line, span(line, line.trim()), Severity::Warning, why));
            }
            _ => {}
        }
    }
    found.sort_by_key(|d| d.start);
    found
}

/// Offers the steps at the start of a line, and then the words and the files that its step takes.
pub(crate) fn complete(path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let line = String::from(text.slice(text.line_to_char(text.char_to_line(caret))..caret));
    let line = line.trim_start();
    if line.starts_with('#') {
        return Vec::new();
    }
    let mut before = line.split(' ').collect::<Vec<_>>();
    // The last word is the one being typed.
    before.pop();
    before.retain(|word| !word.is_empty());
    match before[..] {
        [] => {
            let step = |(step, usage, what): &(&str, &str, &str)| {
                completion(CompletionKind::Function, step, usage.to_string(), what)
            };
            USAGE.iter().map(step).collect()
        }
        ["window"] => value_completions(["fullscreen", "windowed"]),
        ["wait"] => value_completions(["settled"]),
        ["quick"] => value_completions(["on", "off"]),
        ["at", _, _] => value_completions(["right", "hover"]),
        ["open"] => files(path),
        _ => Vec::new(),
    }
}

/// Lists the files of the folder of the script at `path`.
fn files(path: &str) -> Vec<Completion> {
    let root = path.strip_suffix(".play.ded").unwrap_or(path);
    let listing = list_left_out(root.as_ref(), true, usize::MAX, &|| false).unwrap_or_default();
    let files = listing.files.iter().filter(|(_, ignored)| !ignored);
    value_completions(files.map(|(path, _)| &**path))
}

/// Whether `step` waits for the editor to settle when it ends.
fn settles(step: &Step) -> bool {
    match step {
        Step::Wait(time) => time.is_none(),
        Step::Quick(_) => false,
        _ => true,
    }
}

/// Marks the bytes `span` of the line `k`.
fn mark(
    k: usize,
    line: &str,
    span: Range<usize>,
    severity: Severity,
    why: Explanation,
) -> Diagnostic {
    let column = |byte: usize| line[..byte].chars().count();
    let (start, end) = ((k, column(span.start)), (k, column(span.end)));
    Diagnostic { start, end, severity, saved: false, why }
}

/// Locates the slice `part` within `line` by its bytes.
fn span(line: &str, part: &str) -> Range<usize> {
    let start = (part.as_ptr() as usize).saturating_sub(line.as_ptr() as usize).min(line.len());
    start..(start + part.len()).min(line.len())
}

/// Reads the `N` numbers of `text` that are separated by spaces.
fn numbers<const N: usize>(line: &str, text: &str, step: &str) -> Result<[f32; N], Fault> {
    let mut parsed = Vec::new();
    for word in text.split_whitespace() {
        let Ok(number) = word.parse::<f32>() else {
            let message = format!("Invalid number `{word}`");
            return Err(Fault { message, span: span(line, word), suggestion: None });
        };
        parsed.push(number);
    }
    parsed.try_into().map_err(|_: Vec<f32>| {
        let message = match N {
            1 => format!("Expected 1 number after `{step}`"),
            _ => format!("Expected {N} numbers after `{step}`"),
        };
        let place = if text.is_empty() { span(line, line.trim()) } else { span(line, text) };
        Fault { message, span: place, suggestion: None }
    })
}

/// The text between the double quotes of `text`.
pub(crate) fn quoted(text: &str) -> Result<String, String> {
    let inner = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).filter(|_| text.len() > 1);
    let inner = inner.ok_or_else(|| "Expected text in double quotes".to_string())?;
    let (mut out, mut chars) = (String::new(), inner.chars());
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some('"' | '\\')) => out.extend(chars.next()),
            ('\\', Some('n')) => {
                chars.next();
                out.push('\n');
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

/// A duration such as `300ms` or `1.5s`.
pub(crate) fn duration(text: &str) -> Result<Duration, String> {
    let refused = || format!("Invalid duration `{text}`");
    let (number, scale) = match text.strip_suffix("ms") {
        Some(number) => (number, 1e-3),
        None => (text.strip_suffix('s').ok_or_else(refused)?, 1.0),
    };
    let seconds = number.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0);
    Duration::try_from_secs_f64(seconds.ok_or_else(refused)? * scale).map_err(|_| refused())
}

/// Reads the modifiers and key of a chord such as `cmd+shift+p` or `escape`.
pub(crate) fn chord(text: &str) -> Result<(Modifiers, Key), String> {
    use ui::shortcut::Unread;
    let chord = ui::shortcut::parse(text).map_err(|unread| match unread {
        Unread::Modifier(name) => format!("Unknown modifier `{name}`"),
        Unread::Key("") if text.is_empty() => "Missing key after `key`".into(),
        Unread::Key("") => "Missing key after `+`".into(),
        Unread::Key(name) => format!("Unknown key `{name}`"),
    })?;
    // A press of the command key on macOS says both.
    let mac = if chord.modifiers.command { Modifiers::MAC_CMD } else { Modifiers::NONE };
    Ok((chord.modifiers | mac, chord.logical_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(line: &str) -> (String, &str, Option<&'static str>) {
        let fault = parse(line).expect_err(line);
        (fault.message, &line[fault.span], fault.suggestion)
    }

    #[test]
    fn a_line_is_offered_its_steps_and_then_what_its_step_takes() {
        let root = crate::testing::folder("play-complete", &[("demo/src/main.rs", "")]);
        let path = crate::workspace::FilePath::from(&*root.join("demo.play.ded"));
        let labels = |text: &str| {
            let found = complete(&path, &text.into(), text.chars().count());
            found.into_iter().map(|c| c.label).collect::<Vec<_>>()
        };
        assert_eq!(labels("size 1 2\n  s"), STEPS, "the list filters them by what is typed");
        assert!(USAGE.iter().map(|(step, ..)| step).eq(STEPS));
        assert_eq!(labels("at 1 2 h"), ["right", "hover"]);
        assert_eq!(labels("open "), ["src/main.rs"]);
        assert!(labels("# s").is_empty() && labels("size 1").is_empty());
    }

    #[test]
    fn a_blank_line_and_a_comment_are_not_steps() {
        assert_eq!(parse(""), Ok(None));
        assert_eq!(parse("   # a comment"), Ok(None));
    }

    #[test]
    fn each_step_reads_its_arguments() {
        let step = |line| parse(line).unwrap().unwrap();
        assert_eq!(step("size 800 600"), Step::Size([800.0, 600.0]));
        assert_eq!(step("window windowed"), Step::Window { fullscreen: false });
        assert_eq!(step("open src/a b.rs"), Step::Open("src/a b.rs".into()));
        assert_eq!(step("wait settled"), Step::Wait(None));
        assert_eq!(step("wait 300ms"), Step::Wait(Some(Duration::from_millis(300))));
        assert_eq!(step(r#"type "a\nb""#), Step::Type("a\nb".into()));
        assert_eq!(step("at 1 2"), Step::At([1.0, 2.0], Some(Press::Primary)));
        assert_eq!(step("at 1 2 right"), Step::At([1.0, 2.0], Some(Press::Secondary)));
        assert_eq!(step("at 1 2 hover"), Step::At([1.0, 2.0], None));
        assert_eq!(step("scroll -60"), Step::Scroll(-60.0));
        let shot = Step::Shot { name: "a".into(), caption: "A \"b\"".into() };
        assert_eq!(step(r#"shot a "A \"b\"""#), shot);
        assert_eq!(step("shot a"), Step::Shot { name: "a".into(), caption: String::new() });
    }

    #[test]
    fn a_misspelled_step_suggests_the_nearest_step() {
        assert_eq!(fault("  shoot a"), ("Unknown step `shoot`".into(), "shoot", Some("shot")));
        assert_eq!(fault("click 1 2"), ("Unknown step `click`".into(), "click", None));
    }

    #[test]
    fn a_fault_in_the_arguments_marks_the_word_that_it_is_about() {
        assert_eq!(fault("size 800 x").1, "x");
        assert_eq!(fault("size 800"), ("Expected 2 numbers after `size`".into(), "800", None));
        assert_eq!(fault("scroll").1, "scroll");
        assert_eq!(fault("at 1 2 left").1, "left");
        assert_eq!(fault("at 1 y right").1, "y");
        assert_eq!(fault("wait 3").1, "3");
        assert_eq!(fault("key hyper+p").0, "Unknown modifier `hyper`");
        assert_eq!(fault("key cmd+").0, "Missing key after `+`");
        assert_eq!(fault("type bare").0, "Expected text in double quotes");
        assert_eq!(fault("type \"").0, "Expected text in double quotes");
        assert_eq!(fault("shot a caption").1, "caption");
        assert_eq!(fault("open").0, "Missing path after `open`");
    }

    #[test]
    fn a_chord_is_its_modifiers_and_a_key_by_its_name() {
        let cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        assert_eq!(chord("cmd+p"), Ok((cmd, Key::P)));
        assert_eq!(chord("cmd+shift+p"), Ok((cmd | Modifiers::SHIFT, Key::P)));
        assert_eq!(chord("escape"), Ok((Modifiers::NONE, Key::Escape)));
        assert_eq!(chord("alt+down"), Ok((Modifiers::ALT, Key::ArrowDown)));
        assert!(chord("cmd+nosuchkey").is_err());
    }

    #[test]
    fn a_duration_is_in_milliseconds_or_seconds() {
        assert_eq!(duration("300ms"), Ok(Duration::from_millis(300)));
        assert_eq!(duration("1.5s"), Ok(Duration::from_millis(1500)));
        assert!(duration("-1s").is_err());
    }

    #[test]
    fn a_duration_too_long_to_hold_is_refused() {
        assert_eq!(duration("1e300s"), Err("Invalid duration `1e300s`".into()));
        assert!(duration("99999999999999999999999ms").is_err());
    }

    #[test]
    fn a_lint_marks_each_faulty_line_by_its_columns() {
        let found = lint("a.play.ded", &["# ok", "wait settled", "  shoot a", "size é x"]);
        let places: Vec<_> = found.iter().map(|d| (d.start, d.end)).collect();
        assert_eq!(places, [((2, 2), (2, 7)), ((3, 5), (3, 6))]);
        assert_eq!(found[0].why.help.as_deref(), Some("Did you mean `shot`?"));
        assert!(found.iter().all(|d| d.why.chip && d.severity == Severity::Error));
    }

    fn idle_waits(lines: &[&str]) -> Vec<(usize, Severity, bool)> {
        let found = lint("a.play.ded", lines);
        found.iter().map(|d| (d.start.0, d.severity, d.why.unused)).collect()
    }

    #[test]
    fn a_wait_settled_after_a_step_that_settles_is_a_faint_warning() {
        let lines = ["open a.md", "# a comment", "wait settled", "at 1 2"];
        assert_eq!(idle_waits(&lines), [(2, Severity::Warning, true)]);
        let found = lint("a.play.ded", &lines);
        assert_eq!((found[0].start, found[0].end), ((2, 0), (2, 12)));
        assert_eq!(found[0].why.headline, "Redundant `wait settled` after `open`");
        let found = lint("a.play.ded", &["wait settled", "wait settled", "at 1 2"]);
        assert_eq!(found[0].why.headline, "Redundant `wait settled` after `wait settled`");
    }

    #[test]
    fn a_wait_settled_before_a_shot_is_a_warning() {
        let found = lint("a.play.ded", &["wait 1s", "wait settled", "shot a"]);
        let headlines: Vec<_> = found.iter().map(|d| d.why.headline.as_str()).collect();
        assert_eq!(headlines, ["Redundant `wait settled` before `shot`"]);
    }

    #[test]
    fn a_wait_settled_that_settles_is_not_marked() {
        assert!(idle_waits(&["wait settled", "at 1 2"]).is_empty());
        assert!(idle_waits(&["open a.md", "wait 1s", "wait settled", "at 1 2"]).is_empty());
        assert!(idle_waits(&["quick on", "at 1 2", "wait settled", "shot a"]).is_empty());
        assert!(
            idle_waits(&["quick on", "at 1 2", "quick off", "wait settled", "at 3 4"]).is_empty()
        );
    }

    #[test]
    fn every_step_is_colored_as_a_keyword() {
        for step in STEPS {
            let mut syntax =
                crate::document::Syntax::from_kind(Some(crate::filetype::Kind::DedPlay));
            let colors = crate::testing::colors(&mut syntax, step);
            assert_eq!(colors.first(), Some(&(*step, lex::Token::Keyword)), "{step}");
        }
    }

    #[test]
    fn every_script_in_shots_is_not_marked() {
        let shots = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shots");
        for entry in std::fs::read_dir(&shots).unwrap() {
            let path = entry.unwrap().path();
            if !crate::workspace::FilePath::from(&*path).ends_with(".play.ded") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let found = lint("", &lines);
            let headlines: Vec<_> =
                found.iter().map(|d| (d.start.0 + 1, &d.why.headline)).collect();
            assert!(
                headlines.is_empty(),
                "{}: {headlines:?}",
                crate::workspace::FilePath::from(&*path)
            );
        }
    }
}
