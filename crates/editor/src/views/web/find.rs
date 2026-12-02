//! The find in a page.
//!
//! The editor calls `window.dedFind` with the query and a step, and the page answers with a message `found {…}`.
//! [`super::PAGE`] defines `dedFind` over a page's text, and a page such as the PDF viewer may define its own.

use serde_json::{Value, json};
use ui::page_find::{Found, MarkColors, PageFind, mark_colors};

/// The script that searches the page for the query of `page_find`.
///
/// A step of 0 is a new search, which lands on the first match at or after the middle of the window.
pub(crate) fn script(page_find: &PageFind, step: i8) -> String {
    let query = &page_find.bar.query;
    let marks = mark_colors();
    let query = json!({
        "colors": colors(marks),
        "query": query.text,
        "case": query.case,
        "word": query.word,
        "regex": query.regex,
        "step": step,
    });
    format!("window.dedFind?.({query});")
}

/// Writes the colors of the marks as CSS for the page.
fn colors(marks: MarkColors) -> Value {
    let css = |color: egui::Color32| format!("rgb({} {} {})", color.r(), color.g(), color.b());
    json!({
        "currentGround": css(marks.current_ground),
        "currentText": css(marks.current_text),
        "otherGround": css(marks.other_ground),
        "otherText": css(marks.other_text),
    })
}

/// Reads the count that a page reports as JSON, such as `{"total":12,"current":2}`.
///
/// A count that does not parse is none, so a page cannot break the bar by what it sends.
pub(crate) fn read_found(json: &str) -> Option<Found> {
    let value: Value = serde_json::from_str(json).ok()?;
    let current =
        value.get("current").and_then(Value::as_u64).and_then(|at| usize::try_from(at).ok());
    Some(Found {
        total: value.get("total")?.as_u64()?,
        current,
        searching: value.get("searching").and_then(Value::as_bool).unwrap_or(false),
        wrong: value.get("wrong").and_then(Value::as_str).map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_goes_to_the_page_as_a_string_whatever_it_holds() {
        let mut page_find = PageFind::default();
        page_find.bar.query.text = "\"); alert(1); (\"".into();
        page_find.bar.query.case = true;
        let script = script(&page_find, -1);
        assert!(script.starts_with("window.dedFind?.({"), "{script}");
        assert!(script.contains(r#""query":"\"); alert(1); (\"""#), "{script}");
        assert!(script.contains(r#""case":true"#) && script.contains(r#""step":-1"#), "{script}");
        assert!(script.contains(r#""currentGround":"rgb("#), "{script}");
    }

    #[test]
    fn a_count_that_the_page_reports_is_read_and_a_broken_one_is_not() {
        let found = read_found(r#"{"total":12,"current":2,"searching":false,"wrong":null}"#);
        assert_eq!(found, Some(Found { total: 12, current: Some(2), ..Found::default() }));
        let wrong = read_found(r#"{"total":0,"current":null,"wrong":"Not a regular expression"}"#);
        assert_eq!(
            wrong.and_then(|found| found.wrong).as_deref(),
            Some("Not a regular expression")
        );
        assert_eq!(read_found("12"), None);
        assert_eq!(read_found("{\"current\":1}"), None);
    }
}
