//! HTML and HTML-like lexers.
//!
//! A `<script>` is JavaScript, and a `<style>` is CSS, or SCSS or Less by its `lang`.
//! Vue and Svelte also embed JavaScript in their interpolations and in the values of their directives.

use crate::{Carried, Fences, Lang, Lexer, Token, css, javascript, line_into};

/// The language of a file of HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Html,
    /// A Vue single-file component.
    Vue,
    /// A Svelte component.
    Svelte,
}

/// The state that a line of HTML carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside `<!-- -->`.
    Block,
    /// Inside a tag's attributes.
    Tag { raw: Option<Raw>, quote: Option<u8> },
    /// Inside a `<script>`.
    Script(Option<javascript::State>),
    /// Inside a `<style>` of `dialect`.
    Style(css::Dialect, Option<css::State>),
    /// Inside an expression in the text.
    Braces { depth: u16 },
    /// Inside a Svelte expression among a tag's attributes.
    Attribute { raw: Option<Raw>, depth: u16 },
}

/// An element whose text is another language, up to its end tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Raw {
    Script,
    Style(css::Dialect),
}

impl Lexer<'_> {
    pub(crate) fn html(&mut self, dialect: Dialect, carried: Carried) -> Carried {
        let mut state = match carried {
            Carried::Html(state) => Some(state),
            _ => None,
        };
        loop {
            state = match state {
                Some(State::Block) => {
                    (!self.closes(0, b"-->", Token::Comment)).then_some(State::Block)
                }
                Some(State::Tag { raw, quote }) => self.html_attributes(dialect, raw, quote),
                Some(State::Script(inner)) => {
                    self.html_raw(Raw::Script, inner.map(Carried::JavaScript))
                }
                Some(State::Style(sheet, inner)) => {
                    self.html_raw(Raw::Style(sheet), inner.map(Carried::Css))
                }
                Some(State::Braces { depth }) => match self.html_expression(dialect, depth) {
                    0 => self.html_text(dialect),
                    depth => Some(State::Braces { depth }),
                },
                Some(State::Attribute { raw, depth }) => {
                    match self.html_expression(dialect, depth) {
                        0 => self.html_attributes(dialect, raw, None),
                        depth => Some(State::Attribute { raw, depth }),
                    }
                }
                None => self.html_text(dialect),
            };
            if self.at >= self.text.len() {
                return state.map_or(Carried::Code, Carried::Html);
            }
        }
    }

    /// Reads text to the line's end or until a tag, a comment or an expression leaves a state.
    fn html_text(&mut self, dialect: Dialect) -> Option<State> {
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let opens = match dialect {
                Dialect::Html => false,
                Dialect::Vue => self.at(b"{{"),
                Dialect::Svelte => b == b'{',
            };
            if opens {
                let depth = self.html_opener(dialect);
                if depth > 0 {
                    return Some(State::Braces { depth });
                }
                continue;
            }
            if b != b'<' {
                self.step();
                continue;
            }
            if self.at(b"<!--") {
                self.at += 4;
                if !self.closes(from, b"-->", Token::Comment) {
                    return Some(State::Block);
                }
            } else if self.at(b"<![CDATA[") {
                // The text of an XML CDATA section is plain, as any other text is.
                self.at += 9;
            } else if self.peek(1) == Some(b'!') {
                self.at = self.text[from..]
                    .iter()
                    .position(|b| *b == b'>')
                    .map_or(self.text.len(), |at| from + at + 1);
                self.push(from, Token::Number);
            } else if self.peek(1).is_some_and(|b| b.is_ascii_alphabetic())
                || (matches!(self.peek(1), Some(b'/' | b'?'))
                    && self.peek(2).is_some_and(|b| b.is_ascii_alphabetic()))
            {
                // An XML declaration, such as `<?xml version="1.0"?>`, is colored as a tag.
                let closing = matches!(self.peek(1), Some(b'/' | b'?'));
                self.at += 1 + usize::from(closing);
                let name = self.at;
                while self
                    .peek(0)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b':')
                {
                    self.at += 1;
                }
                self.push(name, Token::Keyword);
                let raw = match &self.text[name..self.at] {
                    _ if closing => None,
                    tag if tag.eq_ignore_ascii_case(b"script") => Some(Raw::Script),
                    tag if tag.eq_ignore_ascii_case(b"style") => {
                        Some(Raw::Style(css::Dialect::Css))
                    }
                    _ => None,
                };
                if let Some(state) = self.html_attributes(dialect, raw, None) {
                    return Some(state);
                }
            } else {
                self.at += 1;
            }
        }
        None
    }

    /// Reads a tag's attributes up to its `>` and returns the state that follows.
    ///
    /// The state is none after an ordinary tag, a `<script>` or `<style>` after one of those, and the tag's own where
    /// the line ends inside it. `quote` is the quote of a value carried open from the line before.
    fn html_attributes(
        &mut self,
        dialect: Dialect,
        mut raw: Option<Raw>,
        quote: Option<u8>,
    ) -> Option<State> {
        if let Some(quote) = quote {
            let from = self.at;
            if !self.closes(from, &[quote], Token::String) {
                return Some(State::Tag { raw, quote: Some(quote) });
            }
        }
        let text = self.text;
        // Whether a `=` was just read, so that the next word is a value.
        let mut value = false;
        // The name of the attribute last read, whose value comes next.
        let mut name: &[u8] = b"";
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'>' => {
                    self.at += 1;
                    let empty = self.text[..from].ends_with(b"/");
                    return match raw.filter(|_| !empty) {
                        Some(Raw::Script) => Some(State::Script(None)),
                        Some(Raw::Style(sheet)) => Some(State::Style(sheet, None)),
                        None => None,
                    };
                }
                b'{' if dialect == Dialect::Svelte => {
                    value = false;
                    let depth = self.html_opener(dialect);
                    if depth > 0 {
                        return Some(State::Attribute { raw, depth });
                    }
                }
                b if b.is_ascii_whitespace() || b == b'/' || b == b'?' => self.at += 1,
                b'=' => {
                    self.at += 1;
                    value = true;
                }
                b'"' | b'\'' if value => {
                    self.at += 1;
                    value = false;
                    let close = text[self.at..].iter().position(|&c| c == b);
                    if let (Some(close), true) = (close, vue_directive(dialect, name)) {
                        // A directive's value is code between quotes.
                        let end = self.at + close;
                        self.tokens.push((from..from + 1, Token::String));
                        self.html_code(self.at, end);
                        self.at = end + 1;
                        self.push(end, Token::String);
                        continue;
                    }
                    if !self.closes(from, &[b], Token::String) {
                        return Some(State::Tag { raw, quote: Some(b) });
                    }
                    raw = styled(raw, name, &text[from + 1..self.at - 1]);
                }
                _ => {
                    let stops = |b: u8| {
                        b.is_ascii_whitespace() || b == b'>' || (!value && matches!(b, b'=' | b'/'))
                    };
                    while self.peek(0).is_some_and(|b| !stops(b)) {
                        self.step();
                    }
                    if std::mem::take(&mut value) {
                        self.push(from, Token::String);
                        raw = styled(raw, name, &text[from..self.at]);
                    } else {
                        self.push(from, Token::Decorator);
                        name = &text[from..self.at];
                    }
                }
            }
        }
        Some(State::Tag { raw, quote: None })
    }

    /// Reads the opener of an expression at the cursor and lexes the expression.
    ///
    /// It returns the depth of braces still open at the end of the line, which is 0 where the expression closed.
    fn html_opener(&mut self, dialect: Dialect) -> u16 {
        let from = self.at;
        let depth = if dialect == Dialect::Vue { 2 } else { 1 };
        self.at += usize::from(depth);
        self.push(from, Token::Operator);
        // A Svelte block's tag, such as `#if`, `:else`, `/each` or `@html`, is a keyword.
        if dialect == Dialect::Svelte && matches!(self.peek(0), Some(b'#' | b':' | b'/' | b'@')) {
            let sigil = self.at;
            self.at += 1;
            self.word_bytes();
            self.push(sigil, Token::Keyword);
        }
        self.html_expression(dialect, depth)
    }

    /// Lexes an expression from the cursor as JavaScript through its closing brace.
    ///
    /// It returns the depth still open at the end of the line, which is 0 where the expression closed. Vue ends its
    /// expression at the first `}}`, while Svelte's counts its braces and skips those in strings.
    fn html_expression(&mut self, dialect: Dialect, mut depth: u16) -> u16 {
        let from = self.at;
        let text = self.text;
        let mut at = from;
        let mut close = None;
        while at < text.len() {
            match text[at] {
                b'}' if dialect == Dialect::Vue && text[at..].starts_with(b"}}") => {
                    close = Some((at, 2));
                    break;
                }
                b'"' | b'\'' | b'`' if dialect == Dialect::Svelte => {
                    let quote = text[at];
                    at += 1;
                    while at < text.len() && text[at] != quote {
                        at += if text[at] == b'\\' { 2 } else { 1 };
                    }
                }
                b'{' if dialect == Dialect::Svelte => depth = depth.saturating_add(1),
                b'}' if dialect == Dialect::Svelte => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some((at, 1));
                        break;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        let end = close.map_or(text.len(), |(at, _)| at);
        self.html_code(from, end);
        self.at = end;
        let Some((at, len)) = close else {
            return depth;
        };
        self.at = at + len;
        self.push(at, Token::Operator);
        0
    }

    /// Colors the text from `from` to `end` as JavaScript.
    fn html_code(&mut self, from: usize, end: usize) {
        let text =
            std::str::from_utf8(&self.text[from..end.min(self.text.len())]).unwrap_or_default();
        let mut runs = Vec::new();
        line_into(Lang::JavaScript, Fences::default(), Carried::Code, text, &mut runs);
        self.tokens.extend(
            runs.into_iter().map(|(range, token)| (range.start + from..range.end + from, token)),
        );
    }

    /// Lexes the text of a `<script>` or `<style>` in its own language.
    ///
    /// It returns the state where the line ends before the end tag, leaving the cursor at the end tag otherwise.
    fn html_raw(&mut self, raw: Raw, inner: Option<Carried>) -> Option<State> {
        let (lang, end): (Lang, &[u8]) = match raw {
            Raw::Script => (Lang::JavaScript, b"</script"),
            Raw::Style(css::Dialect::Css) => (Lang::Css, b"</style"),
            Raw::Style(css::Dialect::Scss) => (Lang::Scss, b"</style"),
            Raw::Style(css::Dialect::Less) => (Lang::Less, b"</style"),
        };
        let from = self.at;
        let rest = &self.text[from..];
        let close = rest.windows(end.len()).position(|w| w.eq_ignore_ascii_case(end));
        let until = close.map_or(self.text.len(), |at| from + at);
        let text = std::str::from_utf8(&self.text[from..until]).unwrap_or_default();
        let mut runs = Vec::new();
        let left = line_into(lang, Fences::default(), inner.unwrap_or_default(), text, &mut runs);
        self.tokens.extend(
            runs.into_iter().map(|(range, token)| (range.start + from..range.end + from, token)),
        );
        self.at = until;
        if close.is_some() {
            return None;
        }
        Some(match (raw, left) {
            (Raw::Script, Carried::JavaScript(inner)) => State::Script(Some(inner)),
            (Raw::Script, _) => State::Script(None),
            (Raw::Style(sheet), Carried::Css(inner)) => State::Style(sheet, Some(inner)),
            (Raw::Style(sheet), _) => State::Style(sheet, None),
        })
    }
}

/// Whether the attribute `name` of `dialect` is a Vue directive.
fn vue_directive(dialect: Dialect, name: &[u8]) -> bool {
    dialect == Dialect::Vue
        && (name.starts_with(b"v-") || matches!(name.first(), Some(b':' | b'@' | b'#')))
}

/// Picks the dialect of a `<style>`'s raw text from its attribute `name` and `value`.
fn styled(raw: Option<Raw>, name: &[u8], value: &[u8]) -> Option<Raw> {
    match raw {
        Some(Raw::Style(_)) if name.eq_ignore_ascii_case(b"lang") => {
            Some(Raw::Style(match value {
                b"scss" => css::Dialect::Scss,
                b"less" => css::Dialect::Less,
                _ => css::Dialect::Css,
            }))
        }
        raw => raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Html)]

        fn tags_attributes_values_comments_and_the_doctype_are_colored() {
            "<!DOCTYPE html>" => [Number("<!DOCTYPE html>")],
            "<a href='x' data-id=3 disabled>a &amp; b</a><br/><!-- c -->" => [
                Keyword("a"), Decorator("href"), String("'x'"), Decorator("data-id"), String("3"),
                Decorator("disabled"), Keyword("a").at(42), Keyword("br"), Comment("<!-- c -->"),
            ],
            "a < b" => [],
            "<?xml version=\"1.0\"?><a><![CDATA[x < y]]></a>" => [
                Keyword("xml"), Decorator("version"), String("\"1.0\""), Keyword("a"), Keyword("a"),
            ],
        }

        fn a_tag_and_its_quoted_value_span_lines() {
            "<div class=\"a" => (
                [Keyword("div"), Decorator("class"), String("\"a")],
                Html(State::Tag { raw: None, quote: Some(b'"') }),
            ),
            "  b\" id=main" => (
                [String("  b\""), Decorator("id"), String("main")],
                Html(State::Tag { raw: None, quote: None }),
            ),
            "  hidden>text" => [Decorator("hidden")],
        }

        fn a_comment_spans_lines() {
            "<!-- open" => ([Comment("<!-- open")], Html(State::Block)),
            "<p> -->" => [Comment("<p> -->")],
        }

        fn a_script_is_javascript_up_to_its_end_tag() {
            r#"<script type="module">let x = 1; /* a"# => (
                [
                    Keyword("script"), Decorator("type"), String(r#""module""#), Keyword("let"), Operator("="),
                    Number("1"), Comment("/* a"),
                ],
                Html(State::Script(Some(javascript::State::Block))),
            ),
            r#"*/ f("</div>")</SCRIPT><p>"# => [
                Comment("*/"), Function("f"), String(r#""</div>""#), Keyword("SCRIPT"), Keyword("p"),
            ],
        }

        fn a_style_is_css_up_to_its_end_tag() {
            "<style>" => ([Keyword("style")], Html(State::Style(css::Dialect::Css, None))),
            "p { color: red }</style>" => [Keyword("p"), Key("color"), Keyword("style")],
            "<style/>" => [Keyword("style")],
        }

        fn a_style_whose_lang_is_scss_or_less_is_lexed_in_that_dialect() {
            r#"<style scoped lang="scss">"# => (
                [Keyword("style"), Decorator("scoped"), Decorator("lang"), String(r#""scss""#)],
                Html(State::Style(css::Dialect::Scss, None)),
            ),
            #[lang(Vue)] "<style lang=less>" => (
                [Keyword("style"), Decorator("lang"), String("less")],
                Html(State::Style(css::Dialect::Less, None)),
            ),
        }

        #[lang(Vue)]
        fn vue_interpolates_javascript_in_text_and_in_directives() {
            r#"<p :class="{ done: x }" @click="go(1)" title="{{ a }}">{{ n + 1 }}</p>"# => [
                Keyword("p"), Decorator(":class"), String("\""), String("\""), Decorator("@click"), String("\""),
                Function("go"), Number("1"), String("\""), Decorator("title"), String(r#""{{ a }}""#), Operator("{{"),
                Operator("+"), Number("1"), Operator("}}"), Keyword("p"),
            ],
        }

        #[lang(Vue)]
        fn a_vue_interpolation_spans_lines() {
            "<p>{{" => ([Keyword("p"), Operator("{{")], Html(State::Braces { depth: 2 })),
            "  f('}') }}<b>" => [Function("f"), String("'}'"), Operator("}}"), Keyword("b")],
        }

        #[lang(Svelte)]
        fn svelte_colors_blocks_and_expressions_in_text_and_attributes() {
            r#"{#each items as item, i (item.id)}<li class={x ? "a" : "b"} {...rest}>{i}</li>{/each}"# => [
                Operator("{"), Keyword("#each"), Keyword("as"), Operator("}"), Keyword("li"), Decorator("class"),
                Operator("{"), Operator("?"), String(r#""a""#), String(r#""b""#), Operator("}"), Operator("{"),
                Operator("}"), Operator("{"), Operator("}"), Keyword("li"), Operator("{"), Keyword("/each"),
                Operator("}"),
            ],
        }

        #[lang(Svelte)]
        fn a_svelte_expression_among_attributes_spans_lines() {
            "<b onclick={() => {" => (
                [Keyword("b"), Decorator("onclick"), Operator("{"), Operator("=>")],
                Html(State::Attribute { raw: None, depth: 2 }),
            ),
            r#"  go("}");"# => ([Function("go"), String(r#""}""#)], Html(State::Attribute { raw: None, depth: 2 })),
            "}} hidden>{x}" => [Operator("}").at(1), Decorator("hidden"), Operator("{"), Operator("}")],
        }

        #[lang(Svelte)]
        fn a_brace_in_a_svelte_script_is_javascript() {
            r#"<script lang="ts">"# => (
                [Keyword("script"), Decorator("lang"), String(r#""ts""#)],
                Html(State::Script(None)),
            ),
            "let a = { b: 1 };</script>" => [Keyword("let"), Operator("="), Number("1"), Keyword("script")],
        }
    }
}
