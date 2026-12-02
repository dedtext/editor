//! The strings of an app that `vte` leaves out.
//!
//! They are the marks of a prompt (OSC 133), the folder (OSC 7) and a notification (OSC 9, 99 and 777). They are
//! also the images of the kitty graphics protocol (APC `G`) and of Sixel (DCS `q`), and the question whether the colors
//! are dark or light (CSI `?996n`).
//!
//! The bytes still pass through `vte`, which ignores these strings. The scanner only finds where each one ends, so the
//! screen handles a string once `vte` has handled every byte before it.

use std::path::PathBuf;

/// The most bytes of one OSC command that the scanner keeps.
const LONGEST: usize = 4096;

/// The parameters and the final byte of the question whether the colors are dark or light.
const QUESTION: &[u8] = b"?996n";

/// A string that the scanner found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Osc(Osc),
    /// The control data and payload of a kitty graphics command.
    ///
    /// The string starts after the `G`.
    Graphics(Vec<u8>),
    /// The parameters and data of a Sixel image. The string starts after the `P`.
    Sixel(Vec<u8>),
    /// A question of the app whether the colors are dark or light.
    Scheme,
}

/// A command of the operating system that the scanner found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Osc {
    Mark(Mark),
    /// The folder that the shell is in.
    Folder(PathBuf),
    /// A request of the app for the person's attention.
    Notify,
}

/// A mark of shell integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// A prompt starts (A).
    Prompt,
    /// The prompt ends and the command line starts (B).
    Input,
    /// The command line was entered and its output starts (C).
    Output,
    /// The command ended with its status, if the shell gave one (D).
    Done(Option<i32>),
}

/// The kind of string that the scanner reads.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Kind {
    #[default]
    Osc,
    /// An APC string.
    ///
    /// The string is a graphics command when it starts with `G`.
    Apc,
    /// The parameters of a DCS string, up to its final byte.
    DcsHead,
    /// The data of a Sixel image.
    Sixel,
    /// The data of a DCS string that is not a Sixel image.
    Dcs,
    /// The parameters and the final byte of a CSI sequence.
    Csi,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    String(Kind),
    /// An escape inside a string. A backslash after the escape ends the string.
    StringEscape(Kind),
}

/// Finds the strings that `vte` leaves out in a stream of bytes, across reads.
pub(crate) struct Scanner {
    state: State,
    command: Vec<u8>,
    /// Whether the string grew past its limit, so that it is not read.
    long: bool,
    /// The most bytes of one image's string that the scanner keeps.
    images: usize,
    /// Counts the bytes of the CSI sequence that match [`QUESTION`], or is `usize::MAX` after a byte that does not.
    scheme: usize,
}

impl Default for Scanner {
    fn default() -> Scanner {
        Scanner {
            state: State::Ground,
            command: Vec::new(),
            long: false,
            images: LONGEST,
            scheme: 0,
        }
    }
}

impl Scanner {
    /// Keeps at most `bytes` of one image's string.
    pub(crate) fn limit_images(&mut self, bytes: usize) {
        self.images = bytes;
    }

    /// Scans `bytes` up to the end of the next string that it knows.
    ///
    /// Returns the index after that string's last byte, and the string.
    pub(crate) fn next(&mut self, bytes: &[u8]) -> Option<(usize, Found)> {
        let mut at = 0;
        while at < bytes.len() {
            // Text outside of a sequence is skipped up to the next escape, since only sequences matter here.
            if self.state == State::Ground {
                let Some(escape) = bytes[at..].iter().position(|&byte| byte == 0x1b) else { break };
                at += escape;
            }
            let byte = bytes[at];
            at += 1;
            let ended = match (self.state, byte) {
                (State::Ground, 0x1b) => self.go(State::Escape),
                (State::Ground, _) => false,
                (State::Escape, b']') => self.start(Kind::Osc),
                (State::Escape, b'_') => self.start(Kind::Apc),
                (State::Escape, b'P') => self.start(Kind::DcsHead),
                (State::Escape, b'[') => self.start_csi(),
                (State::Escape, 0x1b) => false,
                (State::Escape, _) => self.go(State::Ground),
                (State::String(Kind::Osc), 0x07) => true,
                // An escape inside a CSI sequence ends the sequence and starts another.
                (State::String(Kind::Csi), 0x1b) => self.go(State::Escape),
                (State::String(kind), 0x1b) => self.go(State::StringEscape(kind)),
                // A cancel ends the string without effect.
                (State::String(_), 0x18 | 0x1a) => self.go(State::Ground),
                (State::String(Kind::DcsHead), _) => {
                    self.push(byte);
                    match byte {
                        // The parameters, then the final byte that names the string.
                        b'0'..=b'9' | b';' => false,
                        b'q' => self.go(State::String(Kind::Sixel)),
                        _ => self.go(State::String(Kind::Dcs)),
                    }
                }
                (State::String(Kind::Dcs), _) => false,
                (State::String(Kind::Csi), 0x20..=0x7e) => {
                    // The bytes are matched against the question as they arrive, since most sequences are colors.
                    self.scheme = if QUESTION.get(self.scheme) == Some(&byte) {
                        self.scheme + 1
                    } else {
                        usize::MAX
                    };
                    let last = byte >= 0x40;
                    if last {
                        self.state = State::Ground;
                    }
                    if last && self.scheme == QUESTION.len() {
                        return Some((at, Found::Scheme));
                    }
                    false
                }
                (State::String(Kind::Csi), _) => false,
                (State::String(_), _) => {
                    self.push(byte);
                    false
                }
                (State::StringEscape(_), b'\\') => true,
                (State::StringEscape(_), b']') => self.start(Kind::Osc),
                (State::StringEscape(_), b'_') => self.start(Kind::Apc),
                (State::StringEscape(_), b'P') => self.start(Kind::DcsHead),
                (State::StringEscape(_), b'[') => self.start_csi(),
                (State::StringEscape(_), 0x1b) => self.go(State::Escape),
                (State::StringEscape(_), _) => self.go(State::Ground),
            };
            if ended {
                let kind = match self.state {
                    State::String(kind) | State::StringEscape(kind) => kind,
                    State::Ground | State::Escape => Kind::Osc,
                };
                self.state = State::Ground;
                if let Some(found) = (!self.long).then(|| self.found(kind)).flatten() {
                    return Some((at, found));
                }
            }
        }
        None
    }

    fn found(&mut self, kind: Kind) -> Option<Found> {
        match kind {
            Kind::Osc => parse(&self.command).map(Found::Osc),
            Kind::Apc => {
                let command = std::mem::take(&mut self.command);
                command.strip_prefix(b"G").map(|rest| Found::Graphics(rest.to_vec()))
            }
            Kind::Sixel => Some(Found::Sixel(std::mem::take(&mut self.command))),
            Kind::DcsHead | Kind::Dcs | Kind::Csi => None,
        }
    }

    /// Starts a string of `kind`, and returns false since the start ends no string.
    fn start(&mut self, kind: Kind) -> bool {
        self.command.clear();
        self.long = false;
        self.go(State::String(kind))
    }

    /// Starts a CSI sequence, and returns false since the start ends no string.
    fn start_csi(&mut self) -> bool {
        self.scheme = 0;
        self.go(State::String(Kind::Csi))
    }

    /// Moves to `state`, and returns false since the move ends no string.
    fn go(&mut self, state: State) -> bool {
        self.state = state;
        false
    }

    fn push(&mut self, byte: u8) {
        let kind = match self.state {
            State::String(kind) | State::StringEscape(kind) => kind,
            State::Ground | State::Escape => Kind::Osc,
        };
        let limit = if kind == Kind::Osc { LONGEST } else { self.images };
        if self.command.len() < limit {
            self.command.push(byte);
        } else {
            self.long = true;
        }
    }
}

fn parse(command: &[u8]) -> Option<Osc> {
    let text = std::str::from_utf8(command).ok()?;
    if let Some(mark) = text.strip_prefix("133;") {
        let mut parts = mark.split(';');
        return Some(Osc::Mark(match parts.next()? {
            "A" => Mark::Prompt,
            "B" => Mark::Input,
            "C" => Mark::Output,
            "D" => Mark::Done(parts.next().and_then(|status| status.parse().ok())),
            _ => return None,
        }));
    }
    // ConEmu's commands of OSC 9 start with a number, such as `9;4;1;50` for progress, and do not notify.
    if let Some(message) = text.strip_prefix("9;") {
        let numbered = message.split(';').next().is_some_and(|part| part.parse::<u8>().is_ok());
        return (!numbered).then_some(Osc::Notify);
    }
    if text.starts_with("777;notify;") {
        return Some(Osc::Notify);
    }
    // A notification of kitty's protocol (OSC 99) may come in parts, and `p=?` asks what the terminal supports.
    if let Some(rest) = text.strip_prefix("99;") {
        let metadata = rest.split(';').next().unwrap_or_default();
        return (!metadata.split(':').any(|pair| pair == "p=?")).then_some(Osc::Notify);
    }
    let url = text.strip_prefix("7;")?;
    let rest = url.strip_prefix("file://")?;
    // The host comes before the path, and is empty for this machine.
    let path = &rest[rest.find('/')?..];
    Some(Osc::Folder(PathBuf::from(decode(path)?)))
}

/// Decodes the escapes of `%` and two hex digits in a URL's path.
fn decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}
