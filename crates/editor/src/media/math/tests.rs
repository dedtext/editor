use super::*;

#[test]
fn an_equation_is_typeset_once_for_each_scale_and_an_unknown_command_gives_why() {
    let ctx = egui::Context::default();
    install(&ctx);
    let image = image(&ctx, "\\frac{1}{2}").unwrap();
    assert!(image.resolution()[0] > 0 && image.resolution()[1] > 0);
    assert_eq!(super::image(&ctx, "\\frac{1}{2}").unwrap().id(), image.id());
    let Err(why) = super::image(&ctx, "\\SI{3}{\\meter}") else { panic!("typeset") };
    assert!(why.contains("\\SI"), "{why}");
}

#[test]
fn an_equation_wider_than_the_largest_texture_gives_why_it_is_not_drawn() {
    let ctx = egui::Context::default();
    install(&ctx);
    assert!(image(&ctx, &"x+".repeat(2000)).is_err());
}

#[test]
fn a_files_equations_are_found_again_only_once_its_version_changes() {
    let ctx = egui::Context::default();
    install(&ctx);
    let first = ropey::Rope::from("\\[a\\]\n");
    let second = ropey::Rope::from("\\[b\\]\n");
    let doc = crate::document::DocId::default();
    let math = |version, text| {
        let equations = find_equations(&ctx, doc, version, text, crate::drivers::tex::equations);
        equations.into_iter().map(|e| e.math.unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(math(1, &first), ["a"]);
    assert_eq!(math(1, &second), ["a"], "the same version is not read again");
    assert_eq!(math(2, &second), ["b"]);
}

#[test]
fn a_context_without_a_typesetter_says_that_math_is_not_available_and_finds_no_equations() {
    let ctx = egui::Context::default();
    assert_eq!(image(&ctx, "x").err().as_deref(), Some(UNAVAILABLE));
    assert!(
        find_equations(
            &ctx,
            crate::document::DocId::default(),
            1,
            &ropey::Rope::from("\\[a\\]\n"),
            crate::drivers::tex::equations
        )
        .is_empty()
    );
}

#[test]
fn a_file_closed_changed_and_opened_again_finds_its_new_equations() {
    let (screen, mut app) =
        crate::testing::opened_in("math-reopen", &[("a.tex", "\\[a\\]\n")], "a.tex");
    let path = app.at("a.tex");
    crate::testing::frames(&screen, &mut app, vec![Vec::new()]);
    app.window.close_tab(app.view(&path));
    std::fs::write(&path, "\\[b\\]\n").unwrap();
    crate::testing::opened(&screen, &mut app, "a.tex");
    crate::testing::frames(&screen, &mut app, vec![Vec::new()]);
    let doc = app.tabs.doc(&path).unwrap();
    let find = crate::drivers::tex::equations;
    let equations = find_equations(&screen.ctx, doc.id(), doc.version(), doc.text(), find);
    let math: Vec<_> = equations.into_iter().map(|e| e.math.unwrap()).collect();
    assert_eq!(math, ["b"]);
}
