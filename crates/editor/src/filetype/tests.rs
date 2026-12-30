use std::sync::atomic::{AtomicUsize, Ordering};

use crate::document::Doc;
use crate::filetype::Kind;
use crate::testing::folder;
use crate::window::{Command, On};

/// Asserts that `kind` is colored by the lexer of `lang` and comments a line with `comment`.
fn lexed(kind: Kind, lang: lex::Lang, comment: &str) {
    assert_eq!(kind.lang(), Some(lang));
    assert_eq!(kind.rules().comment, Some(comment));
}

/// Asserts that the name of each of `paths` makes it of `kind`.
fn assert_kind(kind: Kind, paths: &[&str]) {
    for path in paths {
        assert_eq!(Kind::detect(path, ""), Some(kind), "{path}");
    }
}

#[test]
fn a_scm_file_in_a_queries_folder_is_a_tree_sitter_query_and_any_other_is_scheme() {
    for path in
        ["queries/highlights.scm", "crates/editor/queries/make.scm", "runtime/queries/rust/a.scm"]
    {
        assert_eq!(Kind::detect(path, ""), Some(Kind::TreeSitter), "{path}");
    }
    assert_kind(
        Kind::Scheme,
        &["main.scm", "lib/list.sld", "a.ss", "r6rs/b.sls", "my-queries/c.scm"],
    );
}

#[test]
fn a_lisp_file_is_known_by_its_extension_or_shebang_and_colored_by_lex() {
    use lex::Lang;
    let files = [
        (Kind::Scheme, ["main.scm", "lib/list.sld", "a.ss"]),
        (Kind::Racket, ["main.rkt", "a.rktl", "data.rktd"]),
        (Kind::CommonLisp, ["main.lisp", "a.lsp", "shop.asd"]),
        (Kind::Clojure, ["core.clj", "app.cljs", "deps.edn"]),
    ];
    for (kind, paths) in files {
        assert_kind(kind, &paths);
    }
    assert_eq!(Kind::detect("shop.cl", "(in-package #:shop)\n"), Some(Kind::CommonLisp));
    assert_eq!(
        Kind::detect("add.cl", "__kernel void add() {}\n"),
        Some(Kind::C),
        "OpenCL also writes `.cl`"
    );
    assert_eq!(Kind::detect("run.cl", "#!/usr/bin/env -S sbcl --script\n"), Some(Kind::CommonLisp));
    assert_eq!(Kind::detect("run", "#!/usr/bin/env gosh\n"), Some(Kind::Scheme));
    assert_eq!(Kind::detect("run", "#!/usr/bin/guile3.0 \\\n"), Some(Kind::Scheme));
    assert_eq!(Kind::detect("run", "#!/usr/bin/env racket\n"), Some(Kind::Racket));
    assert_eq!(Kind::detect("run", "#!/usr/bin/env -S sbcl --script\n"), Some(Kind::CommonLisp));
    assert_eq!(Kind::detect("run", "#!/usr/bin/env bb\n"), Some(Kind::Clojure));
    assert_eq!(Kind::detect("run", "#!/usr/bin/env guile\n"), Some(Kind::Scheme));
    for (kind, lang, file) in [
        (Kind::Scheme, Lang::Scheme, "a.scm"),
        (Kind::Racket, Lang::Racket, "a.rkt"),
        (Kind::CommonLisp, Lang::CommonLisp, "a.lisp"),
        (Kind::Clojure, Lang::Clojure, "a.clj"),
    ] {
        assert_eq!(kind.lang(), Some(lang));
        assert_eq!(kind.rules().comment, Some(";; "));
        assert_eq!(kind.file_name("a"), file);
    }
    use ui::tree::Mark;
    for (kind, mark, hue) in [
        (Kind::Scheme, Mark::Text("scm"), ui::Hue::Purple),
        (Kind::Racket, Mark::Symbol("λ"), ui::Hue::Ruby),
        (Kind::CommonLisp, Mark::Symbol("λ"), ui::Hue::Teal),
        (Kind::Clojure, Mark::Text("clj"), ui::Hue::Green),
        (Kind::Haskell, Mark::Symbol("λ"), ui::Hue::Purple),
    ] {
        let tag = kind.tag().unwrap();
        assert_eq!((tag.mark, tag.hue), (mark, hue), "{kind:?}");
    }
    assert_eq!(Kind::Clojure.command(), Some(("clojure-lsp", &["clojure-lsp"][..])));
    assert_eq!(Kind::Lean.command(), Some(("lake", &["lake", "serve"][..])));
    assert_eq!(Kind::Lean.language_id("A.lean"), Some("lean4"));
    assert_eq!(Kind::Terraform.command(), Some(("terraform-ls", &["terraform-ls", "serve"][..])));
    assert_eq!(Kind::Terraform.language_id("main.tf"), Some("terraform"));
    assert_eq!(Kind::Terraform.language_id("prod.tfvars"), Some("terraform-vars"));
    assert_eq!(Kind::Hcl.command(), None, "terraform-ls does not serve other HCL");
    assert_eq!(
        Kind::Racket.command(),
        Some(("racket-langserver", &["racket", "-l", "racket-langserver"][..]))
    );
    assert_eq!(Kind::Racket.language_id("shelf.rkt"), Some("racket"));
    for kind in [Kind::Scheme, Kind::CommonLisp] {
        assert!(kind.command().is_none(), "{kind:?}");
    }
}

#[test]
fn an_elm_file_is_colored_by_haskells_lexer_and_served_by_elm_language_server() {
    assert_kind(Kind::Elm, &["Main.elm", "src/Shelf/Item.elm"]);
    lexed(Kind::Elm, lex::Lang::Haskell, "-- ");
    assert_eq!(Kind::Elm.rules().width, 4);
    assert_eq!(Kind::Elm.file_name("Main"), "Main.elm");
    assert_eq!(Kind::Elm.language_id("Main.elm"), Some("elm"));
    assert_eq!(
        Kind::Elm.command(),
        Some(("elm-language-server", &["elm-language-server", "--stdio"][..]))
    );
}

#[test]
fn a_haskell_file_is_colored_by_lex_and_served_by_hls() {
    assert_kind(Kind::Haskell, &["Main.hs", "src/Data/Shelf.hs", "A.hs-boot", "Sig.hsig"]);
    assert_eq!(Kind::detect("run", "#!/usr/bin/env runhaskell\n"), Some(Kind::Haskell));
    assert_eq!(Kind::detect("run", "#!/usr/bin/env stack\n"), Some(Kind::Haskell));
    lexed(Kind::Haskell, lex::Lang::Haskell, "-- ");
    assert_eq!(Kind::Haskell.rules().width, 2);
    assert_eq!(Kind::Haskell.file_name("Main"), "Main.hs");
    assert_eq!(Kind::Haskell.language_id("Main.hs"), Some("haskell"));
    let (name, command) = Kind::Haskell.command().unwrap();
    assert_eq!(
        (name, command),
        ("haskell-language-server", &["haskell-language-server-wrapper", "--lsp"][..])
    );
}

#[test]
fn a_cargo_lock_is_toml() {
    assert_eq!(Kind::detect("Cargo.lock", ""), Some(Kind::Toml));
    assert_eq!(Kind::detect("crates/a/Cargo.lock", ""), Some(Kind::Toml));
}

#[test]
fn every_dot_ignore_file_is_an_ignore_file() {
    for path in
        [".gitignore", ".hgignore", "web/.eslintignore", ".prettierignore", ".npmignore", ".ignore"]
    {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Ignore), "{path}");
    }
}

#[test]
fn a_cache_folders_tag_is_an_ignore_file() {
    assert_eq!(
        Kind::detect("target/CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55"),
        Some(Kind::Ignore)
    );
}

#[test]
fn gits_own_files_are_known_by_their_names_and_colored_by_lex() {
    let messages = [".git/COMMIT_EDITMSG", ".git/MERGE_MSG", "TAG_EDITMSG", "SQUASH_MSG"];
    assert_kind(Kind::GitCommit, &messages);
    assert_kind(Kind::GitCommit, &[".git/EDIT_DESCRIPTION"]);
    assert_kind(Kind::GitRebase, &[".git/rebase-merge/git-rebase-todo"]);
    assert_kind(
        Kind::GitAttributes,
        &[".gitattributes", "web/.gitattributes", ".git/info/attributes"],
    );
    lexed(Kind::GitCommit, lex::Lang::GitCommit, "# ");
    lexed(Kind::GitRebase, lex::Lang::GitRebase, "# ");
    lexed(Kind::GitAttributes, lex::Lang::GitAttributes, "# ");
}

#[test]
fn an_ini_file_a_systemd_unit_and_a_tools_config_are_ini() {
    for path in [
        "setup.cfg",
        "tox.ini",
        "etc/sysctl.conf",
        "nginx.service",
        "backup.timer",
        "app.desktop",
        "gradle.properties",
        ".editorconfig",
        "home/.gitconfig",
        "repo/.git/config",
        ".flake8",
        "PHP.INI",
    ] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Ini), "{path}");
    }
    assert_eq!(Kind::detect("app/config", ""), None);
    assert_eq!(Kind::detect("config.toml", ""), Some(Kind::Toml));
}

#[test]
fn a_file_is_tagged_with_its_kind_and_a_config_file_with_its_shape() {
    use ui::tree::Mark;
    let mark = |path| Kind::detect(path, "").and_then(Kind::tag).map(|tag| tag.mark);
    assert_eq!(mark("src/main.rs"), Some(Mark::Text("rs")));
    assert_eq!(mark("Cargo.lock"), Some(Mark::Glyph(ui::icon::WRENCH)));
    for path in ["Makefile", "justfile", "Taskfile.yml"] {
        assert_eq!(mark(path), Some(Mark::Glyph(ui::icon::PLAY)), "{path}");
        assert_eq!(Kind::detect(path, "").and_then(Kind::tag), Kind::Make.tag(), "{path}");
    }
    assert_eq!(mark("Dockerfile"), Some(Mark::Glyph(ui::icon::CUBE)));
    assert_eq!(mark("shots/csharp.play.ded"), Some(Mark::Glyph(ui::icon::PLAY)));
    assert_eq!(mark("Containerfile"), Some(Mark::Glyph(ui::icon::CUBE)));
    assert_eq!(mark("fix.diff"), Some(Mark::Diff));
    assert_eq!(mark("fix.patch"), Some(Mark::Diff));
    assert_eq!(mark("nginx.conf"), Some(Mark::Text("{}")));
    assert_eq!(mark("Caddyfile"), Some(Mark::Text("{}")));
    assert_eq!(mark("/etc/apparmor.d/usr.bin.firefox"), Some(Mark::Text("{}")));
    assert_eq!(mark("main.tf"), Some(Mark::Text("{}")));
    assert_eq!(mark("app.hcl"), Some(Mark::Text("{}")));
    assert_eq!(mark("app.ini"), Some(Mark::Glyph(ui::icon::WRENCH)));
    assert_eq!(mark("notes"), None);
}

#[test]
fn an_included_makefile_or_justfile_is_tagged_with_a_wrench_rather_than_play() {
    use ui::tree::Mark;
    let mark = |path| Kind::tag_for(path, Kind::detect(path, "")).map(|tag| tag.mark);
    assert_eq!(mark("bench.mk"), Some(Mark::Glyph(ui::icon::WRENCH)));
    assert_eq!(mark("make/rules.mk"), Some(Mark::Glyph(ui::icon::WRENCH)));
    assert_eq!(mark("docs/mod.just"), Some(Mark::Glyph(ui::icon::WRENCH)));
    assert_eq!(mark(".justfile"), Some(Mark::Glyph(ui::icon::PLAY)));
    assert_eq!(mark("Makefile"), Some(Mark::Glyph(ui::icon::PLAY)));
}

#[test]
fn a_process_lock_is_tagged_with_a_lock_and_a_package_lockfile_with_its_format() {
    use ui::tree::Mark;
    let mark = |path| Kind::tag_for(path, Kind::detect(path, "")).map(|tag| tag.mark);
    for path in ["preferences.lock", "backup/0123456789abcdef.lock", ".lock"] {
        assert_eq!(mark(path), Some(Mark::Glyph(ui::icon::LOCK_SIMPLE)), "{path}");
    }
    assert_eq!(Kind::detect("uv.lock", ""), Some(Kind::Toml));
    assert_eq!(Kind::detect("flake.lock", ""), Some(Kind::Json));
    assert_eq!(Kind::detect("Package.resolved", ""), Some(Kind::Json));
    assert_eq!(Kind::detect("pubspec.lock", ""), Some(Kind::Yaml));
    for path in ["Gemfile.lock", "yarn.lock", "mix.lock"] {
        assert_eq!(mark(path), None, "{path}");
    }
}

#[test]
fn a_font_file_is_tagged_with_a_glyph_by_its_extension() {
    use ui::tree::Mark;
    let mark = |path| Kind::tag_for(path, Kind::detect(path, "")).map(|tag| tag.mark);
    for path in ["fonts/Inter.ttf", "a.otf", "web/a.woff", "web/a.woff2", "A.TTF"] {
        assert_eq!(mark(path), Some(Mark::Glyph(ui::icon::TEXT_AA)), "{path}");
    }
    assert_eq!(mark("src/main.rs"), Some(Mark::Text("rs")));
    assert_eq!(mark("ttf"), None);
}

#[test]
fn a_certificate_is_tagged_with_a_certificate_and_a_private_key_with_a_key() {
    use ui::tree::Mark;
    let mark = |path| Kind::tag_for(path, Kind::detect(path, "")).map(|tag| tag.mark);
    assert_eq!(mark("tls/fullchain.pem"), Some(Mark::Glyph(ui::icon::CERTIFICATE)));
    assert_eq!(mark(".ssh/id_ed25519.pub"), Some(Mark::Glyph(ui::icon::CERTIFICATE)));
    assert_eq!(mark("tls/privkey.pem"), Some(Mark::Glyph(ui::icon::KEY)));
    assert_eq!(mark(".ssh/id_ed25519"), Some(Mark::Glyph(ui::icon::KEY)));
    assert_eq!(mark("src/key.rs"), Some(Mark::Text("rs")));
    assert_eq!(mark("app/.env"), Some(Mark::Glyph(ui::icon::KEY)));
    assert_eq!(mark(".env.production"), Some(Mark::Glyph(ui::icon::KEY)));
    assert_eq!(mark(".env.example"), Some(Mark::Text("sh")));
}

#[test]
fn a_key_or_certificate_is_pem_and_a_dotenv_file_is_shell() {
    for path in [
        "tls/fullchain.pem",
        "server.crt",
        "server.key",
        "req.csr",
        "AuthKey_A.p8",
        ".ssh/id_ed25519",
    ] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Pem), "{path}");
    }
    assert_eq!(
        Kind::detect(
            &crate::workspace::paths::untitled_path("Untitled-1"),
            "-----BEGIN CERTIFICATE-----\nMIIB"
        ),
        Some(Kind::Pem)
    );
    assert_kind(Kind::Shell, &[".env", "app/.env.local", ".env.example", "prod.env"]);
    assert_eq!(Kind::detect(".ssh/id_ed25519.pub", ""), None);
}

#[test]
fn a_txt_file_is_tagged_txt_in_the_color_of_text() {
    use ui::tree::{Mark, Tag};
    let tag = |path| Kind::tag_for(path, Kind::detect(path, ""));
    let txt = Some(Tag { mark: Mark::Text("txt"), hue: ui::Hue::Text });
    for path in ["fonts/Inter-LICENSE.txt", "notes.TXT", "a.b/c.txt"] {
        assert_eq!(tag(path), txt, "{path}");
    }
    assert_eq!(tag("CMakeLists.txt").map(|tag| tag.mark), Some(Mark::Glyph(ui::icon::PLAY)));
    assert_eq!(tag("txt"), None);
    assert_eq!(tag("a.txt/notes"), None);
}

#[test]
fn terraform_files_are_known_by_their_extensions_and_their_state_is_json() {
    assert_eq!(Kind::detect("main.tf", ""), Some(Kind::Terraform));
    assert_eq!(Kind::detect("prod.tfvars", ""), Some(Kind::Terraform));
    assert_eq!(Kind::detect("init.tftpl", ""), Some(Kind::TerraformTemplate));
    assert_eq!(Kind::detect("terragrunt.hcl", ""), Some(Kind::Hcl));
    assert_eq!(Kind::detect("terraform.tfstate", ""), Some(Kind::Json));
    assert_eq!(Kind::detect("a/terraform.tfstate.backup", ""), Some(Kind::Json));
}

#[test]
fn a_template_is_known_by_its_extension_and_is_over_the_host_that_its_name_gives() {
    use lex::{Host, Template};
    let template = |template, host| Some(Kind::Template(template, host));
    assert_eq!(Kind::detect("views/layout.hbs", ""), template(Template::Handlebars, Host::Html));
    assert_eq!(Kind::detect("a.mustache", ""), template(Template::Handlebars, Host::Html));
    assert_eq!(Kind::detect("templates/base.jinja", ""), template(Template::Jinja, Host::Html));
    assert_eq!(
        Kind::detect("roles/web/templates/nginx.conf.j2", ""),
        template(Template::Jinja, Host::Nginx)
    );
    assert_eq!(
        Kind::detect("roles/web/templates/hosts.j2", ""),
        template(Template::Jinja, Host::Text)
    );
    assert_eq!(Kind::detect("deploy.yaml.j2", ""), template(Template::Jinja, Host::Yaml));
    assert_eq!(Kind::detect("page.twig", ""), template(Template::Twig, Host::Html));
    assert_eq!(Kind::detect("page.njk", ""), template(Template::Nunjucks, Host::Html));
    assert_eq!(Kind::detect("_layouts/post.liquid", ""), template(Template::Liquid, Host::Html));
    assert_eq!(Kind::detect("dot_zshrc.tmpl", ""), template(Template::Go, Host::Text));
    assert_eq!(Kind::detect("values.yaml.gotmpl", ""), template(Template::Go, Host::Yaml));
    assert_eq!(Kind::detect("index.gohtml", ""), template(Template::Go, Host::Html));
    assert_eq!(
        Kind::detect("app/views/orders/show.html.erb", ""),
        template(Template::Erb, Host::Html)
    );
    assert_eq!(Kind::detect("config/database.yml.erb", ""), template(Template::Erb, Host::Yaml));
    assert_eq!(Kind::detect("views/index.ejs", ""), template(Template::Ejs, Host::Html));
    assert_eq!(Kind::detect("src/App.vue", ""), Some(Kind::Vue));
    assert_eq!(Kind::detect("src/routes/+page.svelte", ""), Some(Kind::Svelte));
}

#[test]
fn a_yaml_file_in_a_helm_charts_templates_folder_is_a_go_template_where_it_has_a_tag() {
    use lex::{Host, Template};
    let helm = Some(Kind::Template(Template::Go, Host::Yaml));
    assert_eq!(Kind::detect("chart/templates/deployment.yaml", "kind: {{ .Values.kind }}\n"), helm);
    assert_eq!(Kind::detect("chart/templates/service.yml", "{{- if .Values.on }}\n"), helm);
    assert_eq!(Kind::detect("chart/templates/plain.yaml", "kind: Service\n"), Some(Kind::Yaml));
    assert_eq!(
        Kind::detect("chart/templates/new.yaml", ""),
        helm,
        "a new file takes its folder's kind"
    );
    assert_eq!(Kind::detect("chart/values.yaml", "{{ x }}\n"), Some(Kind::Yaml));
    assert_eq!(
        Kind::detect("chart/templates/_helpers.tpl", ""),
        Some(Kind::Template(Template::Go, Host::Text))
    );
    assert_eq!(
        Kind::detect("chart/templates/NOTES.txt", ""),
        Some(Kind::Template(Template::Go, Host::Text))
    );
}

#[test]
fn the_tag_of_a_template_shows_its_kind_and_the_hue_of_its_host() {
    use lex::{Host, Template};
    use ui::Hue;
    use ui::tree::Mark;
    let tag = |kind: Kind| kind.tag().map(|tag| (tag.mark, tag.hue));
    assert_eq!(
        tag(Kind::Template(Template::Jinja, Host::Html)),
        Some((Mark::Text("{}"), Hue::Orange))
    );
    assert_eq!(tag(Kind::Template(Template::Go, Host::Yaml)), Some((Mark::Text("{}"), Hue::Ruby)));
    assert_eq!(tag(Kind::Template(Template::Go, Host::Text)), Some((Mark::Text("{}"), Hue::Text)));
    assert_eq!(tag(Kind::Template(Template::Erb, Host::Yaml)), Some((Mark::Text("<>"), Hue::Ruby)));
    assert_eq!(
        tag(Kind::Template(Template::Ejs, Host::Html)),
        Some((Mark::Text("<>"), Hue::Yellow))
    );
    assert_eq!(tag(Kind::Vue), Some((Mark::Symbol("V"), Hue::Green)));
    assert_eq!(tag(Kind::Svelte), Some((Mark::Text("<>"), Hue::Rust)));
}

#[test]
fn a_csharp_file_is_known_by_its_extensions_and_colored_by_lex() {
    assert_kind(Kind::CSharp, &["Program.cs", "build.csx", "Program.cs.bak"]);
    lexed(Kind::CSharp, lex::Lang::CSharp, "// ");
}

#[test]
fn a_swift_file_is_known_by_its_extension_and_colored_by_lex_and_served_by_sourcekit_lsp() {
    assert_kind(Kind::Swift, &["Sources/App/main.swift", "Package.swift", "View.swift.bak"]);
    assert_eq!(Kind::detect("script", "#!/usr/bin/env swift\nprint(1)"), Some(Kind::Swift));
    lexed(Kind::Swift, lex::Lang::Swift, "// ");
    assert_eq!(Kind::Swift.command().map(|(name, _)| name), Some("sourcekit-lsp"));
    assert_eq!(Kind::Swift.tag().map(|tag| tag.hue), Some(ui::Hue::Orange));
    assert_eq!(Kind::Swift.file_name("App"), "App.swift");
}

#[test]
fn a_lua_file_is_known_by_its_names_and_shebang_and_served_by_lua_language_server() {
    assert_kind(
        Kind::Lua,
        &["init.lua", "nvim/lua/plugins.lua", "app-1.0-1.rockspec", ".luacheckrc"],
    );
    lexed(Kind::Lua, lex::Lang::Lua, "-- ");
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env lua5.4\n"), Some(Kind::Lua));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/luajit\n"), Some(Kind::Lua));
    assert_eq!(Kind::from_fence("lua"), Some(Kind::Lua));
    assert_eq!(Kind::Lua.command().map(|(name, _)| name), Some("lua-language-server"));
    assert_eq!(Kind::Lua.file_name("init"), "init.lua");
}

#[test]
fn a_zig_file_is_known_by_its_extensions_and_colored_by_lex_and_served_by_zls() {
    assert_kind(Kind::Zig, &["src/main.zig", "build.zig", "build.zig.zon"]);
    lexed(Kind::Zig, lex::Lang::Zig, "// ");
    assert_eq!(Kind::Zig.command().map(|(name, _)| name), Some("zls"));
    assert_eq!(Kind::Zig.tag().map(|tag| tag.hue), Some(ui::Hue::Yellow));
    assert_eq!(Kind::Zig.file_name("main"), "main.zig");
}

#[test]
fn an_objective_c_file_is_known_by_its_extension_or_its_headers_start_and_served_by_clangd() {
    assert_kind(Kind::ObjC, &["Sources/Store.m", "Bridge.mm"]);
    assert_eq!(
        Kind::detect("Store.h", "#include <stdio.h>\n@interface Store : NSObject"),
        Some(Kind::ObjC)
    );
    assert_eq!(Kind::detect("store.h", "#include <stdio.h>\nint count;"), Some(Kind::C));
    assert_eq!(Kind::detect("store.h", "#include <vector>"), Some(Kind::Cpp));
    lexed(Kind::ObjC, lex::Lang::ObjC, "// ");
    assert_eq!(Kind::ObjC.command().map(|(name, _)| name), Some("clangd"));
    assert_eq!(Kind::ObjC.name(), "Objective-C");
    assert_eq!(Kind::ObjC.file_name("Store"), "Store.m");
}

#[test]
fn a_wat_file_is_known_by_its_extensions_and_colored_by_lex() {
    assert_kind(Kind::Wat, &["add.wat", "spec/i32.wast"]);
    assert!(Kind::Wat.command().is_none());
    assert_eq!(Kind::Wat.lang(), Some(lex::Lang::Wat));
    assert_eq!(Kind::Wat.rules().comment, Some(";; "));
    assert_eq!(Kind::Wat.tag().map(|tag| tag.hue), Some(ui::Hue::Purple));
    assert_eq!(Kind::Wat.file_name("add"), "add.wat");
}

#[test]
fn a_perl_or_prolog_file_is_known_by_its_extension_or_shebang_and_colored_by_lex() {
    assert_kind(Kind::Perl, &["gen.pl", "lib/Shop/Cart.pm", "gen.pl.bak"]);
    assert_kind(Kind::Prolog, &["facts.prolog", "facts.yap"]);
    assert_eq!(Kind::detect("qt/app.pro", ""), None);
    assert_eq!(Kind::Perl.file_name("main"), "main.pl");
    assert_eq!(Kind::Prolog.file_name("main"), "main.prolog");
    assert_eq!(Kind::detect("script", "#!/usr/bin/perl -w\nprint 1;"), Some(Kind::Perl));
    assert_eq!(Kind::detect("script", "#!/usr/bin/env swipl\nmain."), Some(Kind::Prolog));
    for (kind, lang, comment, hue) in [
        (Kind::Perl, lex::Lang::Perl, "# ", ui::Hue::Teal),
        (Kind::Prolog, lex::Lang::Prolog, "% ", ui::Hue::Rust),
    ] {
        assert!(kind.command().is_none());
        assert_eq!(kind.lang(), Some(lang));
        assert_eq!(kind.rules().comment, Some(comment));
        assert_eq!(kind.tag().map(|tag| tag.hue), Some(hue));
    }
}

#[test]
fn a_pl_file_is_prolog_where_its_start_reads_as_prolog_and_else_perl() {
    let prolog = "/* License */\n\n:- use_module(library(lists)).\n\napp([], L, L).\n";
    assert_eq!(Kind::detect("lists.pl", prolog), Some(Kind::Prolog));
    assert_eq!(Kind::detect("lists.pl", "use strict;\nmy $x = 1;\n"), Some(Kind::Perl));
    assert_eq!(Kind::detect("lists.pl", "#!/usr/bin/env swipl\n"), Some(Kind::Prolog));
    assert_eq!(Kind::detect("Cart.pm", prolog), Some(Kind::Perl), "only `.pl` is shared");
    assert_eq!(Kind::detect("lists.pl~", prolog), Some(Kind::Prolog));
    // The first line does not say, so the file is read further.
    assert_eq!(Doc::new("lists.pl", prolog.into(), None).kind(), Some(Kind::Prolog));
}

#[test]
fn a_shader_file_is_known_by_its_extension_and_colored_by_lex_without_a_server() {
    use lex::Lang;
    use ui::tree::Mark;
    let shaders = [
        ("shaders/lit.frag", Kind::Glsl, Lang::Glsl),
        ("shaders/blur.comp", Kind::Glsl, Lang::Glsl),
        ("rt/hit.rchit", Kind::Glsl, Lang::Glsl),
        ("Shaders/Deferred.hlsl", Kind::Hlsl, Lang::Hlsl),
        ("Shaders/Common.hlsli", Kind::Hlsl, Lang::Hlsl),
        ("Engine/Shaders/Private/Bloom.usf", Kind::Hlsl, Lang::Hlsl),
        ("Assets/Shaders/Lit.shader", Kind::Hlsl, Lang::Hlsl),
        ("Assets/Shaders/Common.cginc", Kind::Hlsl, Lang::Hlsl),
        ("Renderer/Shaders.metal", Kind::Metal, Lang::Metal),
        ("src/mesh.wgsl", Kind::Wgsl, Lang::Wgsl),
    ];
    let mark = Mark::Glyph(ui::icon::CIRCLE_HALF_TILT);
    for (path, kind, lang) in shaders {
        assert_eq!(Kind::detect(path, ""), Some(kind), "{path}");
        assert!(kind.command().is_none(), "{path}");
        assert_eq!(kind.lang(), Some(lang), "{path}");
        assert_eq!(kind.rules().comment, Some("// "), "{path}");
        assert_eq!(kind.tag().map(|tag| tag.mark), Some(mark), "{path}");
    }
    assert_eq!(Kind::Metal.file_name("Shaders"), "Shaders.metal");
    assert_eq!(Kind::Wgsl.name(), "WGSL");
}

#[test]
fn a_fs_or_vs_file_is_glsl_only_where_its_start_scores_as_glsl_since_fsharp_shares_fs() {
    assert_eq!(Kind::detect("shader.fs", "#version 330 core\nout vec4 color;"), Some(Kind::Glsl));
    assert_eq!(Kind::detect("shader.vs", "#version 330 core"), Some(Kind::Glsl));
    assert_eq!(Kind::detect("web/fragment.fs", "precision mediump float;"), Some(Kind::Glsl));
    assert_eq!(Kind::detect("web/fragment.fs", "\u{feff}#ifdef GL_ES"), Some(Kind::Glsl));
    assert_eq!(Kind::detect("src/Program.fs", "module Program"), None);
    assert_eq!(Kind::detect("src/Library.fs", "namespace Library"), None);
    assert_eq!(Kind::detect("src/Library.fs", "#if INTERACTIVE"), None);
    assert_eq!(Kind::detect("shader.fs", "// Either language could open with this comment."), None);
    assert_eq!(
        Kind::detect("shader.fs", "// A blur.\nin vec2 uv;\nout vec4 color;\nvoid main() {"),
        Some(Kind::Glsl)
    );
    assert_eq!(Kind::detect("shader.fs", ""), None);
}

#[test]
fn an_nginx_file_is_known_by_its_name_or_its_folder_and_colored_by_lex() {
    for path in [
        "nginx.conf",
        "deploy/site.nginx",
        "/etc/nginx/conf.d/default.conf",
        "/etc/nginx/sites-available/default",
        "docker/nginx/mime.types",
        "nginx/fastcgi_params",
    ] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Nginx), "{path}");
    }
    for path in ["etc/supervisor/app.conf", "sites-available/default", "nginx/README"] {
        assert_ne!(Kind::detect(path, ""), Some(Kind::Nginx), "{path}");
    }
    assert_eq!(Kind::detect("etc/supervisor/app.conf", ""), Some(Kind::Ini));
    let conf = "/etc/nginx/conf.d/default.conf";
    for start in ["server {\n", "# Proxy.\ninclude mime.types;  # Types.\n", "}\n"] {
        assert_eq!(Kind::detect(conf, start), Some(Kind::Nginx), "{start:?}");
    }
    assert_eq!(
        Kind::detect(conf, "[main]\nkey = value\n"),
        Some(Kind::Ini),
        "a folder only suggests nginx"
    );
    assert_eq!(Kind::detect("nginx.conf", "[main]\n"), Some(Kind::Nginx), "a name decides alone");
    lexed(Kind::Nginx, lex::Lang::Nginx, "# ");
    assert_eq!(Kind::Nginx.file_name("site"), "nginx.conf");
}

#[test]
fn a_caddyfile_is_known_by_its_name_and_colored_by_lex() {
    for path in ["Caddyfile", "deploy/Caddyfile.dev", "sites/api.caddyfile", "app.Caddyfile"] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Caddyfile), "{path}");
    }
    lexed(Kind::Caddyfile, lex::Lang::Caddy, "# ");
    assert_eq!(Kind::Caddyfile.file_name("site"), "Caddyfile");
}

#[test]
fn a_justfile_is_known_by_its_name_extension_or_shebang_and_colored_by_lex() {
    assert_kind(Kind::Just, &["justfile", "app/Justfile", "JUSTFILE", ".justfile", "ci.just"]);
    assert_eq!(Kind::detect("bin/ci", "#!/usr/bin/env -S just --justfile"), Some(Kind::Just));
    assert_ne!(Kind::detect("justfile.md", ""), Some(Kind::Just));
    lexed(Kind::Just, lex::Lang::Just, "# ");
}

#[test]
fn a_taskfile_is_known_by_its_name_and_colored_as_go_templates_over_yaml() {
    assert_kind(Kind::Task, &["Taskfile.yml", "app/taskfile.yaml", "Taskfile.dist.yml"]);
    assert_kind(Kind::Yaml, &["tasks.yml", "my-taskfile.yml", "taskfiles.yml"]);
    lexed(Kind::Task, lex::Lang::Template(lex::Template::Go, lex::Host::Yaml), "# ");
}

#[test]
fn an_apparmor_profile_is_known_by_its_folder_or_its_first_line_and_colored_by_lex() {
    for path in [
        "/etc/apparmor.d/usr.bin.firefox",
        "/etc/apparmor.d/docker-default",
        "/etc/apparmor.d/abstractions/base",
        "/etc/apparmor.d/abstractions/apache2-common",
        "/etc/apparmor.d/tunables/home.d/ubuntu",
        "/etc/apparmor.d/local/usr.sbin.cupsd",
        "/etc/apparmor.d/disable/usr.bin.foo.pl",
        "profiles/apparmor.d/groups/browsers/chromium",
        "deploy/app.apparmor",
    ] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::AppArmor), "{path}");
    }
    for path in [
        "/etc/apparmor.d/local/README",
        "apparmor.d/README.md",
        "apparmor.d/notes.txt",
        "apparmor.d/.gitignore",
        "/etc/apparmor.d/cache/usr.bin.firefox",
        "/etc/apparmor/parser.conf",
        "usr.bin.firefox",
    ] {
        assert_ne!(Kind::detect(path, ""), Some(Kind::AppArmor), "{path}");
    }
    let profile = "# A profile.\n\nabi <abi/3.0>,\n\n/usr/bin/foo {\n}\n";
    assert_eq!(Kind::detect("usr.bin.foo", profile), Some(Kind::AppArmor));
    assert_eq!(Kind::detect("usr.bin.foo", "#include <tunables/global>\n"), Some(Kind::AppArmor));
    assert_eq!(Kind::detect("notes", "# abi <abi/3.0>,\n"), None);
    let untitled = crate::workspace::paths::untitled_path("Untitled-1");
    for line in ["#include <tunables/global>", "include <abstractions/base>", "abi <abi/4.0>,"] {
        assert_eq!(Kind::detect(&untitled, line), Some(Kind::AppArmor), "{line}");
    }
    assert_eq!(Kind::detect(&untitled, "#include <stdio.h>"), Some(Kind::C));
    let tag = Kind::AppArmor.tag().unwrap();
    assert_eq!(tag.mark, ui::tree::Mark::Text("{}"));
    for other in [Kind::Json, Kind::Hcl, Kind::Nginx, Kind::Caddyfile] {
        assert_ne!(other.tag().map(|tag| tag.hue), Some(tag.hue), "{other:?}");
    }
    lexed(Kind::AppArmor, lex::Lang::AppArmor, "# ");
    assert_eq!(Kind::AppArmor.name(), "AppArmor");
    assert_eq!(Kind::AppArmor.file_name("usr.bin.foo"), "usr.bin.foo.apparmor");
}

#[test]
fn a_file_in_an_apparmor_folder_is_apparmor_if_empty_or_starting_with_a_statement() {
    let statements = [
        "",
        "# Site rules.\n\nowner @{HOME}/.cache/** rw,\n",
        "capability net_admin,\n",
        "deny /etc/shadow r,  # Never.\n",
        "@{APP_DIRS} = /opt/app /srv/app\n",
        "include if exists <local/foo>\n",
        "#include \"/etc/apparmor/extra\"\n",
        "profile foo /usr/bin/foo flags=(complain) {\n}\n",
        "abi <abi/3.0>,\n",
    ];
    for path in ["deploy/apparmor/nginx", "security/apparmor/profiles/a/b"] {
        for start in statements {
            assert_eq!(Kind::detect(path, start), Some(Kind::AppArmor), "{path} {start:?}");
        }
        for start in ["Notes on profiles\n", "capability net_admin\n"] {
            assert_eq!(Kind::detect(path, start), None, "{path} {start:?}");
        }
    }
    let documents =
        ["deploy/apparmor/README", "deploy/apparmor/notes.txt", "deploy/apparmor/.keep"];
    for path in documents.into_iter().chain(["deploy/nginx", "deploy/apparmor"]) {
        let kind = Kind::detect(path, "capability net_admin,\n");
        assert_ne!(kind, Some(Kind::AppArmor), "{path}");
    }
    assert_eq!(Kind::detect("apparmor/parser.conf", "write-cache\n"), Some(Kind::Ini));
    assert_eq!(Kind::detect("apparmor/run", "#!/bin/sh\n/usr/bin/foo,\n"), Some(Kind::Shell));
}

#[test]
fn an_sql_file_is_colored_by_lex() {
    let kind = Kind::detect("a.sql", "").unwrap();
    assert_eq!(kind.lang(), Some(lex::Lang::Sql));
}

#[test]
fn a_tex_file_is_known_by_its_extensions_and_colored_by_lex() {
    for path in
        ["paper.tex", "a.ltx", "a.latex", "style.sty", "thesis.cls", "pkg.dtx", "paper.tex.bak"]
    {
        assert_eq!(Kind::detect(path, ""), Some(Kind::Tex), "{path}");
    }
    lexed(Kind::Tex, lex::Lang::Tex, "% ");
}

#[test]
fn a_lean_file_is_colored_by_lex() {
    let kind = Kind::detect("Mathlib/Data/Nat/Basic.lean", "").unwrap();
    assert_eq!(kind, Kind::Lean);
    assert_eq!(kind.lang(), Some(lex::Lang::Lean));
    assert_eq!(kind.rules().comment, Some("-- "));
}

#[test]
fn a_dafny_file_is_colored_by_lex_and_served_by_dafny() {
    let kind = Kind::detect("src/Sort.dfy", "").unwrap();
    assert_eq!(kind, Kind::Dafny);
    assert_eq!(kind.lang(), Some(lex::Lang::Dafny));
    assert_eq!(kind.rules().comment, Some("// "));
    assert_eq!(Kind::Dafny.command(), Some(("dafny", &["dafny", "server"][..])));
    assert_eq!(Kind::Dafny.language_id("Sort.dfy"), Some("dafny"));
}

#[test]
fn hardware_and_coq_files_are_colored_by_lex() {
    use lex::Lang;
    for (path, text, kind, lang, comment) in [
        ("rtl/fifo.vh", "", Kind::Verilog, Lang::Verilog, Some("// ")),
        ("rtl/fifo.sv", "", Kind::SystemVerilog, Lang::Verilog, Some("// ")),
        ("rtl/pkg.svh", "", Kind::SystemVerilog, Lang::Verilog, Some("// ")),
        ("rtl/uart.vhd", "", Kind::Vhdl, Lang::Vhdl, Some("-- ")),
        ("rtl/uart.vhdl", "", Kind::Vhdl, Lang::Vhdl, Some("-- ")),
        ("rtl/fifo.v", "module fifo;", Kind::Verilog, Lang::Verilog, Some("// ")),
        ("theories/Sort.v", "Require Import List.", Kind::Coq, Lang::Coq, None),
    ] {
        assert_eq!(Kind::detect(path, text), Some(kind), "{path}");
        assert_eq!(kind.lang(), Some(lang));
        assert_eq!(kind.rules().comment, comment);
    }
}

#[test]
fn assembly_files_are_colored_by_lex() {
    use lex::Lang;
    for (path, kind, lang, comment) in [
        ("arch/x86/entry.S", Kind::Gas, Lang::Gas, "# "),
        ("out/main.s", Kind::Gas, Lang::Gas, "# "),
        ("boot/hello.asm", Kind::Nasm, Lang::Nasm, "; "),
        ("boot/hello.nasm", Kind::Nasm, Lang::Nasm, "; "),
    ] {
        assert_eq!(Kind::detect(path, ""), Some(kind), "{path}");
        assert_eq!(kind.lang(), Some(lang));
        assert_eq!(kind.rules().comment, Some(comment));
        assert!(!kind.rules().soft_tabs);
    }
    assert_eq!(Kind::Gas.tag().map(|tag| tag.mark), Some(ui::tree::Mark::Text("as")));
    assert_eq!(Kind::Nasm.tag().map(|tag| tag.mark), Some(ui::tree::Mark::Text("asm")));
}

#[test]
fn a_dot_v_file_is_verilog_or_coq_by_the_start_of_its_text_and_unknown_before_it_is_read() {
    assert_eq!(Kind::detect("a.v", ""), None);
    // The license comment fills the first line, so the code after it decides.
    let verilog =
        "// Copyright the authors.\n\n`timescale 1ns/1ps\nmodule m(input a);\nendmodule\n";
    let coq = "(* Copyright the authors. *)\n\nFrom Coq Require Import List.\nLemma l : True.\n";
    assert_eq!(Doc::new("a.v", verilog.into(), None).kind(), Some(Kind::Verilog));
    assert_eq!(Doc::new("a.v", coq.into(), None).kind(), Some(Kind::Coq));
    assert_eq!(Doc::new("a.v~", verilog.into(), None).kind(), Some(Kind::Verilog));
    // A file with no sign of either language is Coq, as ripcloc counts it.
    assert_eq!(Doc::new("a.v", "\n\n".into(), None).kind(), Some(Kind::Coq));
    let root = folder("dot-v", &[("rtl.v", verilog), ("proof.v", coq)]);
    let kind = |name: &str| {
        let start = crate::workspace::files::start(&root.join(name));
        start.and_then(|bytes| Kind::detect(name, &crate::workspace::files::start_text(bytes)))
    };
    assert_eq!(kind("rtl.v"), Some(Kind::Verilog));
    assert_eq!(kind("proof.v"), Some(Kind::Coq));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_file_without_a_deciding_extension_is_of_the_kind_of_its_shebang() {
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env bash\necho"), Some(Kind::Shell));
    assert_eq!(Kind::detect("bin/run", "#!/bin/zsh"), Some(Kind::Shell));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env python3\n"), Some(Kind::Python));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env -S uv run --script"), Some(Kind::Python));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/python3.12"), Some(Kind::Python));
    assert_eq!(Kind::detect("a.py", "#!/bin/bash\n"), Some(Kind::Python));
    assert_eq!(Kind::detect("bin/run", "echo"), None);
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env ruby\n"), Some(Kind::Ruby));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env node\n"), Some(Kind::JavaScript));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env -S deno run\n"), Some(Kind::JavaScript));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/perl5.36\n"), Some(Kind::Perl));
    assert_eq!(Kind::detect("bin/run", "#!/usr/bin/env LANG=C bash\n"), Some(Kind::Shell));
    assert_eq!(Kind::detect("bin/run", "\u{feff}#!/bin/sh\n"), Some(Kind::Shell));
}

#[test]
fn every_kind_with_a_server_names_its_language_by_the_protocols_identifier() {
    for kind in Kind::TEXT {
        assert_eq!(kind.command().is_some(), kind.language_id("a").is_some(), "{kind:?}");
    }
    assert_eq!(Kind::ObjC.language_id("a.m"), Some("objective-c"));
    assert_eq!(Kind::Tsx.language_id("a.tsx"), Some("typescriptreact"));
    assert_eq!(Kind::CSharp.language_id("a.cs"), Some("csharp"));
    assert_eq!(Kind::JavaScript.language_id("src/App.jsx"), Some("javascriptreact"));
    assert_eq!(Kind::JavaScript.language_id("src/App.JSX"), Some("javascriptreact"));
    assert_eq!(Kind::JavaScript.language_id("src/app.js"), Some("javascript"));
}

#[test]
fn every_extension_and_fence_name_of_a_kind_with_a_lexer_names_its_lexer() {
    for kind in Kind::ALL.iter().copied().filter(|kind| kind.lang().is_some()) {
        let language = kind.filetype();
        for name in language.extensions.iter().chain(language.fences) {
            assert_eq!(
                Kind::from_fence(name).and_then(Kind::lang),
                kind.lang(),
                "{name} of {kind:?}"
            );
        }
    }
}

#[test]
fn a_fence_names_a_language_in_any_case_and_a_template_over_the_host_that_its_name_gives() {
    use lex::{Host, Lang, Template};
    let lang = |info: &str| crate::filetype::FENCES.lang(info);
    assert_eq!(lang("Python"), Some(Lang::Python));
    assert_eq!(lang("hbs"), Some(Lang::Template(Template::Handlebars, Host::Html)));
    assert_eq!(lang("django"), Some(Lang::Template(Template::Jinja, Host::Html)));
    assert_eq!(lang("j2"), Some(Lang::Template(Template::Jinja, Host::Text)));
    assert_eq!(lang("gotemplate"), Some(Lang::Template(Template::Go, Host::Text)));
    assert_eq!(lang("go-html-template"), Some(Lang::Template(Template::Go, Host::Html)));
    assert_eq!(lang("helm"), Some(Lang::Template(Template::Go, Host::Yaml)));
    assert_eq!(lang("mk"), Some(Lang::Make));
    assert_eq!(lang("brainfuck"), None);
}

#[test]
fn a_shebang_decides_a_shared_extension_before_its_start_is_scored() {
    assert_eq!(Kind::detect("gen.pl", "#!/usr/bin/perl -w\nfoo.\nbar.\nbaz.\n"), Some(Kind::Perl));
    assert_eq!(
        Kind::detect("main.pl", "#!/usr/bin/env swipl\nmain :- true.\n"),
        Some(Kind::Prolog)
    );
    assert_eq!(Kind::detect("lit.fs", "\u{feff}#version 330\n"), Some(Kind::Glsl));
}

#[test]
fn an_extension_is_read_in_any_case_and_a_backup_of_a_shared_extension_is_still_shared() {
    assert_eq!(Kind::detect("Main.RS", ""), Some(Kind::Rust));
    assert_eq!(Kind::detect("boot.S", ""), Some(Kind::Gas));
    assert_eq!(Kind::detect("boot.s", ""), Some(Kind::Gas));
    assert_eq!(Kind::detect("vec.C", ""), Some(Kind::Cpp));
    assert_eq!(Kind::detect("vec.c", ""), Some(Kind::C));
    assert_eq!(Kind::detect("Store.H", "@interface Store\n"), Some(Kind::ObjC));
    for path in ["store.h.bak", "gen.pl~", "lit.FS", "a.v.orig"] {
        assert!(crate::filetype::shared_extension(path), "{path}");
    }
    assert!(!crate::filetype::shared_extension("a.rs.bak"));
}

#[test]
fn a_files_name_or_folder_decides_its_kind_in_order_before_its_extension() {
    let kind = |path| Kind::detect(path, "");
    assert_eq!(kind("/etc/nginx/conf.d/default.conf"), Some(Kind::Nginx), "nginx before INI");
    assert_eq!(
        kind("/etc/apparmor.d/abstractions/base.conf"),
        Some(Kind::AppArmor),
        "AppArmor before INI"
    );
    assert_eq!(
        kind("/etc/apparmor.d/local/Makefile"),
        Some(Kind::AppArmor),
        "AppArmor before a name"
    );
    assert_eq!(kind("/etc/apparmor.d/local/id_rsa"), Some(Kind::AppArmor), "AppArmor before a key");
    assert_eq!(
        Kind::detect("requirements/CMakeLists.txt", "requests"),
        Some(Kind::CMake),
        "a name before pip"
    );
    assert_eq!(kind("compose.yaml"), Some(Kind::Compose), "Compose before YAML");
    assert_eq!(kind("deploy/prod.env"), Some(Kind::Shell), "dotenv before its extension");
    assert_eq!(kind("site/.gitignore"), Some(Kind::Ignore));
    assert_eq!(kind("queries/highlights.scm"), Some(Kind::TreeSitter), "a query before Scheme");
    assert_eq!(kind("lib/match.scm"), Some(Kind::Scheme));
    let jinja = Some(Kind::Template(lex::Template::Jinja, lex::Host::Text));
    assert_eq!(kind("Dockerfile.j2"), jinja, "a template before a Dockerfile's name");
    assert_eq!(
        kind("Dockerfile.py"),
        Some(Kind::Python),
        "an extension before a Dockerfile's name"
    );
    assert_eq!(kind("Dockerfile.dev"), Some(Kind::Dockerfile));
    assert_eq!(kind("bin/run"), None);
}

#[test]
fn a_first_line_that_two_languages_could_open_with_is_of_the_language_tried_first() {
    let buffer = crate::workspace::paths::untitled_path("Untitled");
    let kind = |text| Kind::detect(&buffer, text);
    assert_eq!(kind("#include <tunables/global>"), Some(Kind::AppArmor), "AppArmor before C");
    assert_eq!(kind("#include <metal_stdlib>"), Some(Kind::Metal), "Metal before C");
    assert_eq!(kind("package main;"), Some(Kind::Java), "Java before Go");
    assert_eq!(kind("import java.util.List;"), Some(Kind::Java), "Java before Python");
    assert_eq!(kind("import Foundation"), Some(Kind::Swift), "Swift before Python");
    assert_eq!(kind("import Lean"), Some(Kind::Lean), "Lean before Python");
    assert_eq!(kind("import os"), Some(Kind::Python), "Python before JavaScript");
    assert_eq!(kind("import \"./app.css\";"), Some(Kind::JavaScript));
    assert_eq!(kind("from rust:1 import x"), Some(Kind::Python), "Python before a Dockerfile");
    assert_eq!(kind("module \"vpc\" {"), Some(Kind::Terraform));
    assert_eq!(kind("module Main where"), Some(Kind::Haskell));
    assert_eq!(kind("#!/bin/sh"), Some(Kind::Shell), "a shebang before any opening");
}

#[test]
fn no_extension_decides_two_kinds_and_a_shared_extension_decides_none() {
    let mut seen = std::collections::HashMap::new();
    for (kind, extensions) in crate::filetype::EXTENSIONS {
        for extension in *extensions {
            assert_eq!(seen.insert(*extension, *kind), None, "{extension}");
            assert!(!crate::filetype::SHARED.contains(extension), "{extension}");
        }
    }
    assert_eq!(Kind::detect("a.h", ""), Some(Kind::C));
    assert_eq!(Kind::detect("a.h", "class A {\npublic:\n};\n"), Some(Kind::Cpp));
    assert_eq!(Kind::detect("a.pl", ""), Some(Kind::Perl));
    assert_eq!(Kind::detect("a.v", ""), None);
    assert_eq!(Kind::detect("a.cl", ""), Some(Kind::C));
    assert_eq!(Kind::detect("a.fs", ""), None);
}

#[test]
fn a_buffer_takes_its_kind_from_a_shebang_or_a_first_line_that_only_one_language_opens_with() {
    let buffer = crate::workspace::paths::untitled_path("Untitled");
    let kind = |text| Kind::detect(&buffer, text);
    assert_eq!(kind("#!/usr/bin/env python3\nprint(1)"), Some(Kind::Python));
    assert_eq!(kind("fn main() {}"), Some(Kind::Rust));
    assert_eq!(kind("use std::io;"), Some(Kind::Rust));
    assert_eq!(kind("package main"), Some(Kind::Go));
    assert_eq!(kind("package com.example.app;"), Some(Kind::Java));
    assert_eq!(kind("import java.util.List;"), Some(Kind::Java));
    assert_eq!(kind("using System.Linq;"), Some(Kind::CSharp));
    assert_eq!(kind("#version 450 core"), Some(Kind::Glsl));
    assert_eq!(kind("#include <metal_stdlib>"), Some(Kind::Metal));
    assert_eq!(kind("#include <stdio.h>"), Some(Kind::C));
    assert_eq!(kind("import SwiftUI"), Some(Kind::Swift));
    assert_eq!(kind("import Foundation"), Some(Kind::Swift));
    assert_eq!(kind("(module $m"), Some(Kind::Wat));
    assert_eq!(kind("use strict;"), Some(Kind::Perl));
    assert_eq!(kind(":- module(lists, [app/3])."), Some(Kind::Prolog));
    assert_eq!(kind("#!/usr/bin/env perl"), Some(Kind::Perl));
    assert_eq!(kind("From Coq Require Import List."), Some(Kind::Coq));
    assert_eq!(kind("Require Import Arith."), Some(Kind::Coq));
    assert_eq!(kind("`timescale 1ns / 1ps"), Some(Kind::Verilog));
    assert_eq!(kind("LIBRARY IEEE;"), Some(Kind::Vhdl));
    assert_eq!(kind(".globl main"), Some(Kind::Gas));
    assert_eq!(kind(".intel_syntax noprefix"), Some(Kind::Gas));
    assert_eq!(kind("BITS 64"), Some(Kind::Nasm));
    assert_eq!(kind("section .text"), Some(Kind::Nasm));
    assert_eq!(kind("import os"), Some(Kind::Python));
    assert_eq!(kind("from pathlib import Path"), Some(Kind::Python));
    assert_eq!(kind("def f(x):"), Some(Kind::Python));
    assert_eq!(kind("import React from 'react';"), Some(Kind::JavaScript));
    assert_eq!(kind("<!DOCTYPE html>"), Some(Kind::Html));
    assert_eq!(kind("<?xml version=\"1.0\"?>"), Some(Kind::Xml));
    assert_eq!(kind("diff --git a/x b/x"), Some(Kind::Diff));
    assert_eq!(kind("#include <stdio.h>"), Some(Kind::C));
    assert_eq!(kind("#import <Foundation/Foundation.h>"), Some(Kind::ObjC));
    assert_eq!(kind("@import UIKit;"), Some(Kind::ObjC));
    assert_eq!(kind("FROM rust:1"), Some(Kind::Dockerfile));
    assert_eq!(kind("cmake_minimum_required(VERSION 3.20)"), Some(Kind::CMake));
    assert_eq!(kind("SELECT 1;"), Some(Kind::Sql));
    assert_eq!(kind("{\"a\": 1}"), Some(Kind::Json));
    assert_eq!(kind("\\documentclass{article}"), Some(Kind::Tex));
    assert_eq!(kind("import Mathlib.Data.Nat.Basic"), Some(Kind::Lean));
    assert_eq!(kind("/-! # Shelves -/"), Some(Kind::Lean));
    assert_eq!(kind("#lang racket"), Some(Kind::Racket));
    assert_eq!(kind("(ns app.core"), Some(Kind::Clojure));
    assert_eq!(kind("(defpackage #:shop"), Some(Kind::CommonLisp));
    assert_eq!(kind("(in-package #:shop)"), Some(Kind::CommonLisp));
    assert_eq!(kind("(define-library (shop stock)"), Some(Kind::Scheme));
    assert_eq!(kind("{-# LANGUAGE GADTs #-}"), Some(Kind::Haskell));
    assert_eq!(kind("module Main where"), Some(Kind::Haskell));
    for plain in
        ["", "notes for today", "def is a keyword", "select a plan", "[section]", "# Title"]
    {
        assert_eq!(kind(plain), None, "{plain}");
    }
    assert_eq!(
        Kind::detect("notes", "fn main() {}"),
        Some(Kind::Rust),
        "a file of no kind is told"
    );
    assert_eq!(
        Kind::detect("usr.bin.foo", "# Foo.\n\n#include <tunables/global>\n"),
        Some(Kind::AppArmor)
    );
    assert_eq!(Kind::detect("lib", "// Copyright.\n//! Shelves.\n"), Some(Kind::Rust));
    assert_eq!(kind("# Imports.\nimport os"), Some(Kind::Python), "past a comment of the row");
    for plain in ["Bits and pieces", "# Notes\n\nfn main() {}", "Notes\n{"] {
        assert_eq!(Kind::detect("notes", plain), None, "{plain:?}");
    }
    assert_eq!(
        Kind::detect("run", "#!/opt/tool\nfn main() {}"),
        None,
        "an unknown shebang decides"
    );
    assert_eq!(Kind::detect("notes.txt", "fn main() {}"), None, "a `.txt` file is plain text");
}

#[test]
fn every_language_that_can_be_chosen_names_a_file_that_is_of_it() {
    for kind in Kind::TEXT {
        // A `.v` file's Verilog is told from Coq only by its start.
        let line = match kind {
            Kind::Verilog => "module m;",
            Kind::Coq => "Lemma l : True.",
            _ => "",
        };
        let path = parent(kind).to_string() + &kind.file_name("a");
        assert_eq!(Kind::detect(&path, line), Some(kind), "{kind:?}");
    }
    let names: Vec<_> = Kind::TEXT.iter().map(|k| k.name().to_lowercase()).collect();
    assert!(names.is_sorted(), "{names:?}");
}

#[test]
fn every_kind_owns_its_line_comment() {
    let mark = |path| Kind::detect(path, "").map(Kind::rules).and_then(|rules| rules.comment);
    let marks =
        [("a.rs", Some("// ")), ("a.sql", Some("-- ")), ("a.py", Some("# ")), ("a.html", None)];
    for (path, comment) in marks {
        assert_eq!(mark(path), comment, "{path}");
    }
}

#[test]
fn a_requirements_file_is_told_by_its_name_and_its_first_line() {
    let pinned = "# This file was autogenerated by uv";
    for path in ["requirements.txt", "app/requirements-dev.txt", "requirements/base.in"] {
        assert_eq!(Kind::detect(path, pinned), Some(Kind::Pip), "{path}");
        assert_eq!(Kind::detect(path, "Django~=5.0"), Some(Kind::Pip), "{path}");
    }
    assert_eq!(Kind::detect("constraints.txt", "-c base.txt"), Some(Kind::Pip));
    assert_eq!(Kind::detect("requirements.txt", "The tool shall be fast."), None);
    assert_eq!(
        Kind::detect("requirements.txt", ""),
        Some(Kind::Pip),
        "a new file takes its name's kind"
    );
    assert_eq!(Kind::detect("requirements.txt", "# Pinned.\n\nrequests\n"), Some(Kind::Pip));
    assert_eq!(Kind::detect("requirements.txt", "# Notes.\nThe tool shall be fast."), None);
    assert_eq!(Kind::detect("notes.txt", "requests"), None);
    assert_eq!(Kind::detect("requirements.md", "requests"), Some(Kind::Markdown));
}

#[test]
fn a_file_that_is_not_text_has_a_row_that_change_language_mode_does_not_offer() {
    let rows = [("b/c.OTF", Kind::Font), ("d.woff2", Kind::Font), ("a.PNG", Kind::Image)];
    for (path, kind) in rows.into_iter().chain([("t.parquet", Kind::Parquet)]) {
        assert_eq!(Kind::detect(path, ""), Some(kind), "{path}");
        assert!(!Kind::TEXT.contains(&kind), "{path}");
    }
    assert_eq!(Kind::detect("a.png.bak", ""), None);
    assert_eq!(Kind::detect("a.HEIC", "").is_some(), cfg!(target_os = "macos"));
    assert_eq!(Kind::tag_for("a.png", Kind::detect("a.png", "")), Kind::Svg.tag());
}

#[test]
fn a_mermaid_file_is_colored_by_lex() {
    assert_kind(Kind::Mermaid, &["flow.mmd", "docs/sequence.mermaid"]);
    let untitled = crate::workspace::paths::untitled_path("Untitled-1");
    assert_eq!(Kind::detect(&untitled, "sequenceDiagram"), Some(Kind::Mermaid));
    lexed(Kind::Mermaid, lex::Lang::Mermaid, "%% ");
}

#[test]
fn a_mermaid_file_and_an_svg_share_the_vector_preview_and_only_mermaid_turns_its_text_into_svg() {
    let preview = |kind: Kind| kind.filetype().preview.map(|preview| preview as *const _);
    assert_eq!(preview(Kind::Mermaid), preview(Kind::Svg));
    assert!(Kind::Mermaid.filetype().svg.is_some() && Kind::Svg.filetype().svg.is_none());
    assert!(Kind::svg_for(lex::Lang::Mermaid).is_some());
    assert!(Kind::svg_for(lex::Lang::Html).is_none());
}

/// The folder that tells the files of `kind` from those of a kind with the same names.
fn parent(kind: Kind) -> &'static str {
    match kind {
        Kind::TreeSitter => "queries/",
        Kind::Theme => "ded/themes/",
        Kind::Shortcuts | Kind::Preferences | Kind::Decorations => "ded/",
        Kind::Language => "ded/languages/",
        Kind::LanguageServer => "ded/servers/",
        _ => "",
    }
}

/// Searches the names of `kind` for a file that [`Kind::detect`] reads as `kind` while holding `text`.
fn file_name(kind: Kind, text: &str) -> Option<String> {
    use crate::filetype::FileName;
    let row = kind.filetype();
    let file = match row.file {
        FileName::First => None,
        FileName::Extension(extension) => Some(format!("a.{extension}")),
        FileName::Whole(name) => Some(name.to_string()),
    };
    let extensions = row.extensions.iter().map(|extension| format!("a.{extension}"));
    let names = row.filenames.iter().map(|name| name.to_string());
    let files = file.into_iter().chain(extensions).chain(names);
    let mut files = files.map(|file| parent(kind).to_string() + &file);
    files.find(|name| Kind::detect(name, text) == Some(kind))
}

/// Writes a test for each shard of the kinds that their idle windows do not redraw.
///
/// A shard opens its windows at once, since they mostly wait and an idle test still takes a slot of nextest.
macro_rules! idle_tests {
    ($($name:ident => $shard:literal),* $(,)?) => {
        const SHARDS: &[usize] = &[$($shard),*];
        $(
            #[test]
            fn $name() {
                assert_no_idle_redraws($shard);
            }
        )*
    };
}

idle_tests! {
    no_kind_with_a_sample_redraws_while_idle_0 => 0,
    no_kind_with_a_sample_redraws_while_idle_1 => 1,
    no_kind_with_a_sample_redraws_while_idle_2 => 2,
    no_kind_with_a_sample_redraws_while_idle_3 => 3,
    no_kind_with_a_sample_redraws_while_idle_4 => 4,
}

#[test]
fn the_shards_are_numbered_in_order_so_that_no_kind_is_left_out() {
    assert!(SHARDS.iter().copied().eq(0..SHARDS.len()));
}

/// Counts down once its window has opened, or has failed to.
struct Opening<'a>(&'a AtomicUsize);

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Opens a sample of each kind in `shard` and fails with every window that draws or is woken while idle.
fn assert_no_idle_redraws(shard: usize) {
    let sampled =
        Kind::TEXT.into_iter().filter_map(|kind| Some((kind, lex::sample(kind.lang()?)?)));
    let files: Vec<(Kind, String, &str)> = sampled
        .skip(shard)
        .step_by(SHARDS.len())
        .map(|(kind, text)| {
            (kind, file_name(kind, text).unwrap_or_else(|| panic!("{kind:?}")), text)
        })
        .collect();
    let (turns, unopened) = (std::sync::Mutex::new(()), AtomicUsize::new(files.len()));
    // Each window has a thread of its own, since the check waits for other threads to wake it.
    let failures: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (files.iter())
            .map(|(kind, name, text)| {
                let (turns, unopened) = (&turns, &unopened);
                scope.spawn(move || {
                    // Windows that all open at once starve each other's walks on a machine of few cores.
                    let opening = Opening(unopened);
                    let turn = crate::system::work::lock(turns);
                    let folder = format!("idle-{}", name.replace(['.', '/'], "-"));
                    let (screen, mut app) = crate::testing::window(&folder, &[(name, text)]);
                    // No language server starts, since the servers that a machine has vary.
                    // The language server feature tests that a window with a served file stays idle.
                    app.shared.limits.message_size = 0;
                    crate::testing::opened(&screen, &mut app, name);
                    // A slow machine may still be walking the folder again after its watch started.
                    crate::testing::walked(&screen, &mut app);
                    drop((turn, opening));
                    // A window that opens wakes the others, so none is idle until every one has opened.
                    while unopened.load(Ordering::SeqCst) > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    // The file is left idle in the view that it opens in, then in its row's preview and in its code.
                    let preview = kind.filetype().preview.map(|preview| preview.command);
                    let commands = [None].into_iter().chain(preview.map(Some));
                    let mut failures = Vec::new();
                    for command in commands.chain([Some(Command::ShowCode)]) {
                        if let Some(command) = command {
                            app.run_command(&screen.ctx, command, On::Shown);
                        }
                        let activity = crate::testing::idle_activity(&screen, &mut app);
                        if !activity.quiet() {
                            let view = command.map_or("opened".into(), |c| format!("{c:?}"));
                            failures.push(format!("{kind:?} in {name}, {view}: {activity:#?}"));
                        }
                    }
                    failures
                })
            })
            .collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "these windows are not idle:\n{}", failures.join("\n"));
}

#[test]
fn only_a_csv_and_a_tsv_keep_their_first_line_in_sight_as_a_header() {
    let headed: Vec<Kind> = Kind::ALL.iter().copied().filter(|k| k.header()).collect();
    assert_eq!(headed, [Kind::Csv, Kind::Tsv]);
}

#[test]
fn a_template_has_css_within_it_only_where_its_host_is_html() {
    use lex::{Host, Template};
    use ui::code::Styles;
    assert_eq!(Kind::Template(Template::Erb, Host::Html).styles(), Styles::Embedded);
    assert_eq!(Kind::Template(Template::Go, Host::Yaml).styles(), Styles::None);
}

#[test]
fn only_pythons_docs_are_rewritten_from_restructured_text() {
    let docs = "Usage\n-----\n\nRun it::\n\n    make x";
    assert_eq!(Kind::Python.docs(docs), "## Usage\n\nRun it:\n\n```\nmake x\n```\n");
    assert_eq!(Kind::Rust.docs(docs), docs);
}

#[test]
fn a_script_that_the_editor_plays_is_known_by_its_double_extension() {
    assert_kind(Kind::DedPlay, &["shots/csharp.play.ded", "shots/scratch/Theme.PLAY.DED"]);
    assert_ne!(Kind::detect("notes.ded", ""), Some(Kind::DedPlay));
    lexed(Kind::DedPlay, lex::Lang::DedPlay, "# ");
}

#[test]
fn json_lines_are_a_kind_apart_from_json_so_that_a_formatter_of_json_never_runs_on_them() {
    assert_kind(Kind::JsonLines, &["a.jsonl", "logs/a.ndjson", "A.JSONL"]);
    assert_kind(Kind::Json, &["a.json", "a.jsonc", "a.json5"]);
    assert_eq!(Kind::from_fence("jsonl"), Some(Kind::JsonLines));
    assert_eq!(Kind::JsonLines.stem(), "json-lines");
}

#[test]
fn a_log_is_colored_by_lex_and_has_no_comments() {
    assert_kind(Kind::Log, &["app.log", "logs/2026-12-17.LOG"]);
    assert_eq!(Kind::Log.lang(), Some(lex::Lang::Log));
    assert_eq!(Kind::Log.rules().comment, None);
}
