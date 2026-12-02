use crate::{Carried, Lexer, Token};

/// The state that a line inside a block carries into the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State;

/// The dashes on each side of a boundary's label.
const DASHES: &[u8] = b"-----";

impl Lexer<'_> {
    pub(crate) fn pem(&mut self, carried: Carried) -> Carried {
        let text = self.text;
        let end = self.trim();
        let inside = carried == Carried::Pem(State);
        if self.at >= end {
            return carried;
        }
        if let Some(begins) = self.pem_boundary(end) {
            return if begins { Carried::Pem(State) } else { Carried::Code };
        }
        match text[self.at] {
            b'#' if !inside => self.run_to(end, Token::Comment),
            b'a'..=b'z' | b'A'..=b'Z' => {
                let separators: &[u8] = if inside { b":" } else { b":=" };
                match text[self.at..end].iter().position(|b| separators.contains(b)) {
                    Some(length) => self.pem_field(self.at + length, end),
                    // A line of base64 is dimmed, since it cannot be read and would otherwise drown the boundaries.
                    None if inside => self.run_to(end, Token::Comment),
                    None => {}
                }
            }
            _ if inside => self.run_to(end, Token::Comment),
            _ => {}
        }
        carried
    }

    /// Colors a `-----BEGIN LABEL-----` or `-----END LABEL-----` line ending at `end`.
    fn pem_boundary(&mut self, end: usize) -> Option<bool> {
        let text = self.text;
        let start = self.at;
        let rest = text[start..end].strip_prefix(DASHES)?;
        let (word, begins) = if rest.starts_with(b"BEGIN") {
            (b"BEGIN".as_slice(), true)
        } else if rest.starts_with(b"END") {
            (b"END".as_slice(), false)
        } else {
            return None;
        };
        self.at += DASHES.len();
        self.push(start, Token::Comment);
        let from = self.at;
        self.at += word.len();
        self.push(from, Token::Keyword);
        let close = text[self.at..end]
            .windows(DASHES.len())
            .position(|window| window == DASHES)
            .map_or(end, |offset| self.at + offset);
        let label = text[self.at..close].iter().take_while(|&&b| b == b' ').count();
        self.at += label;
        self.run_to(close, Token::Type);
        self.run_to(end, Token::Comment);
        Some(begins)
    }

    /// Colors a name that ends at the separator at `separator` and the value after it up to `end`.
    fn pem_field(&mut self, separator: usize, end: usize) {
        self.run_to(separator, Token::Defined);
        self.at = separator + 1;
        self.at += self.text[self.at..end].iter().take_while(|b| b.is_ascii_whitespace()).count();
        self.run_to(end, Token::String);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::cases;

    cases! {
        #![lang(Pem)]

        fn a_pem_boundary_colors_its_dashes_word_and_label_and_opens_a_block() {
            "-----BEGIN CERTIFICATE-----" => (
                [Comment("-----"), Keyword("BEGIN"), Type("CERTIFICATE"), Comment("-----")],
                Pem(State),
            ),
            "-----END RSA PRIVATE KEY-----\r" => [
                Comment("-----"), Keyword("END"), Type("RSA PRIVATE KEY"), Comment("-----"),
            ],
        }

        fn a_pem_body_is_dimmed_and_its_headers_are_named_inside_a_block() {
            "-----BEGIN CERTIFICATE-----" => (
                [Comment("-----"), Keyword("BEGIN"), Type("CERTIFICATE"), Comment("-----")],
                Pem(State),
            ),
            "MIIB+zCCAaGgAwIBAgIU" => ([Comment("MIIB+zCCAaGgAwIBAgIU")], Pem(State)),
            "+wIDAQAB==" => ([Comment("+wIDAQAB==")], Pem(State)),
            "Proc-Type: 4,ENCRYPTED" => ([Defined("Proc-Type"), String("4,ENCRYPTED")], Pem(State)),
            "" => ([], Pem(State)),
        }

        fn a_pem_attribute_before_a_block_is_named_and_other_text_is_plain() {
            "subject=CN = example.com" => [Defined("subject"), String("CN = example.com")],
            "    friendlyName: server" => [Defined("friendlyName"), String("server")],
            "# chain" => [Comment("# chain")],
            "Bag Attributes" => [],
            "-----not a boundary" => [],
        }
    }
}
