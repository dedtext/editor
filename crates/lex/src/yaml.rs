use crate::{Carried, Lexer, Token};

/// The state that a line of YAML carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Flow collections left open, so that a `,` or a bracket on the next line ends a plain value.
    Flow { depth: u32 },
    /// A quoted string left open inside `depth` flow collections.
    Quoted { double: bool, depth: u32 },
    /// A block scalar.
    Block { indent: usize },
}

impl Lexer<'_> {
    pub(crate) fn yaml(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let indent = text.iter().take_while(|&&b| b == b' ').count();
        let mut depth = match carried {
            Carried::Yaml(State::Block { indent: content_indent }) => {
                if text.iter().all(u8::is_ascii_whitespace) {
                    return carried;
                }
                // A document marker ends a block scalar that is not indented, as at the top of a document.
                if indent >= content_indent && !(indent == 0 && document_marker(text)) {
                    self.at = text.len();
                    self.push(indent, Token::String);
                    return carried;
                }
                return self.yaml(Carried::Code);
            }
            Carried::Yaml(State::Quoted { double, depth }) => {
                let closed = self.yaml_quoted(double);
                self.push(0, Token::String);
                if !closed {
                    return carried;
                }
                depth
            }
            Carried::Yaml(State::Flow { depth }) => depth,
            _ => 0,
        };
        if carried == Carried::Code {
            if text.first() == Some(&b'%') {
                self.at = text.len();
                self.push(0, Token::Decorator);
                return Carried::Code;
            }
            if document_marker(text) {
                self.at = 3;
            }
        }
        // The column of the key or sequence entry that owns a block scalar begun on this line.
        let (mut owner, mut block) = (None, false);
        while let Some(&b) = text.get(self.at) {
            let from = self.at;
            let next = text.get(from + 1).copied();
            let spaced = next.is_none_or(|b| b == b' ' || b == b'\t');
            match b {
                b' ' | b'\t' => self.at += 1,
                b'#' if from == 0 || matches!(text[from - 1], b' ' | b'\t') => {
                    self.at = text.len();
                    self.push(from, Token::Comment);
                }
                b'-' | b'?' if spaced => {
                    if b == b'-' {
                        owner = Some(from);
                    }
                    self.at += 1;
                }
                b':' if spaced || (depth > 0 && next.is_some_and(flow_indicator)) => self.at += 1,
                b'[' | b'{' => {
                    depth += 1;
                    self.at += 1;
                }
                b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    self.at += 1;
                }
                b',' if depth > 0 => self.at += 1,
                b'&' | b'*' | b'!' => {
                    self.at += 1;
                    self.yaml_name(depth);
                    self.push(from, if b == b'!' { Token::Type } else { Token::Builtin });
                }
                b'|' | b'>' if depth == 0 => {
                    self.at += 1;
                    while text.get(self.at).is_some_and(|b| b.is_ascii_digit() || b"+-".contains(b))
                    {
                        self.at += 1;
                    }
                    let rest = text[self.at..].trim_ascii_start();
                    block = rest.is_empty() || rest[0] == b'#';
                }
                b'\'' | b'"' => {
                    self.at += 1;
                    let double = b == b'"';
                    if !self.yaml_quoted(double) {
                        self.push(from, Token::String);
                        return Carried::Yaml(State::Quoted { double, depth });
                    }
                    let rest = text[self.at..].trim_ascii_start();
                    let key = rest.first() == Some(&b':')
                        && (depth > 0 || rest.get(1).is_none_or(|b| matches!(b, b' ' | b'\t')));
                    if key {
                        owner = Some(from);
                    }
                    self.push(from, if key { Token::Key } else { Token::String });
                }
                _ => {
                    let key = self.yaml_plain(depth);
                    if self.at == from {
                        self.step();
                        continue;
                    }
                    if key {
                        owner = Some(from);
                    }
                    let token = match &text[from..self.at] {
                        _ if key => Token::Key,
                        word => constant(word).unwrap_or(Token::String),
                    };
                    self.push(from, token);
                }
            }
        }
        match (block, depth) {
            (true, _) => Carried::Yaml(State::Block { indent: owner.map_or(0, |owner| owner + 1) }),
            (false, 0) => Carried::Code,
            (false, depth) => Carried::Yaml(State::Flow { depth }),
        }
    }

    /// Reads a quoted string and returns whether it closed on this line.
    ///
    /// A backslash escapes the byte after it in a double-quoted string, and a doubled quote stands for a quote in a
    /// single-quoted one.
    fn yaml_quoted(&mut self, double: bool) -> bool {
        let text = self.text;
        while let Some(&b) = text.get(self.at) {
            self.at += 1;
            match b {
                // The escaped byte is skipped whole, and a byte of a char that is not ASCII never ends the string.
                b'\\' if double => self.at = (self.at + 1).min(text.len()),
                b'"' if double => return true,
                b'\'' if !double && text.get(self.at) == Some(&b'\'') => self.at += 1,
                b'\'' if !double => return true,
                _ => {}
            }
        }
        false
    }

    /// Reads the name of an anchor, alias or tag.
    fn yaml_name(&mut self, depth: u32) {
        while self
            .text
            .get(self.at)
            .is_some_and(|&b| !matches!(b, b' ' | b'\t') && !(depth > 0 && flow_indicator(b)))
        {
            self.at += 1;
        }
    }

    /// Reads a plain scalar and returns whether a `:` makes it a key.
    ///
    /// It ends at a comment, at a `:` before a space or the line's end, and in a flow collection at a flow indicator.
    fn yaml_plain(&mut self, depth: u32) -> bool {
        let text = self.text;
        let (from, mut at) = (self.at, self.at);
        let mut key = false;
        while let Some(&b) = text.get(at) {
            let next = text.get(at + 1).copied();
            let ends = match b {
                b'#' => at > from && matches!(text[at - 1], b' ' | b'\t'),
                b':' => {
                    key = next.is_none_or(|b| matches!(b, b' ' | b'\t'))
                        || (depth > 0 && next.is_some_and(flow_indicator));
                    key
                }
                b => depth > 0 && flow_indicator(b),
            };
            if ends {
                break;
            }
            at += 1;
        }
        self.at = from + text[from..at].trim_ascii_end().len();
        key
    }
}

/// Whether `b` ends a plain scalar inside a flow collection.
fn flow_indicator(b: u8) -> bool {
    matches!(b, b',' | b'[' | b']' | b'{' | b'}')
}

/// Whether the line `text` starts with `---` or `...` followed by a space or the line's end.
fn document_marker(text: &[u8]) -> bool {
    (text.starts_with(b"---") || text.starts_with(b"..."))
        && text.get(3).is_none_or(|b| matches!(b, b' ' | b'\t'))
}

/// Classifies the plain scalar `word` by YAML's core schema.
fn constant(word: &[u8]) -> Option<Token> {
    let words: &[&[u8]] =
        &[b"~", b"null", b"Null", b"NULL", b"true", b"True", b"TRUE", b"false", b"False", b"FALSE"];
    if words.contains(&word) {
        return Some(Token::Keyword);
    }
    number(word).then_some(Token::Number)
}

/// Whether the plain scalar `word` is a number of YAML's core schema.
fn number(word: &[u8]) -> bool {
    if matches!(word, b".nan" | b".NaN" | b".NAN") {
        return true;
    }
    let digits = |part: &[u8], radix: u32| {
        !part.is_empty() && part.iter().all(|&b| char::from(b).is_digit(radix))
    };
    if let Some(hex) = word.strip_prefix(b"0x") {
        return digits(hex, 16);
    }
    if let Some(octal) = word.strip_prefix(b"0o") {
        return digits(octal, 8);
    }
    let unsigned = word.strip_prefix(b"-").or_else(|| word.strip_prefix(b"+")).unwrap_or(word);
    if matches!(unsigned, b".inf" | b".Inf" | b".INF") {
        return true;
    }
    let (mantissa, exponent) = match unsigned.iter().position(|b| matches!(b, b'e' | b'E')) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let (whole, fraction) = match mantissa.iter().position(|&b| b == b'.') {
        Some(at) => (&mantissa[..at], Some(&mantissa[at + 1..])),
        None => (mantissa, None),
    };
    let decimal = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    let exponent =
        exponent.map(|e| e.strip_prefix(b"-").or_else(|| e.strip_prefix(b"+")).unwrap_or(e));
    (digits(whole, 10) || fraction.is_some_and(|f| digits(f, 10)))
        && decimal(whole)
        && fraction.is_none_or(decimal)
        && exponent.is_none_or(|e| digits(e, 10))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Yaml)]

        fn keys_are_defined_and_plain_values_are_strings() {
            "name: my app  # the name" => [Key("name"), String("my app"), Comment("# the name")],
            "  - item" => [String("item")],
            "- key: value" => [Key("key"), String("value")],
            "url: http://a.b/c#d" => [Key("url"), String("http://a.b/c#d")],
        }

        fn quoted_keys_and_values_keep_their_quotes_and_escapes() {
            r#""a key": 'it''s' "say \"hi\"""# => [Key(r#""a key""#), String("'it''s'"), String(r#""say \"hi\"""#)],
        }

        fn anchors_aliases_tags_and_directives_are_colored() {
            "base: &base !!map" => [Key("base"), Builtin("&base"), Type("!!map")],
            "<<: *base" => [Key("<<"), Builtin("*base")],
            "%YAML 1.2" => [Decorator("%YAML 1.2")],
            "--- !tag" => [Type("!tag")],
        }

        fn a_flow_collection_ends_plain_values_at_its_indicators_across_lines() {
            r#"{a: 1, b: [x, "y"], c:d}"# => [
                Key("a"), Number("1"), Key("b"), String("x"), String(r#""y""#), String("c:d"),
            ],
            "list: [one," => ([Key("list"), String("one")], Yaml(State::Flow { depth: 1 })),
            "  two]" => [String("two")],
        }

        fn a_quoted_string_runs_on_to_its_closing_quote() {
            "k: [\"one" => ([Key("k"), String("\"one")], Yaml(State::Quoted { double: true, depth: 1 })),
            "  # still" => ([String("  # still")], Yaml(State::Quoted { double: true, depth: 1 })),
            "two\", 3]" => [String("two\""), Number("3")],
        }

        fn an_empty_line_has_no_runs_and_carries_nothing() {
            "" => [],
        }

        fn nulls_and_booleans_of_the_core_schema_are_keywords_and_its_numbers_are_numbers() {
            "k: ~" => [Key("k"), Keyword("~")],
            "k: null" => [Key("k"), Keyword("null")],
            "k: True" => [Key("k"), Keyword("True")],
            "k: FALSE" => [Key("k"), Keyword("FALSE")],
            "k: 12" => [Key("k"), Number("12")],
            "k: -3" => [Key("k"), Number("-3")],
            "k: +1.5" => [Key("k"), Number("+1.5")],
            "k: .5" => [Key("k"), Number(".5")],
            "k: 1e9" => [Key("k"), Number("1e9")],
            "k: 6.02E+23" => [Key("k"), Number("6.02E+23")],
            "k: 0x1F" => [Key("k"), Number("0x1F")],
            "k: 0o17" => [Key("k"), Number("0o17")],
            "k: -.inf" => [Key("k"), Number("-.inf")],
            "k: .NaN" => [Key("k"), Number(".NaN")],
            "k: yes" => [Key("k"), String("yes")],
            "k: 1.2.3" => [Key("k"), String("1.2.3")],
            "k: 0x" => [Key("k"), String("0x")],
            "k: 1e" => [Key("k"), String("1e")],
            "k: 12abc" => [Key("k"), String("12abc")],
            "k: ." => [Key("k"), String(".")],
        }

        fn a_block_scalar_runs_over_its_indented_and_blank_lines() {
            "- run: |" => ([Key("run")], Yaml(State::Block { indent: 3 })),
            "    cargo test" => ([String("cargo test")], Yaml(State::Block { indent: 3 })),
            "" => ([], Yaml(State::Block { indent: 3 })),
            "    # not a comment" => ([String("# not a comment")], Yaml(State::Block { indent: 3 })),
            "  name: x" => [Key("name"), String("x")],
            "next: y" => [Key("next"), String("y")],
            "text: >- # folded" => ([Key("text"), Comment("# folded")], Yaml(State::Block { indent: 1 })),
            " body" => ([String("body")], Yaml(State::Block { indent: 1 })),
            "other: 1" => [Key("other"), Number("1")],
        }

        fn a_document_marker_ends_a_block_scalar_at_the_top_of_a_document() {
            "--- |" => ([], Yaml(State::Block { indent: 0 })),
            "text" => ([String("text")], Yaml(State::Block { indent: 0 })),
            "---" => [],
            "%TAG ! tag:a,1:" => [Decorator("%TAG ! tag:a,1:")],
        }
    }
}
