use crate::theme::{self, Theme, theme};
use egui::text::{LayoutJob, LayoutSection, TextFormat};
use egui::{Color32, FontFamily, FontId, Label, Response, Ui, Widget};

/// Whether `family` is monospaced, the face of code.
fn mono(family: &FontFamily) -> bool {
    *family == FontFamily::Monospace || *family == theme::mono_semibold()
}

/// Appends `text` to `job`, in the monospaced face of `format`'s weight where it is code.
pub(crate) fn append(job: &mut LayoutJob, text: &str, format: TextFormat, code: bool) {
    let FontId { size, family } = format.font_id.clone();
    let family = match (code, family == theme::semibold()) {
        (true, true) => theme::mono_semibold(),
        (true, false) => FontFamily::Monospace,
        (false, _) => family,
    };
    // A section of its own, where `LayoutJob::append` would join it to a section of the same format before it.
    let start = job.text.len();
    job.text.push_str(text);
    let format = TextFormat { font_id: FontId::new(size, family), ..format };
    job.sections.push(LayoutSection {
        leading_space: 0.0,
        wrap_indent: 0.0,
        byte_range: start.into()..job.text.len().into(),
        format,
    });
}

/// `text` with each span between backticks set in the monospaced face of the same weight.
pub(crate) fn coded(text: &str, font: FontId, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut add = |part: &str, code| {
        if !part.is_empty() {
            append(&mut job, part, TextFormat::simple(font.clone(), color), code);
        }
    };
    let mut rest = text;
    while let Some(open) = rest.find('`')
        && let Some(close) = rest[open + 1..].find('`')
    {
        let end = open + close + 2;
        add(&rest[..open], false);
        // Each backtick is a section of its own, so that `stepped` can tone it apart from the code between.
        add("`", true);
        add(&rest[open + 1..end - 1], true);
        add("`", true);
        rest = &rest[end..];
    }
    add(rest, false);
    job
}

/// Tones the code of `job`.
///
/// - Each backtick is in `subtle`.
/// - Code among `muted` words is in `text`, one step of contrast up.
pub(crate) fn stepped(job: &mut LayoutJob, t: &Theme) {
    let text = &job.text;
    for s in job.sections.iter_mut().filter(|s| mono(&s.format.font_id.family)) {
        if text[s.byte_range.start.0..s.byte_range.end.0] == *"`" {
            s.format.color = t.subtle;
        } else if s.format.color == t.muted {
            s.format.color = t.text;
        }
    }
}

/// Lays out `text` as [`coded`] does with its code [`stepped`].
pub(crate) fn message(text: &str, font: FontId, color: Color32, t: &Theme) -> LayoutJob {
    let mut job = coded(text, font, color);
    stepped(&mut job, t);
    job
}

/// A label whose spans between backticks are code.
pub(crate) struct BacktickLabel {
    job: LayoutJob,
    wrap: bool,
}

impl BacktickLabel {
    /// Labels `text`, setting its spans between backticks as code.
    pub(crate) fn new(text: &str, font: FontId, color: Color32) -> BacktickLabel {
        BacktickLabel::from_job(coded(text, font, color))
    }

    pub(crate) fn from_job(job: LayoutJob) -> BacktickLabel {
        BacktickLabel { job, wrap: false }
    }

    pub(crate) fn wrap(self) -> BacktickLabel {
        BacktickLabel { wrap: true, ..self }
    }
}

impl Widget for BacktickLabel {
    fn ui(mut self, ui: &mut Ui) -> Response {
        stepped(&mut self.job, &theme(ui));
        let label = Label::new(self.job);
        ui.add(if self.wrap { label.wrap() } else { label })
    }
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Ui};

    use crate::fixtures::WINDOW;
    use crate::testing::Screen;
    use crate::*;

    #[test]
    fn the_backticked_names_of_a_message_are_monospaced_with_subtle_backticks() {
        let marked = "`flat` has no setting named `by`.";
        let t = Theme::dark();
        for (draw, code) in [(danger as fn(&mut Ui, &str) -> _, t.danger), (hint, t.text)] {
            let shot = Screen::new(WINDOW).draw(Vec::new(), |ui| {
                draw(ui, marked);
            });
            let galley = &shot.text_starting("").galley;
            assert_eq!(galley.text(), marked);
            let sections: Vec<_> =
                testing::sections(&galley.job).map(|(text, format)| (text, format.color)).collect();
            assert_eq!(
                sections[..4],
                [
                    ("`", t.subtle),
                    ("flat", code),
                    ("`", t.subtle),
                    (" has no setting named ", sections[3].1)
                ]
            );
            let family = |k: usize| galley.job.sections[k].format.font_id.family.clone();
            assert_eq!(
                [family(1), family(3)],
                [egui::FontFamily::Monospace, egui::FontFamily::Proportional]
            );
            let chips = shot.rects().filter(|r| r.fill == t.sunken).count();
            assert_eq!(chips, 0, "a name is set on a chip");
        }
    }

    #[test]
    fn a_lone_backtick_stays_among_the_words_around_it() {
        let job =
            crate::markup::coded("it's a `tick", egui::FontId::proportional(13.0), Color32::RED);
        assert_eq!(job.text, "it's a `tick");
        assert!(
            job.sections.iter().all(|s| s.format.font_id.family == egui::FontFamily::Proportional)
        );
    }
}
