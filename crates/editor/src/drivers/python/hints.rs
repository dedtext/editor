//! The rules of Python's hints that apply whichever server sends them.

use std::collections::HashMap;

use ropey::Rope;
use ui::code::{Inlay, InlayKind};

use crate::features::lsp::dialect::Tier;
use crate::features::lsp::lambdas::{Lambdas, past, word};

/// The lambdas of Python.
pub(crate) static LAMBDAS: Lambdas = Lambdas {
    names: &["f", "fn", "func", "callback"],
    body: |text| past(word(text, "lambda")?, ":"),
};

/// The words that a checker writes where it does not know a type or does not say one.
const VAGUE: [&str; 2] = ["Unknown", "Any"];

/// The word that a checker writes for a type that it does not know.
pub(crate) const UNKNOWN: &str = "Unknown";

/// Shortens the type `ty` of a hint to what a reader of Python needs.
///
/// - An argument that is `Unknown`, `Any` or a private name such as `_AnyShape` reads as `_`.
/// - Brackets whose arguments all read as `_` go, so `list[Unknown]` reads as `list`.
/// - numpy's `ndarray[shape, dtype[T]]` reads as its alias `NDArray[T]` when the shape does not say anything.
/// - A union loses its `Unknown` members.
/// - An intersection loses the types that it excludes, so `int & ~Literal[0]` reads as `int`.
/// - A `float*`, which ty writes for a `float` that is never an `int`, reads as `float`. So does a `complex*`.
/// - The type that a callable returns is shortened, so `(x) -> list[Any]` reads as `(x) -> list`.
pub(crate) fn shortened(ty: &str) -> String {
    shorten(ty, false)
}

/// Shortens the type `ty` as [`shortened`] does, but with the types that an intersection excludes.
pub(crate) fn with_exclusions(ty: &str) -> String {
    shorten(ty, true)
}

fn shorten(ty: &str, exclusions: bool) -> String {
    let shortened = |ty: &str| shorten(ty, exclusions);
    let ty = ty.trim();
    if let Some(returned) = past(ty, " -> ") {
        let head = &ty[..ty.len() - returned.len()];
        return format!("{head}{}", shortened(returned));
    }
    let members = split(ty, '|');
    if members.len() > 1 {
        let members: Vec<String> =
            members.iter().map(|m| shortened(m)).filter(|m| m != UNKNOWN).collect();
        return match members.is_empty() {
            true => UNKNOWN.to_string(),
            false => members.join(" | "),
        };
    }
    let parts = split(ty, '&');
    if parts.len() > 1 {
        let members = parts.iter().map(|p| p.trim()).filter(|p| exclusions || !p.starts_with('~'));
        let members: Vec<String> = members.map(shortened).collect();
        return if members.is_empty() { ty.to_string() } else { members.join(" & ") };
    }
    let group = ty.strip_prefix('(').and_then(|rest| rest.strip_suffix(')'));
    if let Some(group) = group.filter(|group| split(group, '&').len() > 1) {
        let group = shortened(group);
        return if group.contains(" & ") { format!("({group})") } else { group };
    }
    let Some((head, inner)) = generic(ty) else {
        let exact = ty.strip_suffix('*').filter(|_| !exclusions);
        return exact.unwrap_or(ty).to_string();
    };
    let args: Vec<String> = split(inner, ',').iter().map(|arg| shortened(arg)).collect();
    if head.rsplit('.').next() == Some("ndarray") && args.len() == 2 && vague(&args[0]) {
        if args[1] == "dtype" {
            return "NDArray".to_string();
        }
        if let Some(scalar) = args[1].strip_prefix("dtype[").and_then(|rest| rest.strip_suffix(']'))
        {
            return format!("NDArray[{scalar}]");
        }
    }
    if args.iter().all(|arg| vague(arg)) {
        return head.to_string();
    }
    let args: Vec<&str> =
        args.iter().map(|arg| if vague(arg) { "_" } else { arg.as_str() }).collect();
    format!("{head}[{}]", args.join(", "))
}

/// Whether the type argument `arg` does not say anything.
fn vague(arg: &str) -> bool {
    let private = arg.len() > 1
        && arg.starts_with('_')
        && arg.chars().all(|c| c.is_alphanumeric() || c == '_');
    arg == "_" || VAGUE.contains(&arg) || private
}

/// Splits `ty` into a head and arguments unless it is a `Literal`.
fn generic(ty: &str) -> Option<(&str, &str)> {
    let open = ty.find('[')?;
    let head = &ty[..open];
    let name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    let inner = ty[open + 1..].strip_suffix(']')?;
    let mut depth = 0i32;
    let balanced = inner.chars().all(|c| {
        depth += match c {
            '[' => 1,
            ']' => -1,
            _ => 0,
        };
        depth >= 0
    });
    (!head.is_empty() && head.chars().all(name) && head != "Literal" && balanced)
        .then_some((head, inner))
}

/// Splits `text` at each `sep` outside brackets and quotes.
pub(super) fn split(text: &str, sep: char) -> Vec<&str> {
    let (mut parts, mut depth, mut quote, mut start) = (Vec::new(), 0i32, None, 0);
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '(' | '{') if c != sep => depth += 1,
            (None, ']' | ')' | '}') if c != sep && depth > 0 => depth -= 1,
            (None, c) if c == sep && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// Whether the value that a hint's name is given already says `ty`.
///
/// `after` is the text after the hint. Where the names are unpacked, as in `times, values = [], []`, the value is the
/// one in the same place as the hint's name.
pub(crate) fn repeats(after: &str, ty: &str) -> bool {
    let Some(value) = value(after) else { return false };
    let arguments = value.strip_prefix(ty).and_then(|rest| rest.strip_prefix('('));
    let constructs = arguments.and_then(|rest| past(rest, ")")).is_some_and(str::is_empty);
    constructs || matches!((ty, value), ("list", "[]") | ("dict", "{}") | ("tuple", "()"))
}

/// Rates the `Literal` type `ty` by the value that a hint's name is given.
///
/// - It never shows before a literal, as in `r, x = 0, a`.
/// - It peeks before a choice between literals, as in `r = 0 if x else 1`.
pub(crate) fn constant(after: &str, ty: &str) -> Tier {
    let Some(value) = value(after).filter(|_| ty.starts_with("Literal[")) else {
        return Tier::Always;
    };
    let choice = |part: &str| literal(part.split(" if ").next().unwrap_or(part).trim());
    match literal(value) {
        true => Tier::Never,
        false if value.split(" else ").all(choice) => Tier::Peek,
        false => Tier::Always,
    }
}

/// Whether `ty` is the type of the simple arithmetic that a hint's name is given.
///
/// The arithmetic negates, adds, subtracts, multiplies and takes remainders or powers of names and numbers. A field
/// such as `p.x` counts only next to a number. A `float` counts only next to a number that is a `float`. A division
/// never counts, because `/` and `//` give different types.
pub(crate) fn computed(after: &str, ty: &str) -> bool {
    let Some(numbers) = value(after).and_then(arithmetic) else { return false };
    match ty {
        "int" => numbers.any || !numbers.fields,
        "float" => numbers.float,
        _ => false,
    }
}

/// The operands of an arithmetic expression.
#[derive(Default)]
struct Operands {
    any: bool,
    float: bool,
    fields: bool,
}

/// Reads the operands of `value` if it is an arithmetic expression with an operator.
fn arithmetic(value: &str) -> Option<Operands> {
    let mut operands = Operands::default();
    let (mut depth, mut after_operand, mut operators) = (0usize, false, 0);
    let mut rest = value.trim_start();
    while let Some(c) = rest.chars().next() {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let mut length = c.len_utf8();
        match c {
            '(' if !after_operand => depth += 1,
            ')' if after_operand => depth = depth.checked_sub(1)?,
            '+' | '-' => (operators, after_operand) = (operators + 1, false),
            '*' | '%' if after_operand => {
                (operators, after_operand) = (operators + 1, false);
                length = if rest.starts_with("**") { 2 } else { 1 };
            }
            _ if word(c) && !after_operand => {
                length = rest.find(|c| !word(c)).unwrap_or(rest.len());
                let operand = &rest[..length];
                let number = c.is_ascii_digit() || c == '.';
                let hex = operand.starts_with("0x") || operand.starts_with("0X");
                operands.any |= number;
                operands.float |= number && !hex && operand.contains(['.', 'e', 'E']);
                operands.fields |= !number && operand.contains('.');
                after_operand = true;
            }
            _ => return None,
        }
        rest = rest[length..].trim_start();
    }
    (after_operand && depth == 0 && operators > 0).then_some(operands)
}

/// Whether `value` is a number, a string or a constant such as `True`.
fn literal(value: &str) -> bool {
    let number = value.trim_start_matches('-');
    let text = value.trim_start_matches(['b', 'r', 'u']);
    let string = ['"', '\''].iter().any(|&quote| {
        let inner = text.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote));
        inner.is_some_and(|inner| !inner.contains(quote))
    });
    string
        || ["True", "False", "None"].contains(&value)
        || number.starts_with(|c: char| c.is_ascii_digit())
            && number.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

/// The most lines above a hint that are read for the function around it.
const FUNCTION_LINES: usize = 500;

/// The most chars of a function that are read for its parameters.
const SIGNATURE: usize = 4096;

/// Whether the name before char `at` of `text` is given a parameter that the function around it annotates with `ty`.
///
/// `after` is the text after the hint.
pub(crate) fn copies_parameter(text: &Rope, at: usize, after: &str, ty: &str) -> bool {
    let word = |s: &str| s.chars().all(|c| c.is_alphanumeric() || c == '_');
    let Some(name) = value(after).filter(|value| word(value)) else { return false };
    let parameters = parameters(text, text.char_to_line(at.min(text.len_chars())));
    parameters.is_some_and(|parameters| {
        split(&parameters, ',').into_iter().any(|parameter| {
            let Some((parameter, rest)) = parameter.split_once(':') else { return false };
            let annotation = split(rest, '=')[0].trim().trim_matches(['"', '\'']);
            parameter.trim() == name && shortened(annotation) == ty
        })
    })
}

/// Reads the parameters of the function around the line `line` of `text`, without their comments.
fn parameters(text: &Rope, line: usize) -> Option<String> {
    let indent = |line: usize| text.line(line).chars().take_while(|c| c.is_whitespace()).count();
    let inner = indent(line);
    let mut above = (line.saturating_sub(FUNCTION_LINES)..line).rev();
    let start = above.find(|&line| scope(text, line) && indent(line) < inner)?;
    let source: String = text.chars_at(text.line_to_char(start)).take(SIGNATURE).collect();
    let code: Vec<&str> = source.lines().map(|line| split(line, '#')[0]).collect();
    let code = code.join("\n");
    let (head, rest) = code.split_once('(')?;
    let end = rest.len() - past(rest, ")")?.len() - 1;
    (!head.trim_start().starts_with("class ")).then(|| rest[..end].to_string())
}

/// Rates each type hint of the sorted hints `inlays` by the assignments before it.
///
/// - A hint peeks where the last hint of the same name in the function has the same type.
/// - The hint of an unpacked name peeks where the next name has the same type from simple arithmetic or a parameter.
pub(crate) fn reassigned(text: &Rope, inlays: &[Inlay]) -> Vec<Tier> {
    let mut types: HashMap<String, &str> = HashMap::new();
    let mut line = 0;
    let mut tiers = Vec::with_capacity(inlays.len());
    for inlay in inlays {
        let at = inlay.at.min(text.len_chars());
        let current = text.char_to_line(at);
        if (line + 1..=current).any(|line| scope(text, line)) {
            types.clear();
        }
        line = current;
        let before = text.chars_at(at).reversed();
        let name: String =
            before.take_while(|&c| c.is_alphanumeric() || matches!(c, '_' | '.')).collect();
        let repeated = inlay.kind == InlayKind::Type
            && !name.is_empty()
            && types.insert(name, &inlay.label) == Some(inlay.label.as_str());
        tiers.push(if repeated { Tier::Peek } else { Tier::Always });
    }
    let mut plain = false;
    for (i, inlay) in inlays.iter().enumerate().rev() {
        let next = inlays.get(i + 1).filter(|next| plain && next.label == inlay.label);
        let unpacked = next.is_some_and(|next| {
            let between = text.slice(inlay.at..next.at.min(text.len_chars())).to_string();
            let name = between.strip_prefix(',').map(str::trim);
            name.is_some_and(|name| name.chars().all(|c| c.is_alphanumeric() || c == '_'))
        });
        if unpacked {
            tiers[i] = Tier::Peek;
        }
        // Of the hints with these types, only those of arithmetic and parameters peek by themselves.
        plain = unpacked || inlay.peek && [": int", ": float"].contains(&inlay.label.as_str());
    }
    tiers
}

/// Whether the line `line` of `text` starts a function or a class.
fn scope(text: &Rope, line: usize) -> bool {
    let start = text.line(line).chars().skip_while(|c| c.is_whitespace());
    let start: String = start.take("async def ".len()).collect();
    ["def ", "class ", "async def "].iter().any(|word| start.starts_with(word))
}

/// Whether `ty` is a bare `NDArray` given by a call into numpy.
///
/// numpy's functions give arrays, so a call such as `np.asarray(t)` almost says the type. `after` follows the hint.
pub(crate) fn from_numpy(after: &str, ty: &str) -> bool {
    let numpy = |value: &str| {
        ["np.", "numpy."].iter().any(|module| value.starts_with(module)) && value.ends_with(')')
    };
    ty == "NDArray" && value(after).is_some_and(numpy)
}

/// Finds the value that the name before `after` is given.
///
/// Where the names are unpacked, as in `times, values = [], []`, the value is the one in the same place as the name.
fn value(after: &str) -> Option<&str> {
    let line = after.split('\n').next().unwrap_or("");
    let line = split(line, '#')[0];
    let eq = assignment(line)?;
    let names_after = split(&line[..eq], ',').len() - 1;
    let values: Vec<&str> =
        split(&line[eq + 1..], ',').into_iter().map(str::trim).filter(|v| !v.is_empty()).collect();
    let unpacks_one = names_after > 0 && values.len() == 1;
    (values.len() > names_after && !unpacks_one).then(|| values[values.len() - 1 - names_after])
}

/// Whether the file `uri` that defines a parameter is part of numpy.
///
/// The first argument of numpy's functions is the array that they work on, as `a` in `np.asarray(a, float)`.
/// That argument does not need its name.
pub(crate) fn in_numpy(uri: &str) -> bool {
    uri.contains("/numpy/")
}

/// Finds the `=` that assigns in `line`.
fn assignment(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let at = line.find('=')?;
    let before = at.checked_sub(1).map(|i| bytes[i]);
    let compares = matches!(before, Some(b'=' | b'!' | b'<' | b'>' | b':'))
        || bytes.get(at + 1) == Some(&b'=');
    (!compares).then_some(at)
}

#[cfg(test)]
mod tests {
    use ropey::Rope;
    use ui::code::{Inlay, InlayKind};

    use super::{
        LAMBDAS, computed, constant, copies_parameter, from_numpy, in_numpy, reassigned, repeats,
        shortened, with_exclusions,
    };
    use crate::features::lsp::dialect::Tier;
    use crate::features::lsp::lambdas::assert_hides;

    #[test]
    fn a_callbacks_name_is_hidden_before_a_lambda() {
        let hidden = ["reduce(^lambda a, b: a + b, xs, 0)", "go(1, ^lambda a, b=d[1:2]: a)"];
        assert_hides(&LAMBDAS, "func=", &hidden, &["go(1, ^lambdas)", "go(1, ^print)"]);
    }

    #[test]
    fn an_argument_that_says_nothing_reads_as_a_blank() {
        assert_eq!(shortened("list[Unknown]"), "list");
        assert_eq!(shortened("NDArray[Any]"), "NDArray");
        assert_eq!(shortened("dict[str, Unknown]"), "dict[str, _]");
        assert_eq!(shortened("tuple[Unknown, int]"), "tuple[_, int]");
        assert_eq!(shortened("list[dict[Unknown, Any]]"), "list[dict]");
        assert_eq!(shortened("Literal[\"Unknown\"]"), "Literal[\"Unknown\"]");
        assert_eq!(shortened("tuple[int, ...]"), "tuple[int, ...]");
    }

    #[test]
    fn numpys_array_reads_as_its_alias() {
        assert_eq!(shortened("ndarray[_AnyShape, dtype[Unknown]]"), "NDArray");
        assert_eq!(shortened("ndarray[Unknown, dtype[Any]]"), "NDArray");
        assert_eq!(
            shortened("ndarray[_AnyShape, dtype[signedinteger[_NBitIntP]]]"),
            "NDArray[signedinteger]"
        );
        assert_eq!(shortened("ndarray[_AnyShape, dtype[float64]]"), "NDArray[float64]");
        assert_eq!(
            shortened("ndarray[tuple[int, int], dtype[float64]]"),
            "ndarray[tuple[int, int], dtype[float64]]"
        );
    }

    #[test]
    fn a_union_loses_its_unknown_members() {
        assert_eq!(shortened("int | Unknown"), "int");
        assert_eq!(shortened("list[Unknown] | None"), "list | None");
        assert_eq!(shortened("Unknown | Unknown"), "Unknown");
    }

    #[test]
    fn an_intersection_loses_the_types_that_it_excludes() {
        assert_eq!(shortened("int & ~Literal[0] & ~Literal[False]"), "int");
        assert_eq!(shortened("(str & ~AlwaysFalsy) | None"), "str | None");
        assert_eq!(shortened("(A & B & ~C) | None"), "(A & B) | None");
        assert_eq!(shortened("Row & Sized"), "Row & Sized");
        assert_eq!(with_exclusions("list[Any] & ~AlwaysFalsy"), "list & ~AlwaysFalsy");
        assert_eq!(
            with_exclusions("(str & ~Literal[\"\"]) | None"),
            "(str & ~Literal[\"\"]) | None"
        );
        assert_eq!(shortened("~None & ~int"), "~None & ~int");
        assert_eq!(shortened("Literal[\"a & ~b\"]"), "Literal[\"a & ~b\"]");
    }

    #[test]
    fn the_type_that_a_callable_returns_is_shortened() {
        assert_eq!(shortened("(prefix) -> list[Any]"), "(prefix) -> list");
        assert_eq!(shortened("(x: int) -> list[Unknown] | None"), "(x: int) -> list | None");
        assert_eq!(shortened("() -> () -> dict[str, Any]"), "() -> () -> dict[str, _]");
        assert_eq!(shortened("list[(x) -> list[Any]]"), "list[(x) -> list]");
        assert_eq!(shortened("(() -> int) | Unknown"), "(() -> int)");
        assert_eq!(shortened("(x) -> Unknown"), "(x) -> Unknown");
    }

    #[test]
    fn an_exact_float_loses_its_star_except_among_exclusions() {
        assert_eq!(shortened("float*"), "float");
        assert_eq!(shortened("complex* | None"), "complex | None");
        assert_eq!(shortened("tuple[float*, int]"), "tuple[float, int]");
        assert_eq!(shortened("Literal[\"*\"]"), "Literal[\"*\"]");
        assert_eq!(with_exclusions("list[float*]"), "list[float*]");
    }

    #[test]
    fn a_call_of_a_type_repeats_it() {
        assert!(repeats(" = float(math.floor(a * p))", "float"));
        assert!(repeats(", v = float(a), float(b)", "float"));
        assert!(repeats(" = set()", "set"));
        assert!(!repeats(" = float(a) + float(b)", "float"));
        assert!(!repeats(" = float(a).real", "float"));
        assert!(!repeats(" = floats(a)", "float"));
        assert!(!repeats(" = float(a)", "float | None"));
    }

    #[test]
    fn an_empty_value_repeats_its_type() {
        assert!(repeats(" = []", "list"));
        assert!(repeats(", values = [], []", "list"));
        assert!(repeats(" = [], {}", "dict"));
        assert!(repeats(", b = [], {}", "list"));
        assert!(!repeats(", b = [], {}", "dict"));
        assert!(!repeats(" = [1]", "list"));
        assert!(!repeats(", b = pair()", "list"));
        assert!(!repeats(" == []", "list"));
        assert!(!repeats(" = load()", "list"));
    }

    #[test]
    fn a_literal_type_never_shows_before_a_literal_and_peeks_before_a_choice_of_them() {
        assert_eq!(constant(", x, k = 0, a, b", "Literal[0]"), Tier::Never);
        assert_eq!(constant(", x = -0xff, a  # one, two", "Literal[-255]"), Tier::Never);
        assert_eq!(constant(", x = 'a, b', c", "Literal[\"a, b\"]"), Tier::Never);
        assert_eq!(constant(" = 0 if x else 1", "Literal[0, 1]"), Tier::Peek);
        assert_eq!(constant(" = r", "Literal[0]"), Tier::Always);
        assert_eq!(constant(" = 0 if x else y", "Literal[0, 2]"), Tier::Always);
        assert_eq!(constant(", x = pair()", "Literal[0]"), Tier::Always);
        assert_eq!(constant(", x = 0, a", "int"), Tier::Always);
    }

    #[test]
    fn a_copy_of_a_parameter_has_the_type_in_the_signature_of_its_own_function() {
        let copies = |marked: &str, ty: &str| {
            let at = marked.chars().position(|c| c == '^').unwrap();
            let text = marked.replacen('^', "", 1);
            copies_parameter(&Rope::from(text.as_str()), at, &text[at..], ty)
        };
        let body = |line: &str| {
            format!(
                "class A:\n    def go(self, k: float, n: int = 0, row: Row | None = None, *a: int,\n        \
                 s: \"Set\",  # one, (two\n        u=1) -> None:\n        if k:\n            {line}\n"
            )
        };
        let hidden = [
            ("self.k^ = k", "float"),
            ("r0^ = k  # c", "float"),
            ("m^ = n", "int"),
            ("x, m^ = f, n", "int"),
            ("r^ = row", "Row | None"),
            ("t^ = s", "Set"),
        ];
        for (line, ty) in hidden {
            assert!(copies(&body(line), ty), "{line}");
        }
        let shown = [
            ("r^ = row", "Row"),
            ("m^ = a", "int"),
            ("m^ = u", "int"),
            ("m^ = f(n)", "int"),
            ("m^ = other", "int"),
            ("m^ = n.real", "int"),
        ];
        for (line, ty) in shown {
            assert!(!copies(&body(line), ty), "{line}");
        }
        assert!(!copies("def f(k: int):\n    pass\nm^ = k\n", "int"));
        assert!(!copies("def f(k: int):\n    def g():\n        m^ = k\n", "int"));
        assert!(copies("def f(k: int):\n    def g():\n        pass\n    m^ = k\n", "int"));
    }

    #[test]
    fn simple_arithmetic_says_that_it_is_an_int() {
        let hidden =
            ["-a", "a + b", "a * b", "a % b", "a ** 2", "1 % m", "(a + 1) * -b - 0xe", "p.a + 1"];
        for value in hidden {
            assert!(computed(&format!(" = {value}  # c"), "int"), "{value}");
        }
        let shown = [
            "a", "p.a + p.b", "a / b", "a // b", "f(a) + 1", "a[0] + 1", "a if b else -c", "not a",
            "(a + 1", "a +", "\"%d\" % a", "a + 1 == b",
        ];
        for value in shown {
            assert!(!computed(&format!(" = {value}"), "int"), "{value}");
        }
        assert!(computed(", y = a + 1, b", "int"));
        assert!(!computed(" = a + b", "str"));
    }

    #[test]
    fn arithmetic_says_that_it_is_a_float_only_with_a_number_that_is_one() {
        assert!(computed(" = w * 2.0", "float"));
        assert!(computed(" = p.w + 1e-3", "float"));
        assert!(!computed(" = w * n", "float"));
        assert!(!computed(" = w * 0xe", "float"));
        assert!(!computed(" = w / 2.0", "float"));
    }

    #[test]
    fn a_name_given_the_same_type_again_in_its_function_only_peeks() {
        let marked = "b^int = f()\nif x:\n    b^int = g()\nb^str = h()\nb^int = f()\ns.b^int = b\n\
            def go():\n    b^int = f()\n    b^int = g()\n";
        let (mut text, mut inlays) = (String::new(), Vec::new());
        for (i, part) in marked.split('^').enumerate() {
            let label = if i > 0 { &part[..3] } else { "" };
            if i > 0 {
                let (at, kind) = (text.chars().count(), InlayKind::Type);
                inlays.push(Inlay { at, label: label.into(), kind, droppable: true, peek: false });
            }
            text.push_str(&part[label.len()..]);
        }
        let peeks: Vec<bool> = reassigned(&Rope::from(text), &inlays)
            .into_iter()
            .map(|tier| tier == Tier::Peek)
            .collect();
        assert_eq!(peeks, [false, true, false, false, false, false, true]);
    }

    #[test]
    fn an_unpacked_name_peeks_with_the_arithmetic_of_the_next_name_of_its_type() {
        let text = Rope::from("t, after = after, t - q * after");
        let peeks = |labels: [&str; 2], peek: bool| {
            let inlay = |at, label: &str, peek| Inlay {
                at,
                label: label.into(),
                kind: InlayKind::Type,
                droppable: true,
                peek,
            };
            let inlays = [inlay(1, labels[0], false), inlay(8, labels[1], peek)];
            reassigned(&text, &inlays)[0] == Tier::Peek
        };
        assert!(peeks([": int", ": int"], true));
        assert!(!peeks([": int", ": int"], false));
        assert!(!peeks([": str", ": int"], true));
        assert!(!peeks([": Row", ": Row"], true));
    }

    #[test]
    fn a_bare_array_comes_from_a_call_into_numpy() {
        assert!(from_numpy(" = np.asarray(t, float)", "NDArray"));
        assert!(from_numpy(" = numpy.ones_like(t)", "NDArray"));
        assert!(!from_numpy(" = np.argsort(t)", "NDArray[signedinteger]"));
        assert!(!from_numpy(", v = t[order], v[order]", "NDArray"));
        assert!(!from_numpy(" = np.asarray(t)[0]", "NDArray"));
    }

    #[test]
    fn only_a_file_inside_numpy_is_numpy() {
        assert!(in_numpy(
            "file:///p/.venv/lib/python3.14/site-packages/numpy/_core/multiarray.pyi"
        ));
        assert!(!in_numpy("file:///p/.venv/lib/python3.14/site-packages/numpydoc/docscrape.py"));
        assert!(!in_numpy("file:///p/curve.py"));
    }
}
