//! The cell magic that starts a code cell and the language of its body.
//!
//! IPython reads a cell magic only on a cell's first line, past blank lines. The body after it is the magic's to read,
//! so the body of `%%latex` is LaTeX and that of `%%bash` a script, while `%%time` and `%%capture` run Python.
//!
//! A bare magic of a language that the picker offers is the cell's language there, and its line is not shown. One with
//! arguments, such as `%%bash --out result`, stays in sight.

use crate::filetype::Kind;

/// The languages other than Python that a code cell's picker offers.
pub(crate) const LANGUAGES: [(&str, &str); 5] = [
    ("LaTeX", "latex"),
    ("Bash", "bash"),
    ("HTML", "html"),
    ("SVG", "svg"),
    ("JavaScript", "javascript"),
];

/// The magics whose body is Python.
const PYTHON_BODIES: [&str; 4] = ["time", "timeit", "capture", "prun"];

/// The magics whose name is also a Markdown fence's name for the language of the body.
const LANGUAGE_NAMES: [&str; 7] = ["latex", "html", "HTML", "svg", "javascript", "js", "markdown"];

/// The programs that IPython can run a body with.
const SCRIPTS: [&str; 6] = ["bash", "sh", "zsh", "perl", "ruby", "node"];

/// A cell magic on the first line of a cell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Magic {
    /// The magic's name without its `%%`, such as `bash`.
    pub(crate) name: String,
    /// The text after the name, such as `--out result`.
    pub(crate) args: String,
    /// The chars of its line from the start of the body, without the line's break.
    pub(crate) line: std::ops::Range<usize>,
}

impl Magic {
    /// Classifies the body by its magic.
    pub(crate) fn kind(&self) -> Option<Kind> {
        let program = |path: &str| {
            let name = crate::workspace::paths::name(path);
            SCRIPTS.contains(&name).then(|| Kind::by_program(name)).flatten()
        };
        match self.name.as_str() {
            name if LANGUAGE_NAMES.contains(&name) => Kind::from_fence(name),
            "script" => program(self.args.split_whitespace().next().unwrap_or("")),
            "writefile" | "file" => {
                let path = self.args.split_whitespace().rfind(|word| !word.starts_with('-'))?;
                Kind::detect(path, "")
            }
            name => program(name),
        }
    }

    /// Whether its body is not Python.
    pub(crate) fn foreign(&self) -> bool {
        !PYTHON_BODIES.contains(&self.name.as_str())
            && (self.kind().is_some()
                || !matches!(self.name.as_str(), "python" | "python3" | "pypy"))
    }

    /// Locates a magic without arguments among [`LANGUAGES`].
    pub(crate) fn picked(&self) -> Option<usize> {
        let alias = match self.name.as_str() {
            "sh" => "bash",
            "js" => "javascript",
            "HTML" => "html",
            name => name,
        };
        LANGUAGES
            .iter()
            .position(|(_, magic)| *magic == alias)
            .filter(|_| self.args.trim().is_empty())
    }
}

/// Parses the cell magic of the code cell whose body is `body`.
pub(crate) fn parse(body: &str) -> Option<Magic> {
    let mut at = 0;
    for line in body.split_inclusive('\n').take(2) {
        let text = line.trim_end_matches(['\n', '\r']);
        if text.trim().is_empty() {
            at += line.chars().count();
            continue;
        }
        let rest = text.strip_prefix("%%")?;
        let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let line = at..at + text.chars().count();
        return Some(Magic { name: name.to_string(), args: args.trim().to_string(), line });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_magic_is_read_on_the_first_line_or_after_a_blank_one_and_names_its_bodys_language() {
        let magic = parse("%%latex\nx^2\n").unwrap();
        assert_eq!(
            (magic.name.as_str(), magic.line.clone(), magic.kind()),
            ("latex", 0..7, Some(Kind::Tex))
        );
        assert_eq!(magic.picked(), Some(0));
        let later = parse("\n%%bash --out result\necho\n").unwrap();
        assert_eq!(
            (later.line.clone(), later.kind(), later.picked()),
            (1..20, Some(Kind::Shell), None)
        );
        assert_eq!(parse("x = 1\n%%latex\n"), None);
        assert_eq!(parse("% not a magic\n"), None);
    }

    #[test]
    fn a_magic_of_python_is_not_foreign_and_a_script_or_a_file_is_colored_by_its_program_or_name() {
        assert!(!parse("%%time\nx = 1").unwrap().foreign());
        assert!(!parse("%%capture out\nx = 1").unwrap().foreign());
        assert!(parse("%%html\n<b>").unwrap().foreign());
        assert_eq!(parse("%%script /bin/zsh\nls").unwrap().kind(), Some(Kind::Shell));
        assert_eq!(parse("%%writefile -a notes.md\n# Notes").unwrap().kind(), Some(Kind::Markdown));
        assert_eq!(parse("%%sh\nls").unwrap().picked(), Some(1));
    }

    #[test]
    fn each_magic_names_the_kind_of_its_body() {
        let kind = |cell: &str| parse(cell).unwrap().kind();
        let cases = [
            ("%%latex", Some(Kind::Tex)),
            ("%%html", Some(Kind::Html)),
            ("%%HTML", Some(Kind::Html)),
            ("%%svg", Some(Kind::Svg)),
            ("%%javascript", Some(Kind::JavaScript)),
            ("%%js", Some(Kind::JavaScript)),
            ("%%markdown", Some(Kind::Markdown)),
            ("%%bash", Some(Kind::Shell)),
            ("%%sh", Some(Kind::Shell)),
            ("%%zsh", Some(Kind::Shell)),
            ("%%perl", Some(Kind::Perl)),
            ("%%ruby", Some(Kind::Ruby)),
            ("%%node", Some(Kind::JavaScript)),
            ("%%script bash", Some(Kind::Shell)),
            ("%%script /usr/bin/perl", Some(Kind::Perl)),
            ("%%script ruby", Some(Kind::Ruby)),
            ("%%script node", Some(Kind::JavaScript)),
            ("%%script python", None),
            ("%%script deno", None),
            ("%%script", None),
            ("%%writefile a.rs", Some(Kind::Rust)),
            ("%%file -a run.sh", Some(Kind::Shell)),
            ("%%writefile", None),
            ("%%python", None),
            ("%%python3", None),
            ("%%pypy", None),
            ("%%time", None),
            ("%%capture", None),
            ("%%sql", None),
            ("%%cl", None),
            ("%%dash", None),
            ("%%deno", None),
            ("%%swift", None),
            ("%%md", None),
            ("%%Latex", None),
            ("%%JS", None),
            ("%%Html", None),
            ("%%xhtml", None),
            ("%%tex", None),
        ];
        for (cell, expected) in cases {
            assert_eq!(kind(cell), expected, "{cell}");
        }
    }
}
