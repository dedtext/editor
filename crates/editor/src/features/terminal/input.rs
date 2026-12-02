//! The bytes that a key or the pointer sends to the app in a terminal.

use egui::{Event, Key, Modifiers};
use vte::ansi::KeyboardModes;

use super::screen::Encoding;

/// The modes of the app that change the bytes of a key.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Keys {
    /// The application keys of the cursor (DECCKM).
    pub(crate) cursor: bool,
    /// The flags of the kitty keyboard protocol.
    pub(crate) kitty: KeyboardModes,
}

/// Encodes `modifiers` and ⌥ if `alt` for an escape.
///
/// The value is one more than the sum of shift 1, alt 2, ctrl 4 and super 8.
fn value(modifiers: Modifiers, alt: bool) -> u8 {
    1 + u8::from(modifiers.shift) + 2 * u8::from(alt) + 4 * u8::from(modifiers.ctrl)
}

/// Encodes `key` pressed with `modifiers`.
///
/// `meta` says whether ⌥ sends `Esc` before the key.
/// It is none for a key that types its character, which the text of the press sends instead, and for a chord with ⌘,
/// which stays the editor's.
pub(crate) fn key(key: Key, modifiers: Modifiers, meta: bool, keys: Keys) -> Option<Vec<u8>> {
    if modifiers.mac_cmd {
        return line_edit(key, modifiers);
    }
    let meta = meta && modifiers.alt;
    if !keys.kitty.is_empty()
        && let Some(bytes) = kitty(key, modifiers, meta, keys)
    {
        return Some(bytes);
    }
    // ⌥ types no character with a key that types none, so it counts as a modifier of that key.
    let m = value(modifiers, modifiers.alt);
    let modified = m > 1;
    // ⌥← and ⌥→ move by a word as in the terminals of macOS, unless the app asks for the kitty protocol.
    let word = cfg!(target_os = "macos")
        && keys.kitty.is_empty()
        && modifiers.alt
        && !modifiers.shift
        && !modifiers.ctrl;
    let csi = |end: &str| match modified {
        true => format!("\x1b[1;{m}{end}"),
        false if keys.cursor => format!("\x1bO{end}"),
        false => format!("\x1b[{end}"),
    };
    let tilde = |code: u8| match modified {
        true => format!("\x1b[{code};{m}~"),
        false => format!("\x1b[{code}~"),
    };
    let function = |end: &str| match modified {
        true => format!("\x1b[1;{m}{end}"),
        false => format!("\x1bO{end}"),
    };
    let escaped = |bytes: &[u8], escape: bool| {
        let mut out = if escape { vec![0x1b] } else { Vec::new() };
        out.extend_from_slice(bytes);
        out
    };
    let text = match key {
        Key::ArrowUp => csi("A"),
        Key::ArrowDown => csi("B"),
        Key::ArrowRight if word => "\x1bf".into(),
        Key::ArrowLeft if word => "\x1bb".into(),
        Key::ArrowRight => csi("C"),
        Key::ArrowLeft => csi("D"),
        Key::Home => csi("H"),
        Key::End => csi("F"),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function("P"),
        Key::F2 => function("Q"),
        Key::F3 => function("R"),
        Key::F4 => function("S"),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        Key::Enter => return Some(escaped(b"\r", meta)),
        Key::Tab if modifiers.shift => "\x1b[Z".into(),
        Key::Tab => return Some(escaped(b"\t", meta)),
        // ⌥⌫ deletes a word as in the terminals of macOS, whether or not ⌥ is Meta.
        Key::Backspace if modifiers.ctrl => return Some(escaped(b"\x08", modifiers.alt)),
        Key::Backspace => return Some(escaped(b"\x7f", modifiers.alt)),
        Key::Escape => return Some(escaped(b"\x1b", meta)),
        Key::Space if modifiers.ctrl => return Some(escaped(b"\0", meta)),
        _ if modifiers.ctrl => return control(key).map(|byte| escaped(&[byte], meta)),
        // ⌥ as Meta sends the key's own character, which the text of the press would replace with the character that
        // ⌥ types.
        _ if meta => {
            let c = character(key, modifiers.shift)?;
            return Some(escaped(c.encode_utf8(&mut [0; 4]).as_bytes(), true));
        }
        _ => return None,
    };
    Some(text.into_bytes())
}

/// Encodes a chord of ⌘ that edits the line as in the terminals of macOS, or gives none for a chord of the editor.
///
/// ⌘← and ⌘→ go to the start and the end of the line, ⌘⌫ deletes up to the cursor, and ⌘⏎ sends a return.
fn line_edit(key: Key, modifiers: Modifiers) -> Option<Vec<u8>> {
    if modifiers.shift || modifiers.alt || modifiers.ctrl {
        return None;
    }
    let byte = match key {
        Key::ArrowLeft => 0x01,
        Key::ArrowRight => 0x05,
        Key::Backspace => 0x15,
        Key::Enter => 0x0d,
        _ => return None,
    };
    Some(vec![byte])
}

/// The control byte that ⌃ with `key` sends.
fn control(key: Key) -> Option<u8> {
    let c = character(key, false)?;
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '6' | '`' => Some(0x1e),
        '/' | '-' | '7' => Some(0x1f),
        '2' | '@' => Some(0),
        '8' => Some(0x7f),
        _ => None,
    }
}

/// Maps `key` to its character on a US layout. `shift` makes a letter a capital.
fn character(key: Key, shift: bool) -> Option<char> {
    let name = match key {
        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => return None,
        Key::Minus => "-",
        _ => key.symbol_or_name(),
    };
    let mut chars = name.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let c = c.to_ascii_lowercase();
    Some(if shift { c.to_ascii_uppercase() } else { c })
}

/// Encodes `key` in the kitty keyboard protocol, or gives none where the legacy bytes stand.
fn kitty(key: Key, modifiers: Modifiers, meta: bool, keys: Keys) -> Option<Vec<u8>> {
    let all = keys.kitty.contains(KeyboardModes::REPORT_ALL_KEYS_AS_ESC);
    let code: u32 = match key {
        Key::Escape => 27,
        Key::Enter => 13,
        Key::Tab => 9,
        Key::Backspace => 127,
        _ => character(key, false)? as u32,
    };
    let functional = matches!(key, Key::Escape | Key::Enter | Key::Tab | Key::Backspace);
    // ⌥ with a key that types text types a character unless it is Meta.
    let m = value(modifiers, if functional { modifiers.alt } else { meta });
    // Without the flag that reports every key, a key that types text and Enter, Tab and Backspace without a modifier
    // keep their legacy bytes. Escape is sent as an escape, so that it is told apart from the start of one.
    let legacy = match functional {
        true => key != Key::Escape && m == 1,
        false => m == 1 || (m == 2 && !meta),
    };
    if legacy && !all {
        return None;
    }
    Some(if m == 1 { format!("\x1b[{code}u") } else { format!("\x1b[{code};{m}u") }.into_bytes())
}

/// Encodes `text` that a press typed.
pub(crate) fn text(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// Encodes a paste of `text`.
///
/// The marks of bracketed paste surround the text where the app requests them.
///
/// A line end is sent as a carriage return, as a key's Enter is. The end mark is taken out of the text, so that the text
/// cannot end the paste early.
pub(crate) fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    match bracketed {
        true => format!("\x1b[200~{}\x1b[201~", text.replace("\x1b[201~", "")).into_bytes(),
        false => text.into_bytes(),
    }
}

/// Encodes the `paths` of dropped files as the words that the terminals of macOS type for them.
pub(crate) fn dropped(paths: &[std::path::PathBuf]) -> String {
    let words = paths.iter().map(|path| quoted(&crate::workspace::paths::native(path)) + " ");
    words.collect()
}

/// Quotes `word` so that the shell reads it as itself.
fn quoted(word: &str) -> String {
    if cfg!(windows) {
        return match word.contains([' ', '&', '(', ')', '^', ';', ',']) {
            true => format!("\"{word}\""),
            false => word.into(),
        };
    }
    // A backslash before a control character does not keep it, so such a word is put in single quotes.
    if word.chars().any(char::is_control) {
        return format!("'{}'", word.replace('\'', "'\\''"));
    }
    let plain = |c: char| !c.is_ascii() || c.is_ascii_alphanumeric() || "-_./:@+,%".contains(c);
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        if !plain(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The effect of a chord of the clipboard in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chord {
    Copy,
    Paste,
    /// The app takes the key with ⌃.
    Press(Key),
}

/// Picks what `event` does if it is a chord of the clipboard.
///
/// Off macOS, ⌃C copies only a selection and else interrupts, and ⌃⇧C and ⌃⇧V are always copy and paste.
pub(crate) fn chord(event: &Event, selected: bool, mac: bool) -> Option<Chord> {
    match event {
        Event::Copy if mac || selected => Some(Chord::Copy),
        Event::Copy => Some(Chord::Press(Key::C)),
        Event::Cut if !mac => Some(Chord::Press(Key::X)),
        Event::Key { key, pressed: true, modifiers, .. }
            if !mac && modifiers.ctrl && modifiers.shift && !modifiers.alt =>
        {
            match key {
                Key::C => Some(Chord::Copy),
                Key::V => Some(Chord::Paste),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A button of the pointer, or the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Left,
    Middle,
    Right,
    /// A move with no button down.
    None,
    WheelUp,
    WheelDown,
}

/// An event of the pointer for an app that reports the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pointer {
    pub(crate) button: Button,
    /// Whether the button went down, or else up.
    pub(crate) pressed: bool,
    /// Whether the pointer moved. A move reports the button down, or none.
    pub(crate) moved: bool,
    pub(crate) col: usize,
    pub(crate) row: usize,
}

/// Encodes `pointer` with `modifiers` in `encoding`.
pub(crate) fn pointer(pointer: Pointer, modifiers: Modifiers, encoding: Encoding) -> Vec<u8> {
    let base: u32 = match pointer.button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    let modifier_bits = 4 * u32::from(modifiers.shift)
        + 8 * u32::from(modifiers.alt)
        + 16 * u32::from(modifiers.ctrl)
        + 32 * u32::from(pointer.moved);
    let (col, row) = (pointer.col as u32 + 1, pointer.row as u32 + 1);
    match encoding {
        Encoding::Sgr => {
            let end = if pointer.pressed || pointer.moved { 'M' } else { 'm' };
            format!("\x1b[<{};{col};{row}{end}", base + modifier_bits).into_bytes()
        }
        Encoding::Plain | Encoding::Utf8 => {
            // Only SGR says which button went up.
            let code = if pointer.pressed || pointer.moved { base } else { 3 } + modifier_bits;
            let mut out = b"\x1b[M".to_vec();
            for value in [code, col, row] {
                let value = value + 32;
                match encoding {
                    Encoding::Utf8 => {
                        let c = char::from_u32(value.min(2047)).unwrap_or(' ');
                        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                    }
                    _ => out.push(value.min(255) as u8),
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(k: Key, modifiers: Modifiers) -> Option<String> {
        key(k, modifiers, false, Keys::default()).map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn control_chords_reach_the_app_where_control_is_also_the_command_key() {
        let linux_ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        assert_eq!(press(Key::C, linux_ctrl).as_deref(), Some("\x03"));
        assert_eq!(press(Key::C, Modifiers::MAC_CMD), None);
    }

    #[test]
    fn control_c_interrupts_off_macos_unless_text_is_selected() {
        assert_eq!(chord(&Event::Copy, false, false), Some(Chord::Press(Key::C)));
        assert_eq!(chord(&Event::Copy, true, false), Some(Chord::Copy));
        assert_eq!(chord(&Event::Cut, true, false), Some(Chord::Press(Key::X)));
        assert_eq!(chord(&Event::Copy, false, true), Some(Chord::Copy));
        assert_eq!(chord(&Event::Cut, false, true), None);
        assert_eq!(press(Key::C, Modifiers::CTRL).as_deref(), Some("\x03"));
    }

    #[test]
    fn control_shift_c_and_v_copy_and_paste_off_macos() {
        let shifted = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers { ctrl: true, shift: true, command: true, ..Modifiers::NONE },
        };
        assert_eq!(chord(&shifted(Key::C), false, false), Some(Chord::Copy));
        assert_eq!(chord(&shifted(Key::V), false, false), Some(Chord::Paste));
        assert_eq!(chord(&shifted(Key::C), true, true), None);
    }

    #[test]
    fn command_return_sends_a_return_as_in_terminal() {
        assert_eq!(
            press(Key::Enter, Modifiers::MAC_CMD | Modifiers::COMMAND).as_deref(),
            Some("\r")
        );
    }

    #[test]
    fn arrows_follow_the_cursor_keys_mode_and_the_modifiers() {
        assert_eq!(press(Key::ArrowUp, Modifiers::NONE).as_deref(), Some("\x1b[A"));
        let app = Keys { cursor: true, ..Keys::default() };
        assert_eq!(key(Key::ArrowUp, Modifiers::NONE, false, app), Some(b"\x1bOA".to_vec()));
        assert_eq!(press(Key::ArrowLeft, Modifiers::SHIFT).as_deref(), Some("\x1b[1;2D"));
        assert_eq!(press(Key::PageDown, Modifiers::CTRL).as_deref(), Some("\x1b[6;5~"));
    }

    #[test]
    fn control_letters_send_their_control_bytes() {
        assert_eq!(press(Key::C, Modifiers::CTRL).as_deref(), Some("\x03"));
        assert_eq!(press(Key::OpenBracket, Modifiers::CTRL).as_deref(), Some("\x1b"));
        assert_eq!(press(Key::Space, Modifiers::CTRL).as_deref(), Some("\0"));
    }

    #[test]
    fn a_letter_types_its_text_and_a_command_chord_stays_the_editors() {
        assert_eq!(press(Key::A, Modifiers::NONE), None);
        assert_eq!(press(Key::T, Modifiers::MAC_CMD), None);
        assert_eq!(press(Key::Enter, Modifiers::NONE).as_deref(), Some("\r"));
        assert_eq!(press(Key::Tab, Modifiers::SHIFT).as_deref(), Some("\x1b[Z"));
    }

    #[test]
    fn option_as_meta_sends_escape_before_the_key() {
        let sent = key(Key::B, Modifiers::ALT, true, Keys::default());
        assert_eq!(sent, Some(b"\x1bb".to_vec()));
        assert_eq!(key(Key::B, Modifiers::ALT, false, Keys::default()), None);
    }

    #[test]
    fn the_kitty_protocol_tells_escape_and_chords_apart() {
        let kitty = Keys { kitty: KeyboardModes::DISAMBIGUATE_ESC_CODES, ..Keys::default() };
        let sent = |k, m| key(k, m, false, kitty).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(sent(Key::Escape, Modifiers::NONE).as_deref(), Some("\x1b[27u"));
        assert_eq!(sent(Key::C, Modifiers::CTRL).as_deref(), Some("\x1b[99;5u"));
        assert_eq!(sent(Key::Enter, Modifiers::NONE).as_deref(), Some("\r"));
        assert_eq!(sent(Key::A, Modifiers::NONE), None);
    }

    #[test]
    fn option_with_a_key_that_types_no_character_is_a_modifier() {
        let alt = |k| press(k, Modifiers::ALT);
        assert_eq!(alt(Key::Backspace).as_deref(), Some("\x1b\x7f"));
        assert_eq!(alt(Key::ArrowUp).as_deref(), Some("\x1b[1;3A"));
        assert_eq!(alt(Key::Home).as_deref(), Some("\x1b[1;3H"));
        assert_eq!(alt(Key::Delete).as_deref(), Some("\x1b[3;3~"));
        assert_eq!(alt(Key::Enter).as_deref(), Some("\r"));
        let word =
            if cfg!(target_os = "macos") { ["\x1bb", "\x1bf"] } else { ["\x1b[1;3D", "\x1b[1;3C"] };
        assert_eq!(alt(Key::ArrowLeft).as_deref(), Some(word[0]));
        assert_eq!(alt(Key::ArrowRight).as_deref(), Some(word[1]));
        assert_eq!(
            press(Key::ArrowLeft, Modifiers::ALT | Modifiers::SHIFT).as_deref(),
            Some("\x1b[1;4D")
        );
    }

    #[test]
    fn command_arrows_and_backspace_edit_the_line() {
        assert_eq!(press(Key::ArrowLeft, Modifiers::MAC_CMD).as_deref(), Some("\x01"));
        assert_eq!(press(Key::ArrowRight, Modifiers::MAC_CMD).as_deref(), Some("\x05"));
        assert_eq!(press(Key::Backspace, Modifiers::MAC_CMD).as_deref(), Some("\x15"));
        assert_eq!(press(Key::ArrowLeft, Modifiers::MAC_CMD | Modifiers::SHIFT), None);
    }

    #[test]
    fn the_kitty_protocol_reports_modified_arrows_and_option_backspace() {
        let kitty = Keys { kitty: KeyboardModes::DISAMBIGUATE_ESC_CODES, ..Keys::default() };
        let sent = |k, m| key(k, m, false, kitty).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(sent(Key::ArrowLeft, Modifiers::SHIFT).as_deref(), Some("\x1b[1;2D"));
        assert_eq!(sent(Key::ArrowLeft, Modifiers::ALT).as_deref(), Some("\x1b[1;3D"));
        assert_eq!(sent(Key::Backspace, Modifiers::ALT).as_deref(), Some("\x1b[127;3u"));
        assert_eq!(sent(Key::Minus, Modifiers::CTRL).as_deref(), Some("\x1b[45;5u"));
    }

    #[test]
    #[cfg(unix)]
    fn dropped_paths_are_quoted_for_the_shell() {
        let paths = ["/tmp/a b.png", "/tmp/it's (1).txt", "/tmp/né"].map(std::path::PathBuf::from);
        assert_eq!(dropped(&paths), "/tmp/a\\ b.png /tmp/it\\'s\\ \\(1\\).txt /tmp/né ");
        assert_eq!(dropped(&["/tmp/a\nb".into()]), "'/tmp/a\nb' ");
    }

    #[test]
    fn a_paste_is_bracketed_where_the_app_asks() {
        assert_eq!(paste("a\nb", false), b"a\rb");
        assert_eq!(paste("x\x1b[201~y", true), b"\x1b[200~xy\x1b[201~");
    }

    #[test]
    fn the_pointer_is_reported_in_each_encoding() {
        let press = Pointer { button: Button::Left, pressed: true, moved: false, col: 4, row: 2 };
        assert_eq!(pointer(press, Modifiers::NONE, Encoding::Sgr), b"\x1b[<0;5;3M");
        let release = Pointer { pressed: false, ..press };
        assert_eq!(pointer(release, Modifiers::NONE, Encoding::Sgr), b"\x1b[<0;5;3m");
        assert_eq!(pointer(release, Modifiers::NONE, Encoding::Plain), b"\x1b[M#%#");
        let drag = Pointer { moved: true, ..press };
        assert_eq!(pointer(drag, Modifiers::SHIFT, Encoding::Sgr), b"\x1b[<36;5;3M");
        let wheel = Pointer { button: Button::WheelDown, ..press };
        assert_eq!(pointer(wheel, Modifiers::NONE, Encoding::Sgr), b"\x1b[<65;5;3M");
    }
}
