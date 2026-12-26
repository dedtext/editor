//! reStructuredText rewritten as CommonMark line for line.
//!
//! Each line of the source becomes one line of the rewrite. Some cases put more than one line in its place:
//!
//! - a block of code with no blank line before or after it for a fence to take;
//! - a table with fewer source lines than rows, such as a `list-table` of one column.
//!
//! Markup that has no place in CommonMark, such as a comment, a target or a directive's options, becomes blank.

use std::collections::HashMap;

mod docstring;
pub(crate) mod table;

pub(crate) use docstring::docstring;
use table::{pipe_table, table};

use crate::views::Preview;

/// The document of a reStructuredText file.
pub(crate) static PREVIEW: Preview = Preview {
    build: Some(|doc, _| {
        let source = String::from(doc.text());
        Box::new(ui::code::Document::page_from(commonmark(&source), &source))
    }),
    ..crate::views::document::PREVIEW
};

/// The depth of blocks nested in blocks past which the lines of a block are read as plain text.
const DEPTH: usize = 32;

/// The text or image that a substitution such as `|name|` stands for.
enum Substitution {
    Text(String),
    Image(String),
}

/// The state of a rewrite.
struct Rewrite {
    /// The URL of each external target.
    targets: HashMap<String, String>,
    /// What each substitution stands for, by its name.
    substitutions: HashMap<String, Substitution>,
    /// The adornment of each level of title in the order of first use.
    levels: Vec<(char, bool)>,
    /// The count of auto-numbered footnotes that the text has referred to.
    footnote_refs: usize,
    /// The count of auto-numbered footnotes that the text has defined.
    footnotes: usize,
    /// The count of blocks that contain the block being rewritten.
    depth: usize,
}

/// `source` as CommonMark.
pub(crate) fn commonmark(source: &str) -> String {
    let lines: Vec<&str> = source.split('\n').map(|line| line.trim_end_matches('\r')).collect();
    let mut rewrite = Rewrite {
        targets: HashMap::new(),
        substitutions: HashMap::new(),
        levels: Vec::new(),
        footnote_refs: 0,
        footnotes: 0,
        depth: 0,
    };
    rewrite.define(&lines);
    rewrite.block(&lines).join("\n")
}

/// Lowercases a target's name and makes each run of blanks one space.
fn normal(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Counts the bytes of blanks that `line` starts with.
fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// `lines` set out by the indent that they all share, ignoring blank lines.
fn dedent<'t>(lines: &[&'t str]) -> Vec<&'t str> {
    let shared =
        lines.iter().filter(|line| !blank(line)).map(|line| indent(line)).min().unwrap_or(0);
    lines.iter().map(|line| if blank(line) { "" } else { &line[shared..] }).collect()
}

/// Scans the lines from `from` that are blank or set in, and returns where they end without their last blank lines.
fn extent(lines: &[&str], from: usize) -> usize {
    let mut end = from;
    for (at, line) in lines.iter().enumerate().skip(from) {
        if !blank(line) && indent(line) == 0 {
            break;
        }
        if !blank(line) {
            end = at + 1;
        }
    }
    end
}

/// Whether `line` is a section title's adornment.
fn adornment(line: &str) -> Option<char> {
    let mark = line.chars().next().filter(char::is_ascii_punctuation)?;
    (line.len() >= 3 && line.chars().all(|c| c == mark) && line != "...").then_some(mark)
}

/// Reads the marker of a list item that starts `line`.
fn list_marker(line: &str) -> Option<(&str, usize)> {
    let bytes = line.as_bytes();
    let length = match bytes.first()? {
        b'-' | b'*' | b'+' => 1,
        _ if line.starts_with('•') => '•'.len_utf8(),
        b'(' => {
            let label =
                bytes[1..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'#').count();
            (label > 0 && bytes.get(1 + label) == Some(&b')')).then_some(label + 2)?
        }
        _ => {
            let label =
                bytes.iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'#').count();
            let numbered = bytes[..label].iter().all(u8::is_ascii_digit) || label == 1;
            (label > 0 && numbered && matches!(bytes.get(label), Some(b'.' | b')')))
                .then_some(label + 1)?
        }
    };
    let after = line[length..].len() - line[length..].trim_start().len();
    (after > 0 || length == line.len()).then_some((&line[..length], length + after))
}

/// Reads the name of a field that starts `line`, such as `param x` in `:param x: The value.`, and the text after the name.
fn field(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix(':')?;
    if rest.starts_with([' ', ':']) {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b':' if bytes.get(at + 1).is_none_or(|b| b.is_ascii_whitespace()) => {
                return Some((&rest[..at], rest[at + 1..].trim_start()));
            }
            b':' if bytes.get(at + 1) == Some(&b'`') => return None,
            _ => {}
        }
        at += 1;
    }
    None
}

/// Makes a fence of backticks longer than any run of backticks in `lines`, and at least three long.
fn backtick_fence(lines: &[&str]) -> String {
    let longest = lines.iter().flat_map(|line| line.split(|c| c != '`')).map(str::len).max();
    "`".repeat(longest.unwrap_or(0).max(2) + 1)
}

/// `text` as a CommonMark code span.
fn code_span(text: &str) -> String {
    let text = text.replace('\n', " ");
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let ticks = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{ticks}{pad}{text}{pad}{ticks}")
}

/// `text` with the chars that CommonMark would read as markup escaped, so that it reads as written.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '&' | '|') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `line` with a backslash before a mark at its start that CommonMark would read as a block, such as `#` or `1.`.
fn unblocked(line: &str) -> String {
    let marked = line.starts_with(['#', '>', '='])
        || ["- ", "+ ", "* "].iter().any(|mark| line.starts_with(mark))
        || line == "-"
        || line == "+";
    if marked {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let ordered = digits > 0
        && matches!(line.as_bytes().get(digits), Some(b'.' | b')'))
        && line.as_bytes().get(digits + 1).is_none_or(|b| *b == b' ');
    if ordered {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_string()
}

/// Puts `line` before every line of `text` that is not blank, and `bare` before the blank lines.
fn prefixed(text: &str, line: &str, bare: &str) -> String {
    let lines = text
        .split('\n')
        .map(|text| if text.is_empty() { bare.to_string() } else { format!("{line}{text}") });
    lines.collect::<Vec<_>>().join("\n")
}

/// Writes `lines` into the `count` lines of the rewrite from `out`'s end.
pub(crate) fn place(out: &mut Vec<String>, lines: Vec<String>, count: usize) {
    let mut lines = lines.into_iter();
    for _ in 0..count.saturating_sub(1) {
        out.push(lines.next().unwrap_or_default());
    }
    if count > 0 {
        out.push(lines.collect::<Vec<_>>().join("\n"));
    }
}

impl Rewrite {
    /// Reads the targets and substitutions that `lines` define.
    fn define(&mut self, lines: &[&str]) {
        for line in lines {
            let Some(rest) = line.trim_start().strip_prefix(".. ") else { continue };
            if let Some(target) = rest.strip_prefix('_') {
                let target = target.trim_start_matches('`');
                let Some((name, url)) = target.split_once(':') else { continue };
                let (name, url) = (name.trim_end_matches('`'), url.trim());
                if !url.is_empty() && !url.ends_with('_') {
                    self.targets.insert(normal(name), url.to_string());
                }
            } else if let Some(rest) = rest.strip_prefix('|') {
                let Some((name, directive)) = rest.split_once('|') else { continue };
                let directive = directive.trim_start();
                let substitution = if let Some(text) = directive.strip_prefix("replace::") {
                    Substitution::Text(text.trim().to_string())
                } else if let Some(path) = directive.strip_prefix("image::") {
                    Substitution::Image(path.trim().to_string())
                } else {
                    continue;
                };
                self.substitutions.insert(name.to_string(), substitution);
            }
        }
    }

    /// Rewrites each of `lines` as a line of CommonMark.
    fn block(&mut self, lines: &[&str]) -> Vec<String> {
        if self.depth >= DEPTH {
            return lines.iter().map(|line| unblocked(&escaped(line.trim()))).collect();
        }
        self.depth += 1;
        let mut out = Vec::with_capacity(lines.len());
        // The number of the next item of an enumerated list, which a `#.` or a letter takes.
        let mut number = 1;
        let mut at = 0;
        while at < lines.len() {
            let line = lines[at].trim_end();
            if line.trim().is_empty() {
                out.push(String::new());
                at += 1;
                continue;
            }
            let before = out.len();
            at = self.construct(lines, at, &mut out, &mut number);
            debug_assert!(out.len() > before, "a construct rewrites at least its first line");
            if list_marker(line).is_none() && field(line).is_none() {
                number = 1;
            }
        }
        self.depth -= 1;
        out
    }

    /// Rewrites the construct that starts at the line `at` into `out`, and returns the line after it.
    fn construct(
        &mut self,
        lines: &[&str],
        at: usize,
        out: &mut Vec<String>,
        number: &mut usize,
    ) -> usize {
        let line = lines[at].trim_end();
        let next = lines.get(at + 1).map(|line| line.trim_end());
        let after_blank = at == 0 || blank(lines[at - 1]);
        if indent(line) > 0 {
            let end = extent(lines, at);
            let inner = self.block(&dedent(&lines[at..end]));
            out.extend(inner.iter().map(|line| prefixed(line, "> ", ">")));
            return end;
        }
        // A title between an overline and an underline.
        if let (Some(mark), Some(title)) = (adornment(line), next)
            && lines.get(at + 2).and_then(|line| adornment(line.trim_end())) == Some(mark)
            && !blank(title)
        {
            let heading = self.heading(title.trim(), mark, true);
            out.extend([String::new(), heading, String::new()]);
            return at + 3;
        }
        if let Some(mark) =
            next.and_then(adornment).filter(|_| after_blank && adornment(line).is_none())
        {
            out.push(self.heading(line, mark, false));
            out.push(String::new());
            return at + 2;
        }
        if adornment(line).is_some() && line.len() >= 4 && after_blank {
            out.push("***".to_string());
            return at + 1;
        }
        let mut cell = |text: &str| self.inline(text);
        if let Some((rows, used)) = table(&lines[at..], &mut cell) {
            place(out, pipe_table(&rows), used);
            return at + used;
        }
        if line == ".." || line.starts_with(".. ") {
            return self.explicit(lines, at, out);
        }
        if line == ">>>" || line.starts_with(">>> ") {
            let end = (at..lines.len()).find(|&end| blank(lines[end])).unwrap_or(lines.len());
            return self.fence(lines, at, end, "python", out);
        }
        if let Some((name, text)) = field(line) {
            let end = extent(lines, at + 1);
            let name = self.inline(name);
            return self.item(lines, at, end, text, &format!("- **{name}:**"), 2, out);
        }
        if let Some((marker, length)) = list_marker(line) {
            let end = extent(lines, at + 1);
            let digits = marker.trim_start_matches('(').trim_end_matches(['.', ')']);
            let marker = match digits.parse::<usize>() {
                _ if matches!(marker, "-" | "*" | "+") => marker.to_string(),
                _ if marker == "•" => "-".to_string(),
                Ok(label) => {
                    *number = label;
                    format!("{label}{}", if marker.ends_with(')') { ")" } else { "." })
                }
                Err(_) => format!("{number}."),
            };
            *number += 1;
            let width = marker.len() + 1;
            return self.item(lines, at, end, &line[length..], &marker, width, out);
        }
        if line == "|" || line.starts_with("| ") {
            let end = (at..lines.len())
                .find(|&end| !(lines[end].trim_end() == "|" || lines[end].starts_with("| ")))
                .unwrap_or(lines.len());
            for (k, line) in lines[at..end].iter().enumerate() {
                let text = line.trim_end().trim_start_matches('|').trim();
                let text = if text.is_empty() { "&nbsp;".to_string() } else { self.inline(text) };
                out.push(if at + k + 1 < end { format!("{text}\\") } else { text });
            }
            return end;
        }
        // A definition list's term, which the definition set in under it follows.
        let defines =
            next.is_some_and(|next| !blank(next) && indent(next) > 0) && !line.ends_with("::");
        if defines && (after_blank || indent(lines[at - 1]) > 0) {
            let end = extent(lines, at + 1);
            let mut parts = line.split(" : ");
            let term = self.inline(parts.next().unwrap_or_default());
            let classifiers: Vec<String> =
                parts.map(|part| format!("*{}*", self.inline(part.trim()))).collect();
            let head = if classifiers.is_empty() {
                format!("- **{term}**")
            } else {
                format!("- **{term}** : {}", classifiers.join(" : "))
            };
            let body = self.block(&dedent(&lines[at + 1..end]));
            // The definition goes on the term's own line of the item, so a hard break parts the two.
            let breaks = body.first().is_some_and(|first| {
                !first.is_empty()
                    && !first.starts_with(['-', '*', '+', '`', '>', '|', '#'])
                    && list_marker(first).is_none()
            });
            out.push(if breaks { format!("{head}\\") } else { head });
            out.extend(body.iter().map(|line| prefixed(line, "  ", "")));
            return end;
        }
        self.paragraph(lines, at, out)
    }

    /// Writes the heading of `title` with the adornment `mark`.
    fn heading(&mut self, title: &str, mark: char, overlined: bool) -> String {
        let level = match self.levels.iter().position(|&level| level == (mark, overlined)) {
            Some(level) => level + 1,
            None => {
                self.levels.push((mark, overlined));
                self.levels.len()
            }
        };
        format!("{} {}", "#".repeat(level.min(6)), self.inline(title))
    }

    /// Rewrites a paragraph from the line `at`, and the literal block after the paragraph where the paragraph ends in `::`.
    fn paragraph(&mut self, lines: &[&str], at: usize, out: &mut Vec<String>) -> usize {
        let end = (at..lines.len())
            .find(|&end| blank(lines[end]) || indent(lines[end]) > 0)
            .unwrap_or(lines.len());
        let mut text =
            lines[at..end].iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n");
        let literal = text.ends_with("::");
        if literal {
            text.truncate(text.len() - 2);
            // A `::` after a blank or alone is dropped, and one that ends a word leaves a colon.
            let ends_word = text.ends_with(|c: char| !c.is_whitespace());
            text.truncate(text.trim_end_matches([' ', '\t']).len());
            if ends_word {
                text.push(':');
            }
        }
        let rewritten = self.inline(&text);
        out.extend(rewritten.split('\n').map(unblocked));
        if !literal {
            return end;
        }
        let close = extent(lines, end);
        let first = (end..close).find(|&at| !blank(lines[at])).unwrap_or(close);
        out.extend((end..first).map(|_| String::new()));
        self.fence(lines, first, close, "", out)
    }

    /// Rewrites the lines from `at` to `end` as fenced code in the language `info`.
    ///
    /// The fence opens on the blank line before the code and closes on the blank line after.
    /// Where a blank line is missing, the fence shares a line of the code.
    fn fence(
        &mut self,
        lines: &[&str],
        at: usize,
        end: usize,
        info: &str,
        out: &mut Vec<String>,
    ) -> usize {
        if at >= end {
            return end;
        }
        let code = dedent(&lines[at..end]);
        let fence = backtick_fence(&code);
        let opener = format!("{fence}{info}");
        let mut code: Vec<String> = code.iter().map(|line| line.to_string()).collect();
        match out.last_mut().filter(|last| last.is_empty()) {
            Some(last) => *last = opener,
            None => code[0] = format!("{opener}\n{}", code[0]),
        }
        out.extend(code);
        if lines.get(end).is_some_and(|line| blank(line)) {
            out.push(fence);
            return end + 1;
        }
        if let Some(last) = out.last_mut() {
            last.push('\n');
            last.push_str(&fence);
        }
        end
    }

    /// Rewrites the lines from `at` to `end` as a list item.
    ///
    /// The lines after the first are set in by `width`. The item's text on its first line is `text`.
    #[allow(clippy::too_many_arguments)]
    fn item(
        &mut self,
        lines: &[&str],
        at: usize,
        end: usize,
        text: &str,
        head: &str,
        width: usize,
        out: &mut Vec<String>,
    ) -> usize {
        let mut body = vec![text];
        body.extend(dedent(&lines[at + 1..end]));
        let rewritten = self.block(&body);
        let pad = " ".repeat(width);
        for (k, line) in rewritten.iter().enumerate() {
            out.push(match k {
                0 if line.is_empty() => head.to_string(),
                0 => format!("{head} {}", prefixed(line, &pad, "").trim_start()),
                _ => prefixed(line, &pad, ""),
            });
        }
        end
    }

    /// Rewrites the explicit markup at the line `at`, which is a directive, a footnote or something that draws nothing.
    fn explicit(&mut self, lines: &[&str], at: usize, out: &mut Vec<String>) -> usize {
        let end = extent(lines, at + 1);
        let rest = lines[at].trim_end().strip_prefix("..").unwrap_or_default().trim_start();
        let hidden = |out: &mut Vec<String>| {
            out.extend((at..end).map(|_| String::new()));
            end
        };
        if let Some(label) = rest.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            let (label, text) = label;
            let label = if label.starts_with('#') {
                self.footnotes += 1;
                self.footnotes.to_string()
            } else {
                label.to_string()
            };
            let mut body = vec![text.trim_start()];
            body.extend(dedent(&lines[at + 1..end]));
            let rewritten = self.block(&body);
            out.push(
                format!("**\\[{}\\]** {}", escaped(&label), rewritten[0]).trim_end().to_string(),
            );
            out.extend(rewritten.into_iter().skip(1));
            return end;
        }
        if rest.starts_with(['_', '|']) {
            return hidden(out);
        }
        let Some((name, argument)) = rest.split_once("::") else {
            return hidden(out);
        };
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:+.".contains(&b))
        {
            return hidden(out);
        }
        if argument.starts_with(|c: char| !c.is_whitespace()) {
            return hidden(out);
        }
        let argument = argument.trim();
        // The body's lines, set out by their shared indent, start with its options until a line that is not one.
        let body = dedent(&lines[at + 1..end]);
        let options_end = body.iter().position(|line| field(line).is_none()).unwrap_or(body.len());
        let options: HashMap<&str, &str> =
            body[..options_end].iter().filter_map(|line| field(line)).collect();
        let content = &body[options_end..];
        // The lines of the rewrite for the directive's own line and its options, which draw nothing but `first`.
        let head = |out: &mut Vec<String>, first: String| {
            out.push(first);
            out.extend((0..options_end).map(|_| String::new()));
        };
        let short = name.rsplit(':').next().unwrap_or(name);
        let code = match short {
            "code-block" | "code" | "sourcecode" => Some(argument),
            "ipython" | "doctest" | "testcode" | "testsetup" | "testcleanup"
            | "jupyter-execute" | "plot" => Some("python"),
            "math" => Some("latex"),
            _ => None,
        };
        if let Some(info) = code {
            // A formula given as the argument shows on the directive's own line.
            let formula = (short == "math" && !argument.is_empty()).then(|| code_span(argument));
            head(out, formula.unwrap_or_default());
            let first = content.iter().position(|line| !blank(line)).unwrap_or(content.len());
            out.extend((0..first).map(|_| String::new()));
            // The fence may close on the blank line after the directive, which is outside its body.
            return self.fence(lines, at + 1 + options_end + first, end, info, out);
        }
        match short {
            "note" | "warning" | "tip" | "important" | "caution" | "danger" | "error" | "hint"
            | "attention" | "seealso" | "todo" | "admonition" | "versionadded"
            | "versionchanged" | "deprecated" => {
                let (title, text) = match short {
                    "admonition" => (format!("**{}**", self.inline(argument)), ""),
                    "seealso" => ("**See also:**".to_string(), argument),
                    "versionadded" | "versionchanged" | "deprecated" => {
                        let (version, text) = argument.split_once(' ').unwrap_or((argument, ""));
                        let phrase = match short {
                            "versionadded" => "New in version",
                            "versionchanged" => "Changed in version",
                            _ => "Deprecated since version",
                        };
                        (format!("*{phrase} {}:*", escaped(version)), text)
                    }
                    _ => {
                        let mut title: Vec<char> = short.chars().collect();
                        title[0] = title[0].to_ascii_uppercase();
                        (format!("**{}:**", title.into_iter().collect::<String>()), argument)
                    }
                };
                let mut lines = vec![text];
                lines.extend((0..options_end).map(|_| ""));
                lines.extend(content);
                let rewritten = self.block(&lines);
                let first = format!("{title} {}", rewritten[0]).trim_end().to_string();
                out.push(prefixed(&first, "> ", ">"));
                out.extend(rewritten.iter().skip(1).map(|line| prefixed(line, "> ", ">")));
            }
            "image" | "figure" => {
                let alt = options.get("alt").copied().unwrap_or_default();
                let image = format!("![{}](<{argument}>)", escaped(alt));
                head(out, image);
                out.extend(self.block(content));
            }
            "toctree" | "autosummary" => {
                head(out, String::new());
                for line in content {
                    let entry = match line.trim() {
                        "" => String::new(),
                        entry if short == "autosummary" => format!("- {}", code_span(entry)),
                        entry => {
                            let title = entry.rsplit_once(" <").map_or(entry, |(title, _)| title);
                            format!("- {}", self.inline(title))
                        }
                    };
                    out.push(entry);
                }
            }
            "list-table" | "csv-table" => {
                let title = if argument.is_empty() {
                    String::new()
                } else {
                    format!("**{}**", self.inline(argument))
                };
                head(out, title);
                let first = content.iter().position(|line| !blank(line)).unwrap_or(content.len());
                out.extend((0..first).map(|_| String::new()));
                let mut rows = if short == "list-table" {
                    self.list_rows(&content[first..])
                } else {
                    self.csv_rows(&content[first..], options.get("header").copied())
                };
                let headers: usize =
                    options.get("header-rows").and_then(|rows| rows.parse().ok()).unwrap_or(0);
                if headers > 1 && rows.len() >= headers {
                    let joined = (0..rows[0].len())
                        .map(|column| {
                            rows[..headers]
                                .iter()
                                .map(|row| row.get(column).cloned().unwrap_or_default())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .collect();
                    rows.splice(..headers, [joined]);
                }
                place(out, pipe_table(&rows), content.len() - first);
            }
            "rubric" | "topic" | "sidebar" | "centered" => {
                head(out, format!("**{}**", self.inline(argument)));
                out.extend(self.block(content));
            }
            "function" | "class" | "method" | "attribute" | "data" | "exception" | "decorator"
            | "property" | "staticmethod" | "classmethod" | "describe" | "object"
            | "autofunction" | "autoclass" | "automethod" | "autoattribute" | "autoexception"
            | "autodata" | "autodecorator" | "autoproperty" => {
                let signature = if argument.is_empty() {
                    String::new()
                } else {
                    format!("**{}**", code_span(argument))
                };
                head(out, signature);
                out.extend(self.block(content));
            }
            _ => {
                head(out, String::new());
                out.extend(self.block(content));
            }
        }
        end
    }

    /// Reads the rows of a `list-table`.
    fn list_rows(&mut self, lines: &[&str]) -> Vec<Vec<String>> {
        let mut rows: Vec<Vec<Vec<&str>>> = Vec::new();
        for line in lines {
            let trimmed = line.trim();
            if let Some(cell) =
                trimmed.strip_prefix("* - ").or_else(|| (trimmed == "* -").then_some(""))
            {
                rows.push(vec![vec![cell]]);
            } else if let Some(cell) =
                trimmed.strip_prefix("- ").or_else(|| (trimmed == "-").then_some(""))
            {
                if let Some(row) = rows.last_mut() {
                    row.push(vec![cell]);
                }
            } else if let Some(cell) = rows.last_mut().and_then(|row| row.last_mut()) {
                cell.push(trimmed);
            }
        }
        rows.into_iter()
            .map(|row| row.into_iter().map(|cell| self.inline(cell.join(" ").trim())).collect())
            .collect()
    }

    /// Reads the rows of a `csv-table`.
    fn csv_rows(&mut self, lines: &[&str], header: Option<&str>) -> Vec<Vec<String>> {
        let mut text = header.map(|header| format!("{header}\n")).unwrap_or_default();
        text.push_str(&lines.join("\n"));
        lex::csv::rows(&text)
            .into_iter()
            .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()))
            .map(|row| row.iter().map(|cell| self.inline(cell.trim())).collect())
            .collect()
    }

    /// Writes a reference to the target `name` that shows `text`.
    fn reference(&self, text: &str, name: &str) -> String {
        match self.targets.get(&normal(name)) {
            Some(url) => format!("[{}](<{url}>)", escaped(text)),
            None => escaped(text),
        }
    }

    /// Rewrites the inline markup of `text` as CommonMark.
    fn inline(&mut self, text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let b = bytes[at];
            let opens = (at == 0 || !bytes[at - 1].is_ascii_alphanumeric())
                && bytes.get(at + 1).is_some_and(|b| !b.is_ascii_whitespace());
            let rest = &text[at..];
            if b == b'\\' {
                match rest[1..].chars().next() {
                    Some(' ') => at += 2,
                    Some('\n') => at += 1,
                    Some(c) if c.is_ascii_punctuation() => {
                        out.push('\\');
                        out.push(c);
                        at += 2;
                    }
                    Some(c) => {
                        out.push(c);
                        at += 1 + c.len_utf8();
                    }
                    None => {
                        out.push_str("\\\\");
                        at += 1;
                    }
                }
                continue;
            }
            if rest.starts_with("``")
                && opens
                && let Some(close) = rest[2..].find("``")
            {
                out.push_str(&code_span(&rest[2..2 + close]));
                at += close + 4;
                continue;
            }
            if b == b'`'
                && opens
                && let Some(close) = rest[1..].find('`')
            {
                let content = &rest[1..1 + close];
                let underscores =
                    rest[2 + close..].bytes().take_while(|&b| b == b'_').count().min(2);
                at += close + 2 + underscores;
                if underscores == 0 {
                    out.push_str(&code_span(content));
                    continue;
                }
                let link = match content.strip_suffix('>').and_then(|inner| inner.rsplit_once('<'))
                {
                    Some((title, target)) => {
                        let title = if title.trim().is_empty() { target } else { title.trim_end() };
                        match target.strip_suffix('_') {
                            Some(name) => self.reference(title, name),
                            None => format!(
                                "[{}](<{}>)",
                                escaped(title),
                                target.replace(['\n', ' '], "")
                            ),
                        }
                    }
                    None => self.reference(content, content),
                };
                out.push_str(&link);
                continue;
            }
            if b == b':' && opens {
                let length = rest[1..]
                    .bytes()
                    .take_while(|&b| b.is_ascii_alphanumeric() || b"-_.+:".contains(&b))
                    .count();
                let role = &rest[1..1 + length];
                if length > 1 && role.ends_with(':') && rest[1 + length..].starts_with('`') {
                    let role = &role[..role.len() - 1];
                    if let Some(close) = rest[2 + length..].find('`') {
                        let content = &rest[2 + length..2 + length + close];
                        out.push_str(&self.role(role, content));
                        at += 2 + length + close + 1;
                        continue;
                    }
                }
            }
            if b == b'*' && opens {
                let strong = rest.starts_with("**");
                let mark = if strong { "**" } else { "*" };
                let inner = &rest[mark.len()..];
                let close = inner.match_indices(mark).map(|(close, _)| close).find(|&close| {
                    close > 0
                        && !inner[..close].ends_with(char::is_whitespace)
                        && !inner[..close].ends_with('*')
                });
                if let Some(close) = close {
                    out.push_str(mark);
                    out.push_str(&escaped(&inner[..close]));
                    out.push_str(mark);
                    at += mark.len() * 2 + close;
                    continue;
                }
            }
            if b == b'|'
                && opens
                && let Some(close) =
                    rest[1..].find('|').filter(|&close| !rest[..1 + close].ends_with(' '))
            {
                let name = &rest[1..1 + close];
                at += close + 2;
                let underscores = text[at..].bytes().take_while(|&b| b == b'_').count().min(2);
                at += underscores;
                out.push_str(&match self.substitutions.get(name) {
                    Some(Substitution::Text(text)) => escaped(text),
                    Some(Substitution::Image(path)) => {
                        format!("![{}](<{path}>)", escaped(name))
                    }
                    None => escaped(name),
                });
                continue;
            }
            if b == b'[' && opens {
                let label = rest[1..].find(']').map(|close| &rest[1..1 + close]);
                let label =
                    label.filter(|label| !label.is_empty() && !label.contains(char::is_whitespace));
                if let Some(label) = label.filter(|label| rest[label.len() + 2..].starts_with('_'))
                {
                    at += label.len() + 3;
                    let shown = if label.starts_with('#') {
                        self.footnote_refs += 1;
                        self.footnote_refs.to_string()
                    } else {
                        label.to_string()
                    };
                    out.push_str(&format!("\\[{}\\]", escaped(&shown)));
                    continue;
                }
            }
            if (rest.starts_with("https://") || rest.starts_with("http://"))
                && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric())
            {
                let length = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '`'))
                    .unwrap_or(rest.len());
                let url =
                    rest[..length].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'', '"']);
                out.push_str(&format!("<{url}>"));
                at += url.len();
                continue;
            }
            if b.is_ascii_alphanumeric()
                && (at == 0
                    || !matches!(bytes[at - 1], b'_') && !bytes[at - 1].is_ascii_alphanumeric())
            {
                // A simple reference name is words that single hyphens, underscores, periods, colons or pluses join.
                let mut end = at;
                while end < text.len() {
                    end += rest[end - at..].bytes().take_while(u8::is_ascii_alphanumeric).count();
                    let joined = bytes.get(end).is_some_and(|b| b"-_.:+".contains(b))
                        && bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric);
                    if !joined {
                        break;
                    }
                    end += 1;
                }
                let word = &text[at..end];
                let underscores = text[end..].bytes().take_while(|&b| b == b'_').count();
                let ends = bytes.get(end + underscores).is_none_or(|b| !b.is_ascii_alphanumeric());
                if (1..=2).contains(&underscores) && ends {
                    out.push_str(&self.reference(word, word));
                    at = end + underscores;
                } else {
                    out.push_str(&escaped(word));
                    at = end;
                }
                continue;
            }
            let c = rest.chars().next().unwrap_or_default();
            out.push_str(&escaped(&c.to_string()));
            at += c.len_utf8();
        }
        out
    }

    /// Rewrites the interpreted text `content` of the role `role`, such as `:func:` or `:pep:`.
    fn role(&self, role: &str, content: &str) -> String {
        let short = role.rsplit(':').next().unwrap_or(role);
        // A cross-reference's title, which is its explicit title or its target as Sphinx shows it.
        let (title, target) =
            match content.strip_suffix('>').and_then(|inner| inner.rsplit_once(" <")) {
                Some((title, target)) => (Some(title.trim()), target),
                None => (None, content),
            };
        match short {
            "math" | "code" | "literal" | "samp" | "file" | "kbd" | "command" | "program"
            | "envvar" | "option" | "makevar" | "mimetype" | "regexp" | "token" | "keyword" => {
                code_span(content)
            }
            "emphasis" | "dfn" | "title-reference" | "t" | "title" | "guilabel"
            | "menuselection" => {
                format!("*{}*", escaped(&content.replace("-->", "→")))
            }
            "strong" => format!("**{}**", escaped(content)),
            "sub" | "subscript" | "sup" | "superscript" => escaped(content),
            "abbr" => escaped(content.rsplit_once(" (").map_or(content, |(abbr, _)| abbr)),
            "pep" | "rfc" => {
                let number = content.split('#').next().unwrap_or_default().trim();
                let Ok(n) = number.parse::<u32>() else { return escaped(content) };
                if short == "pep" {
                    format!("[PEP {n}](https://peps.python.org/pep-{n:04}/)")
                } else {
                    format!("[RFC {n}](https://datatracker.ietf.org/doc/html/rfc{n})")
                }
            }
            "ref" | "doc" | "term" | "numref" | "download" | "envvar-ref" => {
                escaped(title.unwrap_or(target))
            }
            _ => {
                if let Some(title) = title {
                    return code_span(title);
                }
                let target = target.trim_start_matches('!');
                let shown = match target.strip_prefix('~') {
                    Some(target) => target.rsplit('.').next().unwrap_or(target),
                    None => target,
                };
                let called = matches!(short, "func" | "meth" | "function" | "method")
                    && !shown.ends_with(')');
                code_span(&if called { format!("{shown}()") } else { shown.to_string() })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewritten(source: &str) -> String {
        let out = commonmark(source);
        assert_eq!(out.split('\n').count(), source.split('\n').count(), "{out}");
        out
    }

    #[test]
    fn titles_take_levels_in_the_order_that_their_adornments_appear() {
        let source = "=====\nGuide\n=====\n\nUsage\n-----\n\nMore\n----\n\nAgain\n=====\n";
        assert_eq!(rewritten(source), "\n# Guide\n\n\n## Usage\n\n\n## More\n\n\n### Again\n\n");
    }

    #[test]
    fn a_literal_block_is_fenced_on_the_blank_lines_around_it() {
        assert_eq!(
            rewritten("Install it::\n\n    pip install x\n\nDone."),
            "Install it:\n```\npip install x\n```\nDone."
        );
        assert_eq!(rewritten("Install it ::\n\n    pip\n"), "Install it\n```\npip\n```");
    }

    #[test]
    fn a_code_block_directive_is_fenced_in_its_language_and_drops_its_options() {
        assert_eq!(
            rewritten(".. code-block:: python\n   :linenos:\n\n   x = 1\n\nAfter."),
            "\n\n```python\nx = 1\n```\nAfter."
        );
    }

    #[test]
    fn inline_markup_becomes_commonmark() {
        let source = "\
Call :func:`numpy.ndim` on ``x``, see `NumPy <https://numpy.org>`_ and Python_, :pep:`8`, :class:`~a.b.Station`.

.. _Python: https://www.python.org";
        assert_eq!(
            rewritten(source),
            "Call `numpy.ndim()` on `x`, see [NumPy](<https://numpy.org>) and [Python](<https://www.python.org>), \
             [PEP 8](https://peps.python.org/pep-0008/), `Station`.\n\n"
        );
    }

    #[test]
    fn a_dunder_name_and_a_tag_stay_as_written() {
        assert_eq!(rewritten("Override __init__ and <b>."), "Override \\_\\_init\\_\\_ and \\<b>.");
    }

    #[test]
    fn a_grid_table_without_its_last_border_becomes_a_pipe_table() {
        let source = "\
+-----------+---------------+
| x         |``isscalar(x)``|
+===========+===============+
| PEP 3141  | ``True``      |
| numbers   |               |
+-----------+---------------+
| arrays    | ``False``     |";
        assert_eq!(
            rewritten(source),
            "| x | `isscalar(x)` |\n| --- | --- |\n| PEP 3141 numbers | `True` |\n| arrays | `False` |\n\n\n"
        );
    }

    #[test]
    fn a_simple_table_joins_a_row_whose_first_column_is_blank_to_the_row_before() {
        let source = "=====  =====\nA      B\n=====  =====\nx      one\n       two\ny      three\n=====  =====\n";
        assert_eq!(
            rewritten(source),
            "| A | B |\n| --- | --- |\n| x | one two |\n| y | three |\n\n\n\n"
        );
    }

    #[test]
    fn a_definition_list_is_a_list_of_terms_with_their_classifiers() {
        assert_eq!(
            rewritten("x : int\n    The value.\ny\n    Another."),
            "- **x** : *int*\\\n  The value.\n- **y**\\\n  Another."
        );
    }

    #[test]
    fn an_admonition_is_a_quote_under_its_title() {
        assert_eq!(
            rewritten(".. note::\n\n   Mind the gap.\n"),
            "> **Note:**\n>\n> Mind the gap.\n"
        );
        assert_eq!(
            rewritten(".. warning:: Not for navigation."),
            "> **Warning:** Not for navigation."
        );
    }

    #[test]
    fn lists_keep_their_items_and_number_an_automatic_enumeration() {
        assert_eq!(
            rewritten("#. one\n#. two\n\n- a\n\n  * nested"),
            "1. one\n2. two\n\n- a\n\n  * nested"
        );
    }

    #[test]
    fn a_field_list_is_a_list_of_bold_names() {
        assert_eq!(rewritten(":Author: Ada\n:Version: 2"), "- **Author:** Ada\n- **Version:** 2");
    }

    #[test]
    fn comments_targets_and_substitution_definitions_draw_nothing() {
        let source = ".. A comment\n   goes on\n\n.. |tw| replace:: Tidewater\n\n|tw| is here.";
        assert_eq!(rewritten(source), "\n\n\n\n\nTidewater is here.");
    }

    #[test]
    fn blocks_nested_past_the_limit_are_plain_text() {
        assert_eq!(rewritten(&("- ".repeat(DEPTH) + "- *a*")), "- ".repeat(DEPTH) + r"\- \*a\*");
        let stairs: String = (0..300).map(|k| " ".repeat(k) + "a\n").collect();
        for source in ["- ".repeat(20_000), ".. note:: ".repeat(20_000), stairs] {
            assert_eq!(rewritten(&source).lines().count(), source.lines().count());
        }
    }

    #[test]
    fn a_list_table_becomes_a_pipe_table() {
        let source = ".. list-table:: Sizes\n   :header-rows: 1\n\n   * - Name\n     - Size\n   * - a\n     - 1\n";
        assert_eq!(
            rewritten(source),
            "**Sizes**\n\n\n| Name | Size |\n| --- | --- |\n| a | 1 |\n\n"
        );
    }

    #[test]
    fn a_doctest_is_fenced_as_python() {
        assert_eq!(
            rewritten("Try:\n\n>>> 1 + 1\n2\n\nDone."),
            "Try:\n```python\n>>> 1 + 1\n2\n```\nDone."
        );
    }

    #[test]
    fn a_paragraph_line_that_would_open_a_block_is_escaped() {
        assert_eq!(
            rewritten("Text that wraps\n- here and\n# there"),
            "Text that wraps\n\\- here and\n\\# there"
        );
    }
}
