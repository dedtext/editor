use egui::{Color32, Event, RawInput, ThemePreference};

use crate::fixtures::{WINDOW, lift, palette_under};
use crate::theme::contrast;
use crate::*;

#[test]
fn the_palette_an_atom_reads_follows_the_theme_preference() {
    assert_eq!(palette_under(ThemePreference::Dark), Theme::dark());
    assert_eq!(palette_under(ThemePreference::Light), Theme::light());
}

/// The difference in lightness that a key and a well need to read as two things at a glance.
const KEY_OFF_WELL: f32 = 8.0;

#[test]
fn a_button_face_is_never_the_input_well() {
    for (mode, t) in [("dark", Theme::dark()), ("light", Theme::light())] {
        let (face, well, hover) =
            (lift(t, t.raised()), lift(t, t.sunken), lift(t, t.raised_hover()));
        assert!(face > 0.0, "{mode}: the button face is not raised off the page");
        assert!(face - well > KEY_OFF_WELL, "{mode}: the input well is not set back from the key");
        assert!(hover > face, "{mode}: hover does not lift the key further");
        assert!(lift(t, t.accent) > 0.0, "{mode}: the primary face is not raised");
    }
}

#[test]
fn each_color_of_a_programs_palette_reads_on_both_grounds_of_an_output() {
    for theme in [Theme::dark(), Theme::light()] {
        for index in 0..16 {
            let color = theme.ansi(lex::ansi::Color::Ansi(index));
            for ground in [theme.bg, theme.sunken] {
                let ratio = contrast(color, ground);
                assert!(ratio >= 3.0, "color {index} is {ratio:.2} on {ground:?} in {theme:?}");
            }
        }
    }
}

#[test]
fn the_sixteen_colors_of_a_programs_palette_differ_in_every_builtin_theme() {
    for (name, palette) in theme::resolve(&std::collections::BTreeMap::new()) {
        let t = Theme::build(&palette);
        let colors: Vec<_> = (0..16).map(|i| t.ansi(lex::ansi::Color::Ansi(i))).collect();
        for (a, first) in colors.iter().enumerate() {
            for (b, second) in colors.iter().enumerate().skip(a + 1) {
                assert_ne!(first, second, "{name}: colors {a} and {b} are the same");
            }
        }
    }
}

#[test]
fn the_grays_of_a_programs_palette_lighten_from_black_to_bright_white() {
    for t in [Theme::dark(), Theme::light()] {
        let lift = |index| {
            let [r, g, b, _] = egui::Rgba::from(t.ansi(lex::ansi::Color::Ansi(index))).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let steps = [0, 8, 7, 15].map(lift);
        assert!(steps.is_sorted_by(|a, b| a < b), "{steps:?} in {t:?}");
    }
}

#[test]
fn bright_white_on_a_light_theme_is_the_lightest_gray_that_keeps_three_to_one() {
    let t = Theme::light();
    let reads = |c| contrast(c, t.bg).min(contrast(c, t.sunken));
    let bright_white = t.ansi(lex::ansi::Color::Ansi(15));
    let ratio = reads(bright_white);
    assert!((3.0..3.1).contains(&ratio), "bright white is {ratio:.2} on the ground");
}

#[test]
fn a_bright_color_is_its_plain_one_moved_toward_the_end_of_contrast() {
    for (t, end) in [(Theme::dark(), egui::Color32::WHITE), (Theme::light(), egui::Color32::BLACK)]
    {
        for plain in 1..7 {
            let color = |index| t.ansi(lex::ansi::Color::Ansi(index));
            assert_eq!(color(plain + 8), color(plain).lerp_to_gamma(end, 0.35));
        }
    }
}

#[test]
fn black_as_a_ground_of_a_run_is_the_sunken_ground() {
    let t = Theme::dark();
    let style = lex::ansi::Style { bg: Some(lex::ansi::Color::Ansi(0)), ..Default::default() };
    let job = crate::output::styled(&t, "ok", &[lex::ansi::Run { start: 0, end: 2, style }], &[]);
    let grounds: Vec<_> = testing::sections(&job).map(|(_, f)| f.background).collect();
    assert_eq!(grounds, [t.sunken]);
    assert_eq!(t.ansi_ground(lex::ansi::Color::Ansi(0)), t.sunken);
}

#[test]
fn the_bold_mono_face_draws_a_wider_stem_than_the_semibold_one() {
    let ctx = testing::context();
    let mut stems = Vec::new();
    let output = ctx.run_ui(testing::input_at(WINDOW, Vec::new()), |ui| {
        for family in [egui::FontFamily::Monospace, theme::mono_semibold(), theme::terminal_bold()]
        {
            let font = egui::FontId::new(64.0, family);
            let galley = ui.painter().layout_no_wrap("|".to_owned(), font, egui::Color32::WHITE);
            stems.push(galley.rows[0].glyphs[0].uv_rect.size.x);
        }
    });
    output.drop_without_applying_deltas();
    assert!(stems.is_sorted_by(|a, b| a < b), "the stems of 400, 600 and 700 are {stems:?}");
}

#[test]
fn a_run_is_laid_out_in_its_theme_color_and_bold_in_the_semibold_face() {
    let t = Theme::dark();
    let style =
        lex::ansi::Style { fg: Some(lex::ansi::Color::Ansi(2)), bold: true, ..Default::default() };
    let job = crate::output::styled(
        &t,
        "   Compiling edit",
        &[lex::ansi::Run { start: 0, end: 12, style }],
        &[],
    );
    let sections =
        testing::sections(&job).map(|(text, f)| (text, f.color, f.font_id.family.clone()));
    let sections: Vec<_> = sections.collect();
    assert_eq!(
        sections,
        [
            ("   Compiling", t.success, crate::theme::terminal_semibold()),
            (" edit", t.text, crate::theme::terminal()),
        ]
    );
}

#[test]
fn a_token_of_an_output_is_laid_out_in_its_syntax_color_beside_a_run_of_the_program() {
    let t = Theme::dark();
    let style = lex::ansi::Style { fg: Some(lex::ansi::Color::Ansi(1)), ..Default::default() };
    let job = crate::output::styled(
        &t,
        "err [1, True]",
        &[lex::ansi::Run { start: 0, end: 3, style }],
        &[(5..6, lex::Token::Number), (8..12, lex::Token::Keyword)],
    );
    let sections: Vec<_> = testing::sections(&job).map(|(text, f)| (text, f.color)).collect();
    assert_eq!(
        sections,
        [
            ("err", t.danger),
            (" [", t.text),
            ("1", t.syntax.of(lex::Token::Number)),
            (", ", t.text),
            ("True", t.syntax.of(lex::Token::Keyword)),
            ("]", t.text),
        ]
    );
}

#[test]
fn plain_texts_hue_is_the_grey_of_a_files_glyph() {
    for t in [theme::Theme::dark(), theme::Theme::light()] {
        assert_eq!(t.hues.of(Hue::Text), t.muted);
    }
}

/// The delay until the next frame that one frame of a focused field asks for, drawn at `time` with `events`.
fn field_wakes_in(ctx: &egui::Context, time: f64, events: Vec<Event>) -> std::time::Duration {
    let input = RawInput { time: Some(time), ..testing::input_at(WINDOW, events) };
    let mut text = String::from("query");
    let output = ctx.run_ui(input, |ui| {
        let field = ui.text_edit_singleline(&mut text);
        field.request_focus();
    });
    let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    output.drop_without_applying_deltas();
    delay
}

#[test]
fn a_caret_blinks_until_the_window_is_idle_and_blinks_again_on_a_key() {
    let ctx = testing::context();
    let idle = CARET_BLINK_FOR.as_secs_f64();
    let blink = std::time::Duration::from_secs(1);
    field_wakes_in(&ctx, 0.0, vec![Event::Text("x".into())]);
    assert!(field_wakes_in(&ctx, 1.0, Vec::new()) < blink, "the caret does not blink");
    assert!(field_wakes_in(&ctx, idle - 0.5, Vec::new()) < blink, "the caret stopped early");
    field_wakes_in(&ctx, idle + 0.5, Vec::new());
    let rested = field_wakes_in(&ctx, idle + 1.0, Vec::new());
    assert_eq!(rested, std::time::Duration::MAX, "an idle caret still blinks");
    let key = testing::press(egui::Key::ArrowLeft);
    field_wakes_in(&ctx, idle + 5.0, vec![key]);
    assert!(
        field_wakes_in(&ctx, idle + 5.5, Vec::new()) < blink,
        "a key does not restart the blink"
    );
}

#[test]
fn a_caret_blinks_in_a_new_window_before_any_input_until_the_window_is_idle() {
    let ctx = testing::context();
    let (idle, blink) = (CARET_BLINK_FOR.as_secs_f64(), std::time::Duration::from_secs(1));
    field_wakes_in(&ctx, 0.0, Vec::new());
    field_wakes_in(&ctx, 0.5, Vec::new());
    assert!(field_wakes_in(&ctx, 1.0, Vec::new()) < blink, "the caret does not blink");
    field_wakes_in(&ctx, idle + 0.5, Vec::new());
    let rested = field_wakes_in(&ctx, idle + 1.0, Vec::new());
    assert_eq!(rested, std::time::Duration::MAX, "an idle caret still blinks");
}

#[test]
fn a_theme_file_changes_a_builtin_theme_or_extends_one_and_skips_what_does_not_read() {
    let file = |text: &str| -> ThemeFile { serde_json::from_str(text).unwrap() };
    let files = std::collections::BTreeMap::from([
        ("dark".to_string(), file(r##"{"colors": {"accent": "#112233"}}"##)),
        ("nord".to_string(), file(r##"{"colors": {"bg": "#2e3440", "nope": "#000000"}}"##)),
        ("paper".to_string(), file(r##"{"mode": "light", "colors": {"text": "red"}}"##)),
        ("loop".to_string(), file(r#"{"extends": "loop"}"#)),
    ]);
    let palettes = resolve_themes(&files);
    let themes: std::collections::BTreeMap<_, _> =
        palettes.iter().map(|(name, palette)| (name.as_str(), Theme::build(palette))).collect();
    assert_eq!(themes["dark"].accent, Color32::from_rgb(0x11, 0x22, 0x33));
    assert_eq!(themes["nord"].accent, themes["dark"].accent, "nord extends the changed dark");
    assert_eq!(themes["nord"].bg, Color32::from_rgb(0x2e, 0x34, 0x40));
    assert!(themes["nord"].is_dark() && !themes["paper"].is_dark());
    assert_eq!(themes["paper"].text, Theme::light().text);
    assert_eq!(themes["loop"], themes["dark"], "a theme that extends itself changes nothing");
    let below = inherited(&files["nord"], "nord", &files);
    assert_eq!(below, palettes["dark"], "the colors below nord are those of the dark theme");
}

#[test]
fn every_color_of_the_builtin_themes_is_listed_with_what_it_colors() {
    for (_, palette) in resolve_themes(&std::collections::BTreeMap::new()) {
        for (name, _) in COLORS {
            assert_ne!(palette.color(name), Color32::PLACEHOLDER, "{name}");
        }
        assert_eq!(palette.colors.len(), COLORS.len());
    }
}

#[test]
fn a_color_is_written_as_it_reads() {
    for text in ["#8ea8ff", "#00000000", "#ffffff"] {
        assert_eq!(hex_text(parse_hex(text).unwrap()), text);
    }
    assert_eq!(parse_hex("#8ea"), None);
}

#[test]
fn every_face_draws_spinners_and_only_a_terminal_draws_a_text_emoji() {
    let ctx = testing::context();
    let mut misses = Vec::new();
    let output = ctx.run_ui(testing::input_at(WINDOW, Vec::new()), |ui| {
        let terminals = [
            theme::terminal(),
            theme::terminal_semibold(),
            theme::terminal_bold(),
            theme::terminal_title(),
        ];
        let others = [
            egui::FontFamily::Proportional,
            egui::FontFamily::Monospace,
            theme::semibold(),
            theme::mono_semibold(),
        ];
        let families = terminals.iter().map(|f| (f, true)).chain(others.iter().map(|f| (f, false)));
        ui.fonts_mut(|fonts| {
            for (family, terminal) in families {
                let font = egui::FontId::new(theme::BODY, family.clone());
                let mut miss = |c: char, drawn: bool| {
                    if fonts.has_glyph(&font, c) != drawn {
                        misses.push((family.clone(), c, drawn));
                    }
                };
                "·✢✶✻✽⠂⠐⑂␟␍␤".chars().for_each(|c| miss(c, true));
                "✳⏺⚠".chars().for_each(|c| miss(c, terminal));
                "✅✨⚡".chars().for_each(|c| miss(c, false));
            }
        });
    });
    output.drop_without_applying_deltas();
    assert_eq!(misses, []);
}

#[test]
fn a_token_of_a_program_output_is_laid_out_in_a_terminal_face() {
    let t = Theme::dark();
    let tokens = [(0..2, lex::Token::Keyword), (3..8, lex::Token::String)];
    let job = crate::output::styled(&t, "if \"✳\" ok", &[], &tokens);
    let terminals = [crate::theme::terminal(), crate::theme::terminal_semibold()];
    let families: Vec<_> = testing::sections(&job).map(|(_, f)| f.font_id.family.clone()).collect();
    assert!(families.iter().all(|family| terminals.contains(family)), "{families:?}");
}

#[test]
fn a_tint_mixes_into_the_ground_and_the_sunken_color_but_leaves_the_ground_of_code_plain() {
    for plain in [Theme::dark(), Theme::light()] {
        let tinted = plain.tinted(Hue::Blue, Share::Half);
        assert!(tinted.bg != plain.bg && tinted.sunken != plain.sunken);
        assert_eq!(tinted.syntax.ground, plain.syntax.ground);
        assert_eq!((plain.mark, tinted.mark), (plain.accent, plain.hues.of(Hue::Blue)));
        assert_eq!(tinted.accent, plain.accent);
    }
}
