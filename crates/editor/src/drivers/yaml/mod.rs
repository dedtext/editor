//! The mappings of a YAML file.

pub(crate) mod complete;

use crate::features::runner::{indent, indented_end};

/// A key of a mapping, through the last line of its value.
pub(crate) struct Entry<'t> {
    pub(crate) line: usize,
    pub(crate) end: usize,
    pub(crate) key: &'t str,
    /// The value on the key's own line, without a comment.
    pub(crate) value: &'t str,
}

/// Looks for the key `key` outside every mapping.
pub(crate) fn top_level(lines: &[&str], key: &str) -> Option<usize> {
    let heads = |line: &str| uncommented(line).strip_suffix(':').map(unquoted) == Some(key);
    lines.iter().position(|line| indent(line) == 0 && heads(line))
}

/// Lists the keys of the mapping that is the value of the key on the line `parent`.
pub(crate) fn entries<'t>(lines: &[&'t str], parent: usize) -> Vec<Entry<'t>> {
    let mut level = None;
    let mut found = Vec::new();
    for line in parent + 1..=indented_end(lines, parent) {
        let (text, at) = (uncommented(lines[line]), indent(lines[line]));
        if text.is_empty() || *level.get_or_insert(at) != at {
            continue;
        }
        let pair = text.split_once(": ").or_else(|| Some((text.strip_suffix(':')?, "")));
        let Some((key, value)) = pair else { continue };
        let end = indented_end(lines, line);
        found.push(Entry { line, end, key: unquoted(key), value: value.trim() });
    }
    found
}

/// Strips the spaces around `line` and its comment.
pub(crate) fn uncommented(line: &str) -> &str {
    let line = line.trim();
    let bytes = line.as_bytes();
    // The last byte that is not a space, since a quote inside a plain value, as in `it's`, does not open a string.
    let (mut at, mut last, mut quote) = (0, None, None);
    while let Some(&b) = bytes.get(at) {
        match quote {
            Some(b'"') if b == b'\\' => at += 1,
            Some(b'\'') if bytes[at..].starts_with(b"''") => at += 1,
            Some(open) if b == open => quote = None,
            Some(_) => {}
            None if b == b'#' && (at == 0 || bytes[at - 1].is_ascii_whitespace()) => {
                return line[..at].trim_end();
            }
            None if matches!(b, b'"' | b'\'')
                && last.is_none_or(|last| b":-[{,".contains(&last)) =>
            {
                quote = Some(b);
            }
            None => {}
        }
        last = if b.is_ascii_whitespace() { last } else { Some(b) };
        at += 1;
    }
    line
}

/// Strips the quotes around `value` even where the closing one is not typed yet.
pub(crate) fn unquoted(value: &str) -> &str {
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
    let Some(quote) = quote else { return value };
    let inside = &value[1..];
    inside.strip_suffix(quote).unwrap_or(inside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_starts_at_a_hash_after_a_space_outside_a_quoted_value() {
        for (line, code) in [
            ("  a: b # c", "a: b"),
            ("# c", ""),
            ("a: b#c", "a: b#c"),
            ("a: 'b # ''c # d' # e", "a: 'b # ''c # d'"),
            (r#"- "b \" # c" # d"#, r#"- "b \" # c""#),
            ("a: it's # c", "a: it's"),
            ("a: ['b # c', d] # e", "a: ['b # c', d]"),
            ("a: 'é # b", "a: 'é # b"),
        ] {
            assert_eq!(uncommented(line), code, "{line}");
        }
    }
}
