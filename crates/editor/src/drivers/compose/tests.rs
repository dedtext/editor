use super::*;
use crate::features::runner::Ran;
use crate::filetype::Kind;
use crate::testing::{
    draw_until, failures, found, opened, opened_in, read_all, selection, until, window,
};

#[test]
fn a_dockerfile_builds_each_named_stage_but_not_an_unnamed_one() {
    let text = "# syntax=docker/dockerfile:1\nFROM rust:1 AS build\nRUN <<EOF\nFROM inside a heredoc\nEOF\nRUN cargo build\n\nFROM alpine\nRUN true\n\nfrom --platform=$BUILDPLATFORM debian as Final\nCOPY --from=build /a /a\n# trailing comment\n";
    assert_eq!(
        found(stage_keys, "", text),
        [(1, 5, Target::block(&BUILD, "build")), (10, 11, Target::block(&BUILD, "Final"))]
    );
    assert_eq!(found(stage_keys, "", "RUN true\n"), []);
}

#[test]
fn a_compose_file_brings_up_each_service_by_its_name() {
    let text = "name: shop\nservices:\n  # the site\n  web:\n    build: .\n    depends_on: [db]\n\n  \"db\":\n    image: postgres\n  cache: {image: redis}\nvolumes:\n  data:\n";
    let up = |name: &str| Target::block(&UP, name);
    assert_eq!(
        found(service_keys, "", text),
        [(3, 5, up("web")), (7, 8, up("db")), (9, 9, up("cache"))]
    );
    assert_eq!(found(service_keys, "", "volumes:\n  data:\n"), []);
}

#[test]
fn the_unit_of_a_dockerfile_is_its_image_and_of_a_compose_file_its_project() {
    let unit = |kind, path| crate::features::runner::unit(Some(kind), path, &[]);
    assert_eq!(unit(Kind::Dockerfile, "Dockerfile"), Some(Target::whole(&BUILD)));
    assert_eq!(unit(Kind::Compose, "compose.yaml"), Some(Target::whole(&UP)));
    assert!(Target::whole(&BUILD).drawn() && Target::whole(&UP).drawn());
    assert!(!Target::block(&BUILD, "a").drawn() && !Target::block(&UP, "a").drawn());
}

#[test]
fn a_container_key_is_labelled_by_what_it_builds_or_brings_up() {
    let labels = [
        Target::whole(&BUILD),
        Target::block(&BUILD, "test"),
        Target::whole(&UP),
        Target::block(&UP, "web"),
    ]
    .map(|t| t.label());
    assert_eq!(labels, ["Build", "Build test", "Up", "Up web"]);
}

#[test]
fn a_container_command_is_read_as_a_build_and_stops_with_more_grace() {
    let failures = |tool: &Tool| {
        let mut results = Results::new(tool.reader);
        results.read("Dockerfile:4");
        results.failures.len()
    };
    assert_eq!((failures(&BUILD), failures(&UP)), (1, 0));
    assert!(BUILD.grace > 1 && UP.grace > 1);
}

#[test]
fn a_build_puts_buildkits_error_on_the_line_of_the_dockerfile_that_it_names() {
    let output = "#5 [build 2/3] RUN false
#5 0.120 Dockerfile:9 printed by the step is not a location
#5 ERROR: process \"/bin/sh -c false\" did not complete successfully: exit code: 1
------
 > [build 2/3] RUN false:
------
Dockerfile.dev:4
--------------------
   3 |     FROM alpine AS build
   4 | >>> RUN false
--------------------
ERROR: failed to build: failed to solve: process \"/bin/sh -c false\" did not complete successfully: exit code: 1";
    let results = read_all(read, output);
    assert_eq!(
        failures(&results),
        [(
            "Dockerfile.dev",
            4,
            "process \"/bin/sh -c false\" did not complete successfully: exit code: 1"
        )]
    );
}

#[test]
fn a_compose_file_is_known_by_its_name() {
    for name in [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "compose.prod.yaml",
        "docker-compose.override.yml",
    ] {
        assert!(compose(name), "{name}");
    }
    for name in ["compose.json", "my-compose.yaml", "ci.yaml", "Dockerfile"] {
        assert!(!compose(name), "{name}");
    }
    assert_eq!(
        crate::filetype::Kind::detect("app/compose.yaml", ""),
        Some(crate::filetype::Kind::Compose)
    );
    assert_eq!(crate::filetype::Kind::detect("app/ci.yaml", ""), Some(crate::filetype::Kind::Yaml));
}

#[test]
fn a_build_of_the_whole_image_marks_the_stage_where_it_failed() {
    let text = "FROM alpine AS deps\nRUN false\n\nFROM alpine AS app\nRUN true\n";
    let (screen, mut app) = opened_in("build-stage", &[("Dockerfile", text)], "Dockerfile");
    let path = app.at("Dockerfile");
    let (id, version) = app.tabs.doc(&path).map(|d| (d.id(), d.version())).unwrap();
    let output = "Dockerfile:2\n--------------------\nERROR: failed to solve: process \"/bin/sh -c false\" did not complete successfully";
    let build = Ran::failed(id, &path, Target::whole(&BUILD), version, output);
    app.extensions.runner.runs.push(build);
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let on = |glyph: &str, line: &str| {
        let row = shot.find(line).rect.y_range();
        shot.texts.iter().any(|p| p.text == glyph && row.contains(p.rect.center().y))
    };
    assert!(shot.has("Build"), "the image is built from the tab bar: {:?}", shot.texts());
    assert!(on(ui::icon::X_CIRCLE, "FROM alpine AS deps"), "{shot:?}");
    assert!(on(ui::icon::PLAY, "FROM alpine AS app"), "{shot:?}");
}

#[test]
fn go_to_definition_in_a_compose_file_goes_from_depends_on_to_the_service_and_opens_a_build() {
    let text =
        "services:\n  web:\n    build: api\n    depends_on: [db]\n  db:\n    image: postgres\n";
    let (screen, mut app) =
        window("compose-define", &[("compose.yaml", text), ("api/Dockerfile", "FROM alpine\n")]);
    opened(&screen, &mut app, "compose.yaml");
    app.go_to(&app.at("compose.yaml"), text.find("db]").unwrap());
    draw_until(&screen, &mut app, |_| true);
    let doc = app.tabs.doc(&app.at("compose.yaml")).unwrap();
    assert_eq!(
        crate::document::doc::line(doc.text(), selection(&app, &app.at("compose.yaml")).1),
        4
    );
    app.go_to(&app.at("compose.yaml"), text.find("api").unwrap() + 1);
    until(&screen, &mut app, |app| app.tabs.doc(&app.at("api/Dockerfile")).is_some());
}
