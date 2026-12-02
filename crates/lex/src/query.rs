//! Tree-sitter queries, such as `highlights.scm`.
//!
//! A capture is a type and a predicate a function. A node's name and a field are plain, since nearly every word is one.

use crate::{Carried, Lexer, Token};

/// Whether `b` may be in the name of a node, a field, a capture or a predicate.
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_-.".contains(&b)
}

impl Lexer<'_> {
    pub(crate) fn query(&mut self) -> Carried {
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let text = self.text;
            let name = || text[from + 1..].iter().take_while(|b| name_byte(**b)).count();
            match b {
                b';' => self.color_rest(from, Token::Comment),
                b'"' => {
                    self.at += 1;
                    self.string(b"\"", true);
                    self.push(from, Token::String);
                }
                b'@' => {
                    self.at += 1;
                    self.run_to(self.at + name(), Token::Type);
                }
                b'#' => {
                    self.at += 1;
                    self.run_to(self.at + name(), Token::Function);
                    self.at += usize::from(matches!(self.peek(0), Some(b'?' | b'!')));
                }
                b'!' if self.peek(1).is_some_and(name_byte) => {
                    self.run_to(from + 1, Token::Operator);
                    self.run_to(self.at + name(), Token::Key);
                }
                b'*' | b'+' | b'?' | b'.' => self.run_to(from + 1, Token::Operator),
                _ if name_byte(b) => {
                    self.at += 1 + name();
                    let word = &self.text[from..self.at];
                    if word == b"MISSING" {
                        self.push(from, Token::Keyword);
                    } else if word.iter().all(u8::is_ascii_digit) {
                        self.push(from, Token::Number);
                    }
                }
                _ => self.step(),
            }
        }
        Carried::Code
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Query)]

        fn a_query_colors_its_captures_predicates_strings_and_quantifiers() {
            "; Function calls" => [Comment("; Function calls")],
            "(call_expression function: (identifier) @function.call)" => [Type("function.call")],
            "((identifier) @constant (#match? @constant \"^[A-Z]\"))" => [
                Type("constant"), Function("match"), Type("constant"), String("\"^[A-Z]\""),
            ],
            "(argument)* @param" => [Operator("*"), Type("param")],
            "(block . (stmt) !body)" => [Operator("."), Operator("!"), Key("body")],
            "(MISSING identifier) (#set! priority 105)" => [Keyword("MISSING"), Function("set"), Number("105")],
        }
    }
}
