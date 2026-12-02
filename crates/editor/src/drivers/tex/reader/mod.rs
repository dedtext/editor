//! The reader of a TeX document into the blocks of a [`ui::paper::Paper`].
//!
//! It reads the parts of LaTeX that most articles are written in:
//!
//!   - the title, authors and date that `\maketitle` sets, and an `abstract`;
//!   - sections and their subsections, numbered, and run-in `\paragraph` headings;
//!   - paragraphs, emphasis, bold and typewriter text, quotes, dashes and accents;
//!   - inline and display math, with the macros of the preamble expanded;
//!   - lists, theorems and proofs, verbatim text, tables, captions and footnotes;
//!   - labels with their references, and citations of a `thebibliography`.
//!
//! An unknown command is dropped, and the text of its braced arguments is code.

use std::collections::HashMap;

use ui::paper::{Block, Extent, Face, Span};

use super::syntax::{self, Macro};

/// The extensions that a graphic named without one is looked for with.
const GRAPHICS: [&str; 6] = ["png", "jpg", "jpeg", "svg", "pdf", "eps"];

/// The deepest that groups and macros may nest, so that a macro that names itself ends.
const DEPTH: usize = 32;

/// The environments that are set as theorems by default.
const THEOREMS: [(&str, &str, bool); 9] = [
    ("theorem", "Theorem", true),
    ("lemma", "Lemma", true),
    ("proposition", "Proposition", true),
    ("corollary", "Corollary", true),
    ("conjecture", "Conjecture", true),
    ("definition", "Definition", false),
    ("remark", "Remark", false),
    ("example", "Example", false),
    ("note", "Note", false),
];

/// The commands whose arguments are dropped with them.
const DROPPED: &[&str] = &[
    "\\vspace",
    "\\hspace",
    "\\setlength",
    "\\addtolength",
    "\\setcounter",
    "\\addtocounter",
    "\\thispagestyle",
    "\\pagestyle",
    "\\bibliographystyle",
    "\\bibliography",
    "\\input",
    "\\include",
    "\\documentclass",
    "\\usepackage",
    "\\newcommand",
    "\\renewcommand",
    "\\providecommand",
    "\\DeclareMathOperator",
    "\\newtheorem",
    "\\graphicspath",
    "\\hypersetup",
    "\\geometry",
    "\\color",
    "\\title",
    "\\date",
    "\\author",
    "\\thanks",
];

/// The folders that `\graphicspath` names, in the order that a graphic is looked for in them.
pub(crate) fn graphics_folders(text: &str) -> Vec<String> {
    let Some(at) = text.find("\\graphicspath") else { return Vec::new() };
    let Some((folders, _)) = syntax::group(text, at + "\\graphicspath".len()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut at = 0;
    while let Some((folder, after)) = syntax::group(folders, at) {
        found.push(folder.trim().to_string());
        at = after;
    }
    found
}

/// The file that each graphic of a TeX file was found as.
#[derive(Default)]
pub(crate) struct Graphics {
    found: HashMap<String, Option<String>>,
}

impl Graphics {
    /// Finds the graphic `name` that the TeX file at `document` names.
    ///
    /// It is looked for in the folder of the file and then in `folders`, in that order. A name without an extension is
    /// tried with the extensions of [`GRAPHICS`]. The file that is found is kept.
    pub(crate) fn find(&mut self, document: &str, folders: &[String], name: &str) -> Option<&str> {
        let found = self.found.entry(name.to_string()).or_insert_with(|| {
            let has_extension = std::path::Path::new(name).extension().is_some();
            let extensions = if has_extension { &[""][..] } else { &GRAPHICS[..] };
            let folders = std::iter::once("").chain(folders.iter().map(String::as_str));
            let mut names = folders.flat_map(|folder| {
                extensions.iter().map(move |extension| match extension.is_empty() {
                    true => format!("{folder}{name}"),
                    false => format!("{folder}{name}.{extension}"),
                })
            });
            let is_file = |name: &str| {
                crate::media::images::local(document, name).is_some_and(|p| p.is_file())
            };
            names.find(|candidate| is_file(candidate))
        });
        found.as_deref()
    }

    /// Forgets each graphic that was not found.
    pub(crate) fn touched(&mut self) {
        self.found.retain(|_, found| found.is_some());
    }
}

/// Finds the extent that the `options` of `\includegraphics` give the graphic.
///
/// A width or a height may be a share of the column, such as `0.5\linewidth`, or a length in a unit of TeX.
fn extent(options: &str) -> Extent {
    let mut extent = Extent::Natural;
    for option in options.split(',') {
        let Some((key, value)) = option.split_once('=') else { continue };
        let value = value.trim();
        extent = match key.trim() {
            "width" => match share(value) {
                Some(share) => Extent::Column(share),
                None => length(value).map_or(extent, Extent::Width),
            },
            // A width already set wins over a height, which then only keeps the aspect.
            "height" if extent == Extent::Natural => length(value).map_or(extent, Extent::Height),
            "scale" => value.parse().map_or(extent, Extent::Scale),
            _ => extent,
        };
    }
    extent
}

/// Reads the share of the column that `value` names, such as `0.8\textwidth`.
fn share(value: &str) -> Option<f32> {
    let widths = ["\\linewidth", "\\textwidth", "\\columnwidth", "\\hsize"];
    let factor = widths.iter().find_map(|width| value.strip_suffix(width))?.trim();
    if factor.is_empty() { Some(1.0) } else { factor.parse().ok() }
}

/// The length `value` in TeX's points, such as `5cm` or `2in`.
fn length(value: &str) -> Option<f32> {
    let split = value.find(|c: char| c.is_ascii_alphabetic())?;
    let (number, unit) = value.split_at(split);
    let points = match unit.trim() {
        "pt" => 1.0,
        "bp" => 72.27 / 72.0,
        "in" => 72.27,
        "cm" => 72.27 / 2.54,
        "mm" => 72.27 / 25.4,
        "pc" => 12.0,
        "em" => 10.0,
        "ex" => 4.3,
        _ => return None,
    };
    number.trim().parse::<f32>().ok().map(|n| n * points)
}

/// Reads the TeX document `text` into blocks.
#[cfg(test)]
pub(crate) fn blocks(text: &str) -> Vec<Block> {
    lined(text).0
}

/// Reads the TeX document `text` into blocks and the zero-based line that each starts on.
pub(crate) fn lined(text: &str) -> (Vec<Block>, Vec<usize>) {
    let labels = Reader::read(text, HashMap::new()).found;
    let reader = Reader::read(text, labels);
    (reader.blocks, reader.lines)
}

/// A list being read.
#[derive(Clone, Copy, PartialEq)]
enum List {
    Bullets,
    Numbers,
    Descriptions,
    Sources,
}

/// The change that an open environment applied.
enum Open {
    List,
    Abstract,
    Face(Face),
    Proof,
    Other,
}

#[derive(Default)]
struct Reader {
    macros: Vec<Macro>,
    /// The target of each label from an earlier read, and the targets that this read has found.
    labels: HashMap<String, String>,
    found: HashMap<String, String>,
    theorems: HashMap<String, (String, bool)>,
    blocks: Vec<Block>,
    spans: Vec<Span>,
    face: Face,
    /// Whether the next paragraph is set in.
    indent: bool,
    lists: Vec<(List, usize)>,
    /// The mark of the item whose first paragraph is being read.
    mark: Option<Vec<Span>>,
    opens: Vec<Open>,
    in_abstract: bool,
    sections: [usize; 3],
    appendix: bool,
    /// The kind of float being read.
    float: Option<&'static str>,
    counts: HashMap<&'static str, usize>,
    theorem_counts: HashMap<String, usize>,
    /// The target that a `\label` names here.
    target: String,
    title: Option<String>,
    authors: Option<String>,
    date: Option<String>,
    notes: Vec<Vec<Span>>,
    depth: usize,
    /// The zero-based source line that each block starts on.
    lines: Vec<usize>,
    /// The address and length of the text without its comments.
    within: (usize, usize),
    /// The byte of that text where each line of the source starts.
    starts: Vec<usize>,
    /// The byte of that text being read.
    here: usize,
    /// The byte where the first char of the block being read was.
    started: Option<usize>,
}

impl Reader {
    fn read(text: &str, labels: HashMap<String, String>) -> Reader {
        let (text, starts) = uncommented(text);
        let (preamble, body) = match text.find("\\begin{document}") {
            Some(at) => (&text[..at], &text[at + "\\begin{document}".len()..]),
            None => ("", text.as_str()),
        };
        let body = body.split("\\end{document}").next().unwrap_or_default();
        let found = |name: &str| {
            let at = text.find(name)?;
            Some(syntax::group(&text, at + name.len())?.0.to_string())
        };
        let mut theorems: HashMap<_, _> = THEOREMS
            .iter()
            .map(|(env, name, slanted)| (env.to_string(), (name.to_string(), *slanted)))
            .collect();
        let mut at = 0;
        while let Some(k) = preamble[at..].find("\\newtheorem") {
            at += k + "\\newtheorem".len();
            let star = usize::from(preamble[at..].starts_with('*'));
            let Some((env, after)) = syntax::group(preamble, at + star) else { continue };
            let after = syntax::bracket(preamble, after).map_or(after, |(_, after)| after);
            let Some((name, _)) = syntax::group(preamble, after) else { continue };
            theorems.insert(env.trim().to_string(), (name.trim().to_string(), true));
        }
        let mut reader = Reader {
            within: (text.as_ptr() as usize, text.len()),
            starts,
            macros: syntax::macros(&text),
            labels,
            theorems,
            title: found("\\title"),
            authors: found("\\author"),
            date: found("\\date"),
            ..Reader::default()
        };
        reader.run(body, true);
        reader.flush();
        for (k, note) in std::mem::take(&mut reader.notes).into_iter().enumerate() {
            let mut spans =
                vec![Span::Text(format!("{}\u{2002}", superscript(k + 1)), Face::default())];
            spans.extend(note);
            reader.push(Block::Note(spans));
        }
        reader
    }

    /// Reads `src` into the paragraph being read, or into blocks where `top`.
    fn run(&mut self, src: &str, top: bool) {
        if self.depth >= DEPTH {
            return;
        }
        self.depth += 1;
        let mut at = 0;
        while let Some(c) = src[at..].chars().next() {
            let rest = &src[at..];
            let address = rest.as_ptr() as usize;
            let (base, len) = self.within;
            if (base..=base + len).contains(&address) {
                self.here = address - base;
            }
            if self.started.is_none() && !c.is_whitespace() {
                self.started = Some(self.here);
            }
            if let Some(end) = self.display_at(src, at, top) {
                at = end;
                continue;
            }
            at += c.len_utf8();
            match c {
                '\n' => {
                    let next =
                        src[at..].find(|c: char| !c.is_whitespace()).map_or(src.len(), |k| at + k);
                    if src[at..next].contains('\n') {
                        if top {
                            self.paragraph_break();
                        }
                        at = next;
                    } else {
                        self.text(" ");
                    }
                }
                '{' => {
                    let Some((inside, end)) = syntax::group(src, at - 1) else { continue };
                    let face = self.face;
                    self.run(inside, top);
                    self.face = face;
                    at = end;
                }
                '}' => {}
                '$' => {
                    let end = closing(src, at, "$");
                    self.math(&src[at..end]);
                    at = (end + 1).min(src.len());
                }
                '~' => self.text("\u{a0}"),
                '-' if rest.starts_with("---") => (self.text("\u{2014}"), at += 2).0,
                '-' if rest.starts_with("--") => (self.text("\u{2013}"), at += 1).0,
                '`' if rest.starts_with("``") => (self.text("\u{201c}"), at += 1).0,
                '`' => self.text("\u{2018}"),
                '\'' if rest.starts_with("''") => (self.text("\u{201d}"), at += 1).0,
                '\'' => self.text("\u{2019}"),
                '&' => self.text(" "),
                '\\' => at = self.command(src, at - 1, top),
                c => {
                    let mut buffer = [0; 4];
                    self.text(c.encode_utf8(&mut buffer));
                }
            }
        }
        self.depth -= 1;
    }

    /// Adds `block`.
    fn push(&mut self, block: Block) {
        let at = self.started.take().unwrap_or(self.here);
        self.lines.push(self.starts.partition_point(|&start| start <= at).saturating_sub(1));
        self.blocks.push(block);
    }

    /// Reads the command at `at` in `src`, and gives the offset after it and its arguments.
    fn command(&mut self, src: &str, at: usize, top: bool) -> usize {
        let Some((name, mut end)) = syntax::command(src, at) else { return src.len() };
        let group = |end: usize| syntax::group(src, end);
        let star = |end: &mut usize| {
            let starred = src[*end..].starts_with('*');
            *end += usize::from(starred);
            starred
        };
        let optional = |end: &mut usize| {
            syntax::bracket(src, *end).map(|(inside, after)| {
                *end = after;
                inside
            })
        };
        match name {
            "\\\\" | "\\newline" | "\\linebreak" => {
                star(&mut end);
                optional(&mut end);
                if self.spans.iter().any(|span| matches!(span, Span::Text(..) | Span::Math(_))) {
                    self.trim_end();
                    self.spans.push(Span::Break);
                }
            }
            "\\(" => {
                let close = closing(src, end, "\\)");
                self.math(&src[end..close]);
                return (close + 2).min(src.len());
            }
            "\\begin" => return self.begin(src, at, top),
            "\\end" => {
                let Some((env, after)) = group(end) else { return end };
                self.end(env.trim(), top);
                return after;
            }
            "\\section" | "\\subsection" | "\\subsubsection" => {
                let numbered = !star(&mut end);
                optional(&mut end);
                let Some((title, after)) = group(end) else { return end };
                if top {
                    self.heading(name, numbered, title);
                }
                return after;
            }
            "\\paragraph" | "\\subparagraph" => {
                star(&mut end);
                optional(&mut end);
                let Some((title, after)) = group(end) else { return end };
                let face = self.face;
                self.face.strong = true;
                self.run(title, false);
                self.face = face;
                self.text(" ");
                return after;
            }
            "\\item" => {
                let label = optional(&mut end);
                if top {
                    self.item(label);
                }
            }
            "\\bibitem" => {
                optional(&mut end);
                let Some((key, after)) = group(end) else { return end };
                if top {
                    self.item(None);
                    self.found.insert(format!("cite:{}", key.trim()), self.target.clone());
                }
                return after;
            }
            "\\includegraphics" => {
                star(&mut end);
                let options = optional(&mut end).unwrap_or_default();
                let Some((file, after)) = group(end) else { return end };
                if top {
                    self.flush();
                    let (source, extent) = (file.trim().to_string(), extent(options));
                    self.push(Block::Graphic { source, extent });
                }
                return after;
            }
            "\\maketitle" if top => self.maketitle(),
            "\\appendix" => (self.appendix, self.sections) = (true, [0; 3]),
            "\\noindent" => self.indent = false,
            "\\par" if top => self.paragraph_break(),
            "\\label" => {
                let Some((key, after)) = group(end) else { return end };
                self.found.insert(key.trim().to_string(), self.target.clone());
                return after;
            }
            "\\ref" | "\\autoref" | "\\cref" | "\\Cref" | "\\pageref" | "\\eqref" => {
                let Some((key, after)) = group(end) else { return end };
                let number = self.labels.get(key.trim()).map_or("??", String::as_str).to_string();
                self.text(&if name == "\\eqref" { format!("({number})") } else { number });
                return after;
            }
            "\\cite" | "\\citep" | "\\citet" | "\\parencite" | "\\textcite" => {
                let note = optional(&mut end);
                let Some((keys, after)) = group(end) else { return end };
                let key = |key: &str| {
                    let key = key.trim();
                    self.labels
                        .get(&format!("cite:{key}"))
                        .cloned()
                        .unwrap_or_else(|| key.to_string())
                };
                let keys: Vec<_> = keys.split(',').map(key).collect();
                let note = note.map(|note| format!(", {note}")).unwrap_or_default();
                self.text(&format!("[{}{note}]", keys.join(", ")));
                return after;
            }
            "\\footnote" => {
                optional(&mut end);
                let Some((note, after)) = group(end) else { return end };
                let spans = self.spans_of(note);
                self.notes.push(spans);
                let (mark, face) = (superscript(self.notes.len()), self.face);
                self.face = Face::default();
                self.text(&mark);
                self.face = face;
                return after;
            }
            "\\caption" => {
                optional(&mut end);
                let Some((caption, after)) = group(end) else { return end };
                let kind = self.float.unwrap_or("Figure");
                let count = self.count(kind);
                self.target = count.to_string();
                let mut spans = vec![Span::Text(format!("{kind} {count}: "), Face::default())];
                spans.extend(self.spans_of(caption));
                if top {
                    self.flush();
                    self.push(Block::Caption(spans));
                }
                return after;
            }
            "\\textbf" | "\\textit" | "\\textsl" | "\\emph" | "\\texttt" | "\\url"
            | "\\nolinkurl" | "\\textsc" | "\\textrm" | "\\textsf" | "\\textup" | "\\textmd"
            | "\\textnormal" | "\\mbox" | "\\text" | "\\underline" | "\\uline" | "\\hbox" => {
                let Some((inside, after)) = group(end) else { return end };
                let face = self.face;
                match name {
                    "\\textbf" => self.face.strong = true,
                    "\\textit" | "\\textsl" => self.face.slanted = true,
                    "\\emph" => self.face.slanted = !self.face.slanted,
                    "\\texttt" | "\\url" | "\\nolinkurl" => self.face.mono = true,
                    "\\textnormal" => self.face = Face::default(),
                    _ => {}
                }
                self.run(inside, false);
                self.face = face;
                return after;
            }
            "\\href" | "\\textcolor" | "\\colorbox" => {
                let Some((_, after)) = group(end) else { return end };
                let Some((inside, after)) = group(after) else { return after };
                self.run(inside, false);
                return after;
            }
            "\\bfseries" | "\\bf" => self.face.strong = true,
            "\\itshape" | "\\it" | "\\em" | "\\slshape" | "\\sl" => self.face.slanted = true,
            "\\ttfamily" | "\\tt" => self.face.mono = true,
            "\\normalfont" | "\\rmfamily" => self.face = Face::default(),
            "\\upshape" => self.face.slanted = false,
            "\\mdseries" => self.face.strong = false,
            "\\quad" => self.text("\u{2003}"),
            "\\qquad" => self.text("\u{2003}\u{2003}"),
            "\\hfill" | "\\ " | "\\;" | "\\:" | "\\enspace" => self.text(" "),
            "\\," | "\\thinspace" => self.text("\u{2009}"),
            "\\qed" => self.text("\u{2003}\u{25a1}"),
            "\\today" => self.text(&today()),
            _ if DROPPED.contains(&name) => {
                star(&mut end);
                while let Some(after) =
                    optional(&mut end).map(|_| end).or_else(|| group(end).map(|(_, after)| after))
                {
                    end = after;
                }
                // A definition's name is bare, as in `\newcommand\R{...}`, and its body follows in a group.
                if name.contains("command") || name == "\\DeclareMathOperator" {
                    end = group(end).map_or(end, |(_, after)| after);
                }
            }
            _ => {
                if let Some(text) = symbol(name) {
                    self.text(text);
                } else if let Some(accent) = accent(name) {
                    let Some((base, after)) = syntax::argument(src, end) else { return end };
                    self.text(&accented(accent, &base));
                    return after;
                } else if let Some(found) = self.macros.iter().find(|m| m.name == name).cloned() {
                    let (body, end) = syntax::call(src, end, &found);
                    self.run(&body, top);
                    return end;
                } else {
                    // A command that is not known keeps the text of its arguments, as `\SI{3}{m}` shows `3 m`.
                    let mut first = true;
                    while let Some((inside, after)) = group(end) {
                        if !first {
                            self.text(" ");
                        }
                        self.run(inside, false);
                        (end, first) = (after, false);
                    }
                }
            }
        }
        end
    }

    /// Reads the `\begin` at `at` in `src` and gives the offset after what it opens.
    fn begin(&mut self, src: &str, at: usize, top: bool) -> usize {
        let after_begin = at + "\\begin".len();
        let Some((env, mut end)) = syntax::group(src, after_begin) else { return after_begin };
        let env = env.trim();
        let raw = |end: usize| {
            let close = format!("\\end{{{env}}}");
            let close_at = src[end..].find(&close).map_or(src.len(), |k| end + k);
            (&src[end..close_at], (close_at + close.len()).min(src.len()))
        };
        match env {
            "verbatim" | "Verbatim" | "lstlisting" | "minted" | "verbatim*" => {
                end = syntax::bracket(src, end).map_or(end, |(_, after)| after);
                if env == "minted" {
                    end = syntax::group(src, end).map_or(end, |(_, after)| after);
                }
                let (text, after) = raw(end);
                self.flush();
                self.push(Block::Verbatim(text.trim_matches('\n').trim_end().to_string()));
                return after;
            }
            "tabular" | "tabular*" | "tabularx" | "array" => {
                if env != "tabular" {
                    end = syntax::group(src, end).map_or(end, |(_, after)| after);
                }
                end = syntax::bracket(src, end).map_or(end, |(_, after)| after);
                end = syntax::group(src, end).map_or(end, |(_, after)| after);
                let (body, after) = raw(end);
                let table = self.table(body);
                self.flush();
                self.push(Block::Verbatim(table));
                return after;
            }
            _ => {}
        }
        if top {
            self.flush();
        }
        let open = match env {
            "itemize" | "enumerate" | "description" | "thebibliography" => {
                let list = match env {
                    "itemize" => List::Bullets,
                    "enumerate" => List::Numbers,
                    "description" => List::Descriptions,
                    _ => {
                        end = syntax::group(src, end).map_or(end, |(_, after)| after);
                        self.push(Block::Heading {
                            level: 1,
                            number: None,
                            spans: plain("References"),
                        });
                        List::Sources
                    }
                };
                end = syntax::bracket(src, end).map_or(end, |(_, after)| after);
                self.lists.push((list, 0));
                Open::List
            }
            "abstract" => {
                self.in_abstract = true;
                Open::Abstract
            }
            "proof" => {
                let note = syntax::bracket(src, end).map(|(note, after)| (end = after, note).1);
                let name = note.unwrap_or("Proof");
                let slanted = Face { slanted: true, ..Face::default() };
                self.spans.push(Span::Text(format!("{name}. "), slanted));
                Open::Proof
            }
            // A float's placement, such as `[h]`, says where TeX puts it on a page, which a paper does not have.
            "table" | "table*" | "figure" | "figure*" => {
                end = syntax::bracket(src, end).map_or(end, |(_, after)| after);
                self.float = Some(if env.starts_with("table") { "Table" } else { "Figure" });
                Open::Other
            }
            "minipage" => {
                end = syntax::bracket(src, end).map_or(end, |(_, after)| after);
                end = syntax::group(src, end).map_or(end, |(_, after)| after);
                Open::Other
            }
            _ => match self.theorems.get(env).cloned() {
                Some((name, slanted)) => {
                    let count = self.theorem_counts.entry(name.clone()).or_default();
                    *count += 1;
                    self.target = count.to_string();
                    let strong = Face { strong: true, ..Face::default() };
                    let head = format!("{name} {count}");
                    self.spans.push(Span::Text(head, strong));
                    if let Some((note, after)) = syntax::bracket(src, end) {
                        end = after;
                        let mut spans = vec![Span::Text(" (".into(), Face::default())];
                        spans.extend(self.spans_of(note));
                        spans.push(Span::Text(")".into(), Face::default()));
                        self.spans.extend(spans);
                    }
                    self.spans.push(Span::Text(". ".into(), strong));
                    let face = self.face;
                    self.face.slanted = slanted;
                    Open::Face(face)
                }
                None => Open::Other,
            },
        };
        self.opens.push(open);
        end
    }

    fn end(&mut self, env: &str, top: bool) {
        let Some(open) = self.opens.pop() else { return };
        if let Open::Proof = open {
            self.text("\u{2003}\u{25a1}");
        }
        if top || !matches!(open, Open::Other) {
            self.flush();
        }
        match open {
            Open::List => _ = self.lists.pop(),
            Open::Abstract => self.in_abstract = false,
            Open::Face(face) => self.face = face,
            Open::Proof | Open::Other => {}
        }
        if env.starts_with("table") || env.starts_with("figure") {
            self.float = None;
        }
        self.indent = !matches!(self.blocks.last(), Some(Block::Display { .. }));
    }

    fn heading(&mut self, name: &str, numbered: bool, title: &str) {
        self.flush();
        let level = match name {
            "\\section" => 1,
            "\\subsection" => 2,
            _ => 3,
        };
        let number = numbered.then(|| {
            let k = usize::from(level) - 1;
            self.sections[k] += 1;
            self.sections[k + 1..].iter_mut().for_each(|n| *n = 0);
            let first = match self.appendix {
                true => char::from(b'A' + (self.sections[0].max(1) - 1).min(25) as u8).to_string(),
                false => self.sections[0].to_string(),
            };
            let rest = self.sections[1..=k].iter().map(usize::to_string);
            std::iter::once(first).chain(rest).collect::<Vec<_>>().join(".")
        });
        if let Some(number) = &number {
            self.target = number.clone();
        }
        let spans = self.spans_of(title);
        self.push(Block::Heading { level, number, spans });
        self.indent = false;
    }

    fn item(&mut self, label: Option<&str>) {
        self.flush();
        let numbers = self.lists.iter().filter(|(list, _)| *list == List::Numbers).count();
        let bullets = self.lists.iter().filter(|(list, _)| *list == List::Bullets).count();
        let Some((list, count)) = self.lists.last_mut() else { return };
        *count += 1;
        let count = *count;
        let mark = match (label, *list) {
            (Some(_), List::Descriptions) | (None, List::Descriptions) => Vec::new(),
            (Some(label), _) => self.spans_of(label),
            (None, List::Numbers) => {
                self.target = numeral(numbers, count);
                plain(&match numbers {
                    2 => format!("({})", self.target),
                    _ => format!("{}.", self.target),
                })
            }
            (None, List::Bullets) => {
                plain(["\u{2022}", "\u{2013}", "\u{2217}", "\u{00b7}"][(bullets - 1).min(3)])
            }
            (None, List::Sources) => {
                self.target = count.to_string();
                plain(&format!("[{count}]"))
            }
        };
        if let (Some(label), Some((List::Descriptions, _))) = (label, self.lists.last()) {
            let face = self.face;
            self.face.strong = true;
            self.run(label, false);
            self.face = face;
            self.text(" ");
        }
        self.mark = Some(mark);
    }

    fn maketitle(&mut self) {
        self.flush();
        if let Some(title) = self.title.clone() {
            let spans = self.spans_of(&title);
            self.push(Block::Title(spans));
        }
        // Authors parted by `\\and` stand side by side on one line, as `\\maketitle` sets them.
        let mut authors = Vec::new();
        for author in self.authors.clone().iter().flat_map(|authors| authors.split("\\and")) {
            let spans = self.spans_of(author);
            if !spans.is_empty() && !authors.is_empty() {
                authors.push(Span::Text("\u{2003}\u{2003}".into(), Face::default()));
            }
            authors.extend(spans);
        }
        if !authors.is_empty() {
            self.push(Block::Byline(authors));
        }
        let date = self.date.clone().unwrap_or_else(|| "\\today".to_string());
        let spans = self.spans_of(&date);
        if !spans.is_empty() {
            self.push(Block::Byline(spans));
        }
        self.indent = false;
    }

    /// Sets the display that opens at `at` in `src`, if one does, and gives the offset after its closer.
    fn display_at(&mut self, src: &str, at: usize, top: bool) -> Option<usize> {
        let (close, len, inner) = syntax::opener(&src[at..])?;
        let close_at = closing(src, at + len, &close);
        let env = src[at..].strip_prefix("\\begin{").and_then(|rest| rest.split('}').next());
        let numbered =
            env.filter(|env| !env.ends_with('*') && !matches!(*env, "displaymath" | "math"));
        self.display(&src[at + len..close_at], inner, numbered, top);
        Some((close_at + close.len()).min(src.len()))
    }

    /// Sets the display `body` with its macros expanded.
    ///
    /// A numbering `env` numbers the equation, unless `body` has more than one row or turns the number off.
    fn display(&mut self, body: &str, inner: Option<&str>, env: Option<&str>, top: bool) {
        let label = body.find("\\label").and_then(|at| syntax::group(body, at + "\\label".len()));
        let tag = body.find("\\tag").and_then(|at| {
            let after = at + "\\tag".len();
            syntax::group(body, after + usize::from(body[after..].starts_with('*')))
        });
        let rows = body.contains("\\\\") || body.contains("\\nonumber") || body.contains("\\notag");
        let number = match (tag, env) {
            (Some((tag, _)), _) => Some(tag.trim().to_string()),
            (None, Some(_)) if !rows => Some(self.count("equation").to_string()),
            _ => None,
        };
        if let Some((key, _)) = label {
            self.found
                .insert(key.trim().to_string(), number.clone().unwrap_or_else(|| "??".into()));
        }
        let cleaned = syntax::clean(body);
        let source = match inner {
            Some(env) => format!("\\begin{{{env}}}{cleaned}\\end{{{env}}}"),
            None => cleaned,
        };
        let math = syntax::expand(&source, &self.macros).unwrap_or(source);
        if !top {
            self.spans.push(Span::Math(math));
            return;
        }
        self.flush();
        self.push(Block::Display { math, number });
        // The text after a display goes on with its paragraph, so it is not set in.
        self.indent = false;
    }

    fn math(&mut self, body: &str) {
        let cleaned = syntax::clean(body);
        if cleaned.is_empty() {
            return;
        }
        let math = syntax::expand(&cleaned, &self.macros).unwrap_or(cleaned);
        self.spans.push(Span::Math(math));
    }

    /// Reads the rows of the tabular `body` as plain text in columns.
    fn table(&mut self, body: &str) -> String {
        let mut rows: Vec<Vec<String>> = Vec::new();
        for row in body.split("\\\\") {
            let mut row = row.to_string();
            for rule in ["\\hline", "\\toprule", "\\midrule", "\\bottomrule"] {
                row = row.replace(rule, "");
            }
            while let Some(at) = row.find("\\cline") {
                let end =
                    syntax::group(&row, at + "\\cline".len()).map_or(row.len(), |(_, end)| end);
                row.replace_range(at..end, "");
            }
            if row.trim().is_empty() {
                continue;
            }
            rows.push(row.split('&').map(|cell| plain_text(&self.spans_of(cell))).collect());
        }
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|k| {
                rows.iter()
                    .filter_map(|row| row.get(k))
                    .map(|cell| cell.chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let line = |row: &Vec<String>| {
            let cells = row.iter().zip(&widths).map(|(cell, width)| format!("{cell:<width$}"));
            cells.collect::<Vec<_>>().join("  ").trim_end().to_string()
        };
        rows.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// Reads the spans of `src` apart from the paragraph being read.
    fn spans_of(&mut self, src: &str) -> Vec<Span> {
        let (spans, face) = (std::mem::take(&mut self.spans), self.face);
        self.face = Face::default();
        self.run(src, false);
        self.trim_end();
        self.face = face;
        let mut read = std::mem::replace(&mut self.spans, spans);
        if let Some(Span::Text(text, _)) = read.first_mut() {
            *text = text.trim_start().to_string();
        }
        read.retain(|span| !matches!(span, Span::Text(text, _) if text.is_empty()));
        read
    }

    fn count(&mut self, what: &'static str) -> usize {
        let count = self.counts.entry(what).or_default();
        *count += 1;
        *count
    }

    /// Adds `text` to the paragraph in the current face.
    fn text(&mut self, text: &str) {
        for c in text.chars() {
            let space = c.is_ascii_whitespace();
            let after_space = match self.spans.last() {
                Some(Span::Text(text, _)) => text.ends_with(|c: char| c.is_ascii_whitespace()),
                Some(Span::Math(_)) => false,
                Some(Span::Break) | None => true,
            };
            if space && after_space {
                continue;
            }
            let c = if space { ' ' } else { c };
            match self.spans.last_mut() {
                Some(Span::Text(text, face)) if *face == self.face => text.push(c),
                _ => self.spans.push(Span::Text(c.to_string(), self.face)),
            }
        }
    }

    fn trim_end(&mut self) {
        while let Some(last) = self.spans.last_mut() {
            match last {
                Span::Text(text, _) => {
                    let trimmed = text.trim_end().len();
                    text.truncate(trimmed);
                    if !text.is_empty() {
                        return;
                    }
                }
                Span::Break => {}
                Span::Math(_) => return,
            }
            self.spans.pop();
        }
    }

    fn paragraph_break(&mut self) {
        let had = self.spans.iter().any(|span| !matches!(span, Span::Break));
        self.flush();
        if had || matches!(self.blocks.last(), Some(Block::Display { .. })) {
            self.indent = !matches!(self.blocks.last(), Some(Block::Heading { .. }));
        }
    }

    /// Ends the paragraph being read.
    fn flush(&mut self) {
        self.trim_end();
        if self.spans.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        let block = match self.lists.len().checked_sub(1) {
            Some(depth) => Block::Item { depth, mark: self.mark.take().unwrap_or_default(), spans },
            None if self.in_abstract => match self.blocks.last_mut() {
                Some(Block::Abstract(earlier)) => {
                    earlier.push(Span::Break);
                    earlier.extend(spans);
                    return;
                }
                _ => Block::Abstract(spans),
            },
            None => Block::Paragraph { spans, indent: self.indent },
        };
        self.push(block);
        self.indent = true;
    }
}

/// Strips the comments from `text`, except in the environments that set their text verbatim.
///
/// It also gives the byte of the result where each line of `text` starts.
/// A comment ends its line without a space, as in TeX, so a line with a comment joins the next.
fn uncommented(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut starts = Vec::new();
    let mut verbatim: Option<&str> = None;
    for line in text.lines() {
        starts.push(out.len());
        match verbatim {
            Some(end) => {
                out.push_str(line);
                if line.contains(end) {
                    verbatim = None;
                }
            }
            None => {
                let code = syntax::before_comment(line);
                out.push_str(code);
                for (begin, end) in [
                    ("\\begin{verbatim}", "\\end{verbatim}"),
                    ("\\begin{Verbatim}", "\\end{Verbatim}"),
                    ("\\begin{lstlisting}", "\\end{lstlisting}"),
                    ("\\begin{minted}", "\\end{minted}"),
                ] {
                    if code.contains(begin) && !code.contains(end) {
                        verbatim = Some(end);
                    }
                }
                // A comment ends its line without a space, as in TeX.
                if code.len() < line.len() {
                    continue;
                }
            }
        }
        out.push('\n');
    }
    (out, starts)
}

/// Locates the first `close` in `src` from `at` that a backslash does not escape, or the end of `src`.
fn closing(src: &str, at: usize, close: &str) -> usize {
    let mut k = at;
    while k < src.len() {
        if src[k..].starts_with(close) {
            return k;
        }
        k += if src.as_bytes()[k] == b'\\' { 2 } else { 1 };
        while !src.is_char_boundary(k.min(src.len())) {
            k += 1;
        }
    }
    src.len()
}

fn plain(text: &str) -> Vec<Span> {
    vec![Span::Text(text.to_string(), Face::default())]
}

fn plain_text(spans: &[Span]) -> String {
    let text = |span: &Span| match span {
        Span::Text(text, _) => text.clone(),
        Span::Math(math) => math.clone(),
        Span::Break => " ".into(),
    };
    spans.iter().map(text).collect()
}

/// Writes the number `count` of a list at the `depth` from 1 among numbered lists, which is `1`, `a`, `i` and then `A`.
fn numeral(depth: usize, count: usize) -> String {
    match depth {
        2 => char::from(b'a' + ((count - 1) % 26) as u8).to_string(),
        3 => roman(count),
        4 => char::from(b'A' + ((count - 1) % 26) as u8).to_string(),
        _ => count.to_string(),
    }
}

fn roman(mut n: usize) -> String {
    let mut out = String::new();
    for (value, digits) in [(10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

fn superscript(n: usize) -> String {
    let digit = |c: char| {
        ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'][c.to_digit(10).unwrap_or(0) as usize]
    };
    n.to_string().chars().map(digit).collect()
}

/// The text that a command without arguments stands for, such as `…` for `\ldots`.
fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "\\%" => "%",
        "\\&" => "&",
        "\\$" => "$",
        "\\#" => "#",
        "\\_" => "_",
        "\\{" => "{",
        "\\}" => "}",
        "\\ldots" | "\\dots" | "\\textellipsis" => "\u{2026}",
        "\\LaTeX" => "LaTeX",
        "\\LaTeXe" => "LaTeX\u{2009}2\u{03b5}",
        "\\TeX" => "TeX",
        "\\S" => "\u{a7}",
        "\\P" => "\u{b6}",
        "\\copyright" => "\u{a9}",
        "\\dag" => "\u{2020}",
        "\\ddag" => "\u{2021}",
        "\\textbackslash" => "\\",
        "\\textasciitilde" => "~",
        "\\textbar" => "|",
        "\\textless" => "<",
        "\\textgreater" => ">",
        "\\textendash" => "\u{2013}",
        "\\textemdash" => "\u{2014}",
        "\\ss" => "\u{df}",
        "\\ae" => "\u{e6}",
        "\\AE" => "\u{c6}",
        "\\oe" => "\u{153}",
        "\\OE" => "\u{152}",
        "\\o" => "\u{f8}",
        "\\O" => "\u{d8}",
        "\\aa" => "\u{e5}",
        "\\AA" => "\u{c5}",
        "\\l" => "\u{142}",
        "\\L" => "\u{141}",
        "\\i" => "\u{131}",
        "\\/" | "\\@" | "\\-" | "\\!" | "\\centering" | "\\raggedright" | "\\raggedleft"
        | "\\newpage" | "\\clearpage" | "\\tableofcontents" | "\\smallskip" | "\\medskip"
        | "\\bigskip" | "\\vfill" | "\\protect" | "\\small" | "\\footnotesize" | "\\scriptsize"
        | "\\tiny" | "\\large" | "\\Large" | "\\LARGE" | "\\huge" | "\\Huge" | "\\normalsize"
        | "\\maketitle" | "\\par" | "\\indent" | "\\sloppy" | "\\hline" | "\\toprule"
        | "\\midrule" | "\\bottomrule" => "",
        _ => return None,
    })
}

/// The accent that a command such as `\'` or `\c` puts on its argument.
fn accent(name: &str) -> Option<char> {
    let accent = name.strip_prefix('\\')?;
    let mut chars = accent.chars();
    let c = chars.next()?;
    (chars.next().is_none() && "'`^\"~=.cvuHr".contains(c)).then_some(c)
}

/// `base` with the accent `accent` on its first letter, or `base` itself where no letter has one.
fn accented(accent: char, base: &str) -> String {
    let table: &[(&str, &str)] = match accent {
        '\'' => &[("aeiouyAEIOUYcnszCNSZ", "áéíóúýÁÉÍÓÚÝćńśźĆŃŚŹ")],
        '`' => &[("aeiouAEIOU", "àèìòùÀÈÌÒÙ")],
        '^' => &[("aeiouAEIOU", "âêîôûÂÊÎÔÛ")],
        '"' => &[("aeiouyAEIOUY", "äëïöüÿÄËÏÖÜŸ")],
        '~' => &[("anoANO", "ãñõÃÑÕ")],
        '=' => &[("aeiouAEIOU", "āēīōūĀĒĪŌŪ")],
        '.' => &[("zZeE", "żŻėĖ")],
        'c' => &[("cCsS", "çÇşŞ")],
        'v' => &[("cszrenCSZRNE", "čšžřěňČŠŽŘŇĚ")],
        'u' => &[("agAG", "ăğĂĞ")],
        'H' => &[("ouOU", "őűŐŰ")],
        'r' => &[("aAuU", "åÅůŮ")],
        _ => &[],
    };
    let base = base.trim().trim_start_matches('\\');
    let base = if base == "i" || base == "\\i" { "i" } else { base };
    let mut chars = base.chars();
    let Some(first) = chars.next() else { return String::new() };
    let found = table.iter().find_map(|(from, to)| {
        let k = from.chars().position(|c| c == first)?;
        to.chars().nth(k)
    });
    std::iter::once(found.unwrap_or(first)).chain(chars).collect()
}

/// Today's date as `\today` sets it, such as `December 3, 2026`.
fn today() -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    // Howard Hinnant's civil-from-days, for the proleptic Gregorian calendar.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{} {day}, {year}", MONTHS[(month - 1) as usize])
}

#[cfg(test)]
mod tests;
