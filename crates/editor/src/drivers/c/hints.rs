//! The rules for when a hint of clangd shows.
//!
//! clangd labels each value of a braced list that has no designator, by its index as `[0]=` or by its field as `.x=`.

use ropey::Rope;
use ui::code::{Inlay, InlayKind};

use crate::features::lsp::dialect::Tier;
use crate::features::lsp::inlay::passes;

/// The most chars before the first hint and after the last that are read for the lists around them.
const SCAN: usize = 1 << 16;

/// The most values of a list whose indices a glance tells.
const GLANCE: usize = 4;

/// The most chars of an argument that are read to see whether it is a literal.
const LITERAL: usize = 64;

/// Rates a hint by the value after it.
///
/// - A field never shows before a variable or a field of the same name.
/// - A parameter of one letter only peeks, unless its argument is a literal.
pub(super) fn value(inlay: &Inlay, text: &Rope) -> Tier {
    let name = inlay.label.trim().trim_end_matches([':', '=']);
    match inlay.kind {
        InlayKind::Other => {
            let field = name.rsplit_once('.').map(|(_, field)| field);
            match field.is_some_and(|field| passes(text, inlay.at, field)) {
                true => Tier::Never,
                false => Tier::Always,
            }
        }
        InlayKind::Parameter if letter(name) && !literal(text, inlay.at) => Tier::Peek,
        _ => Tier::Always,
    }
}

/// Whether `name` is one letter, perhaps with a digit after it, as in `n` and `s1`.
fn letter(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(char::is_alphabetic)
        && chars.next().is_none_or(|c| c.is_ascii_digit())
        && chars.next().is_none()
}

/// Whether the argument at char `at` of `text` is a literal, such as `-1`, `'a'` or `NULL`.
fn literal(text: &Rope, at: usize) -> bool {
    let after = text.chars_at(at.min(text.len_chars())).take(LITERAL).collect::<String>();
    if after.starts_with(['"', '\'']) {
        return true;
    }
    let Some(end) = after.find([',', ')']) else { return false };
    let argument = after[..end].trim();
    let number = argument.trim_start_matches(['-', '+']);
    ["NULL", "nullptr", "true", "false"].contains(&argument)
        || number.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && number.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '\''))
}

/// Rates each index of the sorted hints `inlays` by the list around it.
///
/// Some indices never show:
///
/// - an index in parentheses, which is of a list in the expansion of a macro;
/// - the index of the only value of a list, as in `{0}`.
///
/// Others always show:
///
/// - the index after a value with a designator, as in `{[BLUE] = 1, 2}`;
/// - the index that starts a row whose own braces are left out, as `[1][0]=` does.
///
/// Every index of a list of more than [`GLANCE`] values shows if most values are wider than their indices. Else only
/// those that start a line do. The rest peek.
pub(super) fn indices(text: &Rope, inlays: &[Inlay]) -> Vec<Tier> {
    let index = |i: &Inlay| {
        i.kind == InlayKind::Other && i.label.trim().starts_with('[') && !i.label.contains('.')
    };
    let places: Vec<usize> = inlays.iter().filter(|i| index(i)).map(|i| i.at).collect();
    let mut entries = entries(text, &places).into_iter();
    let tier = |inlay: &Inlay| {
        let Some(entry) = index(inlay).then(|| entries.next()).flatten() else {
            return Tier::Always;
        };
        let label = inlay.label.trim();
        let row = label.matches('[').count() > 1;
        let list = entry.list;
        if list.bracket == Some('(') || list.closed && list.count == 1 {
            Tier::Never
        } else if entry.after_designator || row && label.ends_with("[0]=") {
            Tier::Always
        } else if row || list.closed && list.count <= GLANCE {
            Tier::Peek
        } else if list.wide * 2 > list.count || starts_line(text, inlay.at) {
            Tier::Always
        } else {
            Tier::Peek
        }
    };
    inlays.iter().map(tier).collect()
}

/// Whether only spaces come before char `at` in its line.
fn starts_line(text: &Rope, at: usize) -> bool {
    let before = text.chars_at(at.min(text.len_chars())).reversed();
    before.take_while(|&c| c != '\n').all(char::is_whitespace)
}

/// The values between two brackets.
#[derive(Debug, Clone, Copy, Default)]
struct List {
    /// The bracket that opens the list, if it was read.
    bracket: Option<char>,
    /// Whether both of its brackets were read, so that `count` is of every value.
    closed: bool,
    count: usize,
    /// The number of values that are wider than the hint of their index.
    wide: usize,
}

/// A value of a list.
#[derive(Debug, Clone, Copy)]
struct Entry {
    list: List,
    after_designator: bool,
}

/// A list whose closing bracket is not read yet.
#[derive(Default)]
struct Open {
    list: usize,
    /// The first and the last char of the value being read.
    span: Option<(usize, usize)>,
    /// Whether the value being read starts with the `[` of a designator or a lambda.
    bracketed: bool,
    designator: bool,
    after_designator: bool,
}

impl Open {
    /// Adds the char `c` at `at` to the value being read.
    fn extend(&mut self, at: usize, c: char) {
        match &mut self.span {
            Some((_, last)) => *last = at,
            None => (self.span, self.bracketed) = (Some((at, at)), c == '['),
        }
        self.designator |= self.bracketed && c == '=';
    }

    /// Ends the value being read and counts it in `list`.
    fn end(&mut self, list: &mut List) {
        let Some((first, last)) = self.span.take() else { return };
        let label = format!("[{}]=", list.count).len();
        list.wide += usize::from(last + 1 - first > label);
        list.count += 1;
        self.after_designator = std::mem::take(&mut self.designator);
    }
}

/// Finds the value that starts at each of the sorted chars `places` of `text`.
fn entries(text: &Rope, places: &[usize]) -> Vec<Entry> {
    let (Some(first), Some(last)) = (places.first(), places.last()) else { return Vec::new() };
    let from = text.line_to_char(text.char_to_line(first.saturating_sub(SCAN)));
    let to = (last + SCAN).min(text.len_chars());
    let chars: Vec<char> = text.slice(from..to.max(from)).chars().collect();
    let mut lists = vec![List::default()];
    let mut open = vec![Open::default()];
    let mut found = Vec::with_capacity(places.len());
    let mut remaining = places.iter().peekable();
    for (i, (&c, code)) in chars.iter().zip(code(&chars)).enumerate() {
        let at = from + i;
        let Some(current) = open.last_mut() else { break };
        while remaining.next_if(|&&place| place <= at).is_some() {
            found.push((current.list, current.after_designator));
        }
        match c {
            ',' if code => current.end(&mut lists[current.list]),
            ')' | ']' | '}' if code => {
                current.end(&mut lists[current.list]);
                lists[current.list].closed = lists[current.list].bracket.is_some();
                open.pop();
                match open.last_mut() {
                    Some(outer) => outer.extend(at, c),
                    None => {
                        open.push(Open { list: lists.len(), ..Open::default() });
                        lists.push(List::default());
                    }
                }
            }
            _ if c.is_whitespace() => {}
            '(' | '[' | '{' if code => {
                current.extend(at, c);
                open.push(Open { list: lists.len(), ..Open::default() });
                lists.push(List { bracket: Some(c), ..List::default() });
            }
            // The hint of a value comes after a comment before it, so a comment is no part of a value.
            _ if code => current.extend(at, c),
            '"' | '\'' => current.extend(at, '"'),
            _ => {}
        }
    }
    let entry =
        |(list, after_designator): (usize, bool)| Entry { list: lists[list], after_designator };
    let mut entries: Vec<Entry> = found.into_iter().map(entry).collect();
    // A hint at the end of the text is in a list that is not closed.
    entries.resize(places.len(), Entry { list: List::default(), after_designator: false });
    entries
}

/// Marks the chars of `chars` that are outside strings, characters and comments.
pub(super) fn code(chars: &[char]) -> Vec<bool> {
    let mut marks = vec![true; chars.len()];
    let mut at = 0;
    while at < chars.len() {
        let next = chars.get(at + 1);
        let separator = || at > 0 && chars[at - 1].is_ascii_digit();
        let end = match chars[at] {
            '/' if next == Some(&'/') => line_end(chars, at),
            '/' if next == Some(&'*') => {
                let close = chars[at + 2..].windows(2).position(|pair| pair == ['*', '/']);
                close.map_or(chars.len(), |close| at + 2 + close + 2)
            }
            '\'' if separator() => at,
            quote @ ('"' | '\'') => {
                let mut end = at + 1;
                while end < chars.len() && chars[end] != quote && chars[end] != '\n' {
                    end += if chars[end] == '\\' { 2 } else { 1 };
                }
                (end + 1).min(chars.len())
            }
            _ => at,
        };
        marks[at..end].fill(false);
        at = end.max(at + 1);
    }
    marks
}

fn line_end(chars: &[char], at: usize) -> usize {
    chars[at..].iter().position(|&c| c == '\n').map_or(chars.len(), |length| at + length)
}

#[cfg(test)]
mod tests {
    use ropey::Rope;
    use ui::code::{Inlay, InlayKind};

    use super::{indices, value};
    use crate::features::lsp::dialect::Tier;

    /// Rewrites `marked` to put a hint that peeks between `‹` and `›`, and to drop one that never shows.
    fn drawn(marked: &str) -> String {
        let (mut text, mut inlays) = (String::new(), Vec::new());
        for part in marked.split('«') {
            let (label, code) = part.split_once('»').unwrap_or(("", part));
            if !label.is_empty() {
                let kind = match label.ends_with(':') {
                    true => InlayKind::Parameter,
                    false => InlayKind::Other,
                };
                let at = text.chars().count();
                inlays.push(Inlay { at, label: label.into(), kind, droppable: false, peek: false });
            }
            text.push_str(code);
        }
        let rope = Rope::from(text.as_str());
        let tiers = indices(&rope, &inlays);
        let mut chars: Vec<String> = text.chars().map(String::from).collect();
        for (inlay, tier) in inlays.iter().zip(tiers) {
            let hint = match tier.min(value(inlay, &rope)) {
                Tier::Always => format!("«{}»", inlay.label),
                Tier::Peek => format!("‹{}›", inlay.label),
                Tier::Never => continue,
            };
            chars[inlay.at].insert_str(0, &hint);
        }
        chars.concat()
    }

    fn array(values: &[&str], separator: &str) -> String {
        let hinted = values.iter().enumerate().map(|(i, value)| format!("«[{i}]=»{value}"));
        format!("x[] = {{{}}};", hinted.collect::<Vec<_>>().join(separator))
    }

    #[test]
    fn the_indices_of_a_short_list_peek_and_that_of_an_only_value_never_shows() {
        assert_eq!(drawn("x[] = {«[0]=»t0, «[1]=»t1};"), "x[] = {‹[0]=›t0, ‹[1]=›t1};");
        assert_eq!(drawn("c[4][2] = {«[0]=»{«[0]=»{0.0}}};"), "c[4][2] = {{{0.0}}};");
        assert_eq!(drawn("x[] = {«[0]=»7,};"), "x[] = {7,};");
    }

    #[test]
    fn every_index_of_a_long_list_of_wide_values_shows() {
        let wide = array(&["1.0", "24.0", "120.0", "5040.0", "40320.0"], ", ");
        assert_eq!(drawn(&wide), wide);
        let commas = array(&["\"a, b\"", "'\\''", "f(1, 2)", "/* c, */ 1"], ", ");
        assert!(drawn(&commas).contains("‹[0]=›"), "{}", drawn(&commas));
    }

    #[test]
    fn a_long_list_of_narrow_values_shows_only_the_indices_that_start_a_line() {
        let line = array(&["1", "2", "3", "4", "5", "6"], ", ");
        assert_eq!(drawn(&line), line.replace('«', "‹").replace('»', "›"));
        let lines = "x[] = {\n  «[0]=»1, «[1]=»2, «[2]=»3,\n  «[3]=»4, «[4]=»5, «[5]=»6,\n};";
        let shown = "x[] = {\n  «[0]=»1, ‹[1]=›2, ‹[2]=›3,\n  «[3]=»4, ‹[4]=›5, ‹[5]=›6,\n};";
        assert_eq!(drawn(lines), shown);
    }

    #[test]
    fn an_index_in_the_parentheses_of_a_macro_never_shows() {
        assert_eq!(drawn("raised(«[0]=»message, «[1]=»s[0]);"), "raised(message, s[0]);");
        assert_eq!(drawn("x[] = {«[0]=»(1), «[1]=»(2)};"), "x[] = {‹[0]=›(1), ‹[1]=›(2)};");
    }

    #[test]
    fn an_index_shows_after_a_designator_and_not_after_a_lambda() {
        let after = "x[] = {«[0]=»1, [BLUE] = 2, «[6]=»3, «[7]=»4};";
        assert_eq!(drawn(after), "x[] = {‹[0]=›1, [BLUE] = 2, «[6]=»3, ‹[7]=›4};");
        let lambda = "x[] = {«[0]=»[=] { int a = 1; }, «[1]=»g};";
        assert_eq!(drawn(lambda), "x[] = {‹[0]=›[=] { int a = 1; }, ‹[1]=›g};");
    }

    #[test]
    fn only_the_index_that_starts_a_row_without_braces_shows() {
        let rows = "m[2][2] = {«[0][0]=»1, «[0][1]=»2, «[1][0]=»3, «[1][1]=»4};";
        let shown = "m[2][2] = {«[0][0]=»1, ‹[0][1]=›2, «[1][0]=»3, ‹[1][1]=›4};";
        assert_eq!(drawn(rows), shown);
    }

    #[test]
    fn a_field_shows_unless_its_value_has_the_same_name() {
        assert_eq!(drawn("p = {«.x=»1, «.y=»2};"), "p = {«.x=»1, «.y=»2};");
        assert_eq!(drawn("p = {«.x=»x, «.a.y=»q->y};"), "p = {x, q->y};");
        assert_eq!(drawn("p = {«.x=»y, «.y=»x};"), "p = {«.x=»y, «.y=»x};");
    }

    #[test]
    fn a_parameter_of_one_letter_shows_only_before_a_literal() {
        let call = "memcmp(«s1:»a + 1, «s2:»b, «n:»width - 1);";
        assert_eq!(drawn(call), "memcmp(‹s1:›a + 1, ‹s2:›b, ‹n:›width - 1);");
        let call = "memset(p, «c:»0, «n:»sizeof *p);";
        assert_eq!(drawn(call), "memset(p, «c:»0, ‹n:›sizeof *p);");
        let call = "part(s, «lead:»0, «trail:»len - at);";
        assert_eq!(drawn(call), call);
    }
}
