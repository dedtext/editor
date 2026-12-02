//! The syntax of TeX that is read without running TeX.
//!
//! An equation is found between these delimiters:
//!
//!   - `\[` and `\]`, or `$$` and `$$`;
//!   - the `\begin` and `\end` of a math environment, such as `equation` or `align*`.
//!
//! The macros that the preamble defines are expanded first.

use crate::media::Equation;

/// The most passes of expansion that an equation may take, so that a macro that names itself ends in an error.
const PASSES: usize = 32;

/// The longest that an equation may grow by expansion, in bytes.
const EXPANDED: usize = 16 << 10;

/// The math environments.
const ENVIRONMENTS: [(&str, Option<&str>); 12] = [
    ("equation", None),
    ("equation*", None),
    ("displaymath", None),
    ("math", None),
    ("multline", None),
    ("multline*", None),
    ("align", Some("aligned")),
    ("align*", Some("aligned")),
    ("flalign", Some("aligned")),
    ("flalign*", Some("aligned")),
    ("gather", Some("gathered")),
    ("gather*", Some("gathered")),
];

/// A macro of the preamble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Macro {
    pub(crate) name: String,
    pub(crate) params: usize,
    pub(crate) default: Option<String>,
    pub(crate) body: String,
}

/// Cuts the comment from `line`.
pub(crate) fn before_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'%' => return &line[..at],
            _ => at += 1,
        }
    }
    line
}

/// Returns what closes the display that `rest` opens at its start, and how long the opener is.
pub(crate) fn opener(rest: &str) -> Option<(String, usize, Option<&'static str>)> {
    if rest.starts_with("\\[") {
        return Some(("\\]".into(), 2, None));
    }
    if rest.starts_with("$$") {
        return Some(("$$".into(), 2, None));
    }
    let (name, _) = rest.strip_prefix("\\begin{")?.split_once('}')?;
    let (_, inner) = ENVIRONMENTS.iter().find(|(env, _)| *env == name)?;
    Some((format!("\\end{{{name}}}"), "\\begin{}".len() + name.len(), *inner))
}

/// Collects the display equations of the TeX text `text` in order.
pub(crate) fn equations(text: &str) -> Vec<Equation> {
    let macros = macros(text);
    let mut found = Vec::new();
    // The equation being read, by its first line, its closer, its inner environment and its source so far.
    let mut open: Option<(usize, String, Option<&str>, String)> = None;
    for (k, line) in text.lines().enumerate() {
        let mut rest = before_comment(line);
        loop {
            if let Some((first, close, inner, source)) = &mut open {
                let Some(end) = rest.find(close.as_str()) else {
                    source.push_str(rest);
                    source.push('\n');
                    break;
                };
                source.push_str(&rest[..end]);
                rest = &rest[end + close.len()..];
                let body = clean(source);
                let source = match inner {
                    Some(env) => format!("\\begin{{{env}}}{body}\\end{{{env}}}"),
                    None => body,
                };
                let math = expand(&source, &macros);
                found.push(Equation { lines: *first..k + 1, math });
                open = None;
                continue;
            }
            // An escaped delimiter, such as `\$`, is passed over with its backslash.
            let Some(at) = rest.find(['\\', '$']) else { break };
            match opener(&rest[at..]) {
                Some((close, len, inner)) => {
                    open = Some((k, close, inner, String::new()));
                    rest = &rest[at + len..];
                }
                None => {
                    let next = rest[at + 1..].chars().next().map_or(0, char::len_utf8);
                    rest = &rest[(at + 1 + next).min(rest.len())..];
                }
            }
        }
    }
    found
}

/// Extracts the math of a notebook output's LaTeX `latex`.
///
/// The output is one formula, between `$` and `$`, in a display such as `$$` and `$$`, or bare. A leading
/// `\displaystyle` is left out.
pub(crate) fn output_math(latex: &str) -> Option<String> {
    let text = latex.trim();
    let inline =
        text.strip_prefix('$').and_then(|t| t.strip_suffix('$')).filter(|t| !t.contains('$'));
    let math = match inline {
        Some(inner) => clean(inner),
        None => match equations(text).as_slice() {
            [only] if only.lines == (0..text.lines().count()) => only.math.clone().ok()?,
            [] if !text.contains(['$']) => clean(text),
            _ => return None,
        },
    };
    let math = math.strip_prefix("\\displaystyle").unwrap_or(&math).trim().to_string();
    (!math.is_empty() && crate::media::math::reads(&math)).then_some(math)
}

/// `source` without the parts that number or name an equation, and trimmed.
pub(crate) fn clean(source: &str) -> String {
    let mut out = source.replace("\\nonumber", "").replace("\\notag", "");
    for command in ["\\label", "\\tag*", "\\tag"] {
        while let Some(at) = out.find(command) {
            let after = at + command.len();
            let end = group(&out, after).map_or(after, |(_, end)| end);
            out.replace_range(at..end, "");
        }
    }
    out.trim().to_string()
}

/// Skips the spaces of `text` from the offset `at`, and returns the offset after them.
fn past_spaces(text: &str, at: usize) -> usize {
    text.len() - text[at..].trim_start().len()
}

/// Reads the contents of the braced group at `at` in `text`, past any spaces, and the offset after its closing brace.
pub(crate) fn group(text: &str, at: usize) -> Option<(&str, usize)> {
    let start = past_spaces(text, at);
    if !text[start..].starts_with('{') {
        return None;
    }
    let (mut depth, mut k) = (0usize, start);
    let bytes = text.as_bytes();
    while k < bytes.len() {
        match bytes[k] {
            b'\\' => k += 1,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[start + 1..k], k + 1));
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

/// Reads the command name at `at` in `text`, such as `\R`, and the offset after the name.
pub(crate) fn command(text: &str, at: usize) -> Option<(&str, usize)> {
    let rest = text.get(at..)?.strip_prefix('\\')?;
    let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    let len = if letters > 0 { letters } else { rest.chars().next()?.len_utf8() };
    Some((&text[at..at + 1 + len], at + 1 + len))
}

/// The name that a definition at `at` defines.
fn defined_name(text: &str, at: usize) -> Option<(String, usize)> {
    if let Some((inside, end)) = group(text, at) {
        return Some((inside.trim().to_string(), end));
    }
    let start = past_spaces(text, at);
    let (name, end) = command(text, start)?;
    Some((name.to_string(), end))
}

/// The bracketed text at `at` in `text`, past any spaces, and the offset after it.
pub(crate) fn bracket(text: &str, at: usize) -> Option<(&str, usize)> {
    let start = past_spaces(text, at);
    let rest = text[start..].strip_prefix('[')?;
    let end = rest.find(']')?;
    Some((&rest[..end], start + 1 + end + 1))
}

/// The macros that the preamble of `text` defines.
pub(crate) fn macros(text: &str) -> Vec<Macro> {
    let preamble = text.split("\\begin{document}").next().unwrap_or_default();
    let preamble: String = preamble.lines().map(|l| before_comment(l).to_string() + "\n").collect();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(k) = preamble[at..].find('\\') {
        let start = at + k;
        let Some((name, mut end)) = command(&preamble, start) else { break };
        at = end;
        let definition = match name {
            "\\newcommand" | "\\renewcommand" | "\\providecommand" => {
                if preamble[end..].starts_with('*') {
                    end += 1;
                }
                let Some((name, after)) = defined_name(&preamble, end) else { continue };
                let (params, after) = bracket(&preamble, after)
                    .and_then(|(n, after)| Some((n.trim().parse().ok()?, after)))
                    .unwrap_or((0, after));
                let (default, after) = match bracket(&preamble, after) {
                    Some((default, after)) if params > 0 => (Some(default.to_string()), after),
                    _ => (None, after),
                };
                group(&preamble, after).map(|(body, end)| {
                    (Macro { name, params, default, body: body.to_string() }, end)
                })
            }
            "\\DeclareMathOperator" => {
                let star = preamble[end..].starts_with('*');
                let Some((name, after)) = defined_name(&preamble, end + usize::from(star)) else {
                    continue;
                };
                group(&preamble, after).map(|(body, end)| {
                    let body = format!("\\operatorname{{{body}}}");
                    (Macro { name, params: 0, default: None, body }, end)
                })
            }
            "\\def" => {
                let Some((name, after)) = defined_name(&preamble, end) else { continue };
                group(&preamble, after).map(|(body, end)| {
                    (Macro { name, params: 0, default: None, body: body.to_string() }, end)
                })
            }
            _ => None,
        };
        if let Some((definition, end)) = definition {
            found.retain(|m: &Macro| m.name != definition.name);
            found.push(definition);
            at = end;
        }
    }
    found
}

/// The argument at `at` in `text`.
pub(crate) fn argument(text: &str, at: usize) -> Option<(String, usize)> {
    if let Some((inside, end)) = group(text, at) {
        return Some((inside.to_string(), end));
    }
    let start = past_spaces(text, at);
    if let Some((name, end)) = command(text, start) {
        return Some((name.to_string(), end));
    }
    let c = text[start..].chars().next()?;
    Some((c.to_string(), start + c.len_utf8()))
}

/// Substitutes the arguments of the macro `found` from `end` in `text` into its body, and gives the offset after them.
pub(crate) fn call(text: &str, mut end: usize, found: &Macro) -> (String, usize) {
    let mut args = Vec::new();
    for k in 0..found.params {
        let arg = match (k, &found.default) {
            (0, Some(default)) => match bracket(text, end) {
                Some((arg, after)) => Some((arg.to_string(), after)),
                None => Some((default.clone(), end)),
            },
            _ => argument(text, end),
        };
        let Some((arg, after)) = arg else { break };
        args.push(arg);
        end = after;
    }
    let mut body = found.body.clone();
    for (k, arg) in args.iter().enumerate().rev() {
        body = body.replace(&format!("#{}", k + 1), arg);
    }
    (body, end)
}

/// `source` with every macro of `macros` expanded, or why it could not be.
pub(crate) fn expand(source: &str, macros: &[Macro]) -> Result<String, String> {
    if macros.is_empty() {
        return Ok(source.to_string());
    }
    let mut text = source.to_string();
    for _ in 0..PASSES {
        let (mut out, mut at, mut changed) = (String::with_capacity(text.len()), 0, false);
        while let Some(k) = text[at..].find('\\') {
            let start = at + k;
            out.push_str(&text[at..start]);
            let Some((name, end)) = command(&text, start) else {
                out.push_str(&text[start..]);
                at = text.len();
                break;
            };
            let Some(found) = macros.iter().find(|m| m.name == name) else {
                out.push_str(name);
                at = end;
                continue;
            };
            let (body, end) = call(&text, end, found);
            // A body is set off by a group, so that `\R^2` keeps its superscript on the whole of `\mathbb{R}`.
            out.push_str(&format!("{{{body}}}"));
            (at, changed) = (end, true);
        }
        out.push_str(&text[at..]);
        if out.len() > EXPANDED {
            return Err("A macro expands past the longest equation".into());
        }
        if !changed {
            return Ok(out);
        }
        text = out;
    }
    Err("A macro expands without end".into())
}

#[cfg(test)]
mod tests;
