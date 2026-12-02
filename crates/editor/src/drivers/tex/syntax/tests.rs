use std::ops::Range;

use super::*;

/// Lists the lines and math of each equation of `text`.
fn found(text: &str) -> Vec<(Range<usize>, Result<String, String>)> {
    equations(text).into_iter().map(|e| (e.lines, e.math)).collect()
}

fn ok(lines: Range<usize>, math: &str) -> (Range<usize>, Result<String, String>) {
    (lines, Ok(math.to_string()))
}

#[test]
fn a_display_is_found_between_brackets_or_doubled_dollars_and_inline_math_is_not() {
    let text = "Let $x$ be\n\\[\n  x^2\n\\]\nand $$y$$ too.\n";
    assert_eq!(found(text), [ok(1..4, "x^2"), ok(4..5, "y")]);
}

#[test]
fn a_math_environment_keeps_its_body_and_an_align_becomes_aligned() {
    let text = concat!(
        "\\begin{equation}\n  a = b \\label{eq:a}\n\\end{equation}\n",
        "\\begin{align*}\n  a &= b \\nonumber \\\\\n  &= c\n\\end{align*}\n",
        "\\begin{gather}\nx \\tag{1}\n\\end{gather}\n",
        "\\begin{itemize}\n\\item no\n\\end{itemize}\n",
    );
    assert_eq!(
        found(text),
        [
            ok(0..3, "a = b"),
            ok(3..7, "\\begin{aligned}a &= b  \\\\\n  &= c\\end{aligned}"),
            ok(7..10, "\\begin{gathered}x\\end{gathered}"),
        ]
    );
}

#[test]
fn a_delimiter_in_a_comment_or_escaped_opens_no_equation() {
    let text = "% \\[ not math\nIt costs \\$5 and \\$\\$6.\n100\\% \\[ z \\]\n";
    assert_eq!(found(text), [ok(2..3, "z")]);
}

#[test]
fn text_that_is_not_ascii_before_an_escape_is_passed_over_whole() {
    assert_eq!(found("é\\é \\[ é \\]\n"), [ok(0..1, "é")]);
}

#[test]
fn an_equation_left_open_is_not_found() {
    assert!(found("\\[\n x\n").is_empty());
}

#[test]
fn the_preambles_macros_are_expanded_in_a_group_each() {
    let text = concat!(
        "\\newcommand{\\R}{\\mathbb{R}} % reals\n",
        "\\newcommand\\abs[1]{\\left| #1 \\right|}\n",
        "\\newcommand{\\pair}[2][0]{(#1, #2)}\n",
        "\\DeclareMathOperator{\\tr}{tr}\n",
        "\\def\\eps{\\varepsilon}\n",
        "\\begin{document}\n",
        "\\[ \\R^2 \\abs{x} \\pair{y} \\pair[1]{z} \\tr A \\eps \\Rel \\]\n",
    );
    let math = concat!(
        "{\\mathbb{R}}^2 {\\left| x \\right|} {(0, y)} {(1, z)} {\\operatorname{tr}} A ",
        "{\\varepsilon} \\Rel"
    );
    assert_eq!(found(text), [ok(6..7, math)]);
}

#[test]
fn a_macro_redefined_later_takes_its_last_definition_and_one_inside_another_expands() {
    let text = concat!(
        "\\newcommand{\\v}{a}\n\\renewcommand{\\v}{b}\n\\newcommand{\\w}{\\v\\v}\n",
        "\\begin{document}\n\\[\\w\\]\n",
    );
    assert_eq!(found(text), [ok(4..5, "{{b}{b}}")]);
}

#[test]
fn a_macro_that_names_itself_ends_in_an_error() {
    let text = "\\def\\a{\\a x}\n\\begin{document}\n\\[\\a\\]\n";
    let [(_, math)] = &found(text)[..] else { panic!("one equation") };
    assert!(math.as_ref().is_err_and(|why| why.contains("expands")), "{math:?}");
}

#[test]
fn an_environment_whose_brace_is_not_closed_opens_no_equation() {
    assert_eq!(found("\\begin{equation"), []);
    assert_eq!(opener("\\begin{align*"), None);
}
