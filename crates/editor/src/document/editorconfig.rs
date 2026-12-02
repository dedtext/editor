//! The settings that the `.editorconfig` files above a file give it.
//!
//! The files are read from the file's folder upward until one says `root = true`, and a nearer file's setting wins.
//! These settings are kept:
//!
//!   - `indent_style`, `indent_size` and `tab_width`, which set how Tab and Enter indent and how a server formats;
//!   - `trim_trailing_whitespace` and `insert_final_newline`, which a save applies;
//!   - `charset = utf-8-bom`, which makes a save write a byte order mark.

use std::ops::Range;
use std::path::Path;

use ropey::Rope;

use ec4rs::property::{Charset, FinalNewline, IndentSize, IndentStyle, TabWidth, TrimTrailingWs};
use lex::lines::Rules;

/// The byte order mark that a UTF-8 file may start with.
pub const BOM: char = '\u{FEFF}';

/// The settings that an `.editorconfig` gives one file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Config {
    /// Whether an indent is a tab rather than spaces.
    pub tabs: Option<bool>,
    /// The columns of spaces per indent.
    pub indent_size: Option<usize>,
    /// The columns that a tab counts as.
    pub tab_width: Option<usize>,
    /// Whether a save removes the spaces and tabs at the end of each line.
    pub trim: Option<bool>,
    /// Whether a save ends a text that is not empty with a line break.
    pub final_newline: Option<bool>,
    /// Whether a save writes a byte order mark.
    pub bom: bool,
}

impl Config {
    /// Reads the settings of `file`.
    pub fn from_file(file: &Path) -> Config {
        let Ok(mut properties) = ec4rs::properties_of(file) else { return Config::default() };
        // The fallbacks give `tab_width` the value of `indent_size`, and `indent_size` that of `tab_width`.
        properties.use_fallbacks();
        let indent_size = match properties.get::<IndentSize>() {
            Ok(IndentSize::Value(columns)) => Some(columns),
            _ => None,
        };
        let tab_width = match properties.get::<TabWidth>() {
            Ok(TabWidth::Value(columns)) => Some(columns),
            Err(_) => None,
        };
        let trim = match properties.get::<TrimTrailingWs>() {
            Ok(TrimTrailingWs::Value(trim)) => Some(trim),
            Err(_) => None,
        };
        let final_newline = match properties.get::<FinalNewline>() {
            Ok(FinalNewline::Value(newline)) => Some(newline),
            Err(_) => None,
        };
        Config {
            tabs: properties.get::<IndentStyle>().ok().map(|style| style == IndentStyle::Tabs),
            indent_size: indent_size.filter(|columns| *columns > 0),
            tab_width: tab_width.filter(|columns| *columns > 0),
            trim,
            final_newline,
            bom: matches!(properties.get::<Charset>(), Ok(Charset::Utf8Bom)),
        }
    }

    /// `rules` indented as the settings say.
    pub fn rules(self, rules: Rules) -> Rules {
        let tabs = self.tabs.unwrap_or(rules.tabs);
        let width = if tabs { self.tab_width } else { self.indent_size };
        Rules { tabs, width: width.unwrap_or(rules.width), ..rules }
    }

    /// The splice that a save makes to `text` under the settings.
    ///
    /// Trimming removes only spaces and tabs, so a line keeps its CRLF. A missing final line break is a CRLF where
    /// the text's first line ends in one. `insert_final_newline = false` removes no line break, because a file that
    /// ends without one is rare and removing one is seldom what a project means.
    ///
    /// The splice spans the first change to the last, so a text with nothing to tidy is read but never copied.
    pub fn tidied(self, text: &Rope) -> Option<(Range<usize>, String)> {
        let len = text.len_bytes();
        let trims = if self.trim == Some(true) { trailing(text) } else { Vec::new() };
        // A text of only spaces on one line is left empty, and gets no line break.
        let emptied = trims.first().is_some_and(|trim| *trim == (0..len));
        let ends = len > 0 && text.byte(len - 1) != b'\n';
        let newline = (self.final_newline == Some(true) && ends && !emptied).then(|| {
            let first = (text.len_lines() > 1).then(|| text.line_to_byte(1));
            match first.is_some_and(|after| after >= 2 && text.byte(after - 2) == b'\r') {
                true => "\r\n",
                false => "\n",
            }
        });
        let start = trims.first().map(|trim| trim.start).or(newline.map(|_| len))?;
        let end = if newline.is_some() { len } else { trims.last()?.end };
        let mut out = String::new();
        let push = |out: &mut String, span: Range<usize>| {
            text.byte_slice(span).chunks().for_each(|chunk| out.push_str(chunk));
        };
        let mut from = start;
        for trim in &trims {
            push(&mut out, from..trim.start);
            from = trim.end;
        }
        push(&mut out, from..end);
        out.extend(newline);
        Some((start..end, out))
    }
}

/// Finds the spaces and tabs that end each line of `text`.
///
/// Each line break is found by `memchr` in the rope's chunks. The bytes before a break are read only where the byte
/// just before it is a space, a tab or a carriage return.
fn trailing(text: &Rope) -> Vec<Range<usize>> {
    let mut trims = Vec::new();
    let mut trim = |end: usize| {
        let mut at = end;
        while at > 0 && text.byte(at - 1) == b'\r' {
            at -= 1;
        }
        let stop = at;
        while at > 0 && matches!(text.byte(at - 1), b' ' | b'\t') {
            at -= 1;
        }
        if at < stop {
            trims.push(at..stop);
        }
    };
    let blank = |byte: u8| matches!(byte, b' ' | b'\t' | b'\r');
    let (mut offset, mut last) = (0, b'\n');
    for chunk in text.chunks().map(str::as_bytes) {
        for at in memchr::memchr_iter(b'\n', chunk) {
            let before = if at > 0 { chunk[at - 1] } else { last };
            if blank(before) {
                trim(offset + at);
            }
        }
        offset += chunk.len();
        last = chunk.last().copied().unwrap_or(last);
    }
    if blank(last) {
        trim(offset);
    }
    trims
}

#[cfg(test)]
mod tests {
    use crate::document::{Doc, Text, TextView};
    use crate::testing::{folder, notice, opened, retype, until, window};

    #[test]
    fn a_file_indents_by_the_width_that_its_text_uses_or_else_by_its_language() {
        let rules = |path: &str, text: &str| Doc::new(path, text.into(), None).rules(None);
        assert_eq!(rules("a.rs", "fn f() {\n  x();\n}\n").width, 2, "a Rust file indented by two");
        assert_eq!(rules("a.rs", "").width, 4);
        assert_eq!(rules("a.yaml", "").width, 2);
        assert_eq!(rules("a.yaml", "a:\n    b: 1\n").width, 4);
        assert_eq!(rules("notes", "x\n   y\n").width, 3, "plain text indents by its own width too");
        let mut doc = Doc::new("a.py", "".into(), None);
        let mut view = TextView::default();
        let mut doc = Text::new(&mut doc, &mut view);
        doc.splice(0..0, "if x:\n  y\n");
        assert_eq!(doc.rules(None).width, 2, "an empty file takes the width of its first indent");
        let end = doc.text().len_bytes();
        doc.splice(end..end, "if z:\n    w\nif v:\n    u\n");
        assert_eq!(doc.rules(None).width, 2, "a width once found stays while typing");
        doc.reload("if x:\n    y\n".into());
        assert_eq!(doc.rules(None).width, 4, "a reload finds it again");
    }

    #[test]
    fn an_indent_typed_below_the_lines_that_detection_reads_is_not_detected() {
        let blank = "x\n".repeat(lex::lines::DETECT_LINES);
        let mut doc = Doc::new("notes", blank.clone().into(), None);
        let mut view = TextView::default();
        let mut doc = Text::new(&mut doc, &mut view);
        let end = doc.text().len_bytes();
        doc.splice(end..end, "a\n   b\n");
        assert_eq!(doc.rules(None).width, 4, "the lines past the first are not read");
        doc.splice(0..0, "a\n   b\n");
        assert_eq!(doc.rules(None).width, 3, "an indent typed among the first lines is found");
    }

    #[test]
    fn a_file_indented_by_tabs_or_in_a_tabbed_language_indents_by_tabs() {
        let rules = |path: &str, text: &str| Doc::new(path, text.into(), None).rules(None);
        assert!(rules("a.rs", "fn f() {\n\tx();\n}\n").tabs);
        assert!(rules("main.go", "").tabs, "gofmt indents by tabs");
        assert!(rules("Makefile", "a:\n  b\n").tabs, "spaces never untab a Makefile");
        assert!(!rules("a.rs", "").tabs);
    }

    #[test]
    fn editorconfig_files_set_a_files_indent_with_the_nearer_file_winning() {
        let root = folder(
            "editorconfig",
            &[
                (
                    ".editorconfig",
                    "root = true\n[*]\nindent_style = tab\ntab_width = 8\n[*.py]\nindent_style = space\nindent_size = 2\n",
                ),
                ("sub/.editorconfig", "[*.py]\nindent_size = 3\n"),
                ("a.rs", "fn f() {\n    x();\n}\n"),
                ("a.py", "if x:\n    y\n"),
                ("sub/b.py", ""),
            ],
        );
        let rules = |path: &str| Doc::read(&root, path).unwrap().rules(None);
        let rs = rules("a.rs");
        assert_eq!((rs.tabs, rs.width), (true, 8), "the config overrides the text's spaces");
        let py = rules("a.py");
        assert_eq!((py.tabs, py.width), (false, 2));
        assert_eq!(rules("sub/b.py").width, 3);
    }

    #[test]
    fn a_saved_indent_applies_where_the_text_shows_none() {
        use lex::lines::Indent;
        let rules =
            |path: &str, text: &str, saved| Doc::new(path, text.into(), None).rules(Some(saved));
        assert_eq!(rules("a.rs", "", Indent::Spaces(2)).width, 2);
        assert!(rules("a.rs", "", Indent::Tabs).tabs);
        assert!(!rules("main.go", "", Indent::Spaces(4)).tabs, "a saved pick of spaces untabs Go");
        let found = rules("a.rs", "fn f() {\n   x();\n}\n", Indent::Tabs);
        assert_eq!((found.tabs, found.width), (false, 3), "the text's own indent wins");
    }

    #[test]
    fn an_editorconfig_or_a_pick_overrides_a_saved_indent() {
        use lex::lines::Indent;
        let root = folder(
            "saved-indent",
            &[(".editorconfig", "root = true\n[*]\nindent_size = 3\n"), ("a.rs", "")],
        );
        let configured = Doc::read(&root, "a.rs").unwrap().rules(Some(Indent::Spaces(2)));
        assert_eq!(configured.width, 3, "the editorconfig wins");
        let mut doc = Doc::new("a.rs", "".into(), None);
        doc.choose_indent(Indent::Spaces(8));
        assert_eq!(doc.rules(Some(Indent::Spaces(2))).width, 8, "a pick in the status line wins");
    }

    #[test]
    fn an_editorconfig_without_a_style_sizes_the_indent_that_the_file_uses() {
        let root = folder(
            "editorconfig-size",
            &[
                (".editorconfig", "root = true\n[*]\nindent_size = 2\n"),
                ("a.rs", "fn f() {\n\tx();\n}\n"),
            ],
        );
        let rules = Doc::read(&root, "a.rs").unwrap().rules(None);
        assert_eq!(
            (rules.tabs, rules.width),
            (true, 2),
            "the tab width falls back to the indent size"
        );
        let config = crate::document::Config::from_file(&root.join("a.rs"));
        let plain = Doc::new("a.rs", "".into(), None).rules(None);
        assert_eq!(config.rules(plain).width, 2);
    }

    #[test]
    fn an_open_file_takes_the_settings_of_an_editorconfig_changed_on_disk() {
        let config = "root = true\n[*]\nindent_size = 2\n";
        let (screen, mut app) =
            window("editorconfig-change", &[(".editorconfig", config), ("a.rs", "")]);
        opened(&screen, &mut app, "a.rs");
        assert_eq!(app.tabs.doc(&app.at("a.rs")).unwrap().rules(None).width, 2);
        std::fs::write(app.root().join(".editorconfig"), "root = true\n[*]\nindent_size = 3\n")
            .unwrap();
        notice(&app, ".editorconfig");
        until(&screen, &mut app, |app| {
            app.tabs.doc(&app.at("a.rs")).unwrap().rules(None).width == 3
        });
    }

    #[test]
    fn a_save_tidies_line_ends_as_the_editorconfig_says_and_keeps_crlf() {
        let config = crate::document::Config {
            trim: Some(true),
            final_newline: Some(true),
            ..Default::default()
        };
        // The text that a save writes, the splice applied.
        let tidied = |config: crate::document::Config, text: &str| {
            config.tidied(&ropey::Rope::from(text)).map(|(range, with)| {
                let mut out = text.to_string();
                out.replace_range(range, &with);
                out
            })
        };
        assert_eq!(tidied(config, "a  \n\tb\t\nc").as_deref(), Some("a\n\tb\nc\n"));
        assert_eq!(tidied(config, "a \r\nb").as_deref(), Some("a\r\nb\r\n"));
        assert_eq!(tidied(config, "a\n"), None);
        assert_eq!(tidied(config, ""), None, "an empty file stays empty");
        assert_eq!(tidied(config, " \t "), Some(String::new()), "a blank line gets no line break");
        assert_eq!(tidied(config, "a \r \r\n").as_deref(), Some("a \r\r\n"));
        let trim = crate::document::Config { trim: Some(true), ..Default::default() };
        assert_eq!(tidied(trim, "a \nb ").as_deref(), Some("a\nb"));
        // Lines across many chunks of the rope, each line's spaces and tabs before its carriage return removed.
        let long = "x \t\r\n東京\n".repeat(2000);
        assert_eq!(tidied(trim, &long), Some("x\r\n東京\n".repeat(2000)));
        let keep = crate::document::Config { final_newline: Some(false), ..Default::default() };
        assert_eq!(tidied(keep, "a \n"), None);
    }

    #[test]
    fn a_save_trims_adds_a_final_newline_and_writes_a_byte_order_mark() {
        let (screen, mut app) = window(
            "editorconfig-save",
            &[
                (
                    ".editorconfig",
                    "root = true\n[*]\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n[b.txt]\ncharset = utf-8-bom\n",
                ),
                ("a.txt", "\u{feff}x"),
                ("b.txt", "y"),
            ],
        );
        let ctx = screen.ctx.clone();
        for (name, typed, written) in
            [("a.txt", "x  \ny ", "\u{feff}x\ny\n"), ("b.txt", "z\t", "\u{feff}z\n")]
        {
            opened(&screen, &mut app, name);
            let mut doc = app.text(name);
            assert!(
                !doc.text().to_string().starts_with('\u{feff}'),
                "the text leaves out the mark"
            );
            retype(&mut doc, typed);
            app.window.tabs.save(&ctx, &app.at(name));
            until(&screen, &mut app, |app| !app.tabs.doc(&app.at(name)).unwrap().dirty());
            assert_eq!(std::fs::read_to_string(app.root().join(name)).unwrap(), written);
            assert_eq!(
                app.tabs.doc(&app.at(name)).unwrap().text(),
                written.trim_start_matches('\u{feff}')
            );
        }
    }
}
