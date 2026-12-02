//! Template languages.

use std::ops::Range;

use crate::{Carried, Embedded, Fences, Lang, Lexer, Token, line_into, name_byte};

/// A template language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Template {
    /// Handlebars and Mustache, whose tags are in `{{ }}`.
    Handlebars,
    Jinja,
    Twig,
    Nunjucks,
    /// Liquid, which Jekyll and Shopify write.
    Liquid,
    /// The templates of Go's `text/template` and `html/template`.
    Go,
    /// Embedded Ruby.
    Erb,
    /// Embedded JavaScript.
    Ejs,
}

/// The language of a template's text outside its tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Host {
    /// Text that no language colors, such as a config file of its own form.
    Text,
    Html,
    Yaml,
    Json,
    Toml,
    Ini,
    Shell,
    Css,
    JavaScript,
    Python,
    Ruby,
    Sql,
    Nginx,
    Hcl,
}

impl Host {
    /// The language that colors the text.
    pub fn lang(self) -> Option<Lang> {
        let lang = match self {
            Host::Text => return None,
            Host::Html => Lang::Html,
            Host::Yaml => Lang::Yaml,
            Host::Json => Lang::Json,
            Host::Toml => Lang::Toml,
            Host::Ini => Lang::Ini,
            Host::Shell => Lang::Shell,
            Host::Css => Lang::Css,
            Host::JavaScript => Lang::JavaScript,
            Host::Python => Lang::Python,
            Host::Ruby => Lang::Ruby,
            Host::Sql => Lang::Sql,
            Host::Nginx => Lang::Nginx,
            Host::Hcl => Lang::Hcl,
        };
        Some(lang)
    }
}

impl From<Lang> for Host {
    /// Picks the host whose text `lang` colors, such as HTML for Vue or a template's own host, or else plain text.
    fn from(lang: Lang) -> Host {
        match lang {
            Lang::Html | Lang::Vue | Lang::Svelte => Host::Html,
            Lang::Css | Lang::Scss | Lang::Less => Host::Css,
            Lang::Yaml => Host::Yaml,
            Lang::Json => Host::Json,
            Lang::Toml => Host::Toml,
            Lang::Ini => Host::Ini,
            Lang::Shell => Host::Shell,
            Lang::JavaScript => Host::JavaScript,
            Lang::Python => Host::Python,
            Lang::Ruby => Host::Ruby,
            Lang::Sql => Host::Sql,
            Lang::Nginx => Host::Nginx,
            Lang::Hcl => Host::Hcl,
            Lang::Template(_, host) => host,
            _ => Host::Text,
        }
    }
}

/// The syntax of a template's tags, which Jinja, Twig, Nunjucks and Liquid share.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Syntax {
    Handlebars,
    Jinja,
    Go,
    /// ERB or EJS.
    Embedded(Lang),
}

impl Template {
    fn syntax(self) -> Syntax {
        match self {
            Template::Handlebars => Syntax::Handlebars,
            Template::Jinja | Template::Twig | Template::Nunjucks | Template::Liquid => {
                Syntax::Jinja
            }
            Template::Go => Syntax::Go,
            Template::Erb => Syntax::Embedded(Lang::Ruby),
            Template::Ejs => Syntax::Embedded(Lang::JavaScript),
        }
    }
}

/// The tag or block that a line of a template leaves open for the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside a tag of code that `close` ends.
    Tag(Close),
    /// Inside a comment that `close` ends.
    Comment(Close),
    /// Inside a block whose text is only the host's, up to the tag that `close` names.
    Raw(Close),
}

/// The delimiter that ends an open tag, comment or block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Close {
    /// The `}}` that ends a tag.
    Braces,
    /// The `}}}` that ends a Handlebars tag whose value is not escaped.
    Triple,
    /// The `--}}` that ends a Handlebars comment.
    Dashes,
    /// The `%}` that ends a Jinja statement.
    Percent,
    /// `#}`, which ends a Jinja comment.
    Hash,
    /// The `*/` that ends a Go comment.
    Star,
    /// `%>`, which ends an ERB or EJS tag.
    Angle,
    /// The statement `{% endcomment %}`.
    EndComment,
    /// The statement `{% endraw %}`.
    EndRaw,
    /// The statement `{% endverbatim %}`.
    EndVerbatim,
    /// `{{{{/raw}}}}`, which ends a raw block of Handlebars.
    RawBlock,
}

/// The kind of word that a tag's code reads next.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Next {
    /// Any word.
    Any,
    /// A name that a helper, a filter or a test is called by.
    Call,
    /// The keyword that starts a Jinja statement.
    Statement,
    /// The name of a Jinja block or macro.
    Defined,
}

impl<'t> Lexer<'t> {
    /// Lexes a line of `template` over the text of `host`, given the state `carried`.
    pub(crate) fn template(&mut self, template: Template, host: Host, carried: Carried) -> Carried {
        let (mut state, inner) = match carried {
            Carried::Template { tag, host } => (tag, host),
            _ => (None, None),
        };
        let syntax = template.syntax();
        // The tags and comments of the line, which the host does not read.
        let mut regions: Vec<Range<usize>> = Vec::new();
        // Where the tag or comment that the cursor is in started.
        let mut open = matches!(state, Some(State::Tag(_) | State::Comment(_))).then_some(0);
        while self.at < self.text.len() {
            let from = self.at;
            state = match state {
                None => {
                    let next = self.template_opener(syntax);
                    if let Some(start) = next.1 {
                        open = Some(start);
                    }
                    next.0
                }
                Some(State::Tag(close)) => self.template_tag(syntax, close, Next::Any),
                Some(State::Comment(close)) => self.template_comment(from, close),
                Some(State::Raw(close)) => self.template_raw(close),
            };
            if !matches!(state, Some(State::Tag(_) | State::Comment(_)))
                && let Some(start) = open.take()
            {
                regions.push(start..self.at);
            }
        }
        if let Some(start) = open {
            regions.push(start..self.text.len());
        }
        let inner = match host.lang() {
            Some(lang) => self.template_host(lang, inner, &regions),
            None => None,
        };
        if state.is_none() && inner.is_none() {
            return Carried::Code;
        }
        Carried::Template { tag: state, host: inner }
    }

    /// Lexes the text outside `regions` in `lang` after the state `inner`.
    ///
    /// The host's runs are cut where a tag's lie, and the runs are sorted by where they start.
    fn template_host(
        &mut self,
        lang: Lang,
        inner: Option<Embedded>,
        regions: &[Range<usize>],
    ) -> Option<Embedded> {
        let carried = inner.map_or(Carried::Code, Carried::from);
        let mut runs = Vec::new();
        let next = if regions.is_empty() {
            let text = std::str::from_utf8(self.text).unwrap_or_default();
            line_into(lang, Fences::default(), carried, text, &mut runs)
        } else {
            // Each tag starts and ends at an ASCII delimiter, so the blanked text is still UTF-8.
            let mut blanked = self.text.to_vec();
            for region in regions {
                blanked[region.clone()].fill(b' ');
            }
            let blanked = String::from_utf8(blanked).unwrap_or_default();
            line_into(lang, Fences::default(), carried, &blanked, &mut runs)
        };
        if regions.is_empty() {
            self.tokens.extend(runs);
        } else {
            for (range, token) in runs {
                let mut start = range.start;
                for region in regions.iter().filter(|r| r.start < range.end && range.start < r.end)
                {
                    if start < region.start {
                        self.tokens.push((start..region.start, token));
                    }
                    start = start.max(region.end);
                }
                if start < range.end {
                    self.tokens.push((start..range.end, token));
                }
            }
            self.tokens.sort_by_key(|(range, _)| range.start);
        }
        match next.embedded() {
            Carried::Code => None,
            embedded => Some(embedded),
        }
    }

    /// Reads the host's text up to the next tag and enters the tag.
    ///
    /// The state is none where the line has no tag left, or where the tag closed on its own line. The start is none
    /// where the line has no tag left.
    fn template_opener(&mut self, syntax: Syntax) -> (Option<State>, Option<usize>) {
        let first = match syntax {
            Syntax::Embedded(_) => b'<',
            _ => b'{',
        };
        loop {
            let Some(next) = self.text[self.at..].iter().position(|&b| b == first) else {
                self.at = self.text.len();
                return (None, None);
            };
            self.at += next;
            let from = self.at;
            let escaped = from > 0 && self.text[from - 1] == b'\\';
            match syntax {
                Syntax::Handlebars if self.at(b"{{") && !escaped => {
                    return (self.handlebars_opener(from), Some(from));
                }
                Syntax::Jinja if self.at(b"{#") => {
                    self.at += 2;
                    return (self.template_comment(from, Close::Hash), Some(from));
                }
                Syntax::Jinja if self.at(b"{{") || self.at(b"{%") => {
                    let statement = self.at(b"{%");
                    self.at += 2;
                    if matches!(self.peek(0), Some(b'-' | b'+' | b'~')) {
                        self.at += 1;
                    }
                    self.push(from, Token::Operator);
                    if statement {
                        self.skip_blanks();
                    }
                    let state = if !statement {
                        self.template_tag(syntax, Close::Braces, Next::Any)
                    } else if self.peek(0) == Some(b'#') {
                        self.template_comment(self.at, Close::Percent)
                    } else {
                        self.template_tag(syntax, Close::Percent, Next::Statement)
                    };
                    return (state, Some(from));
                }
                Syntax::Go if self.at(b"{{") => {
                    self.at += 2 + usize::from(self.text[from + 2..].starts_with(b"- "));
                    let code = self.text[self.at..].trim_ascii_start();
                    let state = if code.starts_with(b"/*") {
                        self.at = self.text.len() - code.len() + 2;
                        self.template_comment(from, Close::Star)
                    } else {
                        self.push(from, Token::Operator);
                        self.template_tag(syntax, Close::Braces, Next::Call)
                    };
                    return (state, Some(from));
                }
                Syntax::Embedded(_) if self.at(b"<%%") => self.at += 3,
                Syntax::Embedded(_) if self.at(b"<%#") => {
                    self.at += 3;
                    return (self.template_comment(from, Close::Angle), Some(from));
                }
                Syntax::Embedded(_) if self.at(b"<%") => {
                    self.at += 2;
                    if self.at(b"==") {
                        self.at += 2;
                    } else if matches!(self.peek(0), Some(b'=' | b'-' | b'_')) {
                        self.at += 1;
                    }
                    self.push(from, Token::Operator);
                    return (self.template_tag(syntax, Close::Angle, Next::Any), Some(from));
                }
                _ => self.at += 1,
            }
        }
    }

    /// Enters the Handlebars tag whose `{{` is at `from`.
    fn handlebars_opener(&mut self, from: usize) -> Option<State> {
        if self.at(b"{{{{") {
            // A raw block's opener, such as `{{{{raw}}}}`, or its end, such as `{{{{/raw}}}}`.
            let closing = self.text.get(from + 4) == Some(&b'/');
            self.at += 4;
            self.push(from, Token::Operator);
            let name = self.at;
            let end = self.text[name..].windows(4).position(|w| w == b"}}}}");
            self.at = end.map_or(self.text.len(), |end| name + end);
            self.push(name, Token::Keyword);
            let close = self.at;
            self.at = (close + 4).min(self.text.len());
            self.push(close, Token::Operator);
            return (!closing).then_some(State::Raw(Close::RawBlock));
        }
        if self.at(b"{{!--") {
            self.at += 5;
            return self.template_comment(from, Close::Dashes);
        }
        if self.at(b"{{!") || self.at(b"{{~!") {
            self.at += if self.at(b"{{!") { 3 } else { 4 };
            return self.template_comment(from, Close::Braces);
        }
        let triple = self.at(b"{{{");
        self.at += if triple { 3 } else { 2 };
        if matches!(self.peek(0), Some(b'~' | b'&')) {
            self.at += 1;
        }
        self.push(from, Token::Operator);
        let close = if triple { Close::Triple } else { Close::Braces };
        self.template_tag(Syntax::Handlebars, close, Next::Call)
    }

    /// Reads a comment that starts at `from` up to and past `close`.
    fn template_comment(&mut self, from: usize, close: Close) -> Option<State> {
        let closed = match close {
            Close::Braces => self.closes(from, b"}}", Token::Comment),
            Close::Dashes => self.closes(from, b"--}}", Token::Comment),
            Close::Percent => self.closes(from, b"%}", Token::Comment),
            Close::Hash => self.closes(from, b"#}", Token::Comment),
            Close::Angle => self.closes(from, b"%>", Token::Comment),
            Close::Star => {
                let closed = self.closes(from, b"*/", Token::Comment);
                if closed {
                    // The comment runs on to the `}}` of its tag where only blanks and a trim mark come between.
                    let rest = &self.text[self.at..];
                    let gap = rest.iter().take_while(|b| matches!(b, b' ' | b'\t' | b'-')).count();
                    if rest[gap..].starts_with(b"}}") {
                        self.tokens.pop();
                        self.at += gap + 2;
                        self.push(from, Token::Comment);
                    } else {
                        return self.template_tag(Syntax::Go, Close::Braces, Next::Call);
                    }
                }
                closed
            }
            Close::EndComment => {
                let end = self.jinja_end(b"endcomment");
                self.run_to(end.unwrap_or(self.text.len()), Token::Comment);
                end.is_some()
            }
            // Only the closers above end a comment.
            Close::Triple | Close::EndRaw | Close::EndVerbatim | Close::RawBlock => {
                self.closes(from, b"}}", Token::Comment)
            }
        };
        (!closed).then_some(State::Comment(close))
    }

    /// Reads the host's text of a raw block up to the tag that ends it.
    fn template_raw(&mut self, close: Close) -> Option<State> {
        let end = match close {
            Close::EndVerbatim => self.jinja_end(b"endverbatim"),
            Close::RawBlock => {
                self.text[self.at..].windows(5).position(|w| w == b"{{{{/").map(|at| self.at + at)
            }
            _ => self.jinja_end(b"endraw"),
        };
        self.at = end.unwrap_or(self.text.len());
        end.is_none().then_some(State::Raw(close))
    }

    /// Returns the position where the next Jinja statement whose keyword is `keyword` starts, as in `{%- endraw %}`.
    fn jinja_end(&self, keyword: &[u8]) -> Option<usize> {
        let mut at = self.at;
        while let Some(next) = self.text[at..].windows(2).position(|w| w == b"{%") {
            at += next;
            let rest = &self.text[at + 2..];
            let rest = rest.strip_prefix(b"-").unwrap_or(rest).trim_ascii_start();
            if rest.starts_with(keyword) && !rest.get(keyword.len()).is_some_and(|&b| name_byte(b))
            {
                return Some(at);
            }
            at += 2;
        }
        None
    }

    /// Lexes a tag's code from the cursor up to and past `close`.
    ///
    /// It returns the tag's state where the tag runs on, and else the state that the tag leaves, such as a raw
    /// block after `{% raw %}`.
    fn template_tag(&mut self, syntax: Syntax, close: Close, mut next: Next) -> Option<State> {
        let closer: &[u8] = match close {
            Close::Triple => b"}}}",
            Close::Percent => b"%}",
            Close::Angle => b"%>",
            _ => b"}}",
        };
        if let Syntax::Embedded(lang) = syntax {
            return self.embedded_code(lang, closer);
        }
        // The keyword of a Jinja statement, which may open a raw block or a comment block once the tag closes.
        let mut statement: &'t [u8] = b"";
        // Whether the word before was `is` or `not` after `is`, so that the next word is a test.
        let mut test = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let trim = matches!(b, b'-' | b'+' | b'~') && self.text[from + 1..].starts_with(closer);
            if trim || self.at(closer) {
                self.at += closer.len() + usize::from(trim);
                self.push(from, Token::Operator);
                return match statement {
                    b"comment" => Some(State::Comment(Close::EndComment)),
                    b"raw" => Some(State::Raw(Close::EndRaw)),
                    b"verbatim" => Some(State::Raw(Close::EndVerbatim)),
                    _ => None,
                };
            }
            match b {
                b' ' | b'\t' => self.at += 1,
                b'"' | b'\'' => {
                    self.at += 1;
                    self.string(&[b], true);
                    self.push(from, Token::String);
                }
                b'`' if syntax == Syntax::Go => {
                    self.at += 1;
                    self.string(b"`", false);
                    self.push(from, Token::String);
                }
                b'0'..=b'9' => {
                    self.number(b"");
                    self.push(from, Token::Number);
                }
                b'(' => {
                    self.at += 1;
                    if syntax != Syntax::Jinja {
                        next = Next::Call;
                    }
                }
                b'|' => {
                    self.at += 1;
                    // A `|` before a name pipes into a function in Go and filters in Jinja, and lists the block
                    // parameters of Handlebars, as in `as |item|`.
                    if syntax != Syntax::Handlebars {
                        next = Next::Call;
                    }
                }
                b'#' | b'^' | b'/' if syntax == Syntax::Handlebars && self.opens_tag(from) => {
                    self.at += 1;
                    if self.peek(0) == Some(b'>') {
                        // A partial block, such as `{{#> layout}}`, is drawn as a partial.
                        continue;
                    }
                    if self.peek(0) == Some(b'*') {
                        self.at += 1;
                    }
                    self.template_word(syntax);
                    let name = &self.text[from + 1..self.at];
                    let token = if name.is_empty() || handlebars_builtin(name) || name == b"*inline"
                    {
                        Token::Keyword
                    } else {
                        Token::Function
                    };
                    self.push(from, token);
                    next = Next::Any;
                }
                b'>' if syntax == Syntax::Handlebars
                    && self.opens_tag(from - usize::from(self.text[..from].ends_with(b"#"))) =>
                {
                    self.at += 1;
                    self.push(from, Token::Operator);
                    self.skip_blanks();
                    let name = self.at;
                    while self
                        .peek(0)
                        .is_some_and(|b| name_byte(b) || matches!(b, b'-' | b'/' | b'.'))
                    {
                        self.at += 1;
                    }
                    self.push(name, Token::Module);
                    next = Next::Any;
                }
                b'@' if syntax == Syntax::Handlebars => {
                    self.at += 1;
                    self.word_bytes();
                    self.push(from, Token::Builtin);
                    next = Next::Any;
                }
                b if name_byte(b) || (syntax == Syntax::Go && b == b'$') => {
                    if b == b'$' {
                        self.at += 1;
                    }
                    let word = self.template_word(syntax);
                    let token = match syntax {
                        Syntax::Handlebars => self.handlebars_word(word, next, closer),
                        Syntax::Jinja => {
                            let token = jinja_word(word, next, test, self.peek(0) == Some(b'('));
                            test = next == Next::Any && (word == b"is" || (word == b"not" && test));
                            if next == Next::Statement {
                                statement = word;
                            }
                            next = if matches!(word, b"block" | b"macro") && next == Next::Statement
                            {
                                Next::Defined
                            } else {
                                Next::Any
                            };
                            token
                        }
                        Syntax::Go => go_word(word, b == b'$'),
                        Syntax::Embedded(_) => None,
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                    if syntax != Syntax::Jinja {
                        // After Handlebars' `else`, a helper may follow, as in `{{else if done}}`.
                        let helper = syntax == Syntax::Handlebars && word == b"else";
                        next = if helper { Next::Call } else { Next::Any };
                    }
                }
                b'.' if syntax == Syntax::Go => {
                    // A field such as `.Values.image`, which is drawn plain.
                    self.at += 1;
                    self.word_bytes();
                    next = Next::Any;
                }
                _ => self.step(),
            }
        }
        Some(State::Tag(close))
    }

    /// Whether the byte at `at` is the first of a tag's code.
    fn opens_tag(&self, at: usize) -> bool {
        matches!(self.text[..at].trim_ascii_end().last(), Some(b'{' | b'~' | b'&'))
    }

    /// The name at the cursor.
    fn template_word(&mut self, syntax: Syntax) -> &'t [u8] {
        let (text, from): (&'t [u8], usize) = (self.text, self.at);
        while let Some(b) = self.peek(0) {
            let dash = syntax == Syntax::Handlebars
                && b == b'-'
                && self.peek(1).is_some_and(|b| b.is_ascii_alphanumeric());
            if !(name_byte(b) || dash) {
                break;
            }
            self.at += 1;
        }
        &text[from..self.at]
    }

    /// Classifies the Handlebars name `word` ending at the cursor.
    ///
    /// A name called with arguments is a helper, while a bare name is a value, as in `{{title}}`.
    fn handlebars_word(&self, word: &[u8], next: Next, closer: &[u8]) -> Option<Token> {
        let rest = self.text[self.at..].trim_ascii_start();
        if rest.starts_with(b"=") && !rest.starts_with(b"==") {
            return Some(Token::Key);
        }
        match word {
            b"true" | b"false" | b"null" | b"undefined" | b"as" => return Some(Token::Keyword),
            b"this" => return Some(Token::Builtin),
            _ => {}
        }
        if next != Next::Call {
            return None;
        }
        if handlebars_builtin(word) {
            return Some(Token::Keyword);
        }
        let ends = rest.is_empty()
            || rest.starts_with(closer)
            || rest.starts_with(b")")
            || (rest.starts_with(b"~") && rest[1..].starts_with(closer));
        (!ends && !matches!(self.peek(0), Some(b'.' | b'/'))).then_some(Token::Function)
    }

    /// Lexes the code of an ERB or EJS tag up to and past `closer`.
    ///
    /// It returns the tag's state where the tag runs on. Code that spans lines starts each line over.
    fn embedded_code(&mut self, lang: Lang, closer: &[u8]) -> Option<State> {
        let from = self.at;
        let found = self.text[from..].windows(closer.len()).position(|w| w == closer);
        let mut end = found.map_or(self.text.len(), |at| from + at);
        let close = end;
        if found.is_some() && end > from && matches!(self.text[end - 1], b'-' | b'_' | b'=') {
            end -= 1;
        }
        let text = std::str::from_utf8(&self.text[from..end]).unwrap_or_default();
        let mut runs = Vec::new();
        line_into(lang, Fences::default(), Carried::Code, text, &mut runs);
        self.tokens.extend(
            runs.into_iter().map(|(range, token)| (range.start + from..range.end + from, token)),
        );
        self.at = end;
        if found.is_none() {
            return Some(State::Tag(Close::Angle));
        }
        self.at = close + closer.len();
        self.push(end, Token::Operator);
        None
    }
}

/// Whether `word` is a helper that Handlebars or Ember's Glimmer builds in.
fn handlebars_builtin(word: &[u8]) -> bool {
    words! {word;
        b"if" b"unless" b"each" b"with" b"else" b"lookup" b"log" b"let" b"each-in" b"yield" b"outlet" b"component"
        b"in-element"
    }
}

/// Classifies the Jinja name `word`.
fn jinja_word(word: &[u8], next: Next, test: bool, called: bool) -> Option<Token> {
    match next {
        Next::Statement => Some(Token::Keyword),
        Next::Defined => Some(Token::Defined),
        Next::Call => Some(Token::Function),
        Next::Any => words! {word;
            Keyword: b"and" b"or" b"not" b"in" b"is" b"if" b"else" b"as" b"import" b"from" b"with" b"without" b"context"
                b"recursive" b"ignore" b"missing" b"only" b"contains" b"true" b"false" b"none" b"True" b"False" b"None"
                b"nil" b"null" b"empty" b"blank";
            Builtin: b"loop" b"self" b"super" b"caller" b"varargs" b"kwargs" b"forloop" b"_self" b"_context";
        }
        .or((test || called).then_some(Token::Function)),
    }
}

/// Classifies the Go template name `word`.
fn go_word(word: &[u8], variable: bool) -> Option<Token> {
    if variable {
        return None;
    }
    let token = match word {
        b"if" | b"else" | b"end" | b"range" | b"with" | b"define" | b"template" | b"block"
        | b"break" | b"continue" | b"nil" | b"true" | b"false" => Token::Keyword,
        _ => Token::Function,
    };
    Some(token)
}

#[cfg(test)]
mod tests;
