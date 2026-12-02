//! Diffs and patches in the unified format, such as `git diff` writes.
//!
//! An added line is a string, which is green, and a removed line is a module, the palette's nearest color to red.

use crate::{Carried, Lexer, Token};

/// The starts of the lines that describe a file rather than change it.
const HEADERS: &[&[u8]] = &[
    b"diff ",
    b"index ",
    b"--- ",
    b"+++ ",
    b"new file mode",
    b"deleted file mode",
    b"old mode",
    b"new mode",
    b"similarity index",
    b"dissimilarity index",
    b"rename from",
    b"rename to",
    b"copy from",
    b"copy to",
    b"Binary files",
    b"Only in ",
];

impl Lexer<'_> {
    pub(crate) fn diff(&mut self) -> Carried {
        let text = self.text;
        if HEADERS.iter().any(|header| text.starts_with(header)) {
            self.color_rest(0, Token::Keyword);
        } else if text.starts_with(b"@@") {
            // The range of a hunk, with the line of code that git writes after it to say where the hunk is.
            self.color_rest(0, Token::Decorator);
        } else if text.starts_with(b"+") {
            self.color_rest(0, Token::String);
        } else if text.starts_with(b"-") {
            self.color_rest(0, Token::Module);
        }
        Carried::Code
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Diff)]

        fn a_diff_colors_its_headers_hunks_and_changed_lines() {
            "diff --git a/x.rs b/x.rs" => [Keyword("diff --git a/x.rs b/x.rs")],
            "--- a/x.rs" => [Keyword("--- a/x.rs")],
            "+++ b/x.rs" => [Keyword("+++ b/x.rs")],
            "@@ -1,2 +1,3 @@ fn main() {" => [Decorator("@@ -1,2 +1,3 @@ fn main() {")],
            "+    let x = 1;" => [String("+    let x = 1;")],
            "-    let x = 2;" => [Module("-    let x = 2;")],
            "     let y = 3;" => [],
            "\\ No newline at end of file" => [],
        }
    }
}
