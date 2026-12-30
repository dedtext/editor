//! Reads the raw HTML of a Markdown document as steps.
//!
//! Only the elements that READMEs use often have a meaning of their own:
//!
//! - `<img>` with `src`, `alt`, `width` and `height` is an image of the document, which loads as `![]()` does;
//! - `<br>` and `<hr>` are a hard break and a thematic break;
//! - `<p>`, `<div>`, `<center>` and `<h1>` to `<h6>` are blocks, aligned as their `align` says;
//! - `<video>` and `<audio>` are a clip that their `src` or their first `<source>` names, and their words are dropped;
//! - `<details>` and `<summary>` fold the parts between them under the summary;
//! - `<a href>`, `<b>`, `<strong>`, `<i>` and `<em>` are a link, strong text and emphasis, and `<u>` and `<ins>` are underlined;
//! - `<blockquote>` is a block quote;
//! - `<ul>`, `<ol>` and `<li>` are lists and their items, and in a `<dl>` a `<dt>` is strong and a `<dd>` is set in.
//!
//! Any other tag is dropped and its text kept, as a browser shows the text of an element that it does not know.
//! A comment is dropped, and so is the text of a `<script>` or a `<style>`.

use std::ops::Range;

use pulldown_cmark::{CowStr, Event, HeadingLevel, LinkType, Tag, TagEnd};

use crate::media::Media;

/// A length that an `<img>` gives for a side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Length {
    Points(f32),
    /// A share of the width of the row.
    Share(f32),
}

impl Length {
    /// Reads a length such as `300`, `300px` or `50%`.
    fn parse(value: &str) -> Option<Length> {
        let value = value.trim();
        let (number, share) = match value.strip_suffix('%') {
            Some(number) => (number, true),
            None => (value.strip_suffix("px").unwrap_or(value), false),
        };
        let number: f32 = number.trim().parse().ok().filter(|n: &f32| n.is_finite() && *n > 0.0)?;
        Some(if share { Length::Share(number / 100.0) } else { Length::Points(number) })
    }

    /// The points that it stands for in a row `room` points wide.
    pub(super) fn points(self, room: f32) -> f32 {
        match self {
            Length::Points(points) => points,
            Length::Share(share) => share * room,
        }
    }
}

/// A step of a document that an element of raw HTML stands for.
#[derive(Debug, PartialEq)]
pub(super) enum Step<'a> {
    /// The Markdown event that it stands for, such as strong text for `<b>`.
    Event(Event<'a>),
    /// White space between elements.
    Space,
    /// The width and height of the image whose events follow.
    Size(Option<Length>, Option<Length>),
    /// The kind of medium that the image whose events follow stands for.
    Media(Media),
    /// The start of a block named `name`.
    Block {
        name: &'static str,
        align: Option<egui::Align>,
    },
    /// The end of the innermost block named `name`.
    EndBlock(&'static str),
    /// The start of a fold.
    Details {
        open: bool,
    },
    /// The start and end of underlined text.
    Underline,
    EndUnderline,
    EndDetails,
    Summary,
    EndSummary,
}

/// The state of the reader between the HTML events of a document, such as an `<a>` that a later event closes.
#[derive(Default)]
pub(super) struct Reader {
    /// Whether each `<a>` that is open is a link.
    anchors: Vec<bool>,
    /// The depth of the `<script>` and `<style>` elements that are open.
    hidden: usize,
    /// The `<audio>` or `<video>` that is open, and whether a source of it was read.
    media: Option<(Media, bool)>,
}

impl Reader {
    /// Reads the raw HTML of one event or of a whole HTML block into steps.
    pub(super) fn steps(&mut self, html: &str) -> Vec<Step<'static>> {
        self.steps_with_ranges(html).into_iter().map(|(_, step)| step).collect()
    }

    /// Reads raw HTML into steps and the bytes that each step stands for.
    pub(super) fn steps_with_ranges(&mut self, html: &str) -> Vec<(Range<usize>, Step<'static>)> {
        let (mut found, mut steps) = (Vec::new(), Vec::new());
        let mut rest = html;
        while !rest.is_empty() {
            let start = html.len() - rest.len();
            let at = rest.find('<').unwrap_or(rest.len());
            if at > 0 {
                self.text(&rest[..at], &mut steps);
                found.extend(steps.drain(..).map(|step| (start..start + at, step)));
                rest = &rest[at..];
                continue;
            }
            if let Some(after) = rest.strip_prefix("<!--") {
                rest = after.find("-->").map_or("", |end| &after[end + 3..]);
                continue;
            }
            match tag(rest) {
                Some((element, length)) => {
                    self.element(element, &mut steps);
                    rest = &rest[length..];
                }
                None => {
                    self.text("<", &mut steps);
                    rest = &rest[1..];
                }
            }
            let end = html.len() - rest.len();
            found.extend(steps.drain(..).map(|step| (start..end, step)));
        }
        found
    }

    /// Whether an `<audio>` or a `<video>` is open.
    pub(super) fn in_media(&self) -> bool {
        self.media.is_some()
    }

    /// Adds the steps of the text between tags.
    fn text(&self, text: &str, steps: &mut Vec<Step<'static>>) {
        if self.hidden > 0 || self.media.is_some() || text.is_empty() {
            return;
        }
        let words: Vec<&str> = text.split_ascii_whitespace().collect();
        if words.is_empty() {
            steps.push(Step::Space);
            return;
        }
        if text.starts_with(|c: char| c.is_ascii_whitespace()) {
            steps.push(Step::Space);
        }
        let words = entities(&words.join(" "));
        steps.push(Step::Event(Event::Text(CowStr::from(words))));
        if text.ends_with(|c: char| c.is_ascii_whitespace()) {
            steps.push(Step::Space);
        }
    }

    /// Adds the steps that `element` stands for.
    fn element(&mut self, element: Element<'_>, steps: &mut Vec<Step<'static>>) {
        let Element { name, attributes, closing, void } = element;
        let attribute = |key: &str| {
            let found = attributes.iter().find(|(k, _)| k.eq_ignore_ascii_case(key));
            found.map(|(_, value)| entities(value))
        };
        let name = name.to_ascii_lowercase();
        if matches!(name.as_str(), "script" | "style") {
            self.hidden = if closing { self.hidden.saturating_sub(1) } else { self.hidden + 1 };
            return;
        }
        if self.hidden > 0 {
            return;
        }
        let source = || {
            let source = attribute("src")?.trim().to_string();
            (!source.is_empty()).then_some(source)
        };
        let medium =
            |media| Some(vec![Step::Media(media), start(image(source()?)), end(TagEnd::Image)]);
        let added: Vec<Step<'static>> = match (name.as_str(), closing) {
            ("audio" | "video", false) => {
                let media = match name.as_str() {
                    "audio" => Media::Audio,
                    _ => Media::Video,
                };
                let added = medium(media);
                if !void {
                    self.media = Some((media, added.is_some()));
                }
                added.unwrap_or_default()
            }
            ("audio" | "video", true) => {
                self.media = None;
                Vec::new()
            }
            ("source", false) => match self.media {
                Some((media, false)) => {
                    let added = medium(media);
                    self.media = Some((media, added.is_some()));
                    added.unwrap_or_default()
                }
                _ => Vec::new(),
            },
            ("img", false) => {
                let Some(source) = source() else { return };
                let length = |key| attribute(key).as_deref().and_then(Length::parse);
                let mut steps =
                    vec![Step::Size(length("width"), length("height")), start(image(source))];
                if let Some(alt) = attribute("alt").filter(|alt| !alt.is_empty()) {
                    steps.push(Step::Event(Event::Text(CowStr::from(alt))));
                }
                steps.push(end(TagEnd::Image));
                steps
            }
            ("br", _) => vec![Step::Event(Event::HardBreak)],
            ("hr", false) => vec![Step::Event(Event::Rule)],
            ("b" | "strong", false) => vec![start(Tag::Strong)],
            ("b" | "strong", true) => vec![end(TagEnd::Strong)],
            ("i" | "em", false) => vec![start(Tag::Emphasis)],
            ("i" | "em", true) => vec![end(TagEnd::Emphasis)],
            ("a", false) => {
                let target = attribute("href");
                self.anchors.push(target.is_some());
                target.map(|target| start(link(target))).into_iter().collect()
            }
            ("a", true) if self.anchors.pop() == Some(true) => {
                vec![end(TagEnd::Link)]
            }
            ("u" | "ins", false) => vec![Step::Underline],
            ("u" | "ins", true) => vec![Step::EndUnderline],
            ("blockquote", false) => vec![start(Tag::BlockQuote(None))],
            ("blockquote", true) => vec![end(TagEnd::BlockQuote(None))],
            ("ul", false) => vec![start(Tag::List(None))],
            ("ul", true) => vec![end(TagEnd::List(false))],
            ("ol", false) => {
                let first = attribute("start").and_then(|first| first.trim().parse().ok());
                vec![start(Tag::List(Some(first.unwrap_or(1))))]
            }
            ("ol", true) => vec![end(TagEnd::List(true))],
            ("li", false) => vec![start(Tag::Item)],
            ("li", true) => vec![end(TagEnd::Item)],
            // A term is a strong paragraph, and its description is set in as a list without bullets is.
            ("dt", false) => {
                vec![Step::Block { name: "dt", align: None }, start(Tag::Strong)]
            }
            ("dt", true) => vec![end(TagEnd::Strong), Step::EndBlock("dt")],
            ("dd", false) => {
                vec![start(Tag::List(None)), Step::Block { name: "dd", align: None }]
            }
            ("dd", true) => vec![Step::EndBlock("dd"), end(TagEnd::List(false))],
            ("p" | "div" | "center" | "dl", false) => {
                let name = block_name(&name);
                let align = if name == "center" { Some(egui::Align::Center) } else { None };
                let align = align.or_else(|| attribute("align").as_deref().and_then(aligned));
                vec![Step::Block { name, align }]
            }
            ("p" | "div" | "center" | "dl", true) => vec![Step::EndBlock(block_name(&name))],
            ("details", false) => vec![Step::Details { open: attribute("open").is_some() }],
            ("details", true) => vec![Step::EndDetails],
            ("summary", false) => vec![Step::Summary],
            ("summary", true) => vec![Step::EndSummary],
            (_, false) if let Some(level) = heading_level(&name) => {
                let align = attribute("align").as_deref().and_then(aligned);
                let heading =
                    Tag::Heading { level, id: None, classes: Vec::new(), attrs: Vec::new() };
                vec![Step::Block { name: block_name(&name), align }, start(heading)]
            }
            (_, true) if let Some(level) = heading_level(&name) => {
                vec![end(TagEnd::Heading(level)), Step::EndBlock(block_name(&name))]
            }
            _ => Vec::new(),
        };
        steps.extend(added);
    }
}

fn start(tag: Tag<'static>) -> Step<'static> {
    Step::Event(Event::Start(tag))
}

fn end(tag: TagEnd) -> Step<'static> {
    Step::Event(Event::End(tag))
}

fn image(source: String) -> Tag<'static> {
    let (title, id) = (CowStr::from(""), CowStr::from(""));
    Tag::Image { link_type: LinkType::Inline, dest_url: CowStr::from(source), title, id }
}

fn link(target: String) -> Tag<'static> {
    let (title, id) = (CowStr::from(""), CowStr::from(""));
    Tag::Link { link_type: LinkType::Inline, dest_url: CowStr::from(target), title, id }
}

/// Finds the first `<audio>` or `<video>` of `html` that names a source, and the address of that source.
pub fn first_media(html: &str) -> Option<(Media, String)> {
    let mut media = None;
    for step in Reader::default().steps(html) {
        match step {
            Step::Media(found) => media = Some(found),
            Step::Event(Event::Start(Tag::Image { dest_url, .. })) if let Some(found) = media => {
                return Some((found, dest_url.into_string()));
            }
            _ => {}
        }
    }
    None
}

/// A tag as written.
struct Element<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, &'a str)>,
    closing: bool,
    /// Whether it closes itself, as `<video src="a.mp4"/>` does.
    void: bool,
}

/// Reads the tag that `text` starts with and the bytes that it takes.
///
/// A declaration such as `<!DOCTYPE html>` reads as a tag without a name, which means nothing.
fn tag(text: &str) -> Option<(Element<'_>, usize)> {
    let bytes = text.as_bytes();
    let mut at = 1;
    let closing = bytes.get(at) == Some(&b'/');
    at += usize::from(closing);
    if matches!(bytes.get(at), Some(b'!' | b'?')) {
        let end = text.find('>')?;
        let element = Element { name: "", attributes: Vec::new(), closing, void: false };
        return Some((element, end + 1));
    }
    let name_end = at + text[at..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))?;
    if name_end == at || !bytes[at].is_ascii_alphabetic() {
        return None;
    }
    let name = &text[at..name_end];
    at = name_end;
    let mut attributes = Vec::new();
    let mut void = false;
    let skip = |at: usize| text.len() - text[at..].trim_start().len();
    loop {
        at = skip(at);
        match bytes.get(at)? {
            b'>' => return Some((Element { name, attributes, closing, void }, at + 1)),
            b'/' => {
                at += 1;
                void = bytes.get(at) == Some(&b'>');
            }
            _ => {
                let key_end =
                    at + text[at..].find(|c: char| c.is_ascii_whitespace() || "=>/".contains(c))?;
                if key_end == at {
                    return None;
                }
                let key = &text[at..key_end];
                at = skip(key_end);
                if bytes.get(at) != Some(&b'=') {
                    attributes.push((key, ""));
                    continue;
                }
                at = skip(at + 1);
                let value = match bytes.get(at)? {
                    quote @ (b'"' | b'\'') => {
                        let end = at + 1 + text[at + 1..].find(*quote as char)?;
                        let value = &text[at + 1..end];
                        at = end + 1;
                        value
                    }
                    _ => {
                        let end = at
                            + text[at..]
                                .find(|c: char| c.is_ascii_whitespace() || c == '>')
                                .unwrap_or(text.len() - at);
                        let value = &text[at..end];
                        at = end;
                        value
                    }
                };
                attributes.push((key, value));
            }
        }
    }
}

/// Interns the name of a block element, so that a `Step::EndBlock` matches the block that it ends.
fn block_name(name: &str) -> &'static str {
    ["p", "div", "center", "dl", "dt", "dd", "h1", "h2", "h3", "h4", "h5", "h6"]
        .into_iter()
        .find(|known| *known == name)
        .unwrap_or("p")
}

fn heading_level(name: &str) -> Option<HeadingLevel> {
    Some(match name {
        "h1" => HeadingLevel::H1,
        "h2" => HeadingLevel::H2,
        "h3" => HeadingLevel::H3,
        "h4" => HeadingLevel::H4,
        "h5" => HeadingLevel::H5,
        "h6" => HeadingLevel::H6,
        _ => return None,
    })
}

/// The alignment that an `align` attribute names.
fn aligned(value: &str) -> Option<egui::Align> {
    match value.trim().to_ascii_lowercase().as_str() {
        "center" | "middle" => Some(egui::Align::Center),
        "right" => Some(egui::Align::Max),
        "left" | "justify" => Some(egui::Align::Min),
        _ => None,
    }
}

/// `text` with its character references decoded, such as `&amp;` and `&#169;`.
fn entities(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        decoded.push_str(&rest[..at]);
        rest = &rest[at..];
        let reference = rest.find(';').filter(|&end| end <= 10).and_then(|end| {
            let name = &rest[1..end];
            let char = match name.strip_prefix('#') {
                Some(number) => match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok().and_then(char::from_u32),
                    None => number.parse().ok().and_then(char::from_u32),
                },
                None => match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some('\u{a0}'),
                    "copy" => Some('©'),
                    "mdash" => Some('—'),
                    "ndash" => Some('–'),
                    "middot" => Some('·'),
                    "hellip" => Some('…'),
                    _ => None,
                },
            };
            char.map(|char| (char, end + 1))
        });
        match reference {
            Some((char, length)) => {
                decoded.push(char);
                rest = &rest[length..];
            }
            None => {
                decoded.push('&');
                rest = &rest[1..];
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(words: &str) -> Step<'static> {
        Step::Event(Event::Text(CowStr::from(words.to_string())))
    }

    #[test]
    fn an_img_is_its_size_and_an_image_with_its_alt_text() {
        let steps =
            Reader::default().steps(r#"<img src="a&amp;b.png" alt="Logo" width="300" height=50%>"#);
        let expected = vec![
            Step::Size(Some(Length::Points(300.0)), Some(Length::Share(0.5))),
            start(image("a&b.png".to_string())),
            text("Logo"),
            end(TagEnd::Image),
        ];
        assert_eq!(steps, expected);
    }

    #[test]
    fn a_video_is_its_first_source_and_the_words_inside_it_are_dropped() {
        let html = "<video controls>\n <source src=\"a.webm\" type=\"video/webm\">\n \
            <source src=\"a.mp4\">\n Your browser does not support video.\n</video> after";
        let steps = Reader::default().steps(html);
        assert_eq!(steps[0], Step::Media(Media::Video));
        assert!(
            matches!(&steps[1], Step::Event(Event::Start(Tag::Image { dest_url, .. })) if &**dest_url == "a.webm")
        );
        assert_eq!(steps[2], end(TagEnd::Image));
        assert_eq!(steps[3..], [Step::Space, text("after")]);
    }

    #[test]
    fn an_audio_with_its_own_source_or_closed_in_its_tag_keeps_the_words_after_it() {
        let steps =
            Reader::default().steps("<audio src='a.mp3'/> then <video src=b.mp4></video> end");
        let media: Vec<_> = steps.iter().filter(|step| matches!(step, Step::Media(_))).collect();
        assert_eq!(media, [&Step::Media(Media::Audio), &Step::Media(Media::Video)]);
        assert!(steps.contains(&text("then")) && steps.contains(&text("end")), "{steps:?}");
    }

    #[test]
    fn the_first_media_of_an_output_is_found_in_its_html() {
        let audio = "<audio  controls=\"controls\" >\n<source src=\"data:audio/x-wav;base64,UklG\" \
            type=\"audio/x-wav\" />\nYour browser does not support the audio element.\n</audio>";
        let found = first_media(audio);
        assert_eq!(found, Some((Media::Audio, "data:audio/x-wav;base64,UklG".to_string())));
        assert_eq!(first_media("<video controls></video><img src=a.png>"), None);
        assert_eq!(first_media("<table><tr><td>1</td></tr></table>"), None);
    }

    #[test]
    fn an_img_without_a_source_is_dropped() {
        assert_eq!(Reader::default().steps(r#"<img alt="x"> <img src="">"#), vec![Step::Space]);
    }

    #[test]
    fn a_block_spans_lines_and_its_white_space_collapses() {
        let html = "<p align=\"center\">\n  <img\n    src='a.png'>\n  Some   <b>bold</b>\n</p>\n";
        let steps = Reader::default().steps(html);
        assert_eq!(steps[0], Step::Block { name: "p", align: Some(egui::Align::Center) });
        assert_eq!(steps[1], Step::Space);
        assert!(steps.contains(&text("Some")));
        assert!(steps.contains(&start(Tag::Strong)));
        assert_eq!(steps[steps.len() - 2], Step::EndBlock("p"));
    }

    #[test]
    fn comments_scripts_and_unknown_tags_are_dropped_and_their_text_is_kept() {
        let html = "<!-- note\n--><span>kept</span><script>gone()</script><!DOCTYPE html>";
        assert_eq!(Reader::default().steps(html), vec![text("kept")]);
    }

    #[test]
    fn an_anchor_without_an_href_does_not_end_the_link_around_it() {
        let mut reader = Reader::default();
        let mut steps = reader.steps(r#"<a href="https://example.com">"#);
        for html in [r#"<a name="top">"#, "</a>", "</a>"] {
            steps.extend(reader.steps(html));
        }
        let ends = steps.iter().filter(|s| **s == end(TagEnd::Link));
        assert_eq!((steps.len(), ends.count()), (2, 1));
    }

    #[test]
    fn details_starts_open_only_where_it_says_so() {
        let steps =
            Reader::default().steps("<details open><summary>More</summary></details><details>");
        assert_eq!(steps[0], Step::Details { open: true });
        assert_eq!(steps[1..4], [Step::Summary, text("More"), Step::EndSummary]);
        assert_eq!(steps[4..], [Step::EndDetails, Step::Details { open: false }]);
    }

    #[test]
    fn a_lone_angle_bracket_is_text() {
        assert_eq!(
            Reader::default().steps("a < b"),
            vec![text("a"), Step::Space, text("<"), Step::Space, text("b")]
        );
    }

    #[test]
    fn character_references_decode_and_unknown_ones_stay() {
        assert_eq!(entities("&lt;a&gt; &#169; &#x41; &bogus; & x"), "<a> © A &bogus; & x");
    }

    #[test]
    fn a_length_is_points_or_a_share() {
        assert_eq!(Length::parse("300px"), Some(Length::Points(300.0)));
        assert_eq!(Length::parse(" 25% "), Some(Length::Share(0.25)));
        assert_eq!(Length::parse("10em"), None);
        assert_eq!(Length::parse("-3"), None);
    }
}
