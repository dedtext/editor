//! The completions of a CSS file, from its selectors, its properties and the values of each property.

use lex::{Lang, Token};
use ropey::Rope;
use ui::code::{Completion, CompletionKind};

use crate::filetype::Completer;
use crate::filetype::complete::{Candidate, Line, is_word, lex_lines};

pub(crate) static COMPLETER: Completer =
    Completer { name_chars: NAME_CHARS, strings: false, offer };

/// The chars of a property and of a class besides those of a name, such as in `max-width` and `--gap`.
const NAME_CHARS: &str = "-";

/// The properties that most style sheets use.
const PROPERTIES: &[&str] = &[
    "accent-color",
    "align-content",
    "align-items",
    "align-self",
    "all",
    "animation",
    "animation-delay",
    "animation-direction",
    "animation-duration",
    "animation-fill-mode",
    "animation-iteration-count",
    "animation-name",
    "animation-play-state",
    "animation-timing-function",
    "appearance",
    "aspect-ratio",
    "backdrop-filter",
    "background",
    "background-attachment",
    "background-clip",
    "background-color",
    "background-image",
    "background-position",
    "background-repeat",
    "background-size",
    "border",
    "border-bottom",
    "border-bottom-style",
    "border-collapse",
    "border-color",
    "border-left",
    "border-radius",
    "border-right",
    "border-style",
    "border-top",
    "border-top-style",
    "border-width",
    "bottom",
    "box-shadow",
    "box-sizing",
    "caret-color",
    "clear",
    "clip-path",
    "color",
    "column-gap",
    "columns",
    "content",
    "cursor",
    "direction",
    "display",
    "fill",
    "filter",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-flow",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "gap",
    "grid",
    "grid-area",
    "grid-auto-flow",
    "grid-column",
    "grid-row",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "inset",
    "isolation",
    "justify-content",
    "justify-items",
    "justify-self",
    "left",
    "letter-spacing",
    "line-height",
    "list-style",
    "list-style-position",
    "list-style-type",
    "margin",
    "margin-block",
    "margin-bottom",
    "margin-inline",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "mix-blend-mode",
    "object-fit",
    "object-position",
    "opacity",
    "order",
    "outline",
    "outline-color",
    "outline-offset",
    "outline-style",
    "overflow",
    "overflow-wrap",
    "overflow-x",
    "overflow-y",
    "overscroll-behavior",
    "padding",
    "padding-block",
    "padding-bottom",
    "padding-inline",
    "padding-left",
    "padding-right",
    "padding-top",
    "place-content",
    "place-items",
    "pointer-events",
    "position",
    "resize",
    "right",
    "row-gap",
    "scroll-behavior",
    "scroll-snap-type",
    "stroke",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-decoration-color",
    "text-overflow",
    "text-shadow",
    "text-transform",
    "text-wrap",
    "top",
    "touch-action",
    "transform",
    "transform-origin",
    "transition",
    "transition-duration",
    "transition-property",
    "transition-timing-function",
    "user-select",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "will-change",
    "word-break",
    "writing-mode",
    "z-index",
];

/// The keywords that a property takes, for the properties whose values are mostly keywords.
const VALUES: &[(&[&str], &[&str])] = &[
    (
        &["display"],
        &[
            "block", "inline", "inline-block", "flex", "inline-flex", "grid", "inline-grid",
            "contents", "none", "table", "flow-root", "list-item",
        ],
    ),
    (&["position"], &["static", "relative", "absolute", "fixed", "sticky"]),
    (&["flex-direction"], &["row", "row-reverse", "column", "column-reverse"]),
    (&["flex-wrap"], &["nowrap", "wrap", "wrap-reverse"]),
    (&["flex"], &["none", "auto"]),
    (
        &["justify-content", "align-content", "place-content"],
        &[
            "flex-start", "flex-end", "center", "space-between", "space-around", "space-evenly",
            "start", "end", "stretch",
        ],
    ),
    (
        &["align-items", "align-self", "justify-items", "justify-self", "place-items"],
        &["flex-start", "flex-end", "center", "baseline", "stretch", "start", "end"],
    ),
    (&["grid-auto-flow"], &["row", "column", "dense"]),
    (&["text-align"], &["left", "right", "center", "justify", "start", "end"]),
    (
        &["vertical-align"],
        &["baseline", "top", "middle", "bottom", "text-top", "text-bottom", "sub", "super"],
    ),
    (&["overflow", "overflow-x", "overflow-y"], &["visible", "hidden", "scroll", "auto", "clip"]),
    (&["overscroll-behavior"], &["auto", "contain", "none"]),
    (
        &["cursor"],
        &[
            "auto", "default", "pointer", "text", "move", "not-allowed", "grab", "grabbing",
            "wait", "help", "crosshair", "progress", "col-resize", "row-resize", "zoom-in",
            "zoom-out",
        ],
    ),
    (&["font-weight"], &["normal", "bold", "lighter", "bolder"]),
    (&["font-style"], &["normal", "italic", "oblique"]),
    (&["font-variant"], &["normal", "small-caps"]),
    (
        &["font-family", "font"],
        &[
            "serif", "sans-serif", "monospace", "system-ui", "ui-monospace", "ui-sans-serif",
            "cursive",
        ],
    ),
    (&["white-space"], &["normal", "nowrap", "pre", "pre-wrap", "pre-line", "break-spaces"]),
    (&["text-wrap"], &["wrap", "nowrap", "balance", "pretty"]),
    (&["word-break"], &["normal", "break-all", "keep-all", "break-word"]),
    (&["overflow-wrap"], &["normal", "break-word", "anywhere"]),
    (&["text-overflow"], &["clip", "ellipsis"]),
    (&["visibility"], &["visible", "hidden", "collapse"]),
    (&["box-sizing"], &["content-box", "border-box"]),
    (&["text-transform"], &["none", "uppercase", "lowercase", "capitalize"]),
    (&["text-decoration"], &["none", "underline", "overline", "line-through"]),
    (
        &[
            "border-style",
            "border",
            "border-top",
            "border-right",
            "border-bottom",
            "border-left",
            "border-top-style",
            "border-bottom-style",
            "outline",
            "outline-style",
        ],
        &["none", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset"],
    ),
    (&["border-collapse"], &["collapse", "separate"]),
    (&["table-layout"], &["auto", "fixed"]),
    (&["list-style-type", "list-style"], &["none", "disc", "circle", "square", "decimal"]),
    (&["list-style-position"], &["inside", "outside"]),
    (&["float"], &["left", "right", "none"]),
    (&["clear"], &["left", "right", "both", "none"]),
    (&["pointer-events"], &["auto", "none"]),
    (&["user-select"], &["auto", "none", "text", "all"]),
    (&["touch-action"], &["auto", "none", "pan-x", "pan-y", "manipulation"]),
    (&["resize"], &["none", "both", "horizontal", "vertical"]),
    (&["appearance"], &["none", "auto"]),
    (&["object-fit"], &["fill", "contain", "cover", "none", "scale-down"]),
    (&["background-repeat"], &["repeat", "no-repeat", "repeat-x", "repeat-y", "space", "round"]),
    (&["background-size"], &["auto", "cover", "contain"]),
    (&["background-position", "object-position"], &["top", "bottom", "left", "right", "center"]),
    (&["background-attachment"], &["scroll", "fixed", "local"]),
    (&["background-clip"], &["border-box", "padding-box", "content-box", "text"]),
    (
        &["mix-blend-mode"],
        &[
            "normal", "multiply", "screen", "overlay", "darken", "lighten", "difference",
            "exclusion",
        ],
    ),
    (&["isolation"], &["auto", "isolate"]),
    (
        &["animation-timing-function", "transition-timing-function", "animation", "transition"],
        &["ease", "ease-in", "ease-out", "ease-in-out", "linear", "step-start", "step-end"],
    ),
    (
        &["animation-direction", "animation"],
        &["normal", "reverse", "alternate", "alternate-reverse"],
    ),
    (&["animation-fill-mode", "animation"], &["none", "forwards", "backwards", "both"]),
    (&["animation-iteration-count", "animation"], &["infinite"]),
    (&["animation-play-state"], &["running", "paused"]),
    (&["transition-property", "transition", "will-change"], &["all", "opacity", "transform"]),
    (&["scroll-behavior"], &["auto", "smooth"]),
    (&["scroll-snap-type"], &["none", "x", "y", "both", "mandatory", "proximity"]),
    (&["direction"], &["ltr", "rtl"]),
    (&["writing-mode"], &["horizontal-tb", "vertical-rl", "vertical-lr"]),
    (
        &[
            "width", "height", "min-width", "min-height", "max-width", "max-height", "flex-basis",
            "margin", "margin-top", "margin-right", "margin-bottom", "margin-left",
            "margin-inline", "margin-block", "top", "right", "bottom", "left", "inset",
        ],
        &["auto", "fit-content", "min-content", "max-content"],
    ),
];

/// The properties that take a color.
const COLORED: &[&str] = &[
    "color",
    "background",
    "background-color",
    "border",
    "border-color",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "outline",
    "outline-color",
    "caret-color",
    "accent-color",
    "text-decoration-color",
    "fill",
    "stroke",
    "box-shadow",
    "text-shadow",
];

/// The named colors that style sheets use most.
const COLORS: &[&str] = &[
    "currentColor", "transparent", "black", "white", "gray", "grey", "silver", "red", "maroon",
    "orange", "gold", "yellow", "olive", "lime", "green", "teal", "aqua", "cyan", "blue", "navy",
    "indigo", "purple", "violet", "magenta", "fuchsia", "pink", "brown", "tomato", "coral",
    "salmon", "crimson", "orchid", "plum", "khaki", "beige", "ivory", "lavender", "skyblue",
    "steelblue", "slategray", "whitesmoke",
];

/// The units of a length, a time or an angle.
const UNITS: &[&str] = &[
    "px", "rem", "em", "vh", "vw", "fr", "ch", "s", "ms", "deg", "dvh", "svh", "vmin", "vmax",
    "lh", "ex", "turn", "pt", "cm", "mm", "in",
];

/// The keywords that every property takes.
const GLOBAL_VALUES: &[&str] = &["inherit", "initial", "unset", "revert"];

/// The pseudo-classes and pseudo-elements that most style sheets use.
const PSEUDO: &[&str] = &[
    "active", "after", "before", "checked", "default", "disabled", "empty", "enabled",
    "first-child", "first-letter", "first-line", "first-of-type", "focus", "focus-visible",
    "focus-within", "has", "hover", "is", "last-child", "last-of-type", "link", "marker", "not",
    "nth-child", "nth-last-child", "nth-of-type", "only-child", "placeholder", "root", "selection",
    "target", "visited", "where",
];

/// The at-rules of CSS.
const AT_RULES: &[&str] = &[
    "charset", "container", "counter-style", "font-face", "import", "keyframes", "layer", "media",
    "namespace", "page", "property", "scope", "starting-style", "supports",
];

/// The at-rules whose blocks contain rules rather than declarations.
const GROUPS: &[&str] = &[
    "media", "supports", "container", "layer", "scope", "starting-style", "document", "keyframes",
];

/// The role of a word in the style sheet.
#[derive(Clone, PartialEq)]
enum Role {
    /// A property of the block numbered `block`.
    Property {
        block: usize,
    },
    /// A word of a value of `property`.
    Value {
        property: String,
    },
    /// The unit after the number `number`.
    Unit {
        number: String,
    },
    /// A custom property inside `var(`.
    Var,
    Class,
    Id,
    Pseudo,
    Tag,
    AtRule,
}

/// The state of a walk through the lines near the caret.
#[derive(Default)]
struct Walk {
    /// The number of each open block, and whether it contains declarations rather than rules.
    blocks: Vec<(usize, bool)>,
    numbered: usize,
    /// The text since the last `{`, `}` or `;`.
    segment: String,
    /// The property of the declaration.
    property: Option<String>,
    found: Vec<(usize, String, Role)>,
    /// The role of the word at the caret.
    ///
    /// It is `None` until the walk reaches the caret, and `Some(None)` where nothing completes at the caret.
    caret_role: Option<Option<Role>>,
}

fn offer(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let (lines, word) = lex_lines(Some(Lang::Css), text, caret, NAME_CHARS);
    let mut walk = Walk::default();
    for (index, line) in lines.iter().enumerate() {
        walk.line(line, (index == word.line).then_some(word.start));
    }
    let Some(Some(caret_role)) = walk.caret_role.take() else { return Vec::new() };
    // A property that the caret's own block declares already would repeat it.
    let taken: Vec<&str> = walk
        .found
        .iter()
        .filter(|(_, _, role)| *role == caret_role)
        .map(|(_, name, _)| name.as_str())
        .collect();
    let rank = |name: &str, role: &Role| -> Option<u8> {
        match (&caret_role, role) {
            (Role::Property { .. }, Role::Property { .. }) if taken.contains(&name) => None,
            (Role::Property { .. }, Role::Property { .. }) => Some(0),
            (Role::Value { property }, Role::Value { property: other }) if property == other => {
                Some(0)
            }
            (Role::Value { .. }, Role::Property { .. }) if name.starts_with("--") => Some(2),
            (Role::Var, Role::Property { .. }) if name.starts_with("--") => Some(0),
            (Role::Unit { .. }, Role::Unit { .. }) => Some(0),
            (a, b) if a == b => Some(0),
            _ => None,
        }
    };
    let kind = |role: &Role| match role {
        Role::Property { .. } if matches!(caret_role, Role::Value { .. } | Role::Var) => {
            CompletionKind::Variable
        }
        Role::Property { .. } => CompletionKind::Field,
        Role::Value { .. } => CompletionKind::Word,
        Role::Unit { .. } => CompletionKind::Constant,
        Role::Var => CompletionKind::Variable,
        Role::Class => CompletionKind::Class,
        Role::Id => CompletionKind::Constant,
        Role::Pseudo | Role::Tag | Role::AtRule => CompletionKind::Keyword,
    };
    // The unit of the number at the caret is the one being typed.
    let typed =
        |at: &usize, role: &Role| matches!(role, Role::Unit { .. }) && word.range.contains(at);
    let candidates = walk.found.iter().filter(|(at, _, role)| !typed(at, role));
    let candidates = candidates.filter_map(|(at, name, role)| {
        Some(Candidate {
            rank: rank(name, role)?,
            at: Some(*at),
            name: match &caret_role {
                Role::Unit { number } => format!("{number}{name}"),
                _ => name.clone(),
            },
            kind: kind(role),
        })
    });
    let mut candidates: Vec<Candidate> = candidates.collect();
    let builtin = |rank, names: &[&str], kind| -> Vec<Candidate> {
        names.iter().map(|name| Candidate::builtin(rank, name, kind)).collect()
    };
    match &caret_role {
        Role::Property { .. } => {
            let free =
                PROPERTIES.iter().filter(|name| !taken.contains(name)).copied().collect::<Vec<_>>();
            candidates.extend(builtin(1, &free, CompletionKind::Field));
        }
        Role::Value { property } => {
            let values = VALUES.iter().filter(|(of, _)| of.contains(&property.as_str()));
            for (_, values) in values {
                candidates.extend(builtin(1, values, CompletionKind::Keyword));
            }
            if COLORED.contains(&property.as_str()) {
                candidates.extend(builtin(2, COLORS, CompletionKind::Constant));
            }
            candidates.extend(builtin(3, GLOBAL_VALUES, CompletionKind::Keyword));
        }
        Role::Unit { number } => {
            // The units keep their order, so `px` comes before `pt`.
            let units = UNITS.iter().zip(1u8..).map(|(unit, rank)| {
                Candidate::builtin(rank, &format!("{number}{unit}"), CompletionKind::Constant)
            });
            candidates.extend(units);
        }
        Role::Pseudo => candidates.extend(builtin(1, PSEUDO, CompletionKind::Keyword)),
        Role::Tag => candidates.extend(builtin(1, super::TAGS, CompletionKind::Keyword)),
        Role::AtRule => candidates.extend(builtin(1, AT_RULES, CompletionKind::Keyword)),
        Role::Class | Role::Id | Role::Var => {}
    }
    word.offer(candidates)
}

impl Walk {
    fn line(&mut self, line: &Line, start: Option<usize>) {
        let names = line.names(0..line.text.len(), NAME_CHARS);
        let mut names = names.into_iter().peekable();
        let mut at = 0;
        while at < line.text.len() {
            if let Some(start) = start.filter(|start| self.caret_role.is_none() && *start <= at) {
                self.caret_role = Some(self.caret_role(line, start));
            }
            let run = line.tokens.iter().find(|(range, _)| range.start == at);
            if let Some((range, Token::Comment | Token::String)) = run {
                self.segment.push(' ');
                at = range.end;
                continue;
            }
            if let Some((range, name)) = names.next_if(|(range, _)| range.start <= at) {
                let token = run.map(|(_, token)| *token);
                let counted =
                    range.start == at && !matches!(token, Some(Token::Number | Token::Type));
                let role = self.role(line, at).filter(|_| counted);
                // A value counts only as a word, which leaves out a single char.
                let role = role.filter(|role| !matches!(role, Role::Value { .. }) || is_word(name));
                if let Some(role) = role {
                    self.found.push((line.char(at), name.to_string(), role));
                }
                if let Some((unit, _)) =
                    run.filter(|(_, token)| *token == Token::Number).and_then(|(number, _)| {
                        line.tokens
                            .iter()
                            .find(|(unit, token)| *token == Token::Type && unit.start == number.end)
                    })
                {
                    let role = Role::Unit { number: String::new() };
                    self.found.push((
                        line.char(unit.start),
                        line.text[unit.clone()].to_string(),
                        role,
                    ));
                }
                self.segment.push_str(name);
                at = at.max(range.end);
                continue;
            }
            let c = line.text[at..].chars().next().unwrap_or(' ');
            self.punctuation(c);
            at += c.len_utf8();
        }
        if let Some(start) = start.filter(|_| self.caret_role.is_none()) {
            self.caret_role = Some(self.caret_role(line, start));
        }
        self.segment.push(' ');
    }

    /// Works out the role of the word at the caret.
    ///
    /// A value that starts with a number and a letter is a unit, and a value inside `var(` is a custom property.
    fn caret_role(&self, line: &Line, start: usize) -> Option<Role> {
        let run = line.run_at(start).map(|(_, token)| token);
        if matches!(run, Some(Token::Comment | Token::String)) {
            return None;
        }
        let role = self.role(line, start)?;
        if !matches!(role, Role::Value { .. }) {
            return Some(role);
        }
        let before = line.text[..start].trim_end();
        if before.ends_with('#') {
            return None;
        }
        if before.ends_with("var(") {
            return Some(Role::Var);
        }
        let word = &line.text[start..];
        let sign = usize::from(word.starts_with('-'));
        let digits = word[sign..].chars().take_while(char::is_ascii_digit).count();
        // A bare number offers nothing, so that `z-index: 10` does not show units.
        let unit = word[sign + digits..].starts_with(char::is_alphabetic);
        match digits {
            0 => Some(role),
            _ if unit => Some(Role::Unit { number: word[..sign + digits].to_string() }),
            _ => None,
        }
    }

    /// Works out the role of a name that starts at the byte `at`.
    fn role(&self, line: &Line, at: usize) -> Option<Role> {
        let before = line.text[..at].chars().next_back();
        if before == Some('@') {
            return Some(Role::AtRule);
        }
        match self.blocks.last() {
            Some((block, true)) => Some(match &self.property {
                None => Role::Property { block: *block },
                Some(property) => Role::Value { property: property.clone() },
            }),
            _ if self.segment.trim_start().starts_with('@') => None,
            _ => Some(match before {
                Some('.') => Role::Class,
                Some('#') => Role::Id,
                Some(':') => Role::Pseudo,
                _ => Role::Tag,
            }),
        }
    }

    fn punctuation(&mut self, c: char) {
        match c {
            '{' => {
                let prelude = self.segment.trim_start();
                let rule = match prelude.strip_prefix('@') {
                    Some(at) => !GROUPS.iter().any(|group| at.starts_with(group)),
                    None => true,
                };
                self.numbered += 1;
                self.blocks.push((self.numbered, rule));
                (self.segment, self.property) = (String::new(), None);
            }
            '}' => {
                self.blocks.pop();
                (self.segment, self.property) = (String::new(), None);
            }
            ';' => (self.segment, self.property) = (String::new(), None),
            ':' if self.property.is_none() && self.blocks.last().is_some_and(|(_, rule)| *rule) => {
                self.property = Some(self.segment.trim().to_string());
            }
            _ => self.segment.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::filetype::complete::offered;

    fn labels(text: &str) -> Vec<String> {
        offered(super::offer, text)
    }

    #[test]
    fn a_property_offers_the_properties_of_the_file_then_of_css_but_not_its_own_blocks() {
        let text = ".a { display: flex; dir: x; }\n.b { display: grid; d‸ }";
        assert_eq!(labels(text), ["dir", "direction"]);
    }

    #[test]
    fn a_value_offers_the_values_of_the_same_property_then_its_keywords() {
        let text = ".a { display: flow-root; color: blue; }\n.b { display: b‸ }";
        assert_eq!(labels(text), ["block"]);
        let text = ".a { display: flow-root; }\n.b { display: f‸ }";
        assert_eq!(labels(text), ["flow-root", "flex"]);
    }

    #[test]
    fn a_selector_offers_classes_after_a_dot_and_pseudo_classes_after_a_colon() {
        let text = ".card { color: red; }\n.cart > a:hover {}\n@media (width > 1px) { .c‸ }";
        assert_eq!(labels(text), ["cart", "card"]);
        assert_eq!(labels(".a:hover {}\n.b:h‸ {}"), ["hover", "has"]);
    }

    #[test]
    fn a_number_offers_the_units_of_the_file_then_the_most_used_units() {
        assert_eq!(labels(".a { width: 10p‸ }")[..2], ["10px", "10pt"]);
        assert_eq!(labels(".a { gap: 2rem; }\n.b { margin: 1r‸ }"), ["1rem"]);
        assert!(labels(".a { z-index: 10‸ }").is_empty());
    }

    #[test]
    fn var_offers_only_custom_properties_nearest_first() {
        let text = ":root { --gap: 1px; --gutter: 2px; }\n.a { margin: var(‸) }";
        assert_eq!(labels(text), ["--gutter", "--gap"]);
    }

    #[test]
    fn a_color_property_offers_named_colors_and_a_hex_color_offers_nothing() {
        assert_eq!(labels(".a { color: tr‸ }"), ["transparent"]);
        assert_eq!(labels(".a { border: 1px solid r‸ }"), ["ridge", "red", "revert"]);
        assert!(labels(".a { color: #f‸ }").is_empty());
    }

    #[test]
    fn a_custom_property_completes_in_a_value_and_a_comment_offers_nothing() {
        let text = ":root { --gap: 1px; }\n.a { margin: var(--g‸) }";
        assert_eq!(labels(text), ["--gap"]);
        assert!(labels(".a { color: red; }\n/* co‸ */").is_empty());
    }
}
