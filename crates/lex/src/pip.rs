use crate::{Carried, Lexer, Token};

/// The words that join environment markers.
const JOINERS: &[&str] = &["and", "or", "in", "not"];

/// The bytes of a version comparison, such as `==`, `~=` or `>`.
const COMPARISONS: &[u8] = b"=<>!~";

/// Whether `line` reads as a line of a requirements file.
///
/// The line may be blank, a `#` comment, an option such as `-r base.txt`, or a requirement such as `flask[async]>=3`.
pub fn requirement_line(line: &str) -> bool {
    let line = line.trim();
    let bytes = line.as_bytes();
    match bytes.first() {
        None | Some(b'#') => true,
        Some(b'-') => bytes.get(1).is_some_and(|&b| b == b'-' || b.is_ascii_alphabetic()),
        Some(_) => project_name(bytes).is_some(),
    }
}

/// Measures the project name that starts `bytes`, giving none where what follows does not continue a requirement.
fn project_name(bytes: &[u8]) -> Option<usize> {
    if !bytes.first()?.is_ascii_alphanumeric() {
        return None;
    }
    let name = bytes.iter().take_while(|&&b| package_byte(b)).count();
    let spaces = bytes[name..].iter().take_while(|b| b.is_ascii_whitespace()).count();
    let continues = match bytes.get(name + spaces) {
        None => true,
        Some(b'[' | b';' | b'@' | b',' | b'\\') => true,
        Some(b'#' | b'-') => spaces > 0,
        Some(b) => COMPARISONS.contains(b),
    };
    continues.then_some(name)
}

/// Whether `b` may be part of a package's name, which is ASCII letters, digits, `.`, `_` and `-`.
fn package_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

/// The part of a requirement's text that is being read.
#[derive(PartialEq)]
enum Part {
    /// The extras in brackets after the name.
    Extras,
    /// The versions after the name and extras.
    Versions,
    /// The environment markers after a `;`.
    Markers,
}

impl Lexer<'_> {
    pub(crate) fn pip(&mut self) -> Carried {
        let text = self.text;
        self.requirements_skip_spaces();
        let Some(&first) = text.get(self.at) else {
            return Carried::Code;
        };
        let mut part = Part::Versions;
        if first.is_ascii_alphanumeric() {
            let Some(name) = project_name(&text[self.at..]) else {
                return Carried::Code;
            };
            let from = self.at;
            self.at += name;
            self.push(from, Token::Module);
        } else if first != b'-' && first != b'#' {
            // A URL or a path stands in for a name, as in `./pkg` or `git+https://host/pkg.git`.
            self.requirements_value();
        }
        while self.at < text.len() {
            let b = text[self.at];
            let after_space = self.at == 0 || text[self.at - 1].is_ascii_whitespace();
            let from = self.at;
            match b {
                b'#' if after_space => {
                    self.at = text.len();
                    self.push(from, Token::Comment);
                }
                b'-' if after_space && part != Part::Extras => self.requirements_option(),
                b'[' if part == Part::Versions => {
                    part = Part::Extras;
                    self.at += 1;
                }
                b']' if part == Part::Extras => {
                    part = Part::Versions;
                    self.at += 1;
                }
                b';' => {
                    part = Part::Markers;
                    self.at += 1;
                    self.push(from, Token::Operator);
                }
                b'@' if part == Part::Versions => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                    self.requirements_skip_spaces();
                    self.requirements_value();
                }
                b'\'' | b'"' if part == Part::Markers => {
                    self.at += 1;
                    self.closes(from, &[b], Token::String);
                }
                _ if COMPARISONS.contains(&b) => {
                    self.at +=
                        text[self.at..].iter().take_while(|b| COMPARISONS.contains(b)).count();
                    self.push(from, Token::Operator);
                    if part == Part::Versions {
                        self.requirements_skip_spaces();
                        let from = self.at;
                        self.at += text[self.at..]
                            .iter()
                            .take_while(|&&b| package_byte(b) || matches!(b, b'*' | b'+' | b'!'))
                            .count();
                        self.push(from, Token::Number);
                    }
                }
                _ if b.is_ascii_alphanumeric() || b == b'_' => {
                    let word = self.word();
                    let token = match part {
                        Part::Extras => Token::Type,
                        Part::Markers if JOINERS.contains(&word) => Token::Keyword,
                        Part::Markers => Token::Builtin,
                        Part::Versions => continue,
                    };
                    self.push(from, token);
                }
                _ => self.step(),
            }
        }
        Carried::Code
    }

    /// Colors an option such as `-r`, `--index-url` or `--hash=sha256:…` and the value that follows it.
    fn requirements_option(&mut self) {
        let from = self.at;
        self.at +=
            self.text[self.at..].iter().take_while(|&&b| b == b'-' || package_byte(b)).count();
        self.push(from, Token::Keyword);
        if self.peek(0) == Some(b'=') {
            self.at += 1;
        } else {
            self.requirements_skip_spaces();
        }
        if !matches!(self.peek(0), None | Some(b'-' | b'#' | b'\\')) {
            self.requirements_value();
        }
    }

    /// Colors the word from here up to the next space as a string, such as a path, a URL or an option's value.
    fn requirements_value(&mut self) {
        let from = self.at;
        self.at += self.text[self.at..].iter().take_while(|b| !b.is_ascii_whitespace()).count();
        self.push(from, Token::String);
    }

    fn requirements_skip_spaces(&mut self) {
        self.at += self.text[self.at..].iter().take_while(|b| b.is_ascii_whitespace()).count();
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Pip)]

        fn a_requirement_colors_its_name_extras_versions_and_markers() {
            r#"flask[async]>=3.0,<4 ; python_version >= "3.9" and extra == 'dev'  # web"# => [
                Module("flask"), Type("async"), Operator(">="), Number("3.0"), Operator("<"), Number("4"),
                Operator(";"), Builtin("python_version"), Operator(">="), String(r#""3.9""#), Keyword("and"),
                Builtin("extra"), Operator("=="), String("'dev'"), Comment("# web"),
            ],
            "pkg @ git+https://host/pkg.git" => [Module("pkg"), Operator("@"), String("git+https://host/pkg.git")],
            "numpy == 1.26.*" => [Module("numpy"), Operator("=="), Number("1.26.*")],
        }

        fn a_requirements_option_colors_its_value_and_a_hash_continues_a_line() {
            "-r base.txt" => [Keyword("-r"), String("base.txt")],
            "--index-url=https://pypi.org/simple" => [Keyword("--index-url"), String("https://pypi.org/simple")],
            r"idna==3.7 \" => [Module("idna"), Operator("=="), Number("3.7")],
            "    --hash=sha256:ab12" => [Keyword("--hash"), String("sha256:ab12")],
            "    # via requests" => [Comment("# via requests")],
            "./vendor/pkg" => [String("./vendor/pkg")],
        }

        fn a_line_of_prose_is_plain_and_is_not_a_requirement() {
            "The tool shall be fast" => [],
        }
    }
}
