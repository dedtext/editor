//! CSS, SCSS and Less.

use crate::{Carried, Lexer, Token, unquoted};

/// The language of a style sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Css,
    Scss,
    Less,
}

/// The at-rules that Less shares with CSS.
const AT_RULES: &[&[u8]] = &[
    b"charset",
    b"container",
    b"counter-style",
    b"document",
    b"font-face",
    b"font-feature-values",
    b"font-palette-values",
    b"import",
    b"keyframes",
    b"layer",
    b"media",
    b"namespace",
    b"page",
    b"plugin",
    b"position-try",
    b"property",
    b"scope",
    b"starting-style",
    b"supports",
    b"view-transition",
    b"viewport",
];

/// Whether `name` after its `@` is a standard or vendor at-rule rather than a Less variable.
fn at_rule(name: &[u8]) -> bool {
    name.first() == Some(&b'-') || AT_RULES.iter().any(|rule| name.eq_ignore_ascii_case(rule))
}

/// Whether `b` continues a name, as a letter, digit, `-`, `_` or a byte of a non-ASCII char does.
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80
}

/// The state that a line of CSS carries into the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State {
    /// The braces open, inside which a statement is a declaration unless a `{` ends it as a nested rule's selector.
    depth: u32,
    /// Whether a `/* */` comment is open.
    comment: bool,
    /// Whether a declaration's value is being read.
    value: bool,
}

/// The kind of statement under the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Selector,
    /// An at-rule's prelude, such as `@media screen and (min-width: 40em)`.
    Prelude,
    Property,
    Value,
}

/// Whether `b` can be the last byte of a statement.
fn ends(b: u8) -> bool {
    !b.is_ascii_whitespace() && b != b'/'
}

/// The end of the line as read from an interpolation outside quotes.
///
/// A place is counted in bytes from the end of the line.
#[derive(Default)]
struct Ending {
    /// Where the reading started.
    start: usize,
    /// The places of the first and the last byte of each quoted string, or 0 for the last where the string is open.
    strings: Vec<(usize, usize)>,
    /// The place of the last `}` outside quotes, or 0.
    brace: usize,
    /// The last byte outside quotes that [`ends`] a statement.
    last: u8,
}

impl Ending {
    /// Reads the last byte of the line outside quotes if no `}` closes the interpolation that starts `rest`.
    fn unclosed(&mut self, rest: &[u8]) -> Option<u8> {
        let place = rest.len();
        let string = self.strings.partition_point(|&(first, _)| first >= place);
        let quoted = string.checked_sub(1).is_some_and(|at| self.strings[at].1 <= place);
        // A reading that took the place for a part of a string says nothing about it.
        if place > self.start || quoted {
            self.read(rest);
        }
        (self.brace == 0 || self.brace > place).then_some(self.last)
    }

    fn read(&mut self, rest: &[u8]) {
        *self = Ending { start: rest.len(), ..Ending::default() };
        let mut next = 0;
        for (at, b) in unquoted(rest) {
            if at > next {
                self.strings.push((rest.len() - next, rest.len() - at + 1));
            }
            next = at + 1;
            if b == b'}' {
                self.brace = rest.len() - at;
            }
            if ends(b) {
                self.last = b;
            }
        }
        if next < rest.len() {
            self.strings.push((rest.len() - next, 0));
        }
    }
}

impl Lexer<'_> {
    pub(crate) fn css(&mut self, dialect: Dialect, carried: Carried) -> Carried {
        let mut state = match carried {
            Carried::Css(state) => state,
            _ => State::default(),
        };
        if state.comment {
            state.comment = !self.closes(0, b"*/", Token::Comment);
            if state.comment {
                return Carried::Css(state);
            }
        }
        let mut ending = Ending::default();
        let mut statement = |lexer: &Self, depth| lexer.css_statement(dialect, depth, &mut ending);
        let mut part = if state.value { Part::Value } else { statement(self, state.depth) };
        // Whether the token before is a number, after which letters or `%` are its unit.
        let mut number = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let after_number = std::mem::take(&mut number);
            match b {
                b if b.is_ascii_whitespace() => self.at += 1,
                b'/' if self.peek(1) == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        state.comment = true;
                        state.value = part == Part::Value;
                        return Carried::Css(state);
                    }
                }
                b'/' if self.peek(1) == Some(b'/') && dialect != Dialect::Css => {
                    self.at = self.text.len();
                    self.push(from, Token::Comment);
                }
                b'"' | b'\'' => {
                    self.at += 1;
                    self.string(&[b], true);
                    self.push(from, Token::String);
                }
                b'#' if self.peek(1) == Some(b'{') && dialect == Dialect::Scss => {
                    self.css_interpolation();
                }
                b'@' if self.peek(1) == Some(b'{') && dialect == Dialect::Less => {
                    let close = self.text[from..].iter().position(|&b| b == b'}');
                    self.at = close.map_or(self.text.len(), |at| from + at + 1);
                    self.push(from, Token::Builtin);
                }
                b'$' if dialect == Dialect::Scss => {
                    self.at += 1;
                    self.css_word();
                    self.push(from, Token::Builtin);
                }
                b'{' => {
                    self.at += 1;
                    state.depth += 1;
                    part = statement(self, state.depth);
                }
                b'}' => {
                    self.at += 1;
                    state.depth = state.depth.saturating_sub(1);
                    part = statement(self, state.depth);
                }
                b';' => {
                    self.at += 1;
                    part = statement(self, state.depth);
                }
                b':' if part == Part::Property => {
                    self.at += 1;
                    part = Part::Value;
                }
                b':' if part == Part::Selector => {
                    self.at += self.run(from, b':');
                    let name = self.at;
                    self.css_word();
                    self.push(name, Token::Decorator);
                }
                b'@' => {
                    self.at +=
                        1 + usize::from(dialect == Dialect::Less && self.peek(1) == Some(b'@'));
                    let name = self.at;
                    self.css_word();
                    if dialect == Dialect::Less && !at_rule(&self.text[name..self.at]) {
                        self.push(from, Token::Builtin);
                    } else {
                        self.push(from, Token::Keyword);
                        part = Part::Prelude;
                    }
                }
                b'!' if self.peek(1).is_some_and(|b| b.is_ascii_alphabetic()) => {
                    self.at += 1;
                    self.css_word();
                    self.push(from, Token::Keyword);
                }
                b'=' | b'!' | b'<' | b'>'
                    if part == Part::Prelude && (b != b'!' || self.peek(1) == Some(b'=')) =>
                {
                    self.at += 1 + usize::from(self.peek(1) == Some(b'='));
                    self.push(from, Token::Operator);
                }
                b'#' if matches!(part, Part::Value | Part::Prelude) => {
                    self.at += 1;
                    self.css_word();
                    self.push(from, Token::String);
                }
                b'.' | b'#' if part == Part::Selector => {
                    self.at += 1;
                    let name = self.at;
                    self.css_word();
                    self.push(name, Token::Defined);
                }
                b'.' | b'#'
                    if part == Part::Property
                        && dialect == Dialect::Less
                        && self.peek(1).is_some_and(name_byte) =>
                {
                    self.at += 1;
                    let name = self.at;
                    self.css_word();
                    self.push(name, Token::Function);
                }
                b'%' if dialect == Dialect::Scss
                    && matches!(part, Part::Selector | Part::Prelude)
                    && self.peek(1).is_some_and(name_byte) =>
                {
                    self.at += 1;
                    let name = self.at;
                    self.css_word();
                    self.push(name, Token::Defined);
                }
                b'[' if part == Part::Selector => self.css_attribute(),
                b'*' | b'&' if part == Part::Selector => {
                    self.at += 1;
                    self.push(from, Token::Keyword);
                    // A suffix joined to `&`, as in `&-item` or `&__label`, names a class.
                    if b == b'&' {
                        let suffix = self.at;
                        self.css_word();
                        self.push(suffix, Token::Defined);
                    }
                }
                b'>' | b'+' | b'~' if part == Part::Selector => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                }
                b'%' if after_number => {
                    self.at += 1;
                    self.push(from, Token::Type);
                }
                b'0'..=b'9' => {
                    self.css_number();
                    self.push(from, Token::Number);
                    number = true;
                }
                b'.' | b'-' | b'+' if part != Part::Selector && self.css_signed() => {
                    self.at += 1;
                    self.css_number();
                    self.push(from, Token::Number);
                    number = true;
                }
                b'*' | b'/' | b'+' | b'-' | b'='
                    if (part == Part::Value
                        || part == Part::Prelude && dialect != Dialect::Css)
                        && self.text.get(from + 1).is_none_or(u8::is_ascii_whitespace) =>
                {
                    self.at += 1;
                    self.push(from, Token::Operator);
                }
                b if b == b'-' || b == b'_' || b.is_ascii_alphabetic() || b >= 0x80 => {
                    self.css_word();
                    let word = &self.text[from..self.at];
                    let custom = word.starts_with(b"--");
                    let called = self.peek(0) == Some(b'(');
                    let url = called && word.eq_ignore_ascii_case(b"url");
                    // A module's name before a member, as in `math.div()`, which only SCSS has.
                    let module = dialect == Dialect::Scss
                        && part != Part::Selector
                        && self.peek(0) == Some(b'.')
                        && self.peek(1).is_some_and(|b| b == b'$' || b.is_ascii_alphabetic());
                    let token = match part {
                        _ if after_number => Some(Token::Type),
                        _ if called => Some(Token::Function),
                        _ if module => Some(Token::Module),
                        Part::Selector => Some(Token::Keyword),
                        Part::Property if custom => None,
                        Part::Property => Some(Token::Key),
                        Part::Prelude if matches!(word, b"and" | b"or" | b"not" | b"only") => {
                            Some(Token::Operator)
                        }
                        Part::Prelude
                            if dialect == Dialect::Scss
                                && words! {word; b"if" b"in" b"from" b"through" b"to" b"as" b"with"} =>
                        {
                            Some(Token::Keyword)
                        }
                        Part::Prelude if self.peek(0) == Some(b':') => Some(Token::Key),
                        Part::Prelude | Part::Value => None,
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                    if url {
                        self.css_url();
                    }
                }
                _ => self.step(),
            }
        }
        state.value = part == Part::Value;
        match state {
            State { depth: 0, comment: false, value: false } => Carried::Code,
            state => Carried::Css(state),
        }
    }

    /// Decides the kind of statement from the cursor at `depth` braces.
    ///
    /// A variable's assignment, such as SCSS's `$gap: 4px`, is a declaration at any depth. Otherwise, outside braces a
    /// statement is a selector, and inside them a declaration unless one of these makes the statement a selector:
    ///
    ///   - a `{` on this line ends it;
    ///   - it ends the line with a `,` and has no `:` before a space, as the first line of `.a,\n.b {` does.
    fn css_statement(&self, dialect: Dialect, depth: u32, ending: &mut Ending) -> Part {
        let rest = self.text[self.at..].trim_ascii_start();
        if css_assigned(dialect, rest) {
            return Part::Property;
        }
        if depth == 0 || rest.first() == Some(&b'@') {
            return Part::Selector;
        }
        let (mut interpolations, mut before, mut last, mut declared) = (0u32, 0, 0, false);
        for (at, b) in unquoted(rest) {
            match b {
                b'{' if dialect != Dialect::Css && matches!(before, b'#' | b'@') => {
                    // An interpolation that never closes runs to the end of the line.
                    if let Some(end) = ending.unclosed(&rest[at..]) {
                        last = end;
                        break;
                    }
                    interpolations += 1;
                }
                b'}' if interpolations > 0 => interpolations -= 1,
                _ if interpolations > 0 => {}
                b'{' => return Part::Selector,
                b';' | b'}' => return Part::Property,
                b'/' if before == b'/' && dialect != Dialect::Css => break,
                b':' if rest.get(at + 1).is_none_or(u8::is_ascii_whitespace) => declared = true,
                _ => {}
            }
            before = b;
            if ends(b) {
                last = b;
            }
        }
        if last == b',' && !declared { Part::Selector } else { Part::Property }
    }

    /// Reads an SCSS interpolation from its `#{` to the `}` or the line's end.
    fn css_interpolation(&mut self) {
        let from = self.at;
        self.at += 2;
        self.push(from, Token::Operator);
        let mut depth = 0u32;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'}' if depth == 0 => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                    return;
                }
                b'{' | b'}' => {
                    depth = if b == b'{' { depth + 1 } else { depth - 1 };
                    self.at += 1;
                }
                b'$' => {
                    self.at += 1;
                    self.css_word();
                    self.push(from, Token::Builtin);
                }
                b'"' | b'\'' => {
                    self.at += 1;
                    self.string(&[b], true);
                    self.push(from, Token::String);
                }
                b'0'..=b'9' => {
                    self.css_number();
                    self.push(from, Token::Number);
                }
                b if name_byte(b) => {
                    self.css_word();
                    if self.peek(0) == Some(b'(') {
                        self.push(from, Token::Function);
                    }
                }
                _ => self.step(),
            }
        }
    }

    /// Reads the address of a `url(` whose `(` is at the cursor.
    ///
    /// An unquoted address may contain `//`, `;` and `{`, which would otherwise start a comment or end a statement.
    fn css_url(&mut self) {
        self.at += 1;
        while self.peek(0).is_some_and(|b| b.is_ascii_whitespace()) {
            self.at += 1;
        }
        if matches!(self.peek(0), Some(b'"' | b'\'' | b')') | None) {
            return;
        }
        let from = self.at;
        let close = self.text[from..].iter().position(|&b| b == b')');
        let end = close.map_or(self.text.len(), |at| from + at);
        self.at = from + self.text[from..end].trim_ascii_end().len();
        self.push(from, Token::String);
    }

    /// Reads a name of letters, digits, `-`, `_`, non-ASCII chars and escapes.
    fn css_word(&mut self) {
        while let Some(b) = self.peek(0) {
            match b {
                b'\\' => self.skip_escape(),
                b if name_byte(b) => self.step(),
                _ => break,
            }
        }
    }

    /// Whether the `.`, `-` or `+` at the cursor starts a number, as in `.5`, `-2px` or `+.5`.
    fn css_signed(&self) -> bool {
        match &self.text[self.at..] {
            [_, digit, ..] if digit.is_ascii_digit() => true,
            [b'-' | b'+', b'.', digit, ..] => digit.is_ascii_digit(),
            _ => false,
        }
    }

    /// Reads the digits of a number and its fraction and exponent, leaving its unit after the cursor.
    fn css_number(&mut self) {
        while self.peek(0).is_some_and(|b| b.is_ascii_digit() || b == b'.') {
            self.at += 1;
        }
        let exponent = matches!(self.peek(0), Some(b'e' | b'E'))
            && match self.peek(1) {
                Some(b'+' | b'-') => self.peek(2).is_some_and(|b| b.is_ascii_digit()),
                next => next.is_some_and(|b| b.is_ascii_digit()),
            };
        if exponent {
            self.at += 2;
            while self.peek(0).is_some_and(|b| b.is_ascii_digit()) {
                self.at += 1;
            }
        }
    }

    /// Reads an attribute selector at its `[`, such as `[lang|="en" i]`.
    fn css_attribute(&mut self) {
        self.at += 1;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b']' => {
                    self.at += 1;
                    return;
                }
                b'"' | b'\'' => {
                    self.at += 1;
                    self.string(&[b], true);
                    self.push(from, Token::String);
                }
                b'=' | b'~' | b'|' | b'^' | b'$' | b'*' => {
                    self.at += 1 + usize::from(b != b'=' && self.peek(1) == Some(b'='));
                    self.push(from, Token::Operator);
                }
                b if b.is_ascii_whitespace() => self.at += 1,
                _ => {
                    self.css_word();
                    if self.at == from {
                        self.step();
                    }
                    let operator = self.text[..from].trim_ascii_end().last() == Some(&b'=');
                    self.push(from, if operator { Token::String } else { Token::Decorator });
                }
            }
        }
    }
}

/// Whether the statement `rest` assigns a variable.
fn css_assigned(dialect: Dialect, rest: &[u8]) -> bool {
    let name = match (dialect, rest) {
        (Dialect::Scss, [b'$', name @ ..]) | (Dialect::Less, [b'@', name @ ..]) => name,
        _ => return false,
    };
    let len = name.iter().take_while(|&&b| name_byte(b)).count();
    let colon = name[len..].trim_ascii_start().first() == Some(&b':');
    len > 0 && colon && (dialect == Dialect::Scss || !at_rule(&name[..len]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Css)]

        fn a_selectors_tags_classes_pseudo_classes_and_attributes_are_colored() {
            r#".card > a:hover, #main::before, input[type="text"] {"# => (
                [
                    Defined("card"), Operator(">"), Keyword("a"), Decorator("hover"), Defined("main"),
                    Decorator("before"), Keyword("input"), Decorator("type"), Operator("="), String(r#""text""#),
                ],
                Css(State { depth: 1, comment: false, value: false }),
            ),
            (Code, "ul * + p ~ span {") => (
                [Keyword("ul"), Keyword("*"), Operator("+"), Keyword("p"), Operator("~"), Keyword("span")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
        }

        fn a_declarations_property_number_unit_color_and_function_are_colored() {
            "a { color: #fff !important; margin: -0.5rem 50%; width: calc(1px - var(--gap)) }" => [
                Keyword("a"), Key("color"), String("#fff"), Keyword("!important"), Key("margin"), Number("-0.5"),
                Type("rem"), Number("50"), Type("%"), Key("width"), Function("calc"), Number("1"), Type("px"),
                Operator("-"), Function("var"),
            ],
        }

        fn a_custom_propertys_name_is_plain() {
            ":root { --gap: 4px }" => [Decorator("root"), Number("4"), Type("px")],
        }

        fn an_at_rules_prelude_colors_its_features_and_operators() {
            "@media screen and (min-width: 40em) {" => (
                [Keyword("@media"), Operator("and"), Key("min-width"), Number("40"), Type("em")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
            (Code, "@keyframes spin { from { opacity: 0 } }") => [
                Keyword("@keyframes"), Keyword("from"), Key("opacity"), Number("0"),
            ],
        }

        fn a_nested_rule_inside_braces_is_read_as_a_selector() {
            ".a { color: red; & .b { top: 0 } }" => [
                Defined("a"), Key("color"), Keyword("&"), Defined("b"), Key("top"), Number("0"),
            ],
        }

        fn braces_comments_and_values_are_carried_across_lines() {
            "a {" => ([Keyword("a")], Css(State { depth: 1, comment: false, value: false })),
            "  grid-template-areas:" => (
                [Key("grid-template-areas")],
                Css(State { depth: 1, comment: false, value: true }),
            ),
            r#"    "a b" /* c"# => (
                [String(r#""a b""#), Comment("/* c")],
                Css(State { depth: 1, comment: true, value: true }),
            ),
            "  */;" => ([Comment("  */")], Css(State { depth: 1, comment: false, value: false })),
            "}" => [],
        }

        fn a_selector_split_over_lines_inside_braces_is_read_as_a_selector() {
            ".card {" => ([Defined("card")], Css(State { depth: 1, comment: false, value: false })),
            "  &:hover," => ([Keyword("&"), Decorator("hover")], Css(State { depth: 1, comment: false, value: false })),
            "  &.active {" => (
                [Keyword("&"), Defined("active")],
                Css(State { depth: 2, comment: false, value: false }),
            ),
            "  }" => ([], Css(State { depth: 1, comment: false, value: false })),
            "  transition: opacity 1s," => (
                [Key("transition"), Number("1"), Type("s")],
                Css(State { depth: 1, comment: false, value: true }),
            ),
        }

        #[lang(Scss)]
        fn an_unquoted_url_is_a_string_that_hides_its_slashes_and_semicolons() {
            "a { background: url(//x.com/a;b.png) no-repeat; }" => [
                Keyword("a"), Key("background"), Function("url"), String("//x.com/a;b.png"),
            ],
            #[lang(Css)] r#"a { background: url( "a.png" ) }"# => [
                Keyword("a"), Key("background"), Function("url"), String(r#""a.png""#),
            ],
        }

        #[lang(Scss)]
        fn scss_variables_flags_and_line_comments_are_colored() {
            "$gap: 0.5rem !default; // the gap" => [
                Builtin("$gap"), Number("0.5"), Type("rem"), Keyword("!default"), Comment("// the gap"),
            ],
            "a { $local: 1px; margin: $local }" => [
                Keyword("a"), Builtin("$local"), Number("1"), Type("px"), Key("margin"), Builtin("$local"),
            ],
        }

        #[lang(Scss)]
        fn an_open_quote_after_an_open_interpolation_leaves_the_kind_of_its_statement() {
            "a {" => ([Keyword("a")], Css(State { depth: 1, comment: false, value: false })),
            "b #{'," => (
                [Key("b"), Operator("#{"), String("',")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
            "b, #{c, \"d" => (
                [Keyword("b"), Operator("#{"), String("\"d")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
        }

        #[lang(Scss)]
        fn an_scss_interpolation_colors_its_variable_and_leaves_its_declaration_whole() {
            "a { margin-#{$side}: 0 }" => [
                Keyword("a"), Key("margin-"), Operator("#{"), Builtin("$side"), Operator("}"), Number("0"),
            ],
        }

        #[lang(Scss)]
        fn scss_control_rules_color_their_keywords_and_comparisons() {
            "@each $side in $sides {" => (
                [Keyword("@each"), Builtin("$side"), Keyword("in"), Builtin("$sides")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
            (Code, "} @else if $a != 1px {") => (
                [Keyword("@else"), Keyword("if"), Builtin("$a"), Operator("!="), Number("1"), Type("px")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
        }

        #[lang(Scss)]
        fn a_placeholder_and_a_suffix_joined_to_the_parent_name_classes() {
            "a { @extend %plain; &__title { top: 0 } }" => [
                Keyword("a"), Keyword("@extend"), Defined("plain"), Keyword("&"), Defined("__title"), Key("top"),
                Number("0"),
            ],
        }

        #[lang(Scss)]
        fn an_scss_module_member_names_its_module() {
            "a { width: math.div($w, 2); color: t.$accent }" => [
                Keyword("a"), Key("width"), Module("math"), Function("div"), Builtin("$w"), Number("2"), Key("color"),
                Module("t"), Builtin("$accent"),
            ],
        }

        #[lang(Less)]
        fn a_less_variable_is_a_builtin_and_its_at_rule_a_keyword() {
            "@gap: 4px;" => [Builtin("@gap"), Number("4"), Type("px")],
            "@media @phone {" => (
                [Keyword("@media"), Builtin("@phone")],
                Css(State { depth: 1, comment: false, value: false }),
            ),
            (Code, "@{name}-x { @{prop}: @@var }") => [
                Builtin("@{name}"), Keyword("-x"), Builtin("@{prop}"), Builtin("@@var"),
            ],
            #[lang(Css)] "@gap: 4px;" => [Keyword("@gap"), Number("4"), Type("px")],
        }

        #[lang(Less)]
        fn a_less_mixin_call_is_a_function_and_its_guard_a_keyword() {
            ".a { .rounded(@r); #ns.m(); }" => [
                Defined("a"), Function("rounded"), Builtin("@r"), Function("ns"), Function("m"),
            ],
            ".m(@c) when (lightness(@c) >= 50%) {" => (
                [
                    Defined("m"), Builtin("@c"), Keyword("when"), Function("lightness"), Builtin("@c"), Operator(">"),
                    Number("50"), Type("%"),
                ],
                Css(State { depth: 1, comment: false, value: false }),
            ),
        }

        fn a_line_comment_is_not_one_in_plain_css() {
            "a { b: c } // d" => [Keyword("a"), Key("b"), Keyword("d")],
        }
    }
}
