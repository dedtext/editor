use ui::testing::Screenshot;

use crate::document::{Doc, Syntax, Text, TextView};
use crate::filetype::Kind;
use crate::testing::{colors, draw_until, folder, opened, opened_in, retype, window};
use crate::window::Root;

/// Lexes `text` as a file of `kind` and lists the text of each colored run with its token.
fn runs(kind: Kind, text: &str) -> Vec<(&str, lex::Token)> {
    colors(&mut Syntax::from_kind(Some(kind)), text)
}

/// The colored runs of a text.
trait Colored {
    /// Asserts that the runs contain each run of `expected`.
    fn contains_all(&self, expected: &[(&str, lex::Token)]);
}

impl Colored for [(&str, lex::Token)] {
    fn contains_all(&self, expected: &[(&str, lex::Token)]) {
        for expected in expected {
            assert!(self.contains(expected), "{expected:?} in {self:?}");
        }
    }
}

/// The words of a text with the token of each.
type Words<'t> = &'t [(&'t str, Option<lex::Token>)];

/// Asserts that the lexer of `kind` colors each word of `expected` in `text`.
///
/// A word is found as the first run whose text it is, and a token of none means that no run is that word.
fn agree(kind: Kind, text: &str, expected: Words) {
    let lexed = runs(kind, text);
    for &(word, token) in expected {
        let found = lexed.iter().find(|(run, _)| *run == word).map(|&(_, token)| token);
        assert_eq!(found, token, "{kind:?} {word:?} in {lexed:?}");
    }
}

#[test]
fn literal_constants_are_keywords_and_numbers_stay_numbers() {
    use lex::Token::{Keyword, Number};
    let cases: [(Kind, &str, Words); 11] = [
        (
            Kind::Rust,
            "fn f() -> bool { let n = 1; let x = 2.5; true || false }\n",
            &[
                ("true", Some(Keyword)),
                ("false", Some(Keyword)),
                ("1", Some(Number)),
                ("2.5", Some(Number)),
            ],
        ),
        (
            Kind::C,
            "int f(void) { if (p == NULL) return true; return FALSE; }\n",
            &[("NULL", Some(Keyword)), ("true", Some(Keyword)), ("FALSE", Some(Keyword))],
        ),
        (
            Kind::Cpp,
            "bool f() { return p == nullptr || false; }\n",
            &[("nullptr", Some(Keyword)), ("false", Some(Keyword))],
        ),
        (
            Kind::JavaScript,
            "let a = [true, null, undefined, 1];\n",
            &[
                ("true", Some(Keyword)),
                ("null", Some(Keyword)),
                ("undefined", Some(Keyword)),
                ("1", Some(Number)),
            ],
        ),
        (
            Kind::TypeScript,
            "let a = [false, null];\n",
            &[("false", Some(Keyword)), ("null", Some(Keyword))],
        ),
        (
            Kind::Java,
            "class A { Object f() { return x ? null : true; } }\n",
            &[("null", Some(Keyword)), ("true", Some(Keyword))],
        ),
        (
            Kind::Go,
            "package a\n\nconst (\n\tb = iota\n)\n\nvar x = []any{true, nil}\n",
            &[("iota", Some(Keyword)), ("true", Some(Keyword)), ("nil", Some(Keyword))],
        ),
        (
            Kind::Ruby,
            "x = [true, nil, 3]\n",
            &[("true", Some(Keyword)), ("nil", Some(Keyword)), ("3", Some(Number))],
        ),
        (
            Kind::Json,
            "[true, null, 2]\n",
            &[("true", Some(Keyword)), ("null", Some(Keyword)), ("2", Some(Number))],
        ),
        (
            Kind::Yaml,
            "a: true\nb: null\nc: 4\n",
            &[("true", Some(Keyword)), ("null", Some(Keyword)), ("4", Some(Number))],
        ),
        (
            Kind::Hcl,
            "a = true\nb = null\nc = 5\n",
            &[("true", Some(Keyword)), ("null", Some(Keyword)), ("5", Some(Number))],
        ),
    ];
    for (kind, text, expected) in cases {
        agree(kind, text, expected);
    }
}

#[test]
fn a_preprocessor_directive_is_a_keyword_and_its_header_a_string() {
    use lex::Token::{Keyword, String as Str};
    let text = "#include <stdio.h>\n#pragma once\n#ifdef DEBUG\n#endif\nint x;\n";
    let expected = [
        ("#include", Some(Keyword)),
        ("<stdio.h>", Some(Str)),
        ("#pragma", Some(Keyword)),
        ("#ifdef", Some(Keyword)),
        ("#endif", Some(Keyword)),
    ];
    for kind in [Kind::C, Kind::Cpp] {
        agree(kind, text, &expected);
    }
}

#[test]
fn the_receiver_is_a_builtin_but_rust_paths_keep_self_and_super_as_keywords() {
    use lex::Token::{Builtin, Keyword};
    let cases: [(Kind, &str, Words); 8] = [
        (Kind::Rust, "fn f(&self) -> u8 { 0 }\n", &[("self", Some(Builtin))]),
        (Kind::Rust, "fn f() { self::g(); }\n", &[("self", Some(Keyword))]),
        (Kind::Rust, "use a::{self, b};\n", &[("self", Some(Keyword))]),
        (
            Kind::Rust,
            "fn f() { super::h(); crate::i(); }\n",
            &[("super", Some(Keyword)), ("crate", Some(Keyword))],
        ),
        (Kind::Cpp, "int A::f() { return this->x; }\n", &[("this", Some(Builtin))]),
        (
            Kind::JavaScript,
            "class A extends B { f() { super.f(); return this; } }\n",
            &[("super", Some(Builtin)), ("this", Some(Builtin))],
        ),
        (
            Kind::Java,
            "class A { void f() { this.g(); super.g(); } }\n",
            &[("this", Some(Builtin)), ("super", Some(Builtin))],
        ),
        (
            Kind::Ruby,
            "def f\n  super\n  self\nend\n",
            &[("super", Some(Builtin)), ("self", Some(Builtin))],
        ),
    ];
    for (kind, text, expected) in cases {
        agree(kind, text, expected);
    }
}

#[test]
fn a_constant_is_a_number_and_a_capitalized_name_a_type() {
    use lex::Token::{Function, Number, Type};
    let js = "const LIMIT = Point.of(MAX());\nnew Map();\nMake();\n";
    let js_words = [
        ("LIMIT", Some(Number)),
        ("Point", Some(Type)),
        ("of", Some(Function)),
        ("MAX", Some(Number)),
        ("Map", Some(Type)),
        ("Make", Some(Function)),
    ];
    let cases: [(Kind, &str, Words); 6] = [
        (
            Kind::Rust,
            "const MAX: u8 = 1;\nfn f() -> u8 { Some(MAX).unwrap_or(LOW) }\n",
            &[("MAX", Some(Number)), ("Some", Some(Type)), ("LOW", Some(Number))],
        ),
        (
            Kind::C,
            "int f(void) { return MAX_LEN + MIN(a, b); }\n",
            &[("MAX_LEN", Some(Number)), ("MIN", Some(Number))],
        ),
        (Kind::Cpp, "int f() { return MAX_LEN; }\n", &[("MAX_LEN", Some(Number))]),
        (Kind::JavaScript, js, &js_words),
        (Kind::TypeScript, js, &js_words),
        (
            Kind::Java,
            "class A { int f() { return Math.max(MAX_ID, 1); } }\n",
            &[("Math", Some(Type)), ("max", Some(Function)), ("MAX_ID", Some(Number))],
        ),
    ];
    for (kind, text, expected) in cases {
        agree(kind, text, expected);
    }
}

#[test]
fn a_ruby_instance_or_class_variable_is_defined_and_a_global_plain() {
    use lex::Token::Defined;
    let text = "def f\n  @a = $b + @@c\nend\n";
    agree(Kind::Ruby, text, &[("@a", Some(Defined)), ("$b", None), ("@@c", Some(Defined))]);
}

#[test]
fn a_rust_lifetime_or_label_is_a_builtin() {
    use lex::Token::Builtin;
    let text = "fn f<'a>(x: &'a str) -> &'static str {\n    'outer: loop { break 'outer x; }\n}\n";
    agree(
        Kind::Rust,
        text,
        &[("'a", Some(Builtin)), ("'static", Some(Builtin)), ("'outer", Some(Builtin))],
    );
}

#[test]
fn a_rust_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "// note\nfn main() -> Option<u8> {\n    let s = \"hi\";\n    println!(\"{s}\");\n    Some(1)\n}\n";
    runs(Kind::Rust, text).contains_all(&[
        ("// note", Token::Comment),
        ("fn", Token::Keyword),
        ("main", Token::Function),
        ("Option", Token::Type),
        ("u8", Token::Type),
        ("let", Token::Keyword),
        ("\"hi\"", Token::String),
        ("println!", Token::Function),
        ("1", Token::Number),
    ]);
}

#[test]
fn fields_in_code_are_plain_and_a_method_call_is_a_function_while_css_properties_stay_keys() {
    use lex::Token;
    let code = [(Kind::Go, "func f(p P) { p.y = P{x: 1}; p.Go() }\n", "Go")];
    for (kind, text, method) in code {
        let runs = runs(kind, text);
        for field in ["x", "y"] {
            assert!(runs.iter().all(|(run, _)| *run != field), "{kind:?} {field} in {runs:?}");
        }
        if !method.is_empty() {
            assert!(runs.contains(&(method, Token::Function)), "{kind:?} {method} in {runs:?}");
        }
    }
}

#[test]
fn c_and_cpp_files_are_colored_by_their_lexer() {
    use lex::Token;
    let c = "// note\nstruct point home(void) { return f(\"hi\"); }\n";
    let cpp = "// note\nclass A {};\nint main() { auto s = std::string(\"hi\"); return 0; }\n";
    for (kind, text, function, kind_name) in
        [(Kind::C, c, "home", "point"), (Kind::Cpp, cpp, "main", "A")]
    {
        let runs = runs(kind, text);
        for expected in [
            ("// note", Token::Comment),
            ("return", Token::Keyword),
            ("\"hi\"", Token::String),
            (function, Token::Function),
            (kind_name, Token::Type),
        ] {
            assert!(runs.contains(&expected), "{kind:?} {expected:?} in {runs:?}");
        }
    }
}

#[test]
fn javascript_typescript_and_tsx_files_are_colored_by_their_lexer() {
    use lex::Token;
    let js = "// note\nfunction greet() {\n  return \"hi\";\n}\nconst x = <a/>;\n";
    let ts = "// note\ninterface Point { x: number }\nfunction area(p: Point): string {\n  return \"hi\";\n}\n";
    for (path, text, name, kind) in [
        ("a.jsx", js, "greet", None),
        ("a.ts", ts, "area", Some("Point")),
        ("a.tsx", ts, "area", Some("Point")),
    ] {
        let mut syntax = Syntax::from_kind(Kind::detect(path, ""));
        let runs = colors(&mut syntax, text);
        let common =
            [("// note", Token::Comment), ("function", Token::Keyword), ("return", Token::Keyword)];
        let mut expected = Vec::from(common);
        expected.extend([("\"hi\"", Token::String), (name, Token::Function)]);
        expected.extend(kind.map(|kind| (kind, Token::Type)));
        runs.contains_all(&expected);
    }
}

#[test]
fn a_makefile_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "# note\ninclude config.mk\n.PHONY: build\nbuild:\n\t$(CARGO) build\n";
    assert_eq!(Kind::detect("crates/Makefile", ""), Some(Kind::Make));
    runs(Kind::Make, text).contains_all(&[
        ("# note", Token::Comment),
        ("include", Token::Keyword),
        (".PHONY", Token::Keyword),
        ("build", Token::Function),
        ("CARGO", Token::Builtin),
    ]);
}

#[test]
fn a_cmake_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "# note\ncmake_minimum_required(VERSION 3.20)\nif(WIN32)\n  message(\"hi ${NAME}\")\nendif()\nmy_helper(app)\n";
    for path in ["CMakeLists.txt", "src/CMakeLists.txt", "cmake/Deps.cmake"] {
        assert_eq!(Kind::detect(path, ""), Some(Kind::CMake), "{path}");
    }
    let runs = runs(Kind::CMake, text);
    runs.contains_all(&[
        ("# note", Token::Comment),
        ("cmake_minimum_required", Token::Builtin),
        ("VERSION", Token::Number),
        ("if", Token::Keyword),
        ("endif", Token::Keyword),
        ("message", Token::Builtin),
        ("my_helper", Token::Function),
        ("${NAME}", Token::Builtin),
    ]);
    assert!(
        runs.iter().any(|(text, token)| text.starts_with("\"hi") && *token == Token::String),
        "{runs:?}"
    );
}

#[test]
fn a_tree_sitter_query_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "; note\n((identifier) @function.call\n (#match? @function.call \"^[a-z]\"))\n";
    runs(Kind::TreeSitter, text).contains_all(&[
        ("; note", Token::Comment),
        ("function.call", Token::Type),
        ("match", Token::Function),
        ("\"^[a-z]\"", Token::String),
    ]);
}

#[test]
fn a_ruby_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "# note\nclass Greeter\n  def hello\n    puts \"hi\", :loud\n  end\nend\n";
    assert_eq!(Kind::detect("Gemfile", ""), Some(Kind::Ruby));
    runs(Kind::Ruby, text).contains_all(&[
        ("# note", Token::Comment),
        ("class", Token::Keyword),
        ("Greeter", Token::Type),
        ("def", Token::Keyword),
        ("hello", Token::Function),
        ("\"hi\"", Token::String),
        (":loud", Token::String),
    ]);
}

#[test]
fn a_json_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "{\"name\": \"hi\", \"n\": 1, \"ok\": true, \"none\": null}\n";
    runs(Kind::detect("a.json", "").unwrap(), text).contains_all(&[
        ("\"name\"", Token::Key),
        ("\"hi\"", Token::String),
        ("1", Token::Number),
        ("true", Token::Keyword),
        ("null", Token::Keyword),
    ]);
}

#[test]
fn a_yaml_file_colors_its_keys_as_keys() {
    use lex::Token;
    let text = "# note\nbase: &b\n  \"quoted\": 'hi'\n  n: 1\n  ok: true\nlist: [x, {k: ~}]\nrun: |\n  echo\nother: !t *b\n";
    assert_eq!(Kind::detect("a.yml", ""), Some(Kind::Yaml));
    assert_eq!(Kind::detect(".github/workflows/ci.yaml", ""), Some(Kind::Yaml));
    runs(Kind::detect("a.yaml", "").unwrap(), text).contains_all(&[
        ("# note", Token::Comment),
        ("base", Token::Key),
        ("&b", Token::Builtin),
        ("\"quoted\"", Token::Key),
        ("'hi'", Token::String),
        ("n", Token::Key),
        ("1", Token::Number),
        ("true", Token::Keyword),
        ("x", Token::String),
        ("k", Token::Key),
        ("~", Token::Keyword),
        ("echo", Token::String),
        ("!t", Token::Type),
    ]);
}

#[test]
fn a_terraform_file_colors_its_attributes_as_keys() {
    use lex::Token;
    let text = concat!(
        "# note\n",
        "resource \"aws_instance\" \"web\" {\n",
        "  count = 2\n",
        "  name  = \"web-${upper(var.env)}\"\n",
        "  tags  = { Team = null, on = true }\n",
        "  ids   = [for s in var.list : s if s != \"\"]\n",
        "  data  = <<-EOT\n    body\n  EOT\n",
        "}\n",
    );
    runs(Kind::detect("main.tf", "").unwrap(), text).contains_all(&[
        ("# note", Token::Comment),
        ("resource", Token::Keyword),
        ("\"aws_instance\"", Token::String),
        ("count", Token::Key),
        ("2", Token::Number),
        ("\"web-", Token::String),
        ("upper", Token::Function),
        ("Team", Token::Key),
        ("null", Token::Keyword),
        ("true", Token::Keyword),
        ("for", Token::Keyword),
        ("in", Token::Keyword),
        ("if", Token::Keyword),
        ("<<-EOT", Token::String),
    ]);
}

#[test]
fn a_go_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "// note\nfunc main() {\n\tvar s string = \"hi\"\n\t_ = s\n}\n";
    runs(Kind::Go, text).contains_all(&[
        ("// note", Token::Comment),
        ("func", Token::Keyword),
        ("main", Token::Function),
        ("string", Token::Type),
        ("\"hi\"", Token::String),
    ]);
}

#[test]
fn a_java_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = concat!(
        "// note\n",
        "@Override\n",
        "public static void main(String[] args) {\n",
        "    final int MAX = 0x1F, MASK = 0b1010;\n",
        "    var s = \"\"\"\n        hi\n        \"\"\";\n",
        "    System.out.println(s.strip() + this + null);\n",
        "}\n",
    );
    let runs = runs(Kind::detect("src/Main.java", "").unwrap(), text);
    runs.contains_all(&[
        ("// note", Token::Comment),
        ("@Override", Token::Decorator),
        ("public", Token::Keyword),
        ("void", Token::Type),
        ("main", Token::Function),
        ("String", Token::Type),
        ("int", Token::Type),
        ("MAX", Token::Number),
        ("0x1F", Token::Number),
        ("0b1010", Token::Number),
        ("System", Token::Type),
        ("println", Token::Function),
        ("this", Token::Builtin),
        ("null", Token::Keyword),
    ]);
    assert!(runs.iter().any(|(text, token)| text.starts_with("\"\"\"") && *token == Token::String));
    assert_eq!(Kind::Java.lang(), Some(lex::Lang::Java));
    assert_eq!(Kind::Java.rules().comment, Some("// "));
}

#[test]
fn a_dockerfile_is_colored_by_its_lexer() {
    use lex::Token;
    for name in
        ["Dockerfile", "src/Containerfile", "Dockerfile.dev", "prod.Dockerfile", "a.dockerfile"]
    {
        assert_eq!(Kind::detect(name, ""), Some(Kind::Dockerfile), "{name}");
    }
    assert_eq!(Kind::detect("Dockerfile.md", ""), Some(Kind::Markdown));
    let text = "# note\nFROM rust AS build\nRUN make\nENV A=\"hi\" B=$HOME\n";
    runs(Kind::Dockerfile, text).contains_all(&[
        ("# note", Token::Comment),
        ("FROM", Token::Keyword),
        ("RUN", Token::Keyword),
        ("\"hi\"", Token::String),
        ("HOME", Token::Number),
    ]);
}

#[test]
fn an_xml_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "<?xml version=\"1.0\"?>\n<!-- note -->\n<svg width=\"10\"/>\n";
    runs(Kind::detect("a.svg", "").unwrap(), text).contains_all(&[
        ("xml", Token::Keyword),
        ("<!-- note -->", Token::Comment),
        ("svg", Token::Keyword),
        ("width", Token::Decorator),
        ("\"10\"", Token::String),
    ]);
}

#[test]
fn a_css_scss_or_less_file_is_colored_by_the_css_lexer_alone() {
    use lex::{Lang, Token};
    for (name, kind, lang) in [
        ("a.css", Kind::Css, Lang::Css),
        ("a.scss", Kind::Scss, Lang::Scss),
        ("a.less", Kind::Less, Lang::Less),
    ] {
        assert_eq!(Kind::detect(name, ""), Some(kind), "{name}");
        assert_eq!(kind.lang(), Some(lang), "{name}");
    }
    let text = "/* note */\na.link { color: #fff; width: 10px; content: \"hi\"; }\n";
    runs(Kind::Css, text).contains_all(&[
        ("/* note */", Token::Comment),
        ("a", Token::Keyword),
        ("link", Token::Defined),
        ("color", Token::Key),
        ("#fff", Token::String),
        ("10", Token::Number),
        ("px", Token::Type),
        ("\"hi\"", Token::String),
    ]);
}

#[test]
fn a_diff_is_colored_by_its_lexer() {
    use lex::Token;
    for name in ["a.diff", "src/fix.patch", "0001-fix.patch"] {
        assert_eq!(Kind::detect(name, ""), Some(Kind::Diff), "{name}");
    }
    assert_eq!(Kind::Diff.command(), None);
    let text = "diff --git a/x.rs b/x.rs\nindex 0e9e828..3e32290 100644\n--- a/x.rs\n+++ b/x.rs\n\
                @@ -1,2 +1,2 @@ fn a()\n same\n-old\n+new\n";
    let runs = runs(Kind::Diff, text);
    runs.contains_all(&[
        ("diff --git a/x.rs b/x.rs", Token::Keyword),
        ("index 0e9e828..3e32290 100644", Token::Keyword),
        ("--- a/x.rs", Token::Keyword),
        ("+++ b/x.rs", Token::Keyword),
        ("@@ -1,2 +1,2 @@ fn a()", Token::Decorator),
        ("-old", Token::Module),
        ("+new", Token::String),
    ]);
    assert!(!runs.iter().any(|(run, _)| run.contains("same")), "{runs:?}");
}

#[test]
fn typing_and_deleting_in_a_go_file_colors_it_as_lexing_it_anew_does() {
    let start = "func a() {\n\tx := 1\n\t_ = x\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    let root = folder("syntax", &[("a.go", start)]);
    let mut doc = Doc::read(&root, "a.go").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let edits = [
        start.replace("x := 1", "/* x := 1"),
        start.replace("x := 1", "/* x := 1").replace("2\n", "2 */\n"),
        start.replace(":= 1", ":= \"one\""),
        start.replace("\tx := 1\n\t_ = x\n", ""),
        start.replace("func b", "type B struct{}\nfunc b"),
        String::new(),
        start.to_string(),
    ];
    for text in edits {
        retype(&mut doc, &text);
        assert_eq!(colors(doc.syntax_mut(), &text), runs(Kind::Go, &text), "{text:?}");
    }
}

const HTML: &str = "<p class=\"note\">hi</p>\n<script>\nlet s = \"one\";\nlet t = 2;\n</script>\n<style>\np { color: red; }\n</style>\n";

#[test]
fn an_html_files_scripts_and_styles_are_colored_by_its_lexer() {
    use lex::Token;
    assert_eq!(Kind::detect("a.htm", ""), Some(Kind::Html));
    runs(Kind::Html, HTML).contains_all(&[
        ("p", Token::Keyword),
        ("class", Token::Decorator),
        ("\"note\"", Token::String),
        ("let", Token::Keyword),
        ("\"one\"", Token::String),
        ("color", Token::Key),
    ]);
}

#[test]
fn typing_and_deleting_in_an_html_script_or_style_colors_it_as_lexing_it_anew_does() {
    let root = folder("html-syntax", &[("a.html", HTML)]);
    let mut doc = Doc::read(&root, "a.html").unwrap();
    let mut view = TextView::default();
    let mut doc = Text::new(&mut doc, &mut view);
    let edits = [
        HTML.replace("let s", "/* let s"),
        HTML.replace("let s", "const s"),
        HTML.replace("\"one\";\n", "\"one\";\nif (s) { s = `two`; }\n"),
        HTML.replace("</script>", "</scrip>"),
        HTML.replace("<script>", "<!-- <script>"),
        HTML.replace("<p class", "<script>var a = 1;</script><p class"),
        HTML.replace("<p class", "<script>/* a</script><p class"),
        HTML.replace("<p class", "<script>/* a</script><p class").replace("let t", "*/ let t"),
        HTML.replace("color: red;", "color: #fff;\n  margin: 0 /* a"),
        HTML.replace("<style>", "<style>/* a */ "),
        HTML.replace("</style>", "</styl>"),
        HTML.to_string(),
    ];
    for text in edits {
        retype(&mut doc, &text);
        assert_eq!(colors(doc.syntax_mut(), &text), runs(Kind::Html, &text), "{text:?}");
    }
}

#[test]
fn an_unclosed_string_in_one_script_leaves_the_next_script_colored() {
    use lex::Token;
    let page = "<script>let a = \"one;</script>\n<script>let b = 2;</script>\n";
    let runs = runs(Kind::Html, page);
    assert!(runs.contains(&("2", Token::Number)), "{runs:?}");
    assert!(runs.iter().all(|(text, _)| !text.contains("let b")), "{runs:?}");
}

#[test]
fn the_window_draws_a_go_file_in_the_colors_of_its_lexer() {
    let text = "func main() {\n    s := \"hi\"\n    _ = s\n}\n";
    let root = folder("go-window", &[("main.go", text)]);
    let screen = ui::testing::Screen::new(egui::vec2(1280.0, 840.0));
    let mut app = crate::testing::app(&screen.ctx, root);
    opened(&screen, &mut app, "main.go");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    // Each line is drawn as its own text.
    let color = |line: &str, run: &str| {
        let job = &shot.text_shape(line).galley.job;
        let section =
            job.sections.iter().find(|s| &line[s.byte_range.start.0..s.byte_range.end.0] == run);
        section.unwrap_or_else(|| panic!("{run:?} is a run of its own")).format.color
    };
    let (first, second) = ("func main() {", "    s := \"hi\"");
    let (keyword, string, plain) =
        (color(first, "func"), color(second, "\"hi\""), color(second, "    s "));
    assert!(keyword != plain && string != plain && keyword != string);
}

/// Collects the galleys of each line drawn as `line`.
fn galleys(shot: &Screenshot, line: &str) -> Vec<std::sync::Arc<egui::Galley>> {
    let drawn = shot.shapes.iter().filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(drawn) if drawn.galley.text() == line => Some(drawn.galley.clone()),
        _ => None,
    });
    drawn.collect()
}

#[test]
fn a_string_opened_above_the_view_colors_its_first_line_as_a_string() {
    let text = format!("s = \"\"\"\n{}\"\"\"\n{}", "x = 1\n".repeat(300), "x = 1\n".repeat(30));
    let (screen, mut app) = window("long-string", &[("a.toml", &text)]);
    app.reveal((app.at("a.toml"), (301, 0)..(301, 0)), false);
    // The file is read off the frame, which a loaded machine may slow past any fixed count of frames.
    draw_until(&screen, &mut app, |shot| galleys(shot, "x = 1").len() > 1);
    let shot = (0..3).map(|_| screen.draw(Vec::new(), |ui| app.draw(ui))).last().unwrap();
    let lines = galleys(&shot, "x = 1");
    let (first, last) = (&lines[0].job.sections, &lines[lines.len() - 1].job.sections);
    assert!(first.len() == 1 && last.len() > 1 && first[0].format.color != last[0].format.color);
}

#[test]
fn a_files_regions_are_shared_from_frame_to_frame_and_built_again_when_its_marks_or_text_change() {
    use std::sync::Arc;
    let (_screen, mut app) = opened_in("look", &[("a.py", "x = 1\n")], "a.py");
    let regions = |app: &Root| crate::testing::code_editor(app, &app.at("a.py")).regions;
    let first = regions(&app);
    assert!(Arc::ptr_eq(&first, &regions(&app)));
    let warning = ui::code::Meaning::Warning("unused".to_string().into());
    app.window
        .tabs
        .doc_mut(&app.at("a.py"))
        .unwrap()
        .set_diagnostics(vec![(0..1, warning.clone())]);
    let found = regions(&app);
    assert!(!Arc::ptr_eq(&first, &found) && *found == [(0..1, warning)]);
    app.text("a.py").splice(0..0, "y = 2\n");
    let moved = regions(&app);
    assert!(!Arc::ptr_eq(&found, &moved) && moved[0].0 == (6..7));
}

#[test]
fn a_preview_of_another_kind_draws_the_diagnostics_but_not_the_servers_colors() {
    let (_screen, mut app) = opened_in("look-preview", &[("a.py", "x = 1\n")], "a.py");
    let regions = |app: &Root| crate::testing::code_editor(app, &app.at("a.py")).regions;
    let (color, warning) =
        (ui::code::Meaning::Module, ui::code::Meaning::Warning("unused".to_string().into()));
    let doc = app.window.tabs.doc_mut(&app.at("a.py")).unwrap();
    let semantic = crate::document::marks::Semantic {
        meaning: Some(color.clone()),
        defines: false,
        foreign: false,
    };
    doc.set_tokens(vec![(0..1, semantic)]);
    doc.set_diagnostics(vec![(4..5, warning.clone())]);
    assert_eq!(*regions(&app), [(0..1, color.clone()), (4..5, warning.clone())]);
    app.window.tabs.doc_mut(&app.at("a.py")).unwrap().preview(Some(None));
    assert_eq!(*regions(&app), [(4..5, warning.clone())]);
    app.window.tabs.doc_mut(&app.at("a.py")).unwrap().preview(None);
    assert_eq!(*regions(&app), [(0..1, color), (4..5, warning)]);
}

#[test]
fn a_shell_file_is_colored_by_its_lexer() {
    use lex::Token;
    let text = "# note\nif [ -n \"$HOME\" ]; then\n    echo 'hi' ${USER}\nfi\n";
    runs(Kind::Shell, text).contains_all(&[
        ("# note", Token::Comment),
        ("if", Token::Keyword),
        ("'hi'", Token::String),
        ("echo", Token::Function),
        ("${USER}", Token::Builtin),
    ]);
}

#[test]
fn a_capitalized_name_called_through_a_chain_type_arguments_or_a_template_is_a_function() {
    use lex::Token::{Function, Type};
    let js = "Foo?.();\nconst x = Tag`a`;\nhtml`<b>`;\n(Wrapped)();\n";
    let js_words: Words = &[
        ("Foo", Some(Function)),
        ("Tag", Some(Function)),
        ("html", Some(Function)),
        ("Wrapped", Some(Type)),
    ];
    let ts = "Make!();\nBuild<T>();\nmap<string, Array<T>>(x);\nnew Point<T>();\n";
    let ts_words: Words = &[
        ("Make", Some(Function)),
        ("Build", Some(Function)),
        ("map", Some(Function)),
        ("Point", Some(Type)),
    ];
    for kind in [Kind::JavaScript, Kind::TypeScript, Kind::Tsx] {
        agree(kind, js, js_words);
    }
    for kind in [Kind::TypeScript, Kind::Tsx] {
        agree(kind, ts, ts_words);
    }
}

#[test]
fn a_run_that_starts_before_the_bytes_asked_for_is_among_their_runs() {
    use lex::Token;
    use ui::code::Runs;
    let text = "// a long note\nfunc a() {}\n";
    let doc = Doc::new("a.go", text.into(), None);
    let runs = doc.syntax().runs(doc.text(), 5..9);
    assert_eq!(runs, [(0..14, Token::Comment)]);
    let at = text.find("func a").unwrap();
    assert!(doc.syntax().runs(doc.text(), at..at + 4).contains(&(at..at + 4, Token::Keyword)));
}
