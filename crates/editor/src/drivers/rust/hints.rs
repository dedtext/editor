//! Rust's rules for the hints of rust-analyzer.

use crate::features::lsp::inlay::{argument, bare};
use crate::features::lsp::lambdas::{Lambdas, modified, past};

/// The closures of Rust.
pub(crate) static CLOSURES: Lambdas = Lambdas {
    names: &["f", "func", "callback", "lambda"],
    body: |text| past(modified(text, &["static", "async", "move"]).strip_prefix('|')?, "|"),
};

/// The most chars from a type hint to the code that repeats its type.
///
/// A hint whose type is repeated farther away or on a later line only peeks.
pub(crate) const MAX_REPEAT_DISTANCE: usize = 60;

/// The lifetimes that a hint leaves out.
const ELIDED: [&str; 2] = ["'static", "'_"];

/// Shortens the type in `label` for a hint.
///
/// - The lifetimes in [`ELIDED`] go, and so do the brackets that only a lifetime needed, as in `&(dyn Host + 'static)`.
/// - A function's type loses the function's name, as in `fn(u64) -> Duration`.
pub(crate) fn shortened(label: &str) -> String {
    let mut label = label.to_string();
    for lifetime in ELIDED {
        for (with, without) in [
            (format!(" + {lifetime}"), ""),
            (format!("&{lifetime} "), "&"),
            (format!("<{lifetime}, "), "<"),
            (format!(", {lifetime}>"), ">"),
            (format!(", {lifetime},"), ","),
            (format!("<{lifetime}>"), ""),
        ] {
            label = label.replace(&with, without);
        }
    }
    unbracketed(&nameless(&label))
}

/// Drops the brackets around a `dyn` or `impl` type in `label` that has no other bound.
fn unbracketed(label: &str) -> String {
    let chars: Vec<char> = label.chars().collect();
    let mut dropped = vec![false; chars.len()];
    for open in 0..chars.len() {
        let rest: String = chars[open..].iter().take(6).collect();
        if !(rest.starts_with("(dyn ") || rest.starts_with("(impl ")) {
            continue;
        }
        let mut depth = 0;
        for (close, &c) in chars.iter().enumerate().skip(open) {
            match c {
                '(' | '<' | '[' => depth += 1,
                ')' if depth == 1 => {
                    (dropped[open], dropped[close]) = (true, true);
                    break;
                }
                ')' | '>' | ']' => depth -= 1,
                '+' if depth == 1 => break,
                _ => {}
            }
        }
    }
    chars.iter().zip(dropped).filter(|(_, d)| !d).map(|(c, _)| c).collect()
}

/// Drops the name of each function in `label`, so that `fn from_secs(u64)` reads `fn(u64)`.
fn nameless(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut rest = label;
    while let Some(at) = rest.find("fn ") {
        let word_start = rest[..at].chars().last().is_none_or(|c| !c.is_alphanumeric() && c != '_');
        let after = &rest[at + 3..];
        let name = after.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(after.len());
        out.push_str(&rest[..at + 2]);
        rest = match word_start && name > 0 && after[name..].starts_with('(') {
            true => &after[name..],
            false => &rest[at + 2..],
        };
    }
    out.push_str(rest);
    out
}

/// The collections and iterators whose first type argument is the type of each item.
const COLLECTIONS: [&str; 11] = [
    "Vec", "VecDeque", "HashSet", "BTreeSet", "BinaryHeap", "LinkedList", "Iter", "IterMut",
    "IntoIter", "Drain", "Peekable",
];

/// The traits whose `Item` is the type of each item.
const ITERATORS: [&str; 4] =
    ["Iterator", "DoubleEndedIterator", "ExactSizeIterator", "IntoIterator"];

/// Unwraps a collection, slice, array or iterator type `ty` to the type of its items.
pub(crate) fn element(ty: &str) -> Option<&str> {
    let ty = bare(ty);
    if let Some(inner) = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        let mut depth = 0usize;
        for (at, c) in inner.char_indices() {
            match c {
                '(' | '[' | '<' => depth += 1,
                ')' | ']' | '>' => depth = depth.checked_sub(1)?,
                ';' if depth == 0 => return Some(inner[..at].trim()),
                _ => {}
            }
        }
        return Some(inner.trim());
    }
    let opaque = ty.strip_prefix("impl ").or_else(|| ty.strip_prefix("dyn "));
    if let Some(item) = opaque.and_then(|t| argument(t, &ITERATORS, ['<', '>'])) {
        return item.strip_prefix("Item = ").map(str::trim);
    }
    argument(ty, &COLLECTIONS, ['<', '>'])
}

/// Finds where the code that says `ty` ends in the value after a hint.
///
/// `after` is the text after a type hint, and `ty` is the type of the hint.
///
/// - Where the value starts with a path through the type, as in `Instant::now()`, the code ends with the type.
/// - Where the value is cast to the type, as in `x as usize`, the code ends with the value.
pub(crate) fn repetition(after: &str, ty: &str) -> Option<usize> {
    let value = value(after)?;
    let (value, ty) = unborrowed(value.trim_start(), ty);
    let start = value.as_ptr().addr() - after.as_ptr().addr();
    constructed(value, ty).or_else(|| cast(value, ty)).map(|end| start + end)
}

/// Whether the text of `after` up to `end` stays on the hint's line and is at most [`MAX_REPEAT_DISTANCE`] chars long.
pub(crate) fn nearby(after: &str, end: usize) -> bool {
    let reach = &after[..end];
    !reach.contains('\n') && reach.chars().count() <= MAX_REPEAT_DISTANCE
}

/// Whether the value that the name before `after` is given is a closure.
///
/// The closure already says the parameters, so a hint of the type adds only the trait and the return type.
pub(crate) fn closure(after: &str) -> bool {
    value(after).and_then(CLOSURES.body).is_some()
}

/// Strips the borrows that `value` and `ty` both start with.
fn unborrowed<'a>(mut value: &'a str, mut ty: &'a str) -> (&'a str, &'a str) {
    while let Some(borrow) =
        ["&mut ", "&"].into_iter().find(|b| value.starts_with(b) && ty.starts_with(b))
    {
        value = value[borrow.len()..].trim_start();
        ty = &ty[borrow.len()..];
    }
    (value, ty)
}

/// Whether a hint ends a line of a chain of two lines.
///
/// `line` is the text of the hint's line before the hint, and `after` is the text after the hint. The next line's
/// method already says what a chain of two lines does, so only a longer chain, whose type changes between its steps,
/// gets the hints.
pub(crate) fn short_chain(line: &str, after: &str) -> bool {
    let mut lines = after.split('\n');
    let ends_line = lines.next().is_some_and(|rest| rest.trim().is_empty());
    let step = |text: Option<&str>| text.is_some_and(|text| text.trim_start().starts_with('.'));
    ends_line && step(lines.next()) && !step(Some(line)) && !step(lines.next())
}

/// Whether a hint ends a line of a method chain that goes on in the next line.
pub(crate) fn chain_step(after: &str) -> bool {
    let mut lines = after.split('\n');
    let ends_line = lines.next().is_some_and(|rest| rest.trim().is_empty());
    ends_line && lines.next().is_some_and(|next| next.trim_start().starts_with('.'))
}

/// Whether a hint ends a chain whose last call names its type.
///
/// `line` is the text of the hint's line before the hint, and `after` is the text after the hint.
pub(crate) fn turbofish_chain(line: &str, after: &str) -> bool {
    let call = line.trim_end().rsplit('.').next().unwrap_or("");
    chain_step(after) && call.contains("::<") && call.ends_with(')')
}

/// Whether a hint is the type of a closure's parameter.
///
/// `line` is the text of the hint's line before the hint, and `after` is the text after the hint. The hint is inside
/// the bars of a closure where an odd number of bars that are not `||` come before it.
pub(crate) fn closure_parameter(line: &str, after: &str) -> bool {
    let bars = line.replace("||", "").matches('|').count();
    let next = after.trim_start().chars().next();
    bars % 2 == 1 && matches!(next, Some('|' | ',' | ')'))
}

/// Whether a pattern around the start of `after` is followed by its type.
pub(crate) fn annotated(after: &str) -> bool {
    let mut depth = 0usize;
    for (at, c) in after.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' if depth > 0 => depth -= 1,
            ')' | ']' => {
                let rest = after[at + 1..].trim_start();
                if rest.starts_with(':') && !rest.starts_with("::") {
                    return true;
                }
            }
            '{' | '}' | ';' | '=' | '|' if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

/// The value that `after` gives the name before it, up to the end of its statement, if `after` starts with `=`.
fn value(after: &str) -> Option<&str> {
    let rest = after.trim_start().strip_prefix('=')?;
    if rest.starts_with(['=', '>']) {
        return None;
    }
    let mut depth = 0usize;
    for (at, c) in rest.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return Some(rest[..at].trim()),
            ')' | ']' | '}' => depth -= 1,
            ';' if depth == 0 => return Some(rest[..at].trim()),
            _ => {}
        }
    }
    Some(rest.trim())
}

/// Measures how far into `value` the type `ty` ends.
fn constructed(value: &str, ty: &str) -> Option<usize> {
    let plain = |c: char| c.is_alphanumeric() || c == '_';
    let name = ty
        .rsplit("::")
        .next()
        .filter(|n| !n.is_empty() && ty.chars().all(|c| plain(c) || c == ':'))?;
    let end = value.find(|c: char| !plain(c) && c != ':').unwrap_or(value.len());
    let mut ends = Vec::new();
    for part in value[..end].split("::") {
        let start = part.as_ptr().addr() - value.as_ptr().addr();
        ends.push((part, start + part.len()));
    }
    ends.iter().rev().take(2).find(|(part, _)| *part == name).map(|(_, end)| *end)
}

/// Measures `value` where `value` ends in a cast to `ty`, as in `(row as f32 / height) as usize`.
fn cast(value: &str, ty: &str) -> Option<usize> {
    let casts = value.strip_suffix(ty).is_some_and(|rest| {
        let rest = rest.trim_end();
        rest.strip_suffix("as").is_some_and(|before| before.ends_with([' ', ')']))
    });
    casts.then_some(value.len())
}

#[cfg(test)]
mod tests {
    use super::{
        annotated, closure, closure_parameter, element, nearby, repetition, short_chain, shortened,
        turbofish_chain,
    };

    fn repeats(after: &str, ty: &str) -> bool {
        annotated(after) || repetition(after, ty).is_some()
    }

    #[test]
    fn a_pattern_with_its_type_repeats_the_type() {
        assert!(repeats(", link): (&dyn Host, impl Linker<T>),", "&dyn Host"));
        assert!(repeats("), c): ((u8, u8), u8) = x;", "u8"));
        assert!(!repeats(", b) = (1, 2);", "u8"));
        assert!(!repeats("| u.native.is_none())", "&&Extern"));
        assert!(!repeats(") = opt {", "u8"));
        assert!(!repeats(") in pairs { x::y }", "u8"));
    }

    #[test]
    fn a_value_that_starts_with_the_type_repeats_it() {
        assert!(repeats(" = Instant::now();", "Instant"));
        assert!(repeats(" = ui::testing::Screen::new(egui::vec2(1.0, 2.0));", "Screen"));
        assert!(repeats(" = Severity::Low;", "Severity"));
        assert!(repeats(" = Lowered;", "Lowered"));
        assert!(repeats(" = &Why;", "&Why"));
        assert!(repeats(" = &mut Vec::new();", "&mut Vec"));
        assert!(!repeats(" = &Why;", "Why"));
        assert!(!repeats(" = Why;", "&Why"));
        assert!(!repeats(" = Instant::now().elapsed();", "Duration"));
        assert!(!repeats(" = Vec::new();", "Vec<String>"));
        assert!(!repeats(" = Duration::from_secs;", "fn(u64) -> Duration"));
        assert!(!repeats(" == Instant::now()", "Instant"));
    }

    #[test]
    fn a_repetition_ends_with_the_type_or_the_cast_value() {
        assert_eq!(repetition(" = Instant::now();", "Instant"), Some(10));
        assert_eq!(repetition(" = ui::testing::Screen::new(x);", "Screen"), Some(22));
        assert_eq!(repetition(" = &Why;", "&Why"), Some(7));
        assert_eq!(repetition(" = n as u8;", "u8"), Some(10));
        assert_eq!(repetition(" = Vec::new();", "Vec<String>"), None);
    }

    #[test]
    fn a_repetition_is_nearby_only_on_the_hints_line_within_sixty_chars() {
        let after = " = (row as f32 / track.height() * len) as usize;";
        assert!(nearby(after, repetition(after, "usize").unwrap()));
        let far = format!(" = ({} as f32) as usize;", "row".repeat(20));
        assert!(!nearby(&far, repetition(&far, "usize").unwrap()));
        let later = " =\n    Instant::now();";
        assert!(!nearby(later, repetition(later, "Instant").unwrap()));
    }

    #[test]
    fn only_a_chain_split_over_two_lines_is_short() {
        assert!(short_chain(
            "    labels.iter().chain([7, 8])",
            "\n        .for_each(drop);\n    let x = 1;"
        ));
        assert!(!short_chain("    labels.iter()", "\n        .map(f)\n        .for_each(drop);"));
        assert!(!short_chain("        .map(f)", "\n        .for_each(drop);\n"));
        assert!(!short_chain("    let groups", " = labels.iter();\n        .map(f)"));
        assert!(!short_chain("    labels.iter()", "\n    let x = 1;"));
    }

    #[test]
    fn a_chain_line_that_ends_in_a_turbofish_names_its_type() {
        assert!(turbofish_chain("        .collect::<Vec<_>>()", "\n        .join(\", \");"));
        assert!(turbofish_chain("    xs.iter().sum::<f64>()", "\n        .sqrt();"));
        assert!(!turbofish_chain("        .collect()", "\n        .join(\", \");"));
        assert!(!turbofish_chain("        .collect::<Vec<_>>()", ";\n    let x = 1;"));
    }

    #[test]
    fn a_hint_inside_a_closures_bars_is_a_parameter() {
        assert!(closure_parameter("    .map(|e", "| e.words as f64)"));
        assert!(closure_parameter("    .fold(0, |sum, n", "| sum + n)"));
        assert!(closure_parameter("    .fold(0, |sum", ", n| sum + n)"));
        assert!(!closure_parameter("    let total", " = a || b;"));
        assert!(!closure_parameter("    xs.map(|e| e.words).collect::<Vec<_>>(); let x", " = 1;"));
    }

    #[test]
    fn only_a_value_that_is_itself_a_closure_is_a_closure() {
        assert!(closure(" = |c: Option<char>| c.map_or(0, char::len_utf8);"));
        assert!(closure(" = |from: usize, digit: fn(&u8) -> bool| {\n    from\n};"));
        assert!(closure(" = || 1;"));
        assert!(closure(" = move |x| x + n;"));
        assert!(closure(" =\n    async move |x| x;"));
        assert!(!closure(" = make_adder(1);"));
        assert!(!closure(" = xs.iter().map(|x| x + 1);"));
        assert!(!closure(" = moved || done;"));
        assert!(!closure("| c.len_utf8());"));
    }

    #[test]
    fn a_value_cast_to_the_type_repeats_it() {
        assert!(repeats(" = (row as f32 / track.height() * len) as usize;", "usize"));
        assert!(repeats(" = n as u8;", "u8"));
        assert!(!repeats(" = (n as u8) + 1;", "u8"));
        assert!(!repeats(" = alias;", "as"));
    }

    #[test]
    fn elided_lifetimes_go_and_named_ones_stay() {
        assert_eq!(shortened(": &(dyn Host + 'static)"), ": &dyn Host");
        assert_eq!(
            shortened(": impl Iterator<Item = &[Action<'_, …>]>"),
            ": impl Iterator<Item = &[Action<…>]>"
        );
        assert_eq!(shortened(": &'static str"), ": &str");
        assert_eq!(shortened(": Ref<'_>"), ": Ref");
        assert_eq!(shortened(": Pair<T, '_, U>"), ": Pair<T, U>");
        assert_eq!(shortened(": &'a Cell<'a, '_>"), ": &'a Cell<'a>");
        assert_eq!(shortened(": Box<dyn Fn() + Send + 'static>"), ": Box<dyn Fn() + Send>");
    }

    #[test]
    fn brackets_stay_around_a_type_with_another_bound() {
        assert_eq!(shortened(": &(dyn Host + Send)"), ": &(dyn Host + Send)");
        assert_eq!(shortened(": &(impl Fn(u8) + 'static)"), ": &impl Fn(u8)");
        assert_eq!(shortened(": (u8, &str)"), ": (u8, &str)");
    }

    #[test]
    fn a_function_type_loses_the_name_of_its_function() {
        assert_eq!(shortened(": fn from_secs(u64) -> Duration"), ": fn(u64) -> Duration");
        assert_eq!(shortened(": fn(u8) -> fn new() -> T"), ": fn(u8) -> fn() -> T");
        assert_eq!(shortened(": impl Fn(Option<char>) -> …"), ": impl Fn(Option<char>) -> …");
        assert_eq!(shortened(": Defn something"), ": Defn something");
    }

    #[test]
    fn an_element_is_the_item_of_a_collection_slice_array_or_iterator() {
        assert_eq!(element("Vec<(u8, Command)>"), Some("(u8, Command)"));
        assert_eq!(element(": &[(u8, Command)]"), Some("(u8, Command)"));
        assert_eq!(element("&mut [[u8; 4]; 2]"), Some("[u8; 4]"));
        assert_eq!(element("Iter<'a, Row>"), Some("Row"));
        assert_eq!(element("impl Iterator<Item = &Row>"), Some("&Row"));
        assert_eq!(element("HashMap<u8, Row>"), None);
        assert_eq!(element("ChunkBy<(u8, Command), …>"), None);
        assert_eq!(element("Option<Row>"), None);
    }
}
