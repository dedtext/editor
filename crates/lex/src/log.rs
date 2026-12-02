//! The coloring of logs by the shapes that most of them share.
//!
//! - the level of a message and the method of an HTTP request, where they do not read as prose
//! - dates, times, addresses of IP and numbers with their units
//! - strings that close on their line
//! - faint delimiters, which are the following:
//!   - brackets that close on their line
//!   - a `-` or `|` that stands alone between fields
//!   - a `:` after a closed bracket
//!   - the `=` between a key and its value
//!
//! Each line is lexed alone in one pass, because a log may be very large.

use crate::{Carried, Lexer, Token, lowered, name_byte};

/// The most brackets that may be open at once.
const DEPTH: usize = 32;

/// The units that a number takes in where they touch it.
const UNITS: &[&str] = &[
    "ns", "us", "\u{b5}s", "\u{3bc}s", "ms", "s", "sec", "secs", "m", "min", "mins", "h", "hr",
    "hrs", "d", "B", "kB", "KB", "MB", "GB", "TB", "PB", "KiB", "MiB", "GiB", "TiB", "PiB", "k",
    "K", "M", "G", "T", "Ki", "Mi", "Gi", "Hz", "kHz", "MHz", "GHz", "bps", "kbps", "Kbps", "Mbps",
    "Gbps", "x",
];

/// Picks the token for `word` where it names a level, in lowercase, in capitals or with a first capital.
fn level(word: &[u8]) -> Option<Token> {
    if !(3..=8).contains(&word.len()) {
        return None;
    }
    let mixed =
        !word[1..].iter().all(u8::is_ascii_lowercase) && !word.iter().all(u8::is_ascii_uppercase);
    if mixed {
        return None;
    }
    let mut buffer = [0; 8];
    words! {lowered(word, &mut buffer);
        Keyword: b"trace" b"debug" b"verbose" b"silly" b"info" b"notice";
        Warning: b"warn" b"warning";
        Error: b"err" b"error" b"crit" b"critical" b"fatal";
    }
}

/// The ends of the keys whose value is a level, in lowercase.
const LEVEL_KEYS: &[&[u8]] = &[b"level", b"lvl", b"severity"];

/// The ends of the keys whose value is the method of a request, in lowercase.
const METHOD_KEYS: &[&[u8]] = &[b"method", b"verb"];

/// Whether `text` ends with one of `keys` and its separator, such as `level=` or `lvl: `.
fn keyed(text: &[u8], keys: &[&[u8]]) -> bool {
    let text = text.trim_ascii_end();
    let Some(key) = text.strip_suffix(b"=").or_else(|| text.strip_suffix(b":")) else {
        return false;
    };
    let key = key.trim_ascii_end();
    keys.iter().any(|name| {
        key.len().checked_sub(name.len()).is_some_and(|at| key[at..].eq_ignore_ascii_case(name))
    })
}

/// Whether `word` is a method of HTTP.
fn method(word: &[u8]) -> bool {
    words! {word;
        b"GET" b"HEAD" b"POST" b"PUT" b"PATCH" b"DELETE" b"OPTIONS" b"CONNECT" b"QUERY"
    }
}

/// Whether the text `rest` after a method goes on as a request does.
///
/// A request has a path, a URL or the code of its status after a space, as in `GET /a`, `GET "/a"` or `GET 200`.
fn requests(rest: &[u8]) -> bool {
    let target = rest.trim_ascii_start();
    let quoted = target.strip_prefix(b"\"").unwrap_or(target);
    let url = [&b"/"[..], b"http://", b"https://"].iter().any(|start| quoted.starts_with(start));
    let status = has_digits(target, 3) && !target.get(3).is_some_and(|&b| name_byte(b));
    target.len() < rest.len() && (url || status)
}

/// Whether the bytes on either side of a word set it apart as a field, as in `[error]`, `<warn>` or `| info |`.
fn enclosed(before: u8, after: u8) -> bool {
    matches!((before, after), (b'[', b']') | (b'<', b'>') | (b'|', b'|'))
}

fn month(word: &[u8]) -> bool {
    words! {word;
        b"Jan" b"Feb" b"Mar" b"Apr" b"May" b"Jun" b"Jul" b"Aug" b"Sep" b"Oct" b"Nov" b"Dec"
    }
}

fn weekday(word: &[u8]) -> bool {
    words! {word; b"Mon" b"Tue" b"Wed" b"Thu" b"Fri" b"Sat" b"Sun"}
}

/// Counts the digits that start `text`.
fn digits(text: &[u8]) -> usize {
    text.iter().take_while(|b| b.is_ascii_digit()).count()
}

/// Whether `text` starts with exactly `count` digits.
fn has_digits(text: &[u8], count: usize) -> bool {
    // It reads one byte past `count`, so a long run of digits is not read again for each shape of a date.
    digits(&text[..text.len().min(count + 1)]) == count
}

/// Measures the one or two digits that start `text`, such as a day or an hour.
fn pair(text: &[u8]) -> Option<usize> {
    [2, 1].into_iter().find(|&count| has_digits(text, count))
}

/// Measures the year of this century or the last that starts `text`.
fn year(text: &[u8]) -> Option<usize> {
    let century = text.starts_with(b"19") || text.starts_with(b"20");
    let whole = !text.get(4).is_some_and(|&b| name_byte(b) || b == b':');
    (century && whole && has_digits(text, 4)).then_some(4)
}

/// Measures the date that starts `text`, in one of these forms:
///
/// - `2026-12-17`, `2026/12/17` or `2026.12.17`
/// - `12/17/2026` or `12/17/26`
/// - `17/Dec/2026`, `17-Dec-2026` or `17 Dec 2026`
/// - `Dec 17`, `Dec 17 2026` or `Dec 17, 2026`
/// - the last three after a weekday, such as `Thu Dec 17` or `Thu, 17 Dec 2026`
fn date(text: &[u8]) -> Option<usize> {
    if text.get(..3).is_some_and(weekday) {
        let comma = usize::from(text.get(3) == Some(&b','));
        let at = 3 + comma + usize::from(text.get(3 + comma) == Some(&b' '));
        let rest = &text[at..];
        let dated = at > 3 + comma && !rest.get(..3).is_some_and(weekday);
        return dated.then(|| date(rest)).flatten().map(|length| at + length);
    }
    if text.get(..3).is_some_and(month) {
        let spaces = text[3..].iter().take(2).take_while(|&&b| b == b' ').count();
        let day = 3 + spaces + pair(&text[3 + spaces..]).filter(|_| spaces > 0)?;
        let comma = usize::from(text.get(day) == Some(&b','));
        let after = text.get(day + comma..).and_then(|rest| rest.strip_prefix(b" ")).and_then(year);
        return Some(after.map_or(day, |year| day + comma + 1 + year));
    }
    if has_digits(text, 4) {
        let separator = *text.get(4).filter(|b| b"-/.".contains(b))?;
        let rest = &text[5..];
        let whole =
            has_digits(rest, 2) && rest.get(2) == Some(&separator) && has_digits(&rest[3..], 2);
        return whole.then_some(10);
    }
    let first = pair(text)?;
    let separator = *text.get(first).filter(|b| b"/- ".contains(b))?;
    let rest = &text[first + 1..];
    if rest.get(..3).is_some_and(month) && rest.get(3) == Some(&separator) {
        // The year is not a whole word here, because a `:` and a time may follow it, as in `17/Dec/2026:10:00:00`.
        return has_digits(&rest[4..], 4).then_some(first + 9);
    }
    let second = pair(rest).filter(|&n| separator == b'/' && rest.get(n) == Some(&b'/'))?;
    let end = first + second + 2;
    [4, 2].into_iter().find(|&n| has_digits(&text[end..], n)).map(|year| end + year)
}

/// Measures the time that starts `text`, such as `9:30`, `12:44:07.123`, `12:44:07,123Z` or `12:44:07 +0000`.
fn time(text: &[u8]) -> Option<usize> {
    let mut at = pair(text)?;
    let part = |at: usize| text.get(at) == Some(&b':') && has_digits(&text[at + 1..], 2);
    if !part(at) {
        return None;
    }
    at += 3;
    if part(at) {
        at += 3;
        if matches!(text.get(at), Some(b'.' | b',')) {
            let fraction = digits(&text[at + 1..]);
            at += if fraction > 0 { 1 + fraction } else { 0 };
        }
    }
    Some(at + zone(&text[at..]))
}

/// Measures the zone that starts `text` after a time, such as `Z`, `-08`, `+05:30`, ` +0000` or ` UTC`, or 0 for none.
fn zone(text: &[u8]) -> usize {
    let space = usize::from(text.first() == Some(&b' '));
    let rest = &text[space..];
    let end = match rest {
        [b'Z', ..] if space == 0 => 1,
        [b'U', b'T', b'C', ..] | [b'G', b'M', b'T', ..] => 3,
        [b'A' | b'P', b'M', ..] => 2,
        [b'+' | b'-', offset @ ..] if has_digits(offset, 4) => 5,
        [b'+' | b'-', offset @ ..] if has_digits(offset, 2) => {
            let minutes = offset.get(2) == Some(&b':') && has_digits(&offset[3..], 2);
            // A space before a lone pair of digits is more likely a list or a sum than a zone.
            match (minutes, space) {
                (true, _) => 6,
                (false, 0) => 3,
                (false, _) => return 0,
            }
        }
        _ => return 0,
    };
    if rest.get(end).is_some_and(|&b| name_byte(b)) { 0 } else { space + end }
}

/// Whether the digits that start `text` may start a date or a time.
fn dated(text: &[u8]) -> bool {
    let count = digits(&text[..text.len().min(9)]);
    match (count, text.get(count)) {
        (1 | 2, Some(b':' | b'/' | b'-')) | (4, Some(b'-' | b'/' | b'.')) | (8, Some(b'T')) => true,
        (1 | 2, Some(b' ')) => text.get(count + 1).is_some_and(u8::is_ascii_uppercase),
        _ => false,
    }
}

/// Measures the date, the time or the date with its time that starts `text`.
fn stamp(text: &[u8]) -> Option<usize> {
    // The compact form `20261217T124407Z` of ISO 8601.
    if has_digits(text, 8) && text.get(8) == Some(&b'T') && has_digits(&text[9..], 6) {
        let end = 15 + zone(&text[15..]);
        return whole(text, end).then_some(end);
    }
    let Some(day) = date(text) else {
        return time(text).filter(|&end| whole(text, end));
    };
    let gap = match &text[day..] {
        [b',', b' ', ..] => 2,
        [b'T' | b't' | b' ' | b':' | b'-' | b'_', ..] => 1,
        _ => 0,
    };
    if let Some(clock) = time(&text[day + gap..]).filter(|_| gap > 0) {
        let end = day + gap + clock;
        // The C library's `ctime` writes the year last, as in `Thu Dec 17 12:44:07 2026`.
        let last = text[end..].strip_prefix(b" ").and_then(year);
        let end = last.filter(|_| text[0].is_ascii_alphabetic()).map_or(end, |year| end + 1 + year);
        if whole(text, end) {
            return Some(end);
        }
    }
    whole(text, day).then_some(day)
}

/// Whether a literal may end at byte `end` of `text`.
fn whole(text: &[u8], end: usize) -> bool {
    let after = text.get(end + 1).copied().unwrap_or_default();
    match text.get(end) {
        Some(b'.' | b'-') => !name_byte(after),
        Some(b'/') => !name_byte(after) || after.is_ascii_digit(),
        Some(&b) => !name_byte(b),
        None => true,
    }
}

/// Measures the number with its units that starts `text`.
///
/// It is none where the digits start a longer word instead, such as a hash, an ID or the name of a file.
fn number(text: &[u8]) -> Option<usize> {
    if let [b'0', b'x' | b'X', rest @ ..] = text {
        let end = 2 + rest.iter().take_while(|b| b.is_ascii_hexdigit()).count();
        return (end > 2 && whole(text, end)).then_some(end);
    }
    let (mut at, mut units) = (0, false);
    loop {
        at += digits(&text[at..]);
        while text.get(at) == Some(&b'.') && text.get(at + 1).is_some_and(u8::is_ascii_digit) {
            at += 1;
            at += digits(&text[at..]);
        }
        if let Some(b'e' | b'E') = text.get(at) {
            let sign = usize::from(matches!(text.get(at + 1), Some(b'+' | b'-')));
            let exponent = digits(&text[at + 1 + sign..]);
            at += if exponent > 0 { 1 + sign + exponent } else { 0 };
        }
        let letters = |b: &&u8| b.is_ascii_alphabetic() || **b >= 0x80;
        // A unit is at most four bytes long, so a fifth letter already makes it a word.
        let unit = &text[at..][..text[at..].iter().take(5).take_while(letters).count()];
        if unit.is_empty() {
            // Digits that end the run after a unit make it an ID, such as `4d74926`.
            if units {
                return None;
            }
            at += usize::from(text.get(at) == Some(&b'%'));
            break;
        }
        if !UNITS.iter().any(|known| known.as_bytes() == unit) {
            return None;
        }
        at += unit.len();
        units = true;
        if !text.get(at).is_some_and(u8::is_ascii_digit) {
            // A rate such as `3MB/s`.
            at += if text[at..].starts_with(b"/s") { 2 } else { 0 };
            break;
        }
    }
    whole(text, at).then_some(at)
}

/// Measures the IPv4 address that starts `text`, such as `10.0.0.1`.
fn v4(text: &[u8]) -> Option<usize> {
    let mut at = 0;
    for part in 0..4 {
        if part > 0 {
            text.get(at).filter(|&&b| b == b'.')?;
            at += 1;
        }
        let count = digits(&text[at..text.len().min(at + 4)]);
        let byte = text[at..at + count].iter().fold(0, |byte, b| byte * 10 + u32::from(b - b'0'));
        if !(1..=3).contains(&count) || byte > 255 {
            return None;
        }
        at += count;
    }
    Some(at)
}

/// Measures the IPv6 or MAC address that starts `text`.
///
/// An address of IPv6 is eight groups of hex digits, or fewer around one `::`. A `::` between words of hex letters
/// is more likely a path of code, such as `a::b`, so an address with a `::` has a digit too.
fn v6(text: &[u8]) -> Option<usize> {
    let hex = |at: usize| text[at..].iter().take(5).take_while(|b| b.is_ascii_hexdigit()).count();
    let mut short = text.starts_with(b"::");
    let (mut at, mut groups, mut pairs) = (if short { 2 } else { 0 }, 0, true);
    loop {
        // The last two groups may be written as an IPv4 address, as in `::ffff:10.0.0.1`.
        if let Some(length) = v4(&text[at..]).filter(|_| short || groups == 6) {
            (at, groups) = (at + length, groups + 2);
            break;
        }
        let count = hex(at);
        if count == 0 {
            break;
        }
        if count > 4 {
            return None;
        }
        (at, groups, pairs) = (at + count, groups + 1, pairs && count == 2);
        if groups == 8 {
            break;
        }
        if !short && text[at..].starts_with(b"::") {
            (at, short) = (at + 2, true);
        } else if text.get(at) == Some(&b':') && hex(at + 1) > 0 {
            at += 1;
        } else {
            break;
        }
    }
    let digit = text[..at].iter().any(u8::is_ascii_digit);
    // A bare `::` is the address of every interface, as in `[::]:80` or `:::80`.
    let any = at == 2 && matches!(text[2..], [b']', ..] | [b':', b'0'..=b'9', ..]);
    let mac = groups == 6 && pairs;
    let valid = if short { groups < 8 && (digit || any) } else { groups == 8 || mac };
    if !valid || text[at..].starts_with(b"::") {
        return None;
    }
    if short && text.get(at) == Some(&b'%') {
        at += 1 + text[at + 1..].iter().take_while(|&&b| name_byte(b)).count();
    }
    Some(at)
}

/// Whether at most four hex digits and a `:` start `text`.
fn colon(text: &[u8]) -> bool {
    let count = text.iter().take(5).take_while(|b| b.is_ascii_hexdigit()).count();
    text.get(count) == Some(&b':') && (count > 0 || text.get(1) == Some(&b':'))
}

/// Measures the address that starts `text` with the length of its network, as in `10.0.0.0/8` or `fe80::/10`.
fn address(text: &[u8]) -> Option<usize> {
    let at = v4(text).or_else(|| v6(text))?;
    let network = text.get(at).filter(|&&b| b == b'/').map_or(0, |_| digits(&text[at + 1..]));
    let end = if (1..=3).contains(&network) { at + 1 + network } else { at };
    whole(text, end).then_some(end)
}

/// The part of a line before its message.
struct Head {
    /// Whether the line so far has only dates, numbers, punctuation and words in brackets.
    only: bool,
    /// Whether the last of them was a date or a closed bracket.
    leads: bool,
    /// Whether the last of them was a lone `1`.
    one: bool,
}

/// The brackets that are open.
struct Open {
    brackets: [(u8, usize); DEPTH],
    count: usize,
    /// The number of brackets opened past [`DEPTH`] and still open.
    past: usize,
}

impl Lexer<'_> {
    pub(crate) fn log(&mut self) -> Carried {
        let text = self.text;
        let mut head = Head { only: true, leads: false, one: false };
        let mut open = Open { brackets: [(0, 0); DEPTH], count: 0, past: 0 };
        // The last byte that is not a space or an escape code, or 0 at the start of the line.
        let mut before = 0;
        // Whether a single and a double quote may still open a string, which a quote that does not close rules out.
        let (mut single, mut double) = (true, true);
        let mut unmatched = false;
        while let Some(&b) = text.get(self.at) {
            let from = self.at;
            match b {
                b' ' | b'\t' => {
                    self.at += 1;
                    continue;
                }
                0x1b => {
                    self.at += escape(&text[from..]);
                    continue;
                }
                b'0'..=b'9' => self.log_number(before, &mut head, open.count > 0),
                b'"' if double => {
                    self.at += 1;
                    double = self.string(b"\"", true);
                    self.log_string(from, double);
                    head.only &= open.count > 0;
                }
                b'\'' if single && quotes(&text[..from]) => {
                    self.at += 1;
                    single = self.log_single();
                    self.log_string(from, single);
                    head.only &= open.count > 0;
                }
                b'(' | b'[' | b'{' => {
                    self.at += 1;
                    if open.count < DEPTH {
                        open.brackets[open.count] = (b, self.tokens.len());
                        open.count += 1;
                        self.push(from, Token::Faint);
                    } else {
                        open.past += 1;
                    }
                }
                b')' | b']' | b'}' if open.past > 0 => {
                    self.at += 1;
                    open.past -= 1;
                }
                b')' | b']' | b'}' => {
                    self.at += 1;
                    let opener = match b {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    let opened = &open.brackets[..open.count];
                    if let Some(at) = opened.iter().rposition(|&(bracket, _)| bracket == opener) {
                        unmatched |= self.unmatch(&opened[at + 1..]);
                        open.count = at;
                        self.push(from, Token::Faint);
                        (head.leads, head.one) = (true, false);
                    }
                }
                b'-' | b'|' if bare(text, from) => {
                    self.at += 1;
                    self.push(from, Token::Faint);
                }
                // A colon after a closed bracket ends a header, as in `sshd[812]:`.
                b':' if matches!(text[..from].last(), Some(b']' | b')')) && self.ended(from) => {
                    self.at += 1;
                    self.push(from, Token::Faint);
                }
                b'=' if assigns(text, from) => {
                    self.at += 1;
                    self.push(from, Token::Faint);
                }
                // An address may start with a letter or a `:`, as in `fe80::1` and `::1`.
                b':' | b'a'..=b'f' | b'A'..=b'F'
                    if colon(&text[from..])
                        && !text[..from].last().is_some_and(|&b| name_byte(b) || b == b':')
                        && !self.inside(from)
                        && self.log_address(&mut head) => {}
                _ if name_byte(b) => self.log_word(before, &mut head, open.count > 0),
                _ => self.at += 1,
            }
            before = text[self.at - 1];
        }
        unmatched |= self.unmatch(&open.brackets[..open.count]);
        if unmatched {
            self.tokens.retain(|(range, _)| !range.is_empty());
        }
        Carried::Code
    }

    /// Empties the tokens of the brackets `opened`.
    fn unmatch(&mut self, opened: &[(u8, usize)]) -> bool {
        for &(_, token) in opened {
            let range = &mut self.tokens[token].0;
            range.end = range.start;
        }
        !opened.is_empty()
    }

    /// Colors the string that starts at `from`, or steps past only the quote where the string is not `closed`.
    fn log_string(&mut self, from: usize, closed: bool) {
        if closed {
            self.push(from, Token::String);
        } else {
            self.at = from + 1;
        }
    }

    /// Reads to the end of a string in single quotes, past each apostrophe, and returns whether it closed.
    fn log_single(&mut self) -> bool {
        while self.string(b"'", true) {
            if !self.peek(0).is_some_and(name_byte) {
                return true;
            }
        }
        false
    }

    /// Colors the number, date or time at the cursor or steps past the word that its digits start.
    fn log_number(&mut self, before: u8, head: &mut Head, bracketed: bool) {
        let text = self.text;
        let mut from = self.at;
        let rest = &text[from..];
        let inside = self.inside(from);
        if !inside && self.log_address(head) {
            return;
        }
        if !inside
            && dated(rest)
            && let Some(length) = stamp(rest)
            // A `:` before an hour and a minute makes them a line and a column, as in `main.c:12:15`.
            && (length > 5 || !text[..from].ends_with(b":"))
        {
            self.run_to(from + length, Token::Comment);
            (head.leads, head.one) = (true, false);
            return;
        }
        if !inside && let Some(length) = number(rest) {
            self.at += length;
            if text[..from].ends_with(b"-") {
                from -= 1;
            }
            self.push(from, Token::Number);
            head.one = &rest[..length] == b"1";
            head.leads = before == 0 && !head.one;
            return;
        }
        self.word_bytes();
        head.only &= bracketed;
    }

    /// Whether a digit or an address at `from` is inside a name, a path, a version or an escape of a URL.
    fn inside(&self, from: usize) -> bool {
        let text = self.text;
        match &text[..from] {
            // Java writes an address without its host as `/10.0.0.1:8080`.
            [.., b' ' | b'[' | b'(' | b'=', b'/'] | [b'/'] => address(&text[from..]).is_none(),
            // It goes on from a digit only where that digit ends a number, as in `3/10` but not in `a4:83`.
            [.., b, b'/'] => !b.is_ascii_digit() || !self.ended(from - 1),
            [.., b, b':'] => b.is_ascii_digit() && !self.ended(from - 1),
            [.., b'.' | b'@' | b'%' | b'\\'] => true,
            [.., b, b'-'] => !matches!(b, b' ' | b'\t' | b'(' | b'[' | b'{' | b',' | b'=' | b':'),
            _ => false,
        }
    }

    /// Colors the address at the cursor and its port, and returns whether an address is there.
    fn log_address(&mut self, head: &mut Head) -> bool {
        let text = self.text;
        let Some(length) = address(&text[self.at..]) else { return false };
        self.run_to(self.at + length, Token::Address);
        let port = text.get(self.at + 1..).map_or(0, |rest| digits(&rest[..rest.len().min(6)]));
        if text.get(self.at) == Some(&b':')
            && (1..=5).contains(&port)
            && whole(text, self.at + 1 + port)
        {
            let colon = self.at;
            self.at += 1;
            self.push(colon, Token::Faint);
            self.run_to(colon + 1 + port, Token::Number);
        }
        (head.leads, head.one) = (false, false);
        true
    }

    /// Whether the last token ends at `at`.
    fn ended(&self, at: usize) -> bool {
        self.tokens.last().is_some_and(|(range, _)| range.end == at)
    }

    /// Steps past the word at the cursor and colors the keyword that it starts.
    ///
    /// `before` is the last byte before the word that is not blank, and `bracketed` is whether a bracket is open.
    fn log_word(&mut self, before: u8, head: &mut Head, bracketed: bool) {
        let from = self.at;
        let word = self.word_bytes();
        if let Some(level) = level(word)
            && self.leveled(from, word, before, head)
        {
            // A level takes the colon that ends its field, as in `warning: unused`, but not one inside a name such as
            // `INFO:root`.
            if self.peek(0) == Some(b':') && self.peek(1).is_none_or(|b| b.is_ascii_whitespace()) {
                self.at += 1;
            }
            self.push(from, level);
        } else if method(word) && self.requested(from, before) {
            self.push(from, Token::Keyword);
        } else if word.len() == 3
            && (month(word) || weekday(word))
            && let Some(length) = stamp(&self.text[from..])
        {
            self.at = from + length;
            self.push(from, Token::Comment);
            (head.leads, head.one) = (true, false);
            return;
        }
        head.only &= bracketed;
    }

    /// The text after the cursor.
    fn unescaped(&self) -> &[u8] {
        let mut rest = &self.text[self.at..];
        while rest.first() == Some(&0x1b) {
            rest = &rest[escape(rest)..];
        }
        rest
    }

    /// Whether the method of HTTP read from `from` to the cursor is that of a request.
    fn requested(&self, from: usize, before: u8) -> bool {
        let rest = self.unescaped();
        let then = rest.trim_ascii_start().first().copied().unwrap_or_default();
        requests(rest) || enclosed(before, then) || keyed(&self.text[..from], METHOD_KEYS)
    }

    /// Whether the level `word` stands as a level and not as prose.
    ///
    /// One in capitals always does. Any other does in these places:
    ///
    /// - between brackets or bars, as in `[error]`, `[core:error]`, `<warn>` or `| info |`
    /// - as the value of a key, as in `level=info`
    /// - before a `:` where a field starts, as in `error: no such file` or `main.c:3:5: warning: unused`
    /// - in lowercase after the date, number or bracket that heads a line, as in `12:44:07 info started`
    /// - in lowercase at the start of a line that is set out in columns, as in `info  started`
    fn leveled(&self, from: usize, word: &[u8], before: u8, head: &Head) -> bool {
        if word[1].is_ascii_uppercase() {
            return true;
        }
        let (text, rest) = (self.text, self.unescaped());
        let next = rest.first().copied().unwrap_or_default();
        let then = rest.trim_ascii_start().first().copied().unwrap_or_default();
        let spaced =
            from == 0 || matches!(text[from - 1], b' ' | b'\t') || before != text[from - 1];
        let lower = word[0].is_ascii_lowercase();
        match (before, then) {
            _ if enclosed(before, then) => return true,
            (b'-', b'-') if spaced && next != b'-' => return true,
            (b':', b']') if !spaced => return true,
            (b'=' | b':', _) if keyed(&text[..from], LEVEL_KEYS) => return true,
            _ => {}
        }
        let starts =
            before == 0 || (spaced && b":])}>|-".contains(&before)) || before == b'[' || head.only;
        if starts && next == b':' && rest.get(1) != Some(&b':') {
            return true;
        }
        if !lower || !head.only || !spaced {
            return false;
        }
        match before {
            // A compiler's `error[E0382]: …`, or a line in columns.
            0 => next == b'[' || next == b'\t' || rest.starts_with(b"  "),
            b'.' | b')' | b',' => false,
            _ => next == b' ' && (head.leads || head.one && !matches!(word[0], b'e' | b'w')),
        }
    }
}

/// Whether the `=` at `at` joins a key to its value, as in `status=200`.
fn assigns(text: &[u8], at: usize) -> bool {
    let key = text[..at].last().is_some_and(|&b| name_byte(b));
    let value =
        text.get(at + 1).is_some_and(|&b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'>'));
    key && value
}

/// Whether the byte at `at` has a blank or an end of the line on either side.
fn bare(text: &[u8], at: usize) -> bool {
    let blank = |b: Option<&u8>| b.is_none_or(u8::is_ascii_whitespace);
    blank(text[..at].last()) && blank(text.get(at + 1))
}

/// Whether a `'` after `text` opens a string.
fn quotes(text: &[u8]) -> bool {
    match text {
        [.., a, b'b' | b'u' | b'r'] => !name_byte(*a),
        [b'b' | b'u' | b'r'] => true,
        [.., b] => !name_byte(*b),
        [] => true,
    }
}

/// Measures the terminal escape code that starts `text`, such as the `ESC [32m` that colors what follows.
fn escape(text: &[u8]) -> usize {
    if text.get(1) != Some(&b'[') {
        return 1;
    }
    let parameters = text[2..].iter().take_while(|b| matches!(b, 0x20..=0x3f)).count();
    let last = text.get(2 + parameters).is_some_and(|b| matches!(b, 0x40..=0x7e));
    2 + parameters + usize::from(last)
}

#[cfg(test)]
mod tests {
    use crate::tests::{cases, runs};
    use crate::{Lang, Token};

    cases! {
        #![lang(Log)]

        fn a_level_in_capitals_is_colored_wherever_it_is_a_whole_word() {
            "2026-12-17 12:44:07,123 - app - ERROR - no disk" => [
                Comment("2026-12-17 12:44:07,123"), Faint("-"), Faint("-"), Error("ERROR"), Faint("-"),
            ],
            "[2026-12-17 12:44:07] local.WARNING: slow" => [
                Faint("["), Comment("2026-12-17 12:44:07"), Faint("]"), Warning("WARNING:"),
            ],
            "INFO:root:ready" => [Keyword("INFO")],
            "\u{1b}[2m2026-12-17T12:44:07.123456Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m ready" => [
                Comment("2026-12-17T12:44:07.123456Z"), Keyword("INFO"),
            ],
            "FATAL CRITICAL ERR" => [Error("FATAL"), Error("CRITICAL"), Error("ERR")],
            "HTTP_ERROR INFORMATION DEBUGGER" => [],
        }

        fn a_level_in_lowercase_is_colored_where_a_field_stands() {
            "error: no such file" => [Error("error:")],
            "Warning: deprecated" => [Warning("Warning:")],
            "error[E0382]: borrow" => [Error("error"), Faint("["), Faint("]"), Faint(":")],
            "main.c:3:5: warning: unused" => [Number("3"), Number("5"), Warning("warning:")],
            "main.c:12:15: warning: unused" => [Number("12"), Number("15"), Warning("warning:")],
            "/dev/disk4: error: it failed with error: too large" => [Error("error:")],
            "[core:error] [ warn ] <notice>" => [
                Faint("["), Error("error"), Faint("]"), Faint("["), Warning("warn"), Faint("]"),
                Keyword("notice"),
            ],
            "12:44:07 info started" => [Comment("12:44:07"), Keyword("info")],
            "[web] debug started" => [Faint("["), Faint("]"), Keyword("debug")],
            "16 warn deprecated" => [Number("16"), Warning("warn")],
            "1 info using npm" => [Number("1"), Keyword("info")],
            "web-1  | info: ready" => [Faint("|"), Keyword("info:")],
            "app - error - no disk" => [Faint("-"), Error("error"), Faint("-")],
            "info  ready" => [Keyword("info")],
            "\u{1b}[31merror\u{1b}[0m: no disk" => [Error("error")],
        }

        fn a_level_is_plain_in_the_middle_of_prose() {
            "a warning about an error, for info" => [],
            "error opening the file" => [],
            "12:44:07 Error opening the file" => [Comment("12:44:07")],
            "12:44:07 no error found" => [Comment("12:44:07")],
            "1 warning generated" => [Number("1")],
            "1 error generated" => [Number("1")],
            "it failed with error: too large" => [],
            "std::error::Error in debug.log" => [],
            "app: error opening the file" => [],
            "an error-prone - error-free path" => [Faint("-").at(15)],
        }

        fn the_value_of_a_level_key_is_colored_unless_it_is_quoted() {
            "level=info severity: Error" => [Faint("="), Keyword("info"), Error("Error")],
            r#"{"level":"error"} lvl="WARN""# => [
                Faint("{"), String(r#""level""#), String(r#""error""#), Faint("}"), Faint("="), String(r#""WARN""#),
            ],
        }

        fn a_method_of_http_is_a_keyword_where_it_makes_a_request() {
            "GET /api/items -> PUT https://a.b/c" => [Keyword("GET"), Keyword("PUT")],
            r#"Started PATCH "/a" | POST     "/b""# => [
                Keyword("PATCH"), String(r#""/a""#), Faint("|"), Keyword("POST"), String(r#""/b""#),
            ],
            "http fetch HEAD 200 https://a.b 41ms" => [Keyword("HEAD"), Number("200"), Number("41ms")],
            "[DELETE] method=QUERY" => [Faint("["), Keyword("DELETE"), Faint("]"), Faint("="), Keyword("QUERY")],
            r#""GET / HTTP/1.1" 200"# => [String(r#""GET / HTTP/1.1""#), Number("200")],
        }

        fn a_method_of_http_is_plain_in_prose() {
            "HEAD is now at 4d74926, so GET it and POST a QUERY" => [],
            "the POST request has no OPTIONS" => [],
            "get /items or GET/items or WIDGET /items" => [],
            r#"say "GET it" and "POST""# => [String(r#""GET it""#), String(r#""POST""#)],
        }

        fn a_date_with_its_time_is_one_run() {
            "2026-12-17T12:44:07.123+05:30 x" => [Comment("2026-12-17T12:44:07.123+05:30")],
            "2026-12-15 01:27:25-08 x" => [Comment("2026-12-15 01:27:25-08")],
            "2026/12/17 12:44:07 x" => [Comment("2026/12/17 12:44:07")],
            "20261217T124407Z x" => [Comment("20261217T124407Z")],
            "Dec  7 00:06:40 host" => [Comment("Dec  7 00:06:40")],
            "Thu Dec 17 03:01:53.890 x" => [Comment("Thu Dec 17 03:01:53.890")],
            "at Sun Nov 29 14:31:08 2026" => [Comment("Sun Nov 29 14:31:08 2026")],
            "Thu, 17 Dec 2026 12:44:07 GMT" => [Comment("Thu, 17 Dec 2026 12:44:07 GMT")],
            "17/Dec/2026:10:00:00 +0000" => [Comment("17/Dec/2026:10:00:00 +0000")],
            "12/17/2026, 9:30 PM x" => [Comment("12/17/2026, 9:30 PM")],
            "2026-12-17 x" => [Comment("2026-12-17")],
            "9:30 x" => [Comment("9:30")],
            "May be Sun Dec" => [],
        }

        fn a_number_takes_in_its_unit() {
            "12ms 3.5µs 3.5μs 40ns 1h30m 85% 4KiB 3MB/s" => [
                Number("12ms"), Number("3.5µs"), Number("3.5μs"), Number("40ns"), Number("1h30m"), Number("85%"),
                Number("4KiB"), Number("3MB/s"),
            ],
            "-5 1.5e-3 0x1F 10.0.0.1:8080 3/10 10.0.0.0/8 n=2." => [
                Number("-5"), Number("1.5e-3"), Number("0x1F"), Address("10.0.0.1"), Faint(":"), Number("8080"), Number("3"),
                Number("10"), Address("10.0.0.0/8"), Faint("="), Number("2"),
            ],
            "from /10.0.0.1:8080" => [Address("10.0.0.1"), Faint(":"), Number("8080")],
        }

        fn an_address_is_one_run_apart_from_its_port() {
            "from ::1 to fe80::1%en0 port 22" => [Address("::1"), Address("fe80::1%en0"), Number("22")],
            "[2001:db8::ff00:42:8329]:443 2001:db8::/32" => [
                Faint("["), Address("2001:db8::ff00:42:8329"), Faint("]"), Faint(":"), Number("443"), Address("2001:db8::/32"),
            ],
            "[::]:80 :::80 ::ffff:10.0.0.1 1.2.3.4:5" => [
                Faint("["), Address("::"), Faint("]"), Faint(":"), Number("80"), Address("::"), Faint(":"), Number("80"),
                Address("::ffff:10.0.0.1"), Address("1.2.3.4"), Faint(":"), Number("5"),
            ],
            "/0:0:0:0:0:0:0:0:2181 a4:83:e7:01:22:33 00:11:22:33:44:55" => [
                Address("0:0:0:0:0:0:0:0"), Faint(":"), Number("2181"), Address("a4:83:e7:01:22:33"), Address("00:11:22:33:44:55"),
            ],
        }

        fn a_path_of_code_a_time_and_a_version_are_not_addresses() {
            "std::fmt a::b add::new dead::beef foo::1 c0::foo x::" => [Number("1")],
            "12:44:07 1.2.3 256.1.1.1 abc: 1:2:3" => [
                Comment("12:44:07"), Number("1.2.3"), Number("256.1.1.1"), Number("1"), Number("2"),
                Number("3"),
            ],
        }

        fn a_digit_inside_a_name_a_path_or_an_id_is_plain() {
            "worker-3 x86 v1.2.3 /items/42 http://10.0.0.1/2 a%20b openssl@4 3.txt 2nd 5分" => [],
            "550e8400-e29b-41d4-a716-446655440000" => [],
            "2026-12-08T21_45_48_831Z-debug-0.log" => [],
            "api.log.2026-12-17_13:53:08 a4:83:e7:11:22" => [],
            "/2026/12/17 /10" => [],
        }

        fn a_quote_opens_a_string_only_where_it_closes() {
            r#"say "a \"b\"" and 'it's c' "open 1"# => [
                String(r#""a \"b\"""#), String("'it's c'"), Number("1"),
            ],
            "can't open the users' file" => [],
            "b'abc' 'd'" => [String("'abc'"), String("'d'")],
        }

        fn a_colon_after_a_closed_bracket_and_the_equals_sign_of_a_key_are_faint() {
            "sshd[812]: Failed (b): c [d]:443" => [
                Faint("["), Number("812"), Faint("]"), Faint(":"), Faint("("), Faint(")"), Faint(":"), Faint("["),
                Faint("]"), Faint(":"), Number("443"),
            ],
            "a]: b (c: d) x=1 y=\"z\"" => [Faint("("), Faint(")"), Faint("="), Number("1"), Faint("="), String("\"z\"")],
            "a = b a==b a=> b a= b =c" => [],
        }

        fn only_matched_brackets_and_lone_dashes_and_bars_are_faint() {
            "{a [b (c)]}" => [
                Faint("{"), Faint("["), Faint("("), Faint(")"), Faint("]"), Faint("}"),
            ],
            "a) b] (c [d (e] f" => [Faint("["), Faint("]")],
            "a - b | c -- d a|b --flag -" => [Faint("-"), Faint("|"), Faint("-").at(26)],
            "[0, 1) :)" => [Number("0"), Number("1")],
            "" => [],
        }
    }

    #[test]
    fn brackets_past_the_depth_limit_are_plain_and_the_rest_still_match() {
        let text = "(".repeat(40) + &")".repeat(40);
        assert_eq!(
            runs(Lang::Log, &text),
            [("(", Token::Faint); 32]
                .into_iter()
                .chain([(")", Token::Faint); 32])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_line_of_any_bytes_keeps_its_runs_in_order_and_on_chars() {
        let fragments = [
            "Thu", ",", " ", "17", "Dec", "2026", "-", "12", ":", "T", "Z", "+", "/", ".",
            "\u{1b}", "[", "]", "(", ")", "\"", "'", "\\", "é", "µs", "e", "0x", "::", "10.0.0.1",
            "error", "INFO", "=", "level", "1", "%", "|", "0000",
        ];
        let mut seed = 7u64;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(fragments[(seed >> 33) as usize % fragments.len()]);
            }
            let (tokens, _) = crate::line(Lang::Log, crate::Carried::Code, &text);
            let mut end = 0;
            for (range, _) in tokens {
                assert!(range.start >= end && range.start < range.end, "{text:?} {range:?}");
                assert!(text.get(range.clone()).is_some(), "{text:?} {range:?}");
                end = range.end;
            }
        }
    }
}
