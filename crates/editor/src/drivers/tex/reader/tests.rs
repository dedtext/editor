use super::*;
use crate::media::images::testing::png;
use crate::testing::{draw_until, frames, image_sizes, opened, opened_in, window};
use crate::window::On;

fn text(text: &str) -> Span {
    Span::Text(text.to_string(), Face::default())
}

fn faced(text: &str, face: Face) -> Span {
    Span::Text(text.to_string(), face)
}

fn math(math: &str) -> Span {
    Span::Math(math.to_string())
}

fn paragraph(words: &str, indent: bool) -> Block {
    Block::Paragraph { spans: vec![text(words)], indent }
}

fn item(depth: usize, mark: &str, words: &str) -> Block {
    Block::Item { depth, mark: vec![text(mark)], spans: vec![text(words)] }
}

/// Extracts the spans of the paragraph that `read` starts with, panicking where it starts with another block.
fn first_spans(read: &[Block]) -> &[Span] {
    let Block::Paragraph { spans, .. } = &read[0] else { panic!("{read:?}") };
    spans
}

fn body(source: &str) -> Vec<Block> {
    blocks(&format!(
        "\\documentclass{{article}}\n\\begin{{document}}\n{source}\n\\end{{document}}\n"
    ))
}

#[test]
fn a_blank_line_parts_paragraphs_and_a_paragraph_after_a_heading_is_not_set_in() {
    let read = body("\\section{Intro}\nOne\nline.\n\nTwo.\n");
    let heading = Block::Heading { level: 1, number: Some("1".into()), spans: vec![text("Intro")] };
    assert_eq!(read, [heading, paragraph("One line.", false), paragraph("Two.", true)]);
}

#[test]
fn sections_are_numbered_by_depth_and_a_starred_one_is_not() {
    let read = body("\\section{A}\\subsection{B}\\subsection*{C}\\section{D}\\subsection{E}");
    let numbers: Vec<_> = (read.iter())
        .filter_map(|block| match block {
            Block::Heading { number, .. } => Some(number.clone()),
            _ => None,
        })
        .collect();
    let expected = [Some("1"), Some("1.1"), None, Some("2"), Some("2.1")];
    assert_eq!(numbers, expected.map(|n| n.map(String::from)));
}

#[test]
fn a_reference_before_its_label_reads_the_number_of_what_it_labels() {
    let read = body(
        "See \\ref{sec:b} and \\eqref{eq:e}.\n\\section{A}\\section{B}\\label{sec:b}\n\\begin{equation}x \\label{eq:e}\\end{equation}",
    );
    assert_eq!(first_spans(&read), &[text("See 2 and (1).")]);
    assert!(
        read.contains(&Block::Display { math: "x".into(), number: Some("1".into()) }),
        "{read:?}"
    );
}

#[test]
fn inline_math_keeps_its_source_with_the_preambles_macros_expanded() {
    let read = blocks(
        "\\newcommand{\\R}{\\mathbb{R}}\n\\begin{document}\nOn $\\R^2$ and \\(x\\).\n\\end{document}",
    );
    assert_eq!(
        first_spans(&read),
        &[text("On "), math("{\\mathbb{R}}^2"), text(" and "), math("x"), text(".")]
    );
}

#[test]
fn a_display_ends_its_paragraph_and_the_text_after_it_goes_on_without_an_indent() {
    let read = body("Before\n\\[ a \\]\nafter.");
    assert_eq!(
        read,
        [
            paragraph("Before", false),
            Block::Display { math: "a".into(), number: None },
            paragraph("after.", false),
        ]
    );
}

#[test]
fn an_align_of_several_rows_is_not_numbered_and_is_typeset_as_aligned() {
    let read = body("\\begin{align}\na &= b \\\\\n&= c\n\\end{align}");
    let Block::Display { math, number } = &read[0] else { panic!("{read:?}") };
    assert!(math.starts_with("\\begin{aligned}") && number.is_none(), "{math} {number:?}");
}

#[test]
fn emphasis_bold_and_typewriter_text_are_faces_of_their_runs() {
    let read = body("\\emph{a} \\textbf{b} \\texttt{c} {\\bf d}");
    let Block::Paragraph { spans, .. } = &read[0] else { panic!("{read:?}") };
    let slanted = Face { slanted: true, ..Face::default() };
    let strong = Face { strong: true, ..Face::default() };
    let mono = Face { mono: true, ..Face::default() };
    let expected = [
        faced("a", slanted),
        text(" "),
        faced("b", strong),
        text(" "),
        faced("c", mono),
        text(" "),
        faced("d", strong),
    ];
    assert_eq!(spans, &expected);
}

#[test]
fn quotes_dashes_ties_and_accents_become_their_characters() {
    let read = body("``a'' -- b --- c~d \\'e \\\"{o} 100\\%");
    assert_eq!(
        first_spans(&read),
        &[text("\u{201c}a\u{201d} \u{2013} b \u{2014} c\u{a0}d é ö 100%")]
    );
}

#[test]
fn a_command_that_is_not_known_keeps_the_text_of_its_arguments() {
    assert_eq!(first_spans(&body("\\SI{3}{m} and \\vspace{1em}more")), &[text("3 m and more")]);
}

#[test]
fn a_comment_is_dropped_except_in_verbatim_text() {
    let read = body("Kept % dropped\n\\begin{verbatim}\n50% off\n\\end{verbatim}");
    assert_eq!(read, [paragraph("Kept", false), Block::Verbatim("50% off".into())]);
}

#[test]
fn the_items_of_nested_lists_carry_their_marks_and_depths() {
    let read = body(
        "\\begin{enumerate}\n\\item One\n\\begin{itemize}\\item Sub\\end{itemize}\n\\item Two\n\\end{enumerate}",
    );
    assert_eq!(read, [item(0, "1.", "One"), item(1, "\u{2022}", "Sub"), item(0, "2.", "Two"),]);
}

#[test]
fn maketitle_sets_the_title_the_authors_on_one_line_and_the_date() {
    let read = blocks(
        "\\title{T}\\author{A \\and B}\\date{D}\n\\begin{document}\\maketitle\\end{document}",
    );
    assert_eq!(
        read,
        [
            Block::Title(vec![text("T")]),
            Block::Byline(vec![text("A"), text("\u{2003}\u{2003}"), text("B")]),
            Block::Byline(vec![text("D")]),
        ]
    );
}

#[test]
fn a_theorem_is_numbered_with_a_strong_head_and_a_slanted_body() {
    let read = body("\\begin{theorem}True.\\end{theorem}");
    let Block::Paragraph { spans, .. } = &read[0] else { panic!("{read:?}") };
    let strong = Face { strong: true, ..Face::default() };
    let slanted = Face { slanted: true, ..Face::default() };
    assert_eq!(spans, &[faced("Theorem 1", strong), faced(". ", strong), faced("True.", slanted)]);
}

#[test]
fn a_footnote_leaves_its_mark_and_is_set_at_the_end() {
    let read = body("Text.\\footnote{A note.} More.");
    assert_eq!(
        read,
        [
            paragraph("Text.\u{b9} More.", false),
            Block::Note(vec![text("\u{b9}\u{2002}"), text("A note.")]),
        ]
    );
}

#[test]
fn a_citation_reads_the_number_of_its_source_in_the_bibliography() {
    let read = body(
        "As \\cite{knuth} shows.\n\\begin{thebibliography}{9}\\bibitem{knuth} D. Knuth.\\end{thebibliography}",
    );
    assert_eq!(first_spans(&read), &[text("As [1] shows.")]);
    assert!(read.contains(&item(0, "[1]", "D. Knuth.")), "{read:?}");
}

#[test]
fn a_tabular_is_set_as_columns_of_plain_text() {
    let read =
        body("\\begin{tabular}{lr}\n\\hline\nName & Fee \\\\\nLong name & 5 \\\\\n\\end{tabular}");
    assert_eq!(read, [Block::Verbatim("Name       Fee\nLong name  5".into())]);
}

#[test]
fn a_macro_that_names_itself_ends_without_overflowing() {
    let read = blocks("\\newcommand{\\loop}{\\loop x}\n\\begin{document}\\loop\\end{document}");
    assert!(matches!(&read[..], [Block::Paragraph { .. }]), "{read:?}");
}

#[test]
fn a_graphic_is_a_block_of_its_own_at_the_width_that_its_options_give() {
    let read = body(
        "See this.\n\\begin{figure}\n\\centering\n\\includegraphics[width=0.5\\linewidth]{plot}\n\\caption{A plot.}\n\\end{figure}\n",
    );
    assert_eq!(read[0], paragraph("See this.", false));
    assert_eq!(read[1], Block::Graphic { source: "plot".into(), extent: Extent::Column(0.5) });
    assert!(
        matches!(&read[2], Block::Caption(spans) if spans[0] == text("Figure 1: ")),
        "{read:?}"
    );
}

#[test]
fn a_graphics_width_is_a_share_of_the_column_or_a_length_and_a_width_wins_over_a_height() {
    assert_eq!(extent(""), Extent::Natural);
    assert_eq!(extent("width=\\textwidth"), Extent::Column(1.0));
    assert_eq!(extent("width=.8\\columnwidth, keepaspectratio"), Extent::Column(0.8));
    assert_eq!(extent("width=2in"), Extent::Width(2.0 * 72.27));
    assert_eq!(extent("height=10pt,width=5pt"), Extent::Width(5.0));
    assert_eq!(extent("width=5pt,height=10pt"), Extent::Width(5.0));
    assert_eq!(extent("height=1pc"), Extent::Height(12.0));
    assert_eq!(extent("scale=0.4"), Extent::Scale(0.4));
    assert_eq!(extent("width=3furlongs"), Extent::Natural);
}

#[test]
fn the_graphics_path_lists_its_folders_in_order() {
    let text = "\\usepackage{graphicx}\n\\graphicspath{ {figures/}{./art/} }\n";
    assert_eq!(graphics_folders(text), ["figures/", "./art/"]);
    assert!(graphics_folders("\\begin{document}\\end{document}").is_empty());
}

#[test]
fn a_floats_placement_is_not_read_as_text() {
    let read = body(
        "\\begin{figure}[htbp]\n\\caption{A plot.}\n\\end{figure}\n\\begin{table*}[t]\n\\caption{Rates.}\n\\end{table*}\n",
    );
    let words = format!("{read:?}");
    assert!(!words.contains("htbp") && !words.contains("[t]"), "{words}");
    assert!(words.contains("Figure 1: ") && words.contains("Table 1: "), "{words}");
}

#[test]
fn a_click_on_a_link_to_a_file_in_a_preview_opens_the_file_and_one_to_a_missing_file_says_so() {
    use crate::window::Command;
    let notes = "Read [the rates](docs/rates.md) or [the fees](fees.md) first.\n";
    let (screen, mut app) =
        opened_in("link", &[("notes.md", notes), ("docs/rates.md", "# Rates\n")], "notes.md");
    app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
    let shot = frames(&screen, &mut app, vec![Vec::new()]);
    let (galley, at) = (shot.shapes.iter())
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("Read") => {
                Some((t.galley.clone(), t.pos))
            }
            _ => None,
        })
        .expect("the paragraph");
    let on = |char| at + galley.pos_from_cursor(egui::text::CCursor::new(char)).center().to_vec2();
    frames(&screen, &mut app, ui::testing::click_frames(on(25)).to_vec());
    draw_until(&screen, &mut app, |shot| shot.starts("Could not open"));
    frames(&screen, &mut app, ui::testing::click_frames(on(7)).to_vec());
    assert!(app.tabs.tab(&app.at("docs/rates.md")).is_some(), "the linked file did not open");
}

#[test]
fn a_tex_files_paper_finds_its_graphics_in_the_graphics_path_and_frames_the_name_of_a_pdf() {
    use crate::window::Command;
    let source = "\\documentclass{article}\n\\graphicspath{{figs/}}\n\\begin{document}\n\\includegraphics[width=\\linewidth]{plot}\n\n\\includegraphics{diagram}\n\\end{document}\n";
    let (screen, mut app) =
        window("graphics", &[("paper.tex", source), ("diagram.pdf", "%PDF-1.7\n")]);
    std::fs::create_dir_all(app.root().join("figs")).unwrap();
    std::fs::write(app.root().join("figs/plot.png"), png(60, 20)).unwrap();
    opened(&screen, &mut app, "paper.tex");
    app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
    draw_until(&screen, &mut app, |shot| image_sizes(shot).len() == 1 && shot.has("diagram"));
    let plot = image_sizes(&frames(&screen, &mut app, vec![Vec::new()]))[0];
    assert!(plot.x > 300.0 && (plot.x / plot.y - 3.0).abs() < 0.01, "{plot:?}");
}

#[test]
fn each_block_starts_on_the_source_line_of_its_first_char_after_the_preamble_and_through_a_macro() {
    let text = "\\documentclass{article}\n\\newcommand{\\hi}{Hello}\n\\begin{document}\n\\section{One}\n\n\
                First words\nand more.\n\n% a comment\n\\hi{} again.\n\\[x^2\\]\n\\end{document}\n";
    let (blocks, lines) = lined(text);
    let heading = blocks.iter().position(|b| matches!(b, Block::Heading { .. })).unwrap();
    let display = blocks.iter().position(|b| matches!(b, Block::Display { .. })).unwrap();
    assert_eq!(
        (lines[heading], lines[heading + 1], lines[heading + 2], lines[display]),
        (3, 5, 9, 10)
    );
}
