//! Keyboard shortcuts that run only while exactly their modifiers are down.
//!
//! egui's own matching ignores an extra Shift or Option, so that ⇧⌘S would save where ⌘S saves. A plain key such as
//! Enter or Tab keeps egui's matching, so that ⇧Enter still breaks a line.

use egui::{Event, InputState, Key, KeyboardShortcut, ModifierNames, Modifiers};

/// Consumes each press of `shortcut` this frame, and returns whether there was one.
pub fn consume(input: &mut InputState, shortcut: &KeyboardShortcut) -> bool {
    let before = input.events.len();
    input.events.retain(|event| {
        let Event::Key { key, pressed: true, modifiers, .. } = event else { return true };
        !matches(shortcut, *key, *modifiers)
    });
    input.events.len() < before
}

/// Whether a press of `key` with `modifiers` down is `shortcut`.
///
/// Each modifier must be down exactly when the shortcut names it, except Shift on a symbol's key. The symbol already
/// says whether Shift typed it, so ⌘+ matches ⇧⌘= on a US layout and the `+` key of a Swedish one.
pub fn matches(shortcut: &KeyboardShortcut, key: Key, modifiers: Modifiers) -> bool {
    let (pattern, key) = (shortcut.modifiers, typed(key, modifiers));
    let shift = pattern.shift || (symbol(key) && modifiers.shift);
    // egui lets Control pass beside Command, which is a key of its own on macOS.
    let control = pattern.ctrl || !(modifiers.ctrl && modifiers.mac_cmd);
    key == shortcut.logical_key
        && modifiers.matches_exact(Modifiers { shift, ..pattern })
        && control
}

/// Reads a chord such as `cmd+shift+p` where `cmd` is Control outside macOS and `cmd++` ends in `+`.
pub fn parse(text: &str) -> Result<KeyboardShortcut, Unread<'_>> {
    let (prefix, key) = match text.strip_suffix("++") {
        Some(prefix) => (prefix, "+"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let mut modifiers = Modifiers::NONE;
    for modifier in prefix.split('+').filter(|m| !m.is_empty()) {
        modifiers = modifiers.plus(match modifier.to_ascii_lowercase().as_str() {
            "cmd" | "command" => Modifiers::COMMAND,
            "ctrl" | "control" => Modifiers::CTRL,
            "alt" | "opt" | "option" => Modifiers::ALT,
            "shift" => Modifiers::SHIFT,
            _ => return Err(Unread::Modifier(modifier)),
        });
    }
    let alias_key =
        NAMES.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, key)| *key);
    let capital = || {
        let mut chars = key.chars();
        let first = chars.next()?.to_ascii_uppercase();
        Key::from_name(&format!("{first}{}", chars.as_str()))
    };
    let key = alias_key.or_else(|| Key::from_name(key)).or_else(capital).ok_or(Unread::Key(key))?;
    Ok(KeyboardShortcut::new(modifiers, key))
}

/// The part of a chord that [`parse`] could not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread<'a> {
    Modifier(&'a str),
    /// The last part, or empty where the chord ends with its modifiers.
    Key(&'a str),
}

/// The keys that have names in a chord other than egui's in lowercase.
const NAMES: [(&str, Key); 8] = [
    ("up", Key::ArrowUp),
    ("down", Key::ArrowDown),
    ("left", Key::ArrowLeft),
    ("right", Key::ArrowRight),
    ("pagedown", Key::PageDown),
    ("pageup", Key::PageUp),
    ("-", Key::Minus),
    ("+", Key::Plus),
];

/// Writes `shortcut` in the form that [`parse`] reads, such as `cmd+shift+p`.
pub fn text(shortcut: &KeyboardShortcut) -> String {
    let KeyboardShortcut { modifiers, logical_key } = *shortcut;
    let short_name = NAMES.iter().find(|(_, key)| *key == logical_key).map(|(name, _)| *name);
    let symbol = symbol(logical_key).then(|| logical_key.symbol_or_name());
    let key =
        short_name.or(symbol).map_or_else(|| logical_key.name().to_lowercase(), str::to_string);
    let prefixes = [
        (modifiers.command, "cmd+"),
        (modifiers.ctrl, "ctrl+"),
        (modifiers.alt, "alt+"),
        (modifiers.shift, "shift+"),
    ];
    prefixes.iter().filter(|(down, _)| *down).map(|(_, name)| *name).collect::<String>() + &key
}

/// Writes `shortcut` as the platform's menus do, such as `⇧⌘P` on macOS and `Ctrl+Shift+P` elsewhere.
pub fn label(shortcut: &KeyboardShortcut) -> String {
    let is_mac = cfg!(target_os = "macos");
    let names = if is_mac { ModifierNames::SYMBOLS } else { ModifierNames::NAMES };
    shortcut.format(&names, is_mac)
}

/// Reads the chord that `event` presses.
fn pressed(event: &Event) -> Option<KeyboardShortcut> {
    let chord = |modifiers, key| Some(KeyboardShortcut::new(modifiers, key));
    match event {
        Event::Key { key, pressed: true, modifiers: m, .. } => {
            let key = typed(*key, *m);
            let modifiers = Modifiers {
                command: m.command,
                // Control is the command key outside macOS.
                ctrl: m.ctrl && (m.mac_cmd || !m.command),
                alt: m.alt,
                // A symbol already says whether Shift typed it.
                shift: m.shift && !symbol(key),
                mac_cmd: false,
            };
            chord(modifiers, key)
        }
        Event::Cut => chord(Modifiers::COMMAND, Key::X),
        Event::Copy => chord(Modifiers::COMMAND, Key::C),
        Event::Paste(_) => chord(Modifiers::COMMAND, Key::V),
        _ => None,
    }
}

/// The mark of a frame on which a field waited for a chord.
const LISTENING: &str = "listening";

/// Consumes this frame's chords for a field that waits for one.
///
/// Shortcuts stay off for the next frame too, which handles them before it draws the field.
pub fn hear(ctx: &egui::Context) -> Vec<KeyboardShortcut> {
    crate::frame_mark::mark(ctx, LISTENING);
    ctx.input_mut(|i| {
        let chords = i.events.iter().filter_map(pressed).collect();
        i.events.retain(|event| pressed(event).is_none() && !matches!(event, Event::Text(_)));
        chords
    })
}

/// Whether a field waited for a chord on this frame or the last.
pub fn listening(ctx: &egui::Context) -> bool {
    crate::frame_mark::marked(ctx, LISTENING)
}

/// Whether a press of `shortcut` types or moves the caret, so that a command cannot have it.
pub fn types(shortcut: &KeyboardShortcut) -> bool {
    let name = shortcut.logical_key.name();
    let function = name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
    let m = shortcut.modifiers;
    !function && !(m.command || m.ctrl || m.alt)
}

/// The key that `key` types with `modifiers`.
fn typed(key: Key, modifiers: Modifiers) -> Key {
    if key == Key::Semicolon && modifiers.shift { Key::Colon } else { key }
}

/// Whether `key` is a symbol that the layout decides Shift for.
fn symbol(key: Key) -> bool {
    matches!(
        key,
        Key::Colon
            | Key::Comma
            | Key::Backslash
            | Key::Slash
            | Key::Pipe
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::OpenBracket
            | Key::CloseBracket
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
            | Key::Backtick
            | Key::Minus
            | Key::Period
            | Key::Plus
            | Key::Equals
            | Key::Semicolon
            | Key::Quote
    )
}

#[cfg(test)]
mod tests {
    use egui::{Key, Modifiers};

    use crate::*;

    #[test]
    fn a_chord_reads_its_modifiers_and_its_key_and_is_written_as_it_reads() {
        let chord = egui::KeyboardShortcut::new;
        let (cmd, ctrl) = (Modifiers::COMMAND, Modifiers::CTRL);
        assert_eq!(shortcut::parse("cmd+P"), Ok(chord(cmd, Key::P)));
        assert_eq!(shortcut::parse("ctrl+alt+Right").unwrap().logical_key, Key::ArrowRight);
        let unread = |text| shortcut::parse(text).unwrap_err();
        assert_eq!(unread("hyper+p"), shortcut::Unread::Modifier("hyper"));
        assert_eq!(
            (unread("cmd+"), unread("nope")),
            (shortcut::Unread::Key(""), shortcut::Unread::Key("nope"))
        );
        let chords = [
            "cmd+shift+p", "ctrl+g", "cmd+\\", "cmd+-", "cmd++", "cmd+:", "alt+f5",
            "cmd+ctrl+right", "cmd+backspace", "cmd+pagedown", "cmd+1",
        ];
        for text in chords {
            assert_eq!(shortcut::text(&shortcut::parse(text).unwrap()), text);
        }
        let mac = Modifiers::MAC_CMD | cmd;
        let press = |modifiers| testing::key(Key::P, modifiers);
        assert_eq!(super::pressed(&press(mac)), Some(chord(cmd, Key::P)));
        assert_eq!(
            super::pressed(&press(ctrl | cmd)),
            Some(chord(cmd, Key::P)),
            "Control outside macOS"
        );
        assert_eq!(super::pressed(&press(ctrl)), Some(chord(ctrl, Key::P)));
    }

    #[test]
    fn a_shortcut_takes_only_its_own_modifiers_except_the_shift_that_types_a_symbol() {
        let shortcut = egui::KeyboardShortcut::new;
        let save = shortcut(Modifiers::COMMAND, Key::S);
        let (mac, pc) =
            (Modifiers::MAC_CMD | Modifiers::COMMAND, Modifiers::CTRL | Modifiers::COMMAND);
        assert!(shortcut::matches(&save, Key::S, mac) && shortcut::matches(&save, Key::S, pc));
        for extra in [Modifiers::SHIFT, Modifiers::ALT, Modifiers::CTRL] {
            assert!(!shortcut::matches(&save, Key::S, mac | extra), "{extra:?}");
        }
        let palette = shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
        assert!(!shortcut::matches(&palette, Key::P, mac));
        let zoom = shortcut(Modifiers::COMMAND, Key::Plus);
        assert!(shortcut::matches(&zoom, Key::Plus, mac | Modifiers::SHIFT));
        assert!(!shortcut::matches(&zoom, Key::Plus, mac | Modifiers::ALT));
        let line = shortcut(Modifiers::COMMAND, Key::Colon);
        assert!(shortcut::matches(&line, Key::Semicolon, mac | Modifiers::SHIFT), "a US layout");
    }

    #[test]
    fn a_field_that_hears_a_chord_keeps_the_chord_from_the_commands_until_the_next_frame() {
        let ctx = egui::Context::default();
        let save = shortcut::parse("cmd+s").unwrap();
        let event = testing::key(Key::S, Modifiers::COMMAND);
        let frame = |events, hears: bool| {
            let input = egui::RawInput { events, ..egui::RawInput::default() };
            let (mut listening, mut chords) = (false, Vec::new());
            let _ = ctx.run_ui(input, |ui| {
                listening = shortcut::listening(ui.ctx());
                if hears {
                    chords = shortcut::hear(ui.ctx());
                    assert!(!ui.input_mut(|i| shortcut::consume(i, &save)));
                }
            });
            (listening, chords)
        };
        assert_eq!(frame(vec![event], true), (false, vec![save]));
        assert!(frame(Vec::new(), false).0 && !frame(Vec::new(), false).0);
    }

    #[test]
    fn a_window_that_moves_to_a_viewport_of_fewer_frames_keeps_its_commands() {
        let ctx = testing::context();
        let frame = |viewport, hears: bool| {
            let mut listening = false;
            testing::draw(&ctx, testing::input_in(viewport, egui::Vec2::ZERO, Vec::new()), |ui| {
                set_window_salt(ui.ctx(), 2);
                listening = shortcut::listening(ui.ctx());
                if hears {
                    shortcut::hear(ui.ctx());
                }
            });
            listening
        };
        let second = egui::ViewportId::from_hash_of("second");
        (0..10).for_each(|_| _ = frame(second, true));
        assert!(!frame(egui::ViewportId::ROOT, false), "no field in ROOT waited for a chord");
    }
}
