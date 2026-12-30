//! The links and headings of a Markdown text by their places in its source.

use std::ops::Range;
use std::sync::LazyLock;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, TextMergeWithOffset};

use regex::Regex;

use super::html;

/// Locates each link in Markdown source by its chars and gives its target.
///
/// The spans are in order and do not overlap.
///
/// - A link covers its whole source, such as `[the guide](guide.md)`, and so does the definition of a reference.
/// - An image leads to the link around it or else to its own source.
/// - Raw HTML and bare web addresses have the same links that a [`super::Document`] draws.
pub fn links(text: &str) -> Vec<(Range<usize>, String)> {
    let events =
        Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_GFM).into_offset_iter();
    let definitions = events.reference_definitions().iter();
    let mut found: Vec<(Range<usize>, String)> =
        definitions.map(|(_, def)| (def.span.clone(), def.dest.to_string())).collect();
    let mut html = html::Reader::default();
    // The link being read, from the byte that it starts at.
    let mut link = None::<(usize, String)>;
    let mut in_code = false;
    for (event, range) in TextMergeWithOffset::new(events) {
        let steps = match event {
            // A block of raw HTML is read whole, since a tag may span its lines.
            Event::Start(Tag::HtmlBlock) => html.steps_with_ranges(&text[range.clone()]),
            Event::InlineHtml(_) => html.steps_with_ranges(&text[range.clone()]),
            event => vec![(0..range.len(), html::Step::Event(event))],
        };
        for (within, step) in steps {
            let (start, end) = (range.start + within.start, range.start + within.end);
            match step {
                html::Step::Event(Event::Start(Tag::Link { dest_url, .. })) => {
                    link = Some((start, dest_url.into_string()));
                }
                html::Step::Event(Event::End(TagEnd::Link)) => {
                    found.extend(link.take().map(|(start, target)| (start..end, target)));
                }
                html::Step::Event(Event::Start(Tag::Image { dest_url, .. })) if link.is_none() => {
                    found.push((start..end, dest_url.into_string()));
                }
                html::Step::Event(Event::Start(Tag::CodeBlock(_))) => in_code = true,
                html::Step::Event(Event::End(TagEnd::CodeBlock)) => in_code = false,
                html::Step::Event(Event::Text(_)) if !in_code => {
                    let bare = addresses(&text[start..end]).into_iter();
                    found.extend(bare.map(|(at, to)| (start + at.start..start + at.end, to)));
                }
                _ => {}
            }
        }
    }
    found.retain(|(_, target)| !target.is_empty());
    found.sort_by_key(|(range, _)| range.start);
    // An image or an address in the words of a link is within the span of the link.
    let mut last_end = 0;
    found.retain(|(range, _)| {
        let apart = range.start >= last_end;
        last_end = last_end.max(range.end);
        apart
    });
    let (mut byte, mut char) = (0, 0);
    let mut char_at = |at: usize| {
        char += text[byte..at].chars().count();
        byte = at;
        char
    };
    found.into_iter().map(|(range, to)| (char_at(range.start)..char_at(range.end), to)).collect()
}

/// Lists the zero-based line of each heading by the name that GitHub links to it by.
///
/// The second of two headings with one title has a name that ends in `-1`.
pub fn headings(text: &str) -> Vec<(String, usize)> {
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut counts = std::collections::HashMap::<String, usize>::new();
    let mut title = None::<String>;
    for (event, range) in Parser::new_ext(text, Options::ENABLE_GFM).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { .. }) => title = Some(String::new()),
            Event::Text(words) | Event::Code(words) => {
                title.iter_mut().for_each(|title| title.push_str(&words));
            }
            Event::End(TagEnd::Heading(_)) => {
                let title = title.take().unwrap_or_default().to_lowercase().replace(' ', "-");
                let in_name = |c: &char| c.is_alphanumeric() || matches!(c, '-' | '_');
                let name: String = title.chars().filter(in_name).collect();
                let count = counts.entry(name.clone()).or_default();
                let line = text[..range.start].matches('\n').count();
                found.push((if *count == 0 { name } else { format!("{name}-{count}") }, line));
                *count += 1;
            }
            _ => {}
        }
    }
    found
}

/// Locates each bare web address by its bytes and gives its target.
///
/// An address starts with `http://`, `https://` or `www.` and does not start within a word. Punctuation at its end is
/// left out, and so is a closing bracket that the address does not open.
pub(super) fn addresses(text: &str) -> Vec<(Range<usize>, String)> {
    static ADDRESS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"\b(?:https?://[\w\[]|www\.\w+\.)[^\s<]*").ok());
    let address = |found: regex::Match<'_>| {
        let mut address = found.as_str();
        while let Some(last) = address.chars().next_back().filter(|&last| {
            let unopened = |open| address.matches(last).count() > address.matches(open).count();
            match last {
                ')' => unopened('('),
                ']' => unopened('['),
                _ => "?!.,:;*_~'\">".contains(last),
            }
        }) {
            address = &address[..address.len() - last.len_utf8()];
        }
        let scheme = if address.starts_with("www.") { "http://" } else { "" };
        (found.start()..found.start() + address.len(), format!("{scheme}{address}"))
    };
    ADDRESS.iter().flat_map(|regex| regex.find_iter(text)).map(address).collect()
}

#[cfg(test)]
mod tests {
    use super::{headings, links};

    fn found(text: &str) -> Vec<(String, String)> {
        let chars: Vec<char> = text.chars().collect();
        links(text).into_iter().map(|(range, to)| (chars[range].iter().collect(), to)).collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected.iter().map(|(span, to)| (span.to_string(), to.to_string())).collect()
    }

    #[test]
    fn a_link_is_found_by_its_chars_after_wide_ones() {
        let text = "Café [the *guide*](a.md) or <https://b.c>.\n\n| [x](d.md) |\n| --- |\n";
        let expected = [
            ("[the *guide*](a.md)", "a.md"),
            ("<https://b.c>", "https://b.c"),
            ("[x](d.md)", "d.md"),
        ];
        assert_eq!(found(text), pairs(&expected));
    }

    #[test]
    fn a_reference_and_its_definition_both_lead_to_the_target() {
        let expected = [("[guide][g]", "a.md"), ("[g]: a.md", "a.md")];
        assert_eq!(found("See [guide][g].\n\n[g]: a.md\n"), pairs(&expected));
    }

    #[test]
    fn an_image_leads_to_the_link_around_it_or_else_to_its_source() {
        let expected = [("![a](a.png)", "a.png"), ("[![b](b.png)](b.md)", "b.md")];
        assert_eq!(found("![a](a.png) [![b](b.png)](b.md)"), pairs(&expected));
        assert_eq!(
            found("![a ![b](b.png)](a.png)"),
            pairs(&[("![a ![b](b.png)](a.png)", "a.png")])
        );
    }

    #[test]
    fn raw_html_has_links_in_a_line_and_in_a_block() {
        let inline = "é <a href=\"a.md\">a</a>";
        assert_eq!(found(inline), pairs(&[("<a href=\"a.md\">a</a>", "a.md")]));
        let block =
            "<p>\n  é <a href=\"b.md\">\n  <img src=\"b.png\"></a>\n  <img src=\"c.png\">\n</p>\n";
        let expected = [
            ("<a href=\"b.md\">\n  <img src=\"b.png\"></a>", "b.md"),
            ("<img src=\"c.png\">", "c.png"),
        ];
        assert_eq!(found(block), pairs(&expected));
    }

    #[test]
    fn code_has_no_links() {
        assert_eq!(found("`[a](a.md) https://a.b`\n\n```\n[b](b.md) https://a.b\n```\n"), []);
    }

    #[test]
    fn a_bare_address_ends_before_punctuation_and_a_bracket_that_it_does_not_open() {
        let text = "é https://a.b/c_d, (http://e.f/g_(h)) **www.i.j** and https://k.l?m=1&n=2!";
        let expected = [
            ("https://a.b/c_d", "https://a.b/c_d"),
            ("http://e.f/g_(h)", "http://e.f/g_(h)"),
            ("www.i.j", "http://www.i.j"),
            ("https://k.l?m=1&n=2", "https://k.l?m=1&n=2"),
        ];
        assert_eq!(found(text), pairs(&expected));
        assert_eq!(found("xhttps://a.b https:// www.a http://"), []);
    }

    #[test]
    fn a_bare_address_in_a_links_words_leads_where_the_link_does() {
        let link = "[https://a.b](https://c.d)";
        assert_eq!(found(link), pairs(&[(link, "https://c.d")]));
    }

    #[test]
    fn a_heading_has_the_name_that_github_gives_it() {
        let text = "é\n\n# What's *new* in `v1.2`?\n\n## Notes\n\n## Notes\n\nSetext one\n---\n";
        let expected = [("whats-new-in-v12", 2), ("notes", 4), ("notes-1", 6), ("setext-one", 8)];
        assert_eq!(headings(text), expected.map(|(name, line)| (name.to_string(), line)));
    }
}
