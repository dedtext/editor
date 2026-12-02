//! The overloads that ty lists where a call does not match one of them.

use ui::code::CodeLine;

use super::hints::{shortened, split};
use crate::features::lsp::lambdas::{enclosed, past};

/// The most overloads that are listed before the rest are counted.
const ROW_LIMIT: usize = 5;

/// The most values listed of a `Literal` whose list ty cut short.
const VALUE_LIMIT: usize = 2;

/// Splits the overloads of ty's `message` from its other lines.
///
/// The headline and the lines after the overloads stay in the message. A message whose overloads cannot all be read is
/// left whole, and gives none.
pub(crate) fn split_overloads(message: &str) -> Option<(String, Vec<CodeLine>)> {
    let lines: Vec<&str> = message.lines().filter(|line| !line.trim().is_empty()).collect();
    let (at, heading) = lines.iter().enumerate().skip(1).find_map(|(at, line)| {
        let heading = match line.strip_suffix(':')? {
            line if line.starts_with("Possible overloads for ") => "Overloads:",
            line if line.starts_with("Non-matching overloads for ") => "Other overloads:",
            _ => return None,
        };
        Some((at, heading))
    })?;
    let rows = lines[at + 1..].iter().take_while(|line| line.starts_with("  ")).count();
    let (mut signatures, after) = lines[at + 1..].split_at(rows);
    let mut omitted = 0;
    if let Some((last, rest)) = signatures.split_last()
        && let Some(count) = last.trim().strip_prefix("... omitted ")
    {
        omitted = count.strip_suffix(" overloads")?.parse().ok()?;
        signatures = rest;
    }
    let codes: Vec<String> = signatures
        .iter()
        .map(|line| Some(readable(&Signature::read(line)?)))
        .collect::<Option<_>>()?;
    if codes.is_empty() {
        return None;
    }
    let shown = match codes.len() + omitted <= ROW_LIMIT + 1 && omitted == 0 {
        true => codes.len(),
        false => codes.len().min(ROW_LIMIT),
    };
    let more = codes.len() + omitted - shown;
    let words = |label: &str| CodeLine { label: label.into(), ..CodeLine::default() };
    let mut code_lines: Vec<CodeLine> = lines[1..at].iter().map(|line| words(line)).collect();
    code_lines.push(words(heading));
    let codes = codes.into_iter().take(shown);
    code_lines.extend(codes.map(|code| CodeLine { lead: "def f", code, ..CodeLine::default() }));
    if more > 0 {
        code_lines.push(words(&format!("  and {more} more")));
    }
    let message: Vec<&str> = lines[..1].iter().chain(after).copied().collect();
    Some((message.join("\n"), code_lines))
}

/// Cuts the parameters that `call` leaves at their defaults from the overloads of `code_lines`.
///
/// A parameter that the call has to give stays, and so does one that would be the only one cut. Every overload stays
/// whole where the number of arguments is not certain, or where no overload has a keyword that the call gives.
pub(crate) fn narrow(code_lines: &mut [CodeLine], call: &str) {
    let Some(arguments) = Arguments::read(call) else { return };
    let mut rows: Vec<&mut CodeLine> =
        code_lines.iter_mut().filter(|line| !line.code.is_empty()).collect();
    let signatures: Option<Vec<Signature>> =
        rows.iter().map(|line| Signature::read(&line.code)).collect();
    let Some(signatures) = signatures else { return };
    let known = |keyword: &String| signatures.iter().any(|s| s.takes(keyword));
    if !arguments.keywords.iter().all(known) {
        return;
    }
    let codes: Vec<String> =
        signatures.iter().map(|s| s.narrowed(&arguments).to_string()).collect();
    for (row, code) in rows.iter_mut().zip(codes) {
        row.code = code;
    }
}

/// Drops the second half of a `label` that says the same thing twice, as in `Defined here: Defined here`.
pub(crate) fn once(label: &str) -> &str {
    let half = label.len().saturating_sub(": ".len()) / 2;
    match label.split_at_checked(half) {
        Some((first, rest)) if rest.strip_prefix(": ") == Some(first) => first,
        _ => label,
    }
}

/// The parts of a signature such as `[T](x: T, /) -> T`.
struct Signature<'t> {
    /// The type parameters between the brackets.
    generics: Option<&'t str>,
    parameters: Vec<&'t str>,
    returned: &'t str,
}

impl std::fmt::Display for Signature<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(generics) = self.generics {
            write!(f, "[{generics}]")?;
        }
        write!(f, "({}) -> {}", self.parameters.join(", "), self.returned)
    }
}

impl<'t> Signature<'t> {
    fn read(text: &'t str) -> Option<Signature<'t>> {
        let mut rest = text.trim();
        let mut generics = None;
        if rest.starts_with('[') {
            let after = enclosed(rest)?;
            generics = Some(&rest[1..rest.len() - after.len() - 1]);
            rest = after;
        }
        let after = rest.starts_with('(').then(|| enclosed(rest))??;
        let parameters = split(&rest[1..rest.len() - after.len() - 1], ',');
        let parameters = parameters.into_iter().map(str::trim).filter(|p| !p.is_empty()).collect();
        let returned = after.strip_prefix(" -> ").filter(|returned| !returned.is_empty())?;
        Some(Signature { generics, parameters, returned })
    }

    /// Whether an argument can be given by the name `keyword`.
    fn takes(&self, keyword: &str) -> bool {
        self.parameters.iter().any(|p| p.starts_with("**") || name(p) == keyword)
    }

    /// Cuts each run of parameters that `arguments` leave at their defaults to an ellipsis.
    fn narrowed(&self, arguments: &Arguments) -> Signature<'t> {
        let parameters = &self.parameters;
        let marker = |p: &str| p == "/" || p == "*";
        let optional = |p: &str| p.starts_with('*') || past(p, "=").is_some();
        let mut visible: Vec<bool> =
            parameters.iter().map(|p| !marker(p) && !optional(p)).collect();
        // The object that a method is called on is not among the arguments.
        let bound = parameters.first().is_some_and(|p| matches!(name(p), "self" | "cls"));
        let star = parameters.iter().position(|p| p.starts_with('*')).unwrap_or(parameters.len());
        let places = (usize::from(bound)..star).filter(|&k| parameters[k] != "/");
        let mut spare = arguments.positional;
        for place in places.take(arguments.positional) {
            visible[place] = true;
            spare -= 1;
        }
        for (k, p) in parameters.iter().enumerate() {
            let has_name = |keyword: &String| name(p) == keyword;
            let is_parameter = |keyword: &String| parameters.iter().any(|p| name(p) == keyword);
            visible[k] |= match p.strip_prefix("**") {
                Some(_) => !arguments.keywords.iter().all(is_parameter),
                None if p.starts_with('*') => spare > 0 && !marker(p),
                None => arguments.keywords.iter().any(has_name),
            };
        }
        let cut =
            parameters.iter().zip(&visible).filter(|(p, visible)| !marker(p) && !**visible).count();
        let mut left: Vec<&str> = Vec::new();
        for (k, p) in parameters.iter().enumerate() {
            let shown = match *p {
                _ if cut < 2 => true,
                "/" => visible[..k].contains(&true),
                "*" => visible[k..].contains(&true),
                _ => visible[k],
            };
            if shown {
                left.push(p);
            } else if !marker(p) && left.last() != Some(&"…") {
                left.push("…");
            }
        }
        Signature { parameters: left, ..*self }
    }
}

/// Cuts the type and the default from `parameter`.
fn name(parameter: &str) -> &str {
    parameter.split([':', '=']).next().unwrap_or(parameter).trim()
}

/// Writes `signature` without the parts that only a type checker needs.
///
/// - The list of type parameters is cut, and one with a private name such as `_AddableT1` reads as `T`, or as `T1` and
///   `T2` where there are several.
/// - A `Literal` that ty cut short keeps its first values.
/// - The type that the function returns is shortened as a hint's is.
fn readable(signature: &Signature) -> String {
    let generics = signature.generics.map(|generics| split(generics, ','));
    let generics: Vec<&str> = generics.into_iter().flatten().map(str::trim).collect();
    // A type parameter with a bound or a default says more than its name.
    let plain = generics.iter().all(|generic| generic.chars().all(in_name));
    let private: Vec<&str> =
        generics.iter().copied().filter(|generic| plain && generic.starts_with('_')).collect();
    let letters: Vec<(&str, String)> = match private.as_slice() {
        [one] => vec![(*one, "T".to_string())],
        several => several.iter().zip(1..).map(|(name, k)| (*name, format!("T{k}"))).collect(),
    };
    let returned = shortened(signature.returned);
    let whole = Signature {
        generics: signature.generics.filter(|_| !plain),
        parameters: signature.parameters.clone(),
        returned: &returned,
    };
    let whole = literals(&whole.to_string());
    let taken = |letter: &str| words(&whole).any(|(word, _)| word == letter);
    match letters.iter().any(|(_, letter)| taken(letter)) {
        true => whole,
        false => renamed(&whole, &letters),
    }
}

/// Cuts each `Literal` of `text` that ty cut short to its first values.
fn literals(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once(", ... omitted ") {
        let values = before.rfind("Literal[").map(|at| at + "Literal[".len());
        let (Some(values), Some((_, after))) = (values, after.split_once(" literals]")) else {
            break;
        };
        let first: Vec<&str> =
            split(&before[values..], ',').into_iter().take(VALUE_LIMIT).collect();
        out.push_str(&before[..values]);
        out.push_str(&first.join(","));
        out.push_str(", …]");
        rest = after;
    }
    out + rest
}

/// Writes each name of `letters` in `text` as its letter.
fn renamed(text: &str, letters: &[(&str, String)]) -> String {
    let (mut out, mut end) = (String::new(), 0);
    for (word, at) in words(text) {
        // A name such as `_T@dict` belongs to a class, not to the signature.
        let scoped = text[at + word.len()..].starts_with('@');
        if let Some((_, letter)) = letters.iter().find(|(name, _)| *name == word && !scoped) {
            out.push_str(&text[end..at]);
            out.push_str(letter);
            end = at + word.len();
        }
    }
    out + &text[end..]
}

/// Lists the names of `text` outside quotes with their first bytes.
fn words(text: &str) -> impl Iterator<Item = (&str, usize)> {
    let (mut quote, mut start) = (None, None);
    text.char_indices().chain([(text.len(), ' ')]).filter_map(move |(at, c)| {
        if quote.is_none() && in_name(c) {
            start.get_or_insert(at);
            return None;
        }
        match quote {
            Some(open) if open == c => quote = None,
            None if matches!(c, '"' | '\'') => quote = Some(c),
            _ => {}
        }
        start.take().map(|start| (&text[start..at], start))
    })
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The arguments of a call.
#[derive(Debug, PartialEq)]
struct Arguments {
    positional: usize,
    keywords: Vec<String>,
}

impl Arguments {
    /// Reads the arguments of the call that ends the expression `code`.
    ///
    /// It gives none where the count is not certain, as where the call unpacks a list with `*` or is still being typed.
    fn read(code: &str) -> Option<Arguments> {
        let mut arguments = Arguments { positional: 0, keywords: Vec::new() };
        let mut texts = texts(code)?;
        if texts.last()?.trim().is_empty() {
            texts.pop();
        }
        let lone = texts.len() == 1;
        for text in &texts {
            let text = text.trim();
            let mut names = words(text).map(|(word, _)| word);
            // The commas of `lambda a, b: a` and of `f(a for a, b in c)` do not separate arguments.
            let split_lambda =
                text.split_once("lambda").is_some_and(|(_, rest)| !rest.contains(':'));
            if text.is_empty() || text.starts_with('*') || split_lambda {
                return None;
            }
            if !lone && names.any(|word| word == "for") {
                return None;
            }
            let keyword = text.split_once('=').filter(|(_, value)| !value.starts_with('='));
            match keyword.map(|(name, _)| name.trim()).filter(|name| name.chars().all(in_name)) {
                Some(name) => arguments.keywords.push(name.to_string()),
                None => arguments.positional += 1,
            }
        }
        Some(arguments)
    }
}

/// Splits the arguments of the call that ends `code` at their commas.
///
/// A string or an inner pair of brackets reads as a `"`, and comments are left out.
fn texts(code: &str) -> Option<Vec<String>> {
    let mut open: Vec<(char, Vec<String>)> = Vec::new();
    let mut last = None;
    let mut rest = code.trim_end();
    while let Some(c) = rest.chars().next() {
        let mut next = &rest[c.len_utf8()..];
        let mut read = c;
        match c {
            '#' => {
                rest = next.find('\n').map_or("", |at| &next[at..]);
                continue;
            }
            '"' | '\'' => {
                next = unquoted(rest, c)?;
                read = '"';
            }
            '(' | '[' | '{' => {
                open.push((c, vec![String::new()]));
                rest = next;
                continue;
            }
            ')' | ']' | '}' => {
                let (bracket, texts) = open.pop()?;
                if !matches!((bracket, c), ('(', ')') | ('[', ']') | ('{', '}')) {
                    return None;
                }
                if open.is_empty() && next.is_empty() {
                    last = (bracket == '(').then_some(texts);
                }
                read = '"';
            }
            ',' => {
                open.last_mut()?.1.push(String::new());
                rest = next;
                continue;
            }
            _ => {}
        }
        if let Some(text) = open.last_mut().and_then(|(_, texts)| texts.last_mut()) {
            text.push(read);
        }
        rest = next;
    }
    last.filter(|_| open.is_empty())
}

/// Skips the string in `quote` that `text` starts with.
fn unquoted(text: &str, quote: char) -> Option<&str> {
    let long = quote.to_string().repeat(3);
    let close = if text.starts_with(&long) { long } else { quote.to_string() };
    let mut rest = &text[close.len()..];
    loop {
        if let Some(after) = rest.strip_prefix(close.as_str()) {
            return Some(after);
        }
        let mut chars = rest.chars();
        match chars.next()? {
            '\\' => _ = chars.next()?,
            '\n' if close.len() == 1 => return None,
            _ => {}
        }
        rest = chars.as_str();
    }
}

#[cfg(test)]
mod tests {
    use super::{Arguments, CodeLine, narrow, once, split_overloads};

    const SUM: &str = "No overload of function `sum` matches arguments\n\n\
        Possible overloads for function `sum`:\n  \
        (iterable: Iterable[bool | Literal[1, 2, 3, 4, 5, ... omitted 41 literals]], /, start: int = 0) -> int\n  \
        [_SupportsSumNoDefaultT](iterable: Iterable[_SupportsSumNoDefaultT], /) -> _SupportsSumNoDefaultT | Literal[0]\n  \
        [_AddableT1, _AddableT2](iterable: Iterable[_AddableT1], /, start: _AddableT2) -> _AddableT1 | _AddableT2";

    fn codes(signature: &str) -> String {
        let message = format!("Bad\nPossible overloads for function `f`:\n  {signature}");
        split_overloads(&message).unwrap().1.pop().unwrap().code
    }

    fn narrowed(signature: &str, call: &str) -> String {
        let mut lines = [CodeLine { code: signature.into(), ..CodeLine::default() }];
        narrow(&mut lines, call);
        let [line] = lines;
        line.code
    }

    #[test]
    fn overloads_are_code_under_a_heading() {
        let (message, lines) = split_overloads(SUM).unwrap();
        assert_eq!(message, "No overload of function `sum` matches arguments");
        let lines: Vec<_> = lines.iter().map(|l| (l.label.as_str(), l.code.as_str())).collect();
        assert_eq!(
            lines,
            [
                ("Overloads:", ""),
                ("", "(iterable: Iterable[bool | Literal[1, 2, …]], /, start: int = 0) -> int"),
                ("", "(iterable: Iterable[T], /) -> T | Literal[0]"),
                ("", "(iterable: Iterable[T1], /, start: T2) -> T1 | T2"),
            ]
        );
    }

    #[test]
    fn notes_before_the_overloads_stay_before_them_and_those_after_stay_in_the_message() {
        let raw = "Bad\n`int` is not iterable\nNon-matching overloads for function `f`:\n  () -> int\nNote";
        let (message, lines) = split_overloads(raw).unwrap();
        let labels: Vec<_> = lines.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(message, "Bad\nNote");
        assert_eq!(labels, ["`int` is not iterable", "Other overloads:", ""]);
    }

    #[test]
    fn overloads_past_the_most_are_counted_unless_one_is_left() {
        let last = |count: usize, tail: &str| {
            let rows = "\n  (x: int) -> int".repeat(count);
            let raw = format!("Bad\nPossible overloads for function `f`:{rows}{tail}");
            let mut lines = split_overloads(&raw).unwrap().1;
            (lines.len() - 1, lines.pop().unwrap().label)
        };
        assert_eq!(last(5, ""), (5, String::new()));
        assert_eq!(last(6, ""), (6, String::new()));
        assert_eq!(last(7, ""), (6, "  and 2 more".into()));
        assert_eq!(last(50, "\n  ... omitted 3 overloads"), (6, "  and 48 more".into()));
    }

    #[test]
    fn a_message_whose_overloads_cannot_be_read_is_left_whole() {
        let heading = "Bad\nPossible overloads for function `f`:";
        for rows in ["", "\n  (x: int", "\n  (x: int) -> int\n  something else", "\n  (x: int)"] {
            assert_eq!(split_overloads(&format!("{heading}{rows}")), None, "{rows}");
        }
        assert_eq!(split_overloads("Name `x` used when not defined"), None);
    }

    #[test]
    fn a_type_parameter_keeps_its_name_where_the_name_says_something() {
        assert_eq!(codes("[Ordered, _T](a: Ordered, b: _T) -> _T"), "(a: Ordered, b: T) -> T");
        assert_eq!(codes("[_T](a: _T, b: T) -> _T"), "(a: _T, b: T) -> _T");
        assert_eq!(codes("[_T: int](a: _T) -> _T"), "[_T: int](a: _T) -> _T");
        assert_eq!(
            codes("[_T](a: _T@dict, b: Literal[\"_T\"]) -> _T"),
            "(a: _T@dict, b: Literal[\"_T\"]) -> T"
        );
    }

    #[test]
    fn a_literal_that_ty_lists_in_full_stays_in_full() {
        let full = "(mode: Literal[\"a\", \"b\", \"c\", \"d\"]) -> IO";
        assert_eq!(codes(full), full);
        let cut = "(a: Literal[1, 2, 3, ... omitted 4 literals], b: Literal[\"x\", \"y\", \"z\", ... omitted 9 literals] = \"x\") -> IO[Any]";
        assert_eq!(codes(cut), "(a: Literal[1, 2, …], b: Literal[\"x\", \"y\", …] = \"x\") -> IO");
    }

    #[test]
    fn a_parameter_left_at_its_default_is_cut_unless_it_is_the_only_one() {
        let open = "(file: str, mode: str = \"r\", buffering: int = -1, encoding: str | None = None) -> IO";
        assert_eq!(narrowed(open, "open(1.5, mode=3)"), "(file: str, mode: str = \"r\", …) -> IO");
        assert_eq!(
            narrowed(open, "open(1.5, encoding=3)"),
            "(file: str, …, encoding: str | None = None) -> IO"
        );
        assert_eq!(narrowed(open, "open(1.5, 2, 3)"), open);
        assert_eq!(narrowed(open, "open()"), "(file: str, …) -> IO");
    }

    #[test]
    fn markers_stay_only_beside_a_parameter_that_they_mark() {
        let go = "(self, a: int = 0, /, b: int = 0, *, c: int = 0, d: int) -> int";
        assert_eq!(narrowed(go, "x.go(1)"), "(self, a: int = 0, /, …, *, …, d: int) -> int");
        let go = "(a: int, b: int = 0, *, c: int = 0) -> int";
        assert_eq!(narrowed(go, "go(1)"), "(a: int, …) -> int");
    }

    #[test]
    fn spare_arguments_keep_the_parameters_that_collect_them() {
        let go = "(a: int, *rest: int, b: int = 0, c: int = 0, **others: int) -> int";
        assert_eq!(narrowed(go, "go(1, 2)"), "(a: int, *rest: int, …) -> int");
        assert_eq!(narrowed(go, "go(1, z=2)"), "(a: int, …, **others: int) -> int");
        assert_eq!(narrowed(go, "go(1, b=2)"), "(a: int, …, b: int = 0, …) -> int");
    }

    #[test]
    fn overloads_stay_whole_where_the_arguments_are_uncertain_or_a_keyword_is_unknown() {
        let go = "(a: int, b: int = 0, c: int = 0) -> int";
        for call in
            ["go(1, *x)", "go(**x)", "go(1", "go", "go[1]", "go(1).x", "go(1, d=2)", "go('a)"]
        {
            assert_eq!(narrowed(go, call), go, "{call}");
        }
    }

    #[test]
    fn arguments_are_told_apart_from_what_is_inside_them() {
        let read = |code| Arguments::read(code).map(|a| (a.positional, a.keywords.join(" ")));
        assert_eq!(read("f()"), Some((0, String::new())));
        assert_eq!(read("a(1, 2).f(x, [1, 2], {3: 4}, g(5, 6),)"), Some((4, String::new())));
        assert_eq!(read("f(\"a, (b\", '''c\n, d''', key = 1)"), Some((2, "key".into())));
        assert_eq!(
            read("f(\n  1,  # one, (two\n  a == b,\n  c := 3,\n)"),
            Some((3, String::new()))
        );
        assert_eq!(read("f(x, key=lambda x: x)"), Some((1, "key".into())));
        assert_eq!(read("f(x for x in y)"), Some((1, String::new())));
        assert_eq!(read("f(lambda a, b: a)"), None);
        assert_eq!(read("f(a for a, b in c)"), None);
        assert_eq!(read("f(1,, 2)"), None);
    }

    #[test]
    fn a_label_that_repeats_itself_is_said_once() {
        assert_eq!(once("Defined here: Defined here"), "Defined here");
        assert_eq!(once("Defined here: defined there"), "Defined here: defined there");
        assert_eq!(once(": "), "");
        assert_eq!(once("é: é"), "é");
        assert_eq!(once(""), "");
    }
}
