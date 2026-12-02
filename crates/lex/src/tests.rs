use super::*;

/// The fences that name the few languages that the cases fence.
const FENCES: Fences = Fences(fenced);

fn fenced(word: &str) -> Option<Lang> {
    let lang = match word.to_ascii_lowercase().as_str() {
        "py" | "python" => Lang::Python,
        "rust" => Lang::Rust,
        "tsx" => Lang::JavaScript,
        "json" => Lang::Json,
        "html" => Lang::Html,
        "jinja" => Lang::Template(Template::Jinja, Host::Html),
        "md" => Lang::Markdown,
        _ => return None,
    };
    Some(lang)
}

/// Lexes the sample of `lang` repeated to 20 MB within a second.
///
/// It prints the milliseconds, the megabytes a second, the runs, the slowest line and the bytes of a [`Carried`].
/// Each test in `bench` calls it for one sample, and runs in release with the first command below.
/// The second command runs the benchmark of a single language.
///
/// ```sh
/// cargo test --release -p editor-lex bench:: -- --ignored --nocapture
/// cargo test --release -p editor-lex bench::go -- --exact --ignored --nocapture
/// ```
pub(crate) fn bench(lang: Lang) {
    use std::time::{Duration, Instant};
    let sample = crate::sample(lang).unwrap_or_else(|| panic!("{lang:?} has no sample"));
    let mut text = String::with_capacity(21 << 20);
    while text.len() < 20 << 20 {
        text.push_str(sample);
        if !sample.ends_with('\n') {
            text.push('\n');
        }
    }
    let start = Instant::now();
    let (mut carried, mut runs, mut slowest) = (Carried::Code, 0, Duration::ZERO);
    for row in text.split('\n') {
        let at = Instant::now();
        let (tokens, next) = line(lang, carried, row);
        slowest = slowest.max(at.elapsed());
        (carried, runs) = (next, runs + tokens.len());
    }
    let elapsed = start.elapsed();
    let megabytes = text.len() as f64 / f64::from(1 << 20);
    let rate = megabytes / elapsed.as_secs_f64();
    let size = std::mem::size_of::<Carried>();
    println!(
        "{lang:?}\t{megabytes:.0} MB\t{} ms\t{rate:.0} MB/s\t{runs} runs\tslowest line {slowest:?}\tcarried {size} bytes",
        elapsed.as_millis()
    );
    assert!(elapsed < Duration::from_secs(1), "{lang:?} lexed 20 MB in more than a second");
}

/// The texts that a long line repeats in pairs.
const UNITS: &[&str] = &[
    "a", "A1", "1", "_", " ", "\t", "\"", "'", "`", "\\", "(", ")", "[", "]", "{", "}", "<", ">",
    "/", "*", "//", "/*", "#", "$", "%", "&", "|", "!", "?", "@", "^", "~", "=", "+", "-", "--",
    ":", ";", ",", ".", "<!--", "<a", "{{", "{%", "${", "$(", "<<", "r#", "```", "é", "if ",
    "http://",
];

/// Times the lexing of a line of about `size` bytes that repeats `unit`.
///
/// It is the fastest of three.
fn repeated(lang: Lang, unit: &str, size: usize) -> std::time::Duration {
    let text = unit.repeat(size / unit.len());
    let time = || {
        let start = std::time::Instant::now();
        std::hint::black_box(line(lang, Carried::Code, &text));
        start.elapsed()
    };
    (0..3).map(|_| time()).min().unwrap_or_default()
}

// Run it with `cargo test --release -p editor-lex long_line -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark, run alone in release"]
fn the_time_to_lex_a_long_line_grows_with_its_length_alone() {
    let (next, slow) = (std::sync::atomic::AtomicUsize::new(0), std::sync::Mutex::new(Vec::new()));
    let lex = || {
        while let Some(&lang) = EVERY.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let pairs = UNITS.iter().flat_map(|a| UNITS.iter().map(move |b| format!("{a}{b}")));
            let mut found: Vec<_> = pairs
                .filter(|unit| repeated(lang, unit, 4 << 10).as_micros() > 250)
                .map(|unit| (repeated(lang, &unit, 16 << 10), unit))
                .filter(|(time, _)| time.as_millis() >= 4)
                .collect();
            found.sort_by(|a, b| b.cmp(a));
            if !found.is_empty() {
                println!("{lang:?}\t{} units\t{:?}", found.len(), &found[..found.len().min(12)]);
                slow.lock().unwrap().push(lang);
            }
        }
    };
    std::thread::scope(|scope| (0..4).for_each(|_| _ = scope.spawn(lex)));
    let slow = slow.into_inner().unwrap();
    assert!(slow.is_empty(), "{slow:?} lex a line of 16 KB in 4 ms or more");
}

/// Writes a test for every case of a language.
///
/// Each line is lexed after the state that the line before it left. A test fails with every line whose runs or state
/// differ from those that its arm gives.
///
/// - `#![lang(Go)]` names the language of every case, and `#[lang(Csv)]` before a case or a line overrides it.
/// - `"text" => [Keyword("if"), Number("1")]` lists the runs of a line that leaves code.
/// - `"text" => ([Comment("/* a")], Block { depth: 1, doc: false })` also names the [`Carried`] state that it leaves.
/// - `(Code, "text")` lexes a line after the state that it names, rather than after the previous line.
/// - `Keyword("a").at(3)` is a run that starts at byte 3, because its text also occurs earlier in the line.
///
/// A line with its own language starts in code, and the lines after it keep that language. A state is written with
/// the variants of [`Carried`] in scope. Each case runs alone, as in `cargo nextest run -p editor-lex go::tests::`.
macro_rules! cases {
    (#![lang $lang:tt] $($(#[lang $case:tt])? fn $name:ident() { $($lines:tt)* })*) => {
        $(
            #[test]
            fn $name() {
                let lang = $crate::tests::cases!(@lang $lang $($case)?);
                let mut lines = $crate::tests::Lines::new(lang);
                $crate::tests::cases!(@lines lines $($lines)*);
                lines.finish();
            }
        )*
    };
    (@lines $lines:ident) => {};
    (@lines $lines:ident #[lang $lang:tt] $($rest:tt)*) => {
        $lines.lang($crate::tests::cases!(@lang $lang));
        $crate::tests::cases!(@lines $lines $($rest)*);
    };
    (@lines $lines:ident ($start:expr, $text:literal) => $out:tt $(, $($rest:tt)*)?) => {
        $lines.start($crate::tests::cases!(@state $start));
        $crate::tests::cases!(@lines $lines $text => $out $(, $($rest)*)?);
    };
    (@lines $lines:ident $text:literal => [$($runs:tt)*] $(, $($rest:tt)*)?) => {
        $lines.line($text, &$crate::tests::cases!(@runs $($runs)*), $crate::Carried::Code);
        $crate::tests::cases!(@lines $lines $($($rest)*)?);
    };
    (@lines $lines:ident $text:literal => ([$($runs:tt)*], $state:expr $(,)?) $(, $($rest:tt)*)?) => {
        let state = $crate::tests::cases!(@state $state);
        $lines.line($text, &$crate::tests::cases!(@runs $($runs)*), state);
        $crate::tests::cases!(@lines $lines $($($rest)*)?);
    };
    (@runs $($token:ident($text:literal) $(.at($at:literal))?),* $(,)?) => {
        [$($crate::tests::Run::new($crate::Token::$token, $text) $(.at($at))?),*]
    };
    (@state $state:expr) => {{
        #[allow(unused_imports)]
        use $crate::Carried::*;
        $state
    }};
    (@lang ($lang:ident)) => {
        $crate::Lang::$lang
    };
    (@lang (Template($template:ident, $host:ident))) => {
        $crate::Lang::Template($crate::Template::$template, $crate::Host::$host)
    };
    (@lang $default:tt $lang:tt) => {
        $crate::tests::cases!(@lang $lang)
    };
}

pub(crate) use cases;

/// A run that a case expects, by token and text, and by its start where the text also occurs earlier in the line.
pub(crate) struct Run {
    token: Token,
    text: &'static str,
    at: Option<usize>,
}

impl Run {
    pub(crate) fn new(token: Token, text: &'static str) -> Self {
        Run { token, text, at: None }
    }

    /// The same run, starting at the byte `at` of its line.
    pub(crate) fn at(self, at: usize) -> Self {
        Run { at: Some(at), ..self }
    }
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}({:?})", self.token, self.text)?;
        match self.at {
            Some(at) => write!(f, ".at({at})"),
            None => Ok(()),
        }
    }
}

/// The lines of a case in one language.
pub(crate) struct Lines {
    lang: Lang,
    carried: Carried,
    count: usize,
    failures: Vec<String>,
}

impl Lines {
    pub(crate) fn new(lang: Lang) -> Self {
        Lines { lang, carried: Carried::Code, count: 0, failures: Vec::new() }
    }

    /// Lexes the lines after this one in `lang`, starting in code.
    pub(crate) fn lang(&mut self, lang: Lang) {
        (self.lang, self.carried) = (lang, Carried::Code);
    }

    /// Lexes the next line after `carried`.
    pub(crate) fn start(&mut self, carried: Carried) {
        self.carried = carried;
    }

    /// Lexes `text` and records a failure unless the runs are `runs` and the state that `text` leaves is `leaves`.
    pub(crate) fn line(&mut self, text: &str, runs: &[Run], leaves: Carried) {
        self.count += 1;
        let mut tokens = Vec::new();
        let next = line_into(self.lang, FENCES, self.carried, text, &mut tokens);
        let found = placed(text, &tokens);
        let expected = runs.iter().map(Run::to_string).collect::<Vec<_>>().join(", ");
        if found != expected || next != leaves {
            self.failures.push(format!(
                "line {} in {:?}, {text:?}\n  expected [{expected}] leaving {leaves:?}\n  found    [{found}] leaving {next:?}",
                self.count, self.lang,
            ));
        }
        self.carried = next;
    }

    /// Fails with every failing line.
    pub(crate) fn finish(self) {
        let failures = self.failures;
        assert!(
            failures.is_empty(),
            "{} lines failed\n\n{}",
            failures.len(),
            failures.join("\n\n")
        );
    }
}

/// Writes the colored runs `tokens` of the line `text` as a case arm.
///
/// A run that does not start at the next occurrence of its text also gives its start, as `Keyword("a").at(3)`.
fn placed(text: &str, tokens: &[(Range<usize>, Token)]) -> String {
    let mut from = 0;
    let runs = tokens.iter().map(|(range, token)| {
        let run = &text[range.clone()];
        let first = text.get(from..).and_then(|rest| rest.find(run)).map(|at| from + at);
        from = range.end;
        if first == Some(range.start) {
            format!("{token:?}({run:?})")
        } else {
            format!("{token:?}({run:?}).at({})", range.start)
        }
    });
    runs.collect::<Vec<_>>().join(", ")
}

/// Each colored run of the line `text` in `lang`, after `carried`, by its text, and the state for the next line.
pub(crate) fn lexed(lang: Lang, carried: Carried, text: &str) -> (Vec<(&str, Token)>, Carried) {
    let (tokens, next) = line(lang, carried, text);
    (tokens.into_iter().map(|(range, token)| (&text[range], token)).collect(), next)
}

/// Each colored run of the line `text`, starting in code.
pub(crate) fn runs(lang: Lang, text: &str) -> Vec<(&str, Token)> {
    lexed(lang, Carried::Code, text).0
}

/// Colors the line `text` in `lang` after `carried`.
pub(crate) fn colored_from(lang: Lang, carried: Carried, text: &str) -> (String, Carried) {
    let (runs, next) = lexed(lang, carried, text);
    let runs = runs.into_iter().map(|(text, token)| format!("{text:?} {token:?}"));
    (runs.collect::<Vec<_>>().join(", "), next)
}

/// Colors the line `text`, starting in code, and quotes each run as its text and token.
pub(crate) fn colored(lang: Lang, text: &str) -> String {
    colored_from(lang, Carried::Code, text).0
}

#[test]
fn every_sample_lexed_line_by_line_closes_what_it_opens() {
    for &lang in SAMPLED {
        let sample = sample(lang).unwrap_or_else(|| panic!("{lang:?} has no sample"));
        let end = |rows: &mut dyn Iterator<Item = &str>| {
            rows.fold(Carried::Code, |carried, row| line(lang, carried, row).1)
        };
        // Perl's sample ends after `__END__`, whose lines are data to the end of the file.
        // A Mermaid file ends inside its diagram.
        let closed = match lang {
            Lang::Perl => Carried::Perl(perl::State::Data),
            Lang::Mermaid => Carried::Mermaid(mermaid::FLOWCHART),
            _ => Carried::Code,
        };
        assert_eq!(end(&mut sample.split('\n')), closed, "{lang:?}");
        assert_eq!(end(&mut sample.lines()), closed, "{lang:?} without its last newline");
    }
}

#[test]
fn a_line_lexed_from_any_char_after_any_state_keeps_its_runs_in_order_and_on_chars() {
    use Carried::{C, JavaScript, Just, Lua, Ruby, Rust, Sql, Yaml};
    let mermaid = mermaid::starts();
    let js = [
        Carried::Code,
        JavaScript(javascript::State::Block),
        JavaScript(javascript::State::Template { depth: 3 }),
    ];
    let cases: [(Lang, &[Carried], &str); _] = [
        (
            Lang::C,
            &[
                Carried::Code,
                C(c::State::Block),
                C(c::State::Line),
                C(c::State::Quoted),
                C(c::State::Raw { delimiter: [b'a'; 16], len: u8::MAX }),
            ],
            "#include <a.h> /* c */ x = R\"ab(1)ab\" + u8\"é\\\" + 'q' + 0x1p-3 // ü \\",
        ),
        (
            Lang::Go,
            &[Carried::Code, Carried::BLOCK, Carried::Quoted { quote: b'`' }],
            "s := \"a \\\"b\\\" 東京\" + `c` /* d */ 0x1p-4 'é' // e",
        ),
        (
            Lang::Java,
            &[Carried::Code, Carried::BLOCK, Carried::Quoted { quote: b'"' }],
            "s = \"a \\\"b\\\" 東京\" + \"\"\"c\"\"\" /* d */ 0x1p-4f 'é' @Ann non-sealed // e",
        ),
        (
            Lang::Json,
            &[Carried::Code],
            r#"{"name": "caf\u00e9 – naïve ☕", "size": -1.25E-7, "ok": true, "odd": "\é"}"#,
        ),
        (Lang::JavaScript, &js, "b\", c)"),
        (Lang::JavaScript, &js, "c}` + d"),
        (Lang::JavaScript, &js, "\\"),
        (Lang::JavaScript, &js, "*/ x"),
        (Lang::JavaScript, &js, "${a}`"),
        (Lang::JavaScript, &js, "é'x"),
        (Lang::JavaScript, &js, "\\é"),
        (
            Lang::Ruby,
            &[
                Carried::Code,
                Ruby(ruby::State::Block),
                Ruby(ruby::State::Quoted { quote: b'"' }),
                Ruby(ruby::State::Heredoc { terminator: 0, indented: true }),
            ],
            "def ünïcode?(a, *b) = %w[é ö] + :\"日本\" + \"#{x} \\\" é\" # 終わり <<~EOS 1.5e+3 @@v $0",
        ),
        (
            Lang::Lua,
            &[
                Carried::Code,
                Lua(lua::State::Long { level: 1, comment: true }),
                Lua(lua::State::Quoted { quote: b'\'' }),
            ],
            "local é <const> = [=[ü]=] .. 'ö\\z' -- [[ 東京 ]] f\"x\" 0x1p-3 ]] ]=] \\",
        ),
        (
            Lang::Rust,
            &[
                Carried::Code,
                Rust(rust::State::Quoted),
                Rust(rust::State::Raw { hashes: 2 }),
                Rust(rust::State::Block { depth: 2 }),
            ],
            r####"let s = r##"é "# x"##; 'a' '\u{1F600}' b"\x7f" /* /* é */ */ 1.5e-3 #[a("]")] f!()"####,
        ),
        (
            Lang::Sql,
            &[
                Carried::Code,
                Sql(sql::State::Quoted),
                Sql(sql::State::Block),
                Sql(sql::State::Table { call: true }),
            ],
            "VALUES (1, 'Zoë\\'s café 東京', NULL), (2, 'b",
        ),
        (
            Lang::Yaml,
            &[
                Carried::Code,
                Yaml(yaml::State::Flow { depth: 2 }),
                Yaml(yaml::State::Quoted { double: false, depth: 0 }),
                Yaml(yaml::State::Block { indent: 1 }),
            ],
            r#"- "caf\é ☕": {ключ: 'it''s', n: -1.5e3, t: !!str &a *b} # é"#,
        ),
        (
            Lang::Just,
            &[
                Carried::Code,
                Just(just::State::Body),
                Just(just::State::Quoted { quote: b'"', triple: false }),
                Just(just::State::Quoted { quote: b'\'', triple: true }),
            ],
            r#"@é-b $c='é' *d=(e + "\é") : f (g::h 'i') && j {{ k('é') }} x'~' '''é''' := [l] `é` # é"#,
        ),
        (
            Lang::Mermaid,
            &mermaid,
            concat!(
                r#"é["ü → b"] -->|ö| c((東京)) -- tèxt --> d>flàg] & e:::hôt ||--o{ f <|-- g ->>+ h-xi "#,
                r#"<<é>> [*] #f96 2024-01-06 12:30 x-axis q@{ k: "v" } ::icon(é a[/é\] Person(é b "open %% é"#,
            ),
        ),
    ];
    for (lang, starts, text) in cases {
        for at in text.char_indices().map(|(at, _)| at).chain([text.len()]) {
            for &carried in starts {
                let rest = &text[at..];
                let mut end = 0;
                for (range, _) in line(lang, carried, rest).0 {
                    let fits = end <= range.start && range.start < range.end;
                    assert!(
                        fits && rest.get(range.clone()).is_some(),
                        "{lang:?} {carried:?} {rest:?} {range:?}"
                    );
                    end = range.end;
                }
            }
        }
    }
}

#[test]
fn the_carried_state_stays_small() {
    assert_eq!(std::mem::size_of::<Carried>(), 40);
    assert!(std::mem::size_of::<ruby::State>() <= 16);
    assert_eq!(std::mem::size_of::<css::State>(), 8);
}

#[test]
fn csv_rows_read_quotes_doubled_quotes_and_a_field_across_lines_and_keep_ragged_rows() {
    let text = "name, value\r\n\"a, \"\"b\"\"\",1\n\n\"two\n\nlines\" x,2,\n3\n\"open";
    let rows = [
        vec!["name", "value"],
        vec!["a, \"b\"", "1"],
        vec!["two\n\nlines x", "2", ""],
        vec!["3"],
        vec!["open"],
    ];
    assert_eq!(super::csv_rows(text), rows);
    assert_eq!(super::csv_rows("an\"unfinished,\"\"\n"), [["an\"unfinished", ""]]);
    assert!(super::csv_rows("").is_empty());
}

#[test]
fn csv_fields_from_give_each_rows_start_and_leave_a_row_open_at_the_end_for_the_text_after() {
    let text = "a,b\n\n\"two\nlines\",c\r\nd\n\"open,\ne";
    let mut fields = Vec::new();
    let open = super::csv_fields_from(text, b',', false, |field, ends, row| {
        fields.push((field.into_owned(), ends, row));
    });
    let field = |s: &str, ends, row| (s.to_string(), ends, row);
    let expected = [
        field("a", false, 0),
        field("b", true, 0),
        field("two\nlines", false, 5),
        field("c", true, 5),
        field("d", true, 20),
    ];
    assert_eq!((fields, open), (expected.to_vec(), Some(22)));
    let mut last = Vec::new();
    assert_eq!(
        super::csv_fields_from(&text[22..], b',', true, |f, e, r| last.push((f, e, r))),
        None
    );
    assert_eq!(last, [("open,\ne".into(), true, 0)]);
}

#[test]
fn editing_a_csv_quote_lexes_again_until_the_carried_state_agrees() {
    let text = "name,value\n\"first\nsecond\",2\nlast,3\n";
    let mut lexed = Lexed::default();
    lexed.update(Lang::Csv, Fences::default(), text);
    let edited = text.replace("\"first", "first");
    assert_eq!(lexed.update(Lang::Csv, Fences::default(), &edited), 2);
    let mut fresh = Lexed::default();
    fresh.update(Lang::Csv, Fences::default(), &edited);
    assert_eq!(lexed, fresh);
    assert_eq!(lexed.update(Lang::Csv, Fences::default(), text), 2);
    fresh.update(Lang::Csv, Fences::default(), text);
    assert_eq!(lexed, fresh);
    assert_eq!(lexed.update(Lang::Csv, Fences::default(), &text.replace("last,3", "last,4")), 1);
}

#[test]
fn python_numbers_of_every_form_are_whole_runs() {
    use Token::*;
    let numbers = runs(Lang::Python, "n = 1_000 + 0x1F + 1e-3 + .5 + 2j - x1");
    assert_eq!(
        numbers.into_iter().filter(|(_, t)| *t == Number).collect::<Vec<_>>(),
        [("1_000", Number), ("0x1F", Number), ("1e-3", Number), (".5", Number), ("2j", Number)]
    );
}

#[test]
fn a_calls_keyword_arguments_named_like_constants_are_not_types() {
    let runs = runs(Lang::Python, r#"arrears: Bool(label="Fixed", true="In", false="Out")"#);
    let kinds: Vec<&str> =
        runs.iter().filter(|(_, t)| *t == Token::Type).map(|(r, _)| *r).collect();
    assert_eq!(kinds, ["Bool"]);
}

#[test]
fn a_signature_spanning_lines_carries_its_parameters_into_the_lines_after_it() {
    let mut lexed = Lexed::default();
    let text = concat!(
        "def f(\n    x: Vector,\n    y: dict[\n        str, int],\n) -> Matrix:\n",
        "    z: Float = g(\n        a,\n    )"
    );
    lexed.update(Lang::Python, Fences::default(), text);
    let kinds = |lexed: &Lexed, text: &str| -> Vec<String> {
        (lexed.tokens())
            .filter(|(_, t)| *t == Token::Type)
            .map(|(r, _)| text[r].to_string())
            .collect()
    };
    assert_eq!(kinds(&lexed, text), ["Vector", "dict", "str", "int", "Matrix", "Float"]);
    // Calling `f` rather than defining it, its arguments are no parameters, until its bracket closes.
    let called = text.replacen("def f(", "f(", 1);
    assert_eq!(lexed.update(Lang::Python, Fences::default(), &called), 5);
    assert_eq!(kinds(&lexed, &called), ["Matrix", "Float"]);
}

#[test]
fn a_triple_quoted_string_opened_on_one_line_colors_the_next() {
    let (tokens, carried) = line(Lang::Python, Carried::Code, r#"x = 1  """A doc"#);
    assert_eq!(tokens.last().map(|(_, t)| *t), Some(Token::String));
    assert_eq!(
        carried,
        Carried::Long {
            quote: b'"',
            nest: Nest::default(),
            doc: false,
            formatted: false,
            raw: false,
            quotes: 3
        }
    );
    let (tokens, carried) = line(Lang::Python, carried, r#"def not \""" code""" + 1"#);
    assert_eq!(
        tokens,
        [(0..20, Token::String), (21..22, Token::Operator), (23..24, Token::Number)]
    );
    assert_eq!(carried, Carried::Code);
    let (_, carried) = line(Lang::Toml, Carried::Code, "a = '''one");
    assert_eq!(line(Lang::Toml, carried, r"two\'''").0, [(0..7, Token::String)]);
}

#[test]
fn a_triple_quoted_formatted_string_colors_its_fields_on_every_line() {
    let (_, carried) = line(Lang::Python, Carried::Code, r#"q = f""""#);
    let next = r#"  where id = {ident(x)} """ + 1"#;
    let runs = line(Lang::Python, carried, next).0;
    assert_eq!(
        runs.into_iter().map(|(r, t)| format!("{:?} {t:?}", &next[r])).collect::<Vec<_>>(),
        [
            r#""  where id = " String"#,
            r#""ident" Function"#,
            r#"" \"\"\"" String"#,
            r#""+" Operator"#,
            r#""1" Number"#,
        ]
    );
}

#[test]
fn an_edit_inside_a_line_relexes_that_line_alone() {
    let mut lexed = Lexed::default();
    let text = "import math\n\n\ndef f(x):\n    return x\n";
    assert_eq!(lexed.update(Lang::Python, Fences::default(), text), 6);
    let typed = text.replace("return x", "return x + 1");
    assert_eq!(lexed.update(Lang::Python, Fences::default(), &typed), 1);
    assert_eq!(
        lexed.update(
            Lang::Python,
            Fences::default(),
            &typed.replace("math\n", "math\nimport os\n")
        ),
        1,
        "a line added"
    );
}

#[test]
fn closing_a_long_string_relexes_until_a_line_starts_as_it_did() {
    let mut lexed = Lexed::default();
    let text = "a = \"\"\"x\ny\n\"\"\"\n# \"\"\"\nc = 1\nd = 2";
    lexed.update(Lang::Python, Fences::default(), text);
    let closed = text.replace("y\n", "y\"\"\"\n");
    // The closed line, the one after it now opening a string, and the comment line it closes again.
    assert_eq!(lexed.update(Lang::Python, Fences::default(), &closed), 3);
    let numbers: Vec<&str> =
        lexed.tokens().filter(|(_, t)| *t == Token::Number).map(|(r, _)| &closed[r]).collect();
    assert_eq!(numbers, ["1", "2"]);
}

/// Lexes the Markdown line `text` into runs and the next line's state.
fn markdown(carried: Carried, text: &str) -> (Vec<(Range<usize>, Token)>, Carried) {
    let mut tokens = Vec::new();
    let carried = line_into(Lang::Markdown, FENCES, carried, text, &mut tokens);
    (tokens, carried)
}

#[test]
fn a_fences_info_string_names_the_language_of_its_lines_by_its_first_word() {
    let lang = |fence: &str| match markdown(Carried::Code, fence).1 {
        Carried::Fence { lang, .. } => lang,
        _ => None,
    };
    assert_eq!(lang("```py"), Some(Lang::Python));
    assert_eq!(lang("~~~~ Rust"), Some(Lang::Rust));
    assert_eq!(lang("```{python}"), Some(Lang::Python));
    assert_eq!(lang("```{.tsx .numberLines}"), Some(Lang::JavaScript));
    assert_eq!(lang("```json title=\"a.json\""), Some(Lang::Json));
    assert_eq!(lang("```md"), None);
    assert_eq!(lang("```brainfuck"), None);
}

#[test]
fn a_fenced_lines_runs_are_those_of_its_language() {
    let fenced = markdown(Carried::Code, "  ```py").1;
    for code in ["    def black(trade: European) -> Price:  # off", "x = f'{y}' + 1"] {
        assert_eq!(markdown(fenced, code).0, line(Lang::Python, Carried::Code, code).0);
    }
}

#[test]
fn a_fenced_language_carries_its_state_from_line_to_line() {
    let mut carried = markdown(Carried::Code, "```rust").1;
    let mut runs = Vec::new();
    for code in ["/* a comment", "# still", "*/ fn f() {}"] {
        let (tokens, next) = markdown(carried, code);
        runs.push(tokens.into_iter().map(|(r, t)| (&code[r], t)).collect::<Vec<_>>());
        carried = next;
    }
    assert_eq!(runs[1], [("# still", Token::Comment)]);
    assert_eq!(runs[2][0], ("*/", Token::Comment));
    assert!(matches!(carried, Carried::Fence { inner: Carried::Code, .. }));
}

#[test]
fn a_fenced_html_page_carries_its_script_from_line_to_line() {
    let mut carried = markdown(Carried::Code, "```html").1;
    for code in ["<script>", "/* open"] {
        carried = markdown(carried, code).1;
    }
    assert_eq!(markdown(carried, "still */").0, [(0..8, Token::Comment)]);
}

#[test]
fn opening_a_fence_relexes_the_lines_after_it() {
    let mut lexed = Lexed::default();
    let text = "# Title\n\ntext\n# Next\n*end*";
    lexed.update(Lang::Markdown, FENCES, text);
    let opened = text.replace("text", "```");
    // The fence, and the lines after it that it now holds.
    assert_eq!(lexed.update(Lang::Markdown, FENCES, &opened), 3);
    let runs: Vec<(&str, Token)> = lexed.tokens().map(|(r, t)| (&opened[r], t)).collect();
    assert_eq!(
        runs,
        [
            ("# Title", Token::Keyword),
            ("```", Token::Comment),
            ("# Next", Token::String),
            ("*end*", Token::String)
        ]
    );
    let closed = opened.replace("# Next", "```");
    assert_eq!(lexed.update(Lang::Markdown, FENCES, &closed), 2);
    assert_eq!(lexed.tokens().last(), Some((closed.len() - 5..closed.len(), Token::Emphasis)));
}

/// The marker line and kind of each cell of `text`.
fn markers(text: &str) -> Vec<(Option<usize>, CellKind)> {
    cells(text).into_iter().map(|(marker, _, kind, _)| (marker, kind)).collect()
}

#[test]
fn a_notebooks_head_takes_the_banners_directly_around_its_marker() {
    let text = "x = 1\n# ====\n#%% A\n# ----\ny = 2\n# %% B\n# ====\n# %% C\n";
    let heads: Vec<_> = cells(text).into_iter().map(|(_, head, ..)| head).collect();
    assert_eq!(heads, [0..0, 1..4, 5..7, 7..8]);
    assert_eq!(markers("# ====\n# %%\n"), [(Some(1), CellKind::Code)]);
}

// A title of `=` signs was read as metadata, since its words contain `=`, and the cell showed no title.
#[test]
fn a_markers_title_may_contain_equals_signs_and_its_metadata_is_kept_on_a_retitle() {
    let titles: Vec<_> = cells("# %% ===== RNG =====\n#%% A [markdown] tags=[\"x\"]\n")
        .into_iter()
        .map(|c| c.3)
        .collect();
    assert_eq!(titles, ["===== RNG =====", "A"]);
    assert_eq!(retitled("#%% A [markdown] tags=[\"x\"]", "B"), "# %% B [markdown] tags=[\"x\"]");
}

#[test]
fn a_marker_changes_its_kind_and_keeps_its_title_and_metadata() {
    let line = "#%% A [md] tags=[\"x\"]";
    assert_eq!(rekinded(line, CellKind::Code), "# %% A tags=[\"x\"]");
    assert_eq!(rekinded("# %% A", CellKind::Markdown), "# %% A [markdown]");
    assert_eq!(rekinded("# %%", CellKind::Raw), "# %% [raw]");
    assert_eq!(cells(&format!("{}\n", rekinded(line, CellKind::Raw)))[0].2, CellKind::Raw);
}

#[test]
fn a_notebook_counts_its_lines_before_the_first_marker_as_a_cell_unless_blank() {
    use CellKind::*;
    let text = "import math\n# %% Setup\nx = 1\n#%% [markdown]\n# Notes\n# %%   [raw] tags=[\"a\"]\n# %%x\n";
    assert_eq!(markers(text), [(None, Code), (Some(1), Code), (Some(3), Markdown), (Some(5), Raw)]);
    assert_eq!(markers("\n  \n# %%\nx = 1\n"), [(Some(2), Code)]);
    assert!(markers("x = 1\n  # %% indented\n").is_empty());
}

// A docstring being typed merged every later cell into its own, pairing its quotes with a later cell's docstring.
#[test]
fn a_notebook_marker_ends_a_triple_quoted_string_left_open_as_running_the_cell_ends_it() {
    let text = "# %%\ns = \"\"\"\n# %%\nx = 1\n# %%\ny = \"\"\"doc\"\"\"\n# %%\n";
    let code = CellKind::Code;
    assert_eq!(markers(text), [(Some(0), code), (Some(2), code), (Some(4), code), (Some(6), code)]);
}

// A string left open used to color every later cell as a string.
// A marker followed by `\r` is still a marker, so a file written with CRLF has the cells it has with LF.
#[test]
fn a_notebook_written_with_crlf_has_the_cells_that_it_has_with_lf() {
    use CellKind::*;
    let text = "# %%\r\nx = 1\r\n# %%\r\ny = 2\r\n";
    assert_eq!(markers(text), [(Some(0), Code), (Some(2), Code)]);
    let mixed = "x = 1\r\n# %% Setup\r\n#%%\r\n# %% [markdown]\r\n# Notes\n# %%\n";
    assert_eq!(
        markers(mixed),
        [(None, Code), (Some(1), Code), (Some(2), Code), (Some(3), Markdown), (Some(5), Code)]
    );
}

/// `text` after `key` under `rules` with the chars of `selection` selected, and the selection after it.
fn keyed(
    key: lines::Key,
    rules: lines::Rules,
    text: &str,
    selection: (usize, usize),
) -> (String, (usize, usize)) {
    let (mut text, mut selection) = (text.to_string(), selection);
    lines::pressed(key, rules, &mut text, &mut selection);
    (text, selection)
}

#[test]
fn line_comments_toggle_in_rust_and_sql() {
    let comment = lines::Key::Comment;
    for (mark, text, out) in [
        ("// ", "fn f() {\n    g();\n}", "// fn f() {\n//     g();\n// }"),
        ("-- ", "select 1\nfrom t", "-- select 1\n-- from t"),
    ] {
        let rules = lines::Rules::commented(mark, None);
        let (commented, all) = keyed(comment, rules, text, (0, text.chars().count()));
        assert_eq!(commented, out);
        assert_eq!(keyed(comment, rules, &commented, all).0, text);
    }
}

#[test]
fn rust_indents_by_whole_steps() {
    let rust = lines::Rules::commented("// ", Some('{'));
    assert_eq!(keyed(lines::Key::Backspace, rust, "        x", (8, 8)), ("    x".into(), (4, 4)));
    assert_eq!(
        keyed(lines::Key::Break, rust, "fn f() {", (8, 8)),
        ("fn f() {\n    ".into(), (13, 13))
    );
    let python = lines::Rules::commented("# ", Some(':'));
    assert_eq!(keyed(lines::Key::Break, python, "# if x:", (7, 7)).0, "# if x:\n");
    assert_eq!(keyed(lines::Key::Break, python, "if x:", (5, 5)).0, "if x:\n    ");
}

#[test]
fn a_two_column_language_indents_breaks_and_deletes_by_two() {
    let yaml = lines::Rules { width: 2, ..lines::Rules::commented("# ", Some(':')) };
    assert_eq!(keyed(lines::Key::Break, yaml, "  key:", (6, 6)), ("  key:\n    ".into(), (11, 11)));
    assert_eq!(keyed(lines::Key::Break, yaml, "  # key:", (8, 8)).0, "  # key:\n  ");
    assert_eq!(keyed(lines::Key::Indent, yaml, "a", (1, 1)), ("a ".into(), (2, 2)));
    assert_eq!(keyed(lines::Key::Indent, yaml, "a\nb", (0, 3)).0, "  a\n  b");
    assert_eq!(keyed(lines::Key::Dedent, yaml, "    a", (5, 5)), ("  a".into(), (3, 3)));
    assert_eq!(keyed(lines::Key::Backspace, yaml, "     x", (5, 5)), ("    x".into(), (4, 4)));
}

#[test]
fn a_detected_width_overrides_the_language_and_is_kept_within_the_widest_indent() {
    let rust = lines::Rules::commented("// ", Some('{'));
    assert_eq!(rust.indented(None).width, 4);
    let two = rust.indented(Some(lines::Indent::Spaces(2)));
    assert_eq!(keyed(lines::Key::Break, two, "fn f() {", (8, 8)).0, "fn f() {\n  ");
    let wide = lines::Rules { width: 40, ..rust };
    assert_eq!(keyed(lines::Key::Indent, wide, "", (0, 0)).0, " ".repeat(8));
}

#[test]
fn a_text_indented_by_tabs_indents_by_tabs_and_spaces_never_untab_a_tabbed_language() {
    let rust = lines::Rules::commented("// ", Some('{'));
    let tabbed = rust.indented(Some(lines::Indent::Tabs));
    assert_eq!(keyed(lines::Key::Indent, tabbed, "ab", (1, 1)), ("a\tb".into(), (2, 2)));
    assert_eq!(keyed(lines::Key::Indent, tabbed, "a\nb", (0, 3)).0, "\ta\n\tb");
    assert_eq!(keyed(lines::Key::Break, tabbed, "\tf() {", (6, 6)).0, "\tf() {\n\t\t");
    assert_eq!(keyed(lines::Key::Dedent, tabbed, "\t\ta", (3, 3)), ("\ta".into(), (2, 2)));
    let make = lines::Rules { tabs: true, ..lines::Rules::default() };
    assert_eq!(make.indented(Some(lines::Indent::Spaces(2))), make);
}

#[test]
fn indent_guides_count_whole_indents_of_the_given_width() {
    assert_eq!(lines::indents("a\n  b\n    c\n\n  d\n\te", 2), [0, 1, 2, 1, 1, 1]);
    assert_eq!(lines::indents("a\n  b\n    c", 4), [0, 0, 1]);
}

#[test]
fn the_width_of_indent_is_the_most_common_step_into_a_deeper_line() {
    use lines::Indent::{Spaces, Tabs};
    let detect = |text: &str| lines::detect_indent(text.split('\n'));
    assert_eq!(detect("a:\n  b:\n    c: 1\n  d: 2\ne:\n  f: 3"), Some(Spaces(2)));
    assert_eq!(detect("fn f() {\n    if x {\n        y();\n    }\n}"), Some(Spaces(4)));
    assert_eq!(
        detect("def f(\n        a,\n):\n    b\nclass C:\n    d"),
        Some(Spaces(4)),
        "the common step wins"
    );
    assert_eq!(detect("a\n  b\nc\n    d"), Some(Spaces(2)), "the narrower of a tie wins");
    assert_eq!(detect("/**\n * a\n */\nx"), None, "a step of one column is left out");
    assert_eq!(detect("a\n\tb\n\t\tc\nd\n  e"), Some(Tabs), "more lines are indented by tabs");
    assert_eq!(detect("a\n\tb\n  c\n    d"), Some(Spaces(2)), "more lines are indented by spaces");
    assert_eq!(detect("a\n\n  \nb"), None);
    assert_eq!(detect(""), None);
}

#[test]
fn a_line_of_prose_is_plain_and_is_not_a_requirement() {
    assert!(!requirement_line("The tool shall be fast."));
    assert!(!requirement_line("Requirements:"));
    assert!(!requirement_line("- a list item"));
    assert!(requirement_line("# This file was autogenerated by uv"));
    assert!(requirement_line("requests"));
    assert!(requirement_line("Django~=5.0"));
    assert!(requirement_line("-e ."));
    assert!(requirement_line("--extra-index-url https://example.com"));
}

#[test]
fn a_rebase_command_before_only_blanks_is_a_keyword() {
    for text in ["pick ", "p\t ", "fixup -C "] {
        let (tokens, _) = line(Lang::GitRebase, Carried::Code, text);
        assert_eq!(tokens.first().map(|(_, token)| *token), Some(Token::Keyword), "{text:?}");
    }
}

#[test]
fn a_carriage_return_or_a_form_feed_parts_git_attributes() {
    for text in ["*.txt\rtext", "*.txt text\x0c-diff"] {
        let (tokens, _) = line(Lang::GitAttributes, Carried::Code, text);
        assert!(tokens.iter().any(|(_, token)| *token == Token::Key), "{text:?}");
    }
}

#[test]
fn a_multibyte_char_literal_in_assembly_is_colored_whole() {
    for text in ["'é", "'é'", "'\\é'"] {
        let (tokens, _) = line(Lang::Gas, Carried::Code, text);
        assert_eq!(tokens, [(0..text.len(), Token::String)], "{text:?}");
    }
}

#[test]
fn literal_constants_are_keywords_in_every_lexer() {
    let cases = [
        (Lang::Toml, "a = true", "true"),
        (Lang::Sql, "select null", "null"),
        (Lang::ObjC, "x = NO;", "NO"),
        (Lang::ObjC, "x = Nil;", "Nil"),
        (Lang::ObjC, "x = @NO;", "@NO"),
        (Lang::CSharp, "x = null;", "null"),
        (Lang::Swift, "x = nil", "nil"),
        (Lang::Zig, "x = null;", "null"),
        (Lang::Lean, "def x := none", "none"),
        (Lang::Coq, "Definition x := tt.", "tt"),
        (Lang::Coq, "Definition x := None.", "None"),
        (Lang::Dafny, "var x := null;", "null"),
        (Lang::Verilog, "x = null;", "null"),
        (Lang::Vhdl, "x := false;", "false"),
        (Lang::Nginx, "gzip off;", "off"),
        (Lang::Caddy, "admin on", "on"),
        (Lang::Just, "set quiet := true", "true"),
        (Lang::Ini, "Private=no", "no"),
        (Lang::AppArmor, "$x = true", "true"),
        (Lang::Perl, "return undef;", "undef"),
        (Lang::Prolog, "a :- fail.", "fail"),
        (Lang::Haskell, "x = True", "True"),
        (Lang::Scheme, "(f #t)", "#t"),
        (Lang::Racket, "(f #false)", "#false"),
        (Lang::CommonLisp, "(f nil)", "nil"),
        (Lang::Clojure, "(f nil)", "nil"),
        (Lang::Glsl, "bool b = false;", "false"),
        (Lang::Ruby, "puts __FILE__", "__FILE__"),
    ];
    for (lang, text, word) in cases {
        assert!(runs(lang, text).contains(&(word, Token::Keyword)), "{lang:?} {word} in {text:?}");
    }
    assert!(runs(Lang::JavaScript, "x = NaN").contains(&("NaN", Token::Number)));
}

#[test]
fn the_receiver_of_a_method_is_a_builtin_in_every_lexer() {
    let cases = [
        (Lang::C, "this->x = 1;", "this"),
        (Lang::CSharp, "this.x = base.y;", "this"),
        (Lang::CSharp, "this.x = base.y;", "base"),
        (Lang::Verilog, "this.x = super.y;", "this"),
        (Lang::Verilog, "this.x = super.y;", "super"),
        (Lang::Ruby, "super(self)", "super"),
        (Lang::Ruby, "super(self)", "self"),
        (Lang::JavaScript, "super(this)", "super"),
        (Lang::Swift, "super.f(self)", "self"),
        (Lang::ObjC, "[super f:self];", "super"),
    ];
    for (lang, text, word) in cases {
        assert!(runs(lang, text).contains(&(word, Token::Builtin)), "{lang:?} {word} in {text:?}");
    }
}

cases! {
    #![lang(Python)]

    fn each_kind_of_python_token_is_colored_as_it_is_spelled() {
        r#"def f(x): return x if x else rb'a\'b' + "é" # done"# => [
            Keyword("def"), Defined("f"), Keyword("return"), Keyword("if"), Keyword("else"), String(r"rb'a\'b'"),
            Operator("+"), String(r#""é""#), Comment("# done"),
        ],
        "match point:" => [Keyword("match")],
        "type Pair = tuple[int, int]" => [
            Keyword("type"), Operator("="), Builtin("tuple"), Builtin("int"), Builtin("int"),
        ],
        "match = type(x)" => [Operator("="), Builtin("type")],
    }

    fn a_match_or_a_case_before_a_bracket_is_a_keyword_where_it_heads_a_block() {
        "match (a, b):  # c" => [Keyword("match"), Comment("# c")],
        "match *a, b:" => [Keyword("match"), Operator("*")],
        "    case (1) | [':']: pass" => [
            Keyword("case"), Number("1"), Operator("|"), String("':'"), Keyword("pass"),
        ],
        "match(a)[1:2]" => [Function("match"), Number("1"), Number("2")],
        "match[a] = {b: 1}" => [Operator("="), Number("1")],
        "case - 1" => [Operator("-"), Number("1")],
        "match (" => ([Keyword("match")], Nested(Nest { depth: 1, params: 0, bases: 0, annotation: None })),
    }

    fn type_parameters_leave_the_colors_of_the_brackets_after_them() {
        "def f[T: Base, *Ts](x: Vector[T]) -> T:" => [
            Keyword("def"), Defined("f"), Type("Base"), Operator("*"), Type("Vector"), Type("T"), Operator("->"),
            Type("T"),
        ],
        "class Box[T](Base[T]):" => [Keyword("class"), Class("Box"), Type("Base"), Type("T")],
    }

    fn each_statement_of_a_line_is_colored_as_the_first_one_is() {
        "x = 1; y: Rate = 2" => [Operator("="), Number("1"), Type("Rate"), Operator("="), Number("2")],
        "if x: import a.b" => [Keyword("if"), Keyword("import"), Module("a"), Module("b")],
        "if f(lambda: 1): y: Rate" => [
            Keyword("if"), Function("f"), Keyword("lambda"), Number("1"), Type("Rate"),
        ],
        "while lambda: x: y: Rate" => [Keyword("while"), Keyword("lambda"), Type("Rate")],
        r#"def f() -> Rate: "Doc.""# => [
            Keyword("def"), Defined("f"), Operator("->"), Type("Rate"), Docstring(r#""Doc.""#),
        ],
    }

    fn a_backslash_continues_a_string_of_one_quote() {
        r"x = 'a\\" => [Operator("="), String(r"'a\\")],
        r"x = 'a\" => (
            [Operator("="), String(r"'a\")],
            Long { quote: b'\'', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 1 },
        ),
        "def b' + 1" => [String("def b'"), Operator("+"), Number("1")],
        r"x = f'{a}\" => (
            [Operator("="), String("f'"), String(r"\")],
            Long { quote: b'\'', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: true, raw: false, quotes: 1 },
        ),
        "b" => [String("b")],
        "b" => [],
    }

    fn the_name_of_a_char_in_a_formatted_string_is_text() {
        r#"f"\N{EM DASH}{a}""# => [String(r#"f"\N{EM DASH}"#), String("\"")],
        r#"rf"\N{f(a)}""# => [String(r#"rf"\N"#), Function("f"), String("\"")],
    }

    fn a_signatures_name_and_annotations_are_colored_by_where_they_stand() {
        "def f(x: Vector) -> Matrix:" => [Keyword("def"), Defined("f"), Type("Vector"), Operator("->"), Type("Matrix")],
        "def g(n: int = len(xs), *, f=lambda y: y) -> dict[str, float]:" => [
            Keyword("def"), Defined("g"), Type("int"), Operator("="), Builtin("len"), Operator("*"), Operator("="),
            Keyword("lambda"), Operator("->"), Type("dict"), Type("str"), Type("float"),
        ],
    }

    fn a_calls_keyword_arguments_are_plain_even_inside_an_annotation() {
        r#"size: Length(min=0, step=Unit(1, "mm"), display="mm")"# => [
            Type("Length"), Operator("="), Number("0"), Operator("="), Type("Unit"), Number("1"), String(r#""mm""#),
            Operator("="), String(r#""mm""#),
        ],
        "def f(x: Vector = zeros(n=2), min=1, y: int = 0):" => [
            Keyword("def"), Defined("f"), Type("Vector"), Operator("="), Function("zeros"), Operator("="), Number("2"),
            Operator("="), Number("1"), Type("int"), Operator("="), Number("0"),
        ],
        "max(xs, key=len) == 1" => [Builtin("max"), Operator("="), Builtin("len"), Operator("=="), Number("1")],
    }

    fn a_classs_bases_are_colored_as_kinds() {
        "class CapQuote(Base):" => [Keyword("class"), Class("CapQuote"), Type("Base")],
        "class HW2F(Dynamics[Underlying], metaclass=M): x = f(y)" => [
            Keyword("class"), Class("HW2F"), Type("Dynamics"), Type("Underlying"), Operator("="), Type("M"),
            Operator("="), Function("f"),
        ],
    }

    fn an_annotated_assignments_type_is_colored_until_its_value() {
        "y: Float = len(xs) + 1" => [Type("Float"), Operator("="), Builtin("len"), Operator("+"), Number("1")],
        "self.rate: Rate" => [Type("Rate")],
        "else: x = float(y)" => [Keyword("else"), Operator("="), Builtin("float")],
        "d = {a: b, c: d[1:2]}" => [Operator("="), Number("1"), Number("2")],
    }

    fn calls_decorators_and_imports_are_colored_by_their_place() {
        "np.zeros((0, 0))" => [Function("zeros"), Number("0"), Number("0")],
        "@test.within(0.0)" => [Decorator("@test.within"), Number("0.0")],
        "x = a @ b" => [Operator("="), Operator("@")],
        "v = xs.sum() + sum(xs)" => [Operator("="), Function("sum"), Operator("+"), Builtin("sum")],
        "import numpy.linalg as la" => [
            Keyword("import"), Module("numpy"), Module("linalg"), Keyword("as"), Module("la"),
        ],
        "from std.math import Vector" => [Keyword("from"), Module("std"), Module("math"), Keyword("import")],
    }

    fn a_string_standing_alone_is_a_docstring() {
        r#"    "One line."  # note"# => [Docstring(r#""One line.""#), Comment("# note")],
        r#"r"""Raw.""""# => [Docstring(r#"r"""Raw.""""#)],
        r#"    """Runs"# => (
            [Docstring(r#""""Runs"#)],
            Long { quote: b'"', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: true, formatted: false, raw: false, quotes: 3 },
        ),
        r#"    on.""""# => [Docstring(r#"    on.""""#)],
        r#""a".join(b)"# => [String(r#""a""#), Function("join")],
        r#"f"{x}""# => [String("f\""), String("\"")],
        r#"x = """A"# => (
            [Operator("="), String(r#""""A"#)],
            Long { quote: b'"', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 3 },
        ),
        (Code, "f(") => ([Function("f")], Nested(Nest { depth: 1, params: 0, bases: 0, annotation: None })),
        r#""arg","# => ([String(r#""arg""#)], Nested(Nest { depth: 1, params: 0, bases: 0, annotation: None })),
    }

    fn a_formatted_strings_fields_are_code_between_plain_braces() {
        r#"f"BS {vol(an, S0):.5f} err {(p - r) * 2:.2f}""# => [
            String("f\"BS "), Function("vol"), String(":.5f"), String(" err "), Operator("-"), Operator("*"),
            Number("2"), String(":.2f"), String("\""),
        ],
        r#"f' (sigma_S = {hw["sigma_S"]!r:>{width}})'"# => [
            String("f' (sigma_S = "), String(r#""sigma_S""#), String("!r:>"), String(")'"),
        ],
        r#"f"{d["k"]}" + 1"# => [String("f\""), String(r#""k""#), String("\""), Operator("+"), Number("1")],
    }

    fn a_formatted_strings_doubled_braces_and_its_comparisons_stay_whole() {
        r#"f"{{x}} {a != b}""# => [String("f\"{{x}} "), Operator("!="), String("\"")],
        r#"rb"{x}" + 1"# => [String(r#"rb"{x}""#), Operator("+"), Number("1")],
    }

    fn a_notebook_marker_lexes_as_code_after_a_triple_quoted_string_left_open() {
        r#"s = """"# => (
            [Operator("="), String(r#"""""#)],
            Long { quote: b'"', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 3 },
        ),
        "# %% B" => [Comment("# %% B")],
        r#"s = """"# => (
            [Operator("="), String(r#"""""#)],
            Long { quote: b'"', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 3 },
        ),
        "# not a marker" => (
            [String("# not a marker")],
            Long { quote: b'"', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 3 },
        ),
    }
}

cases! {
    #![lang(Csv)]

    fn csv_colors_each_field_by_its_column_and_each_comma_as_a_comment() {
        " a ,1,,\"x, \"\"東京\"\"\",e,f,g\r" => [
            Keyword("a"), Comment(","), Number("1"), Comment(","), Comment(","), Module(r#""x, ""東京""""#), Comment(","),
            Function("e"), Comment(","), Keyword("f"), Comment(","), Number("g"),
        ],
        "an\"unfinished,2" => [Keyword("an\"unfinished"), Comment(","), Number("2")],
        "" => [],
    }

    fn csv_carries_a_quoted_field_and_its_column_until_its_undoubled_closing_quote() {
        "1,\"first\r" => ([Keyword("1"), Comment(","), Number("\"first\r")], CsvQuoted { column: 1 }),
        "" => ([], CsvQuoted { column: 1 }),
        r#"""中,2"# => ([Number(r#"""中,2"#)], CsvQuoted { column: 1 }),
        "end\",3\r" => [Number("end\""), Comment(","), String("3")],
        "4" => [Keyword("4")],
    }
}

cases! {
    #![lang(Tsv)]

    fn tsv_parts_fields_by_tabs_and_keeps_commas_inside_them() {
        "a, b\t1\t\"x\ty\"" => [Keyword("a, b"), Comment("\t"), Number("1"), Comment("\t"), String("\"x\ty\"")],
    }
}

cases! {
    #![lang(Toml)]

    fn each_kind_of_toml_token_is_colored_as_it_is_spelled() {
        "[[presets.a]] # one" => [Keyword("[[presets.a]]"), Comment("# one")],
        r#""true" = true"# => [Key(r#""true""#), Keyword("true")],
        "site.name = 1" => [Key("site.name"), Number("1")],
        r#"a = ["x\"y", 'z\', -1.5e+3, 1979-05-27T07:32:00Z, false, inf]"# => [
            Key("a"), String(r#""x\"y""#), String(r"'z\'"), Number("-1.5e+3"), Number("1979-05-27T07:32:00Z"),
            Keyword("false"), Number("inf"),
        ],
        // A key with a dash inside an inline table once colored its `-features` as a number. The table's keys are plain.
        r#"a = { version = "1", default-features = false, "b c" = 2 }"# => [
            Key("a"), String(r#""1""#), Keyword("false"), String(r#""b c""#), Number("2"),
        ],
    }

    fn a_line_inside_an_open_toml_array_is_no_table_header() {
        "values = [" => ([Key("values")], TomlArray { depth: 1 }),
        r#"  ["a", 2],"# => ([String(r#""a""#), Number("2")], TomlArray { depth: 1 }),
        "]" => [],
        "[table]" => [Keyword("[table]")],
    }

    fn inf_is_a_number_in_toml() {
        "a = inf" => [Key("a"), Number("inf")],
    }
}

cases! {
    #![lang(Markdown)]

    fn each_kind_of_markdown_block_is_colored_as_it_is_spelled() {
        "## The `core` ABI" => [Keyword("## The `core` ABI")],
        "#hashtag and 1 # 2" => [],
        "> - a `b` c" => [Keyword(">"), Keyword("-"), String("`b`")],
        "  12. ``a ` b`` and `` " => [Keyword("12."), String("``a ` b``")],
        "- - -" => [Comment("- - -")],
        "| a | `b|c` |" => [Faint("|"), Faint("|"), String("`b|c`"), Faint("|")],
    }

    fn emphasis_and_strong_are_colored_only_where_they_open_and_close() {
        "*one* and **two *three* two** and __four__" => [
            Emphasis("*one*"), Strong("**two *three* two**"), Strong("__four__"),
        ],
        r"2 * 3 * 4 and snake_case_name and \*not*" => [],
    }

    fn a_mark_that_nothing_closes_leaves_the_marks_of_other_lengths_to_close() {
        "**a *b* `` c `d` **" => [Emphasis("*b*"), String("`d`")],
        "*a **b** _c *d" => [Strong("**b**")],
    }

    fn code_inside_emphasis_stays_code() {
        "- **`num`, `fin` and more** by `make`" => [
            Keyword("-"), Strong("**"), String("`num`"), Strong(", "), String("`fin`"), Strong(" and more**"),
            String("`make`"),
        ],
        "*a `b`*" => [Emphasis("*a "), String("`b`"), Emphasis("*")],
        "**a `b** c`" => [Strong("**a `b**")],
    }

    fn a_tables_delimiter_row_is_its_symbols_alone() {
        "| --- | :-: | --: |" => [Faint("| --- | :-: | --: |")],
        "  ---|---" => [Faint("---|---")],
        "---" => [Comment("---")],
        "- | a" => [Keyword("-"), Faint("|")],
    }

    fn a_links_text_and_target_are_colored_apart() {
        "see [the *ABI*](CURRENT.md#the-abi) and ![a](b.png)" => [
            Keyword("[the *ABI*]"), Comment("(CURRENT.md#the-abi)"), Keyword("![a]"), Comment("(b.png)"),
        ],
        "[a][ref] - [ ] todo" => [Keyword("[a]"), Comment("[ref]")],
        "[ref]: https://x.org" => [Keyword("[ref]"), Comment(": https://x.org")],
    }

    fn a_fenced_blocks_contents_are_one_run_and_head_nothing() {
        "```" => ([Comment("```")], Fence { mark: b'`', len: 3, lang: None, inner: Code }),
        "# not a heading" => ([String("# not a heading")], Fence { mark: b'`', len: 3, lang: None, inner: Code }),
        "~~~" => ([String("~~~")], Fence { mark: b'`', len: 3, lang: None, inner: Code }),
        "``" => ([String("``")], Fence { mark: b'`', len: 3, lang: None, inner: Code }),
        "  ````  " => [Comment("````  ")],
        "```a` b```" => [String("```a` b```")],
    }

    fn a_fence_of_an_unknown_language_is_one_run() {
        "```brainfuck" => ([Comment("```brainfuck")], Fence { mark: b'`', len: 3, lang: None, inner: Code }),
        "+[-->]" => ([String("+[-->]")], Fence { mark: b'`', len: 3, lang: None, inner: Code }),
    }

    fn a_closing_fence_ends_a_string_left_open_inside() {
        "```python" => ([Comment("```python")], Fence { mark: b'`', len: 3, lang: Some(Lang::Python), inner: Code }),
        r#"s = """open"# => (
            [Operator("="), String(r#""""open"#)],
            Fence { mark: b'`', len: 3, lang: Some(Lang::Python), inner: Long { quote: b'"', nest: Nest { depth: 0, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 3 } },
        ),
        "```" => [Comment("```")],
    }

    fn a_fence_holding_a_python_nest_keeps_the_carried_state_small() {
        "```py" => ([Comment("```py")], Fence { mark: b'`', len: 3, lang: Some(Lang::Python), inner: Code }),
        r#"f(""""# => (
            [Function("f"), String(r#"""""#)],
            Fence { mark: b'`', len: 3, lang: Some(Lang::Python), inner: Long { quote: b'"', nest: Nest { depth: 1, params: 0, bases: 0, annotation: None }, doc: false, formatted: false, raw: false, quotes: 3 } },
        ),
    }
}

cases! {
    #![lang(Ignore)]

    fn an_ignore_file_fades_only_a_line_that_starts_with_a_hash_as_fainter_than_a_comment() {
        "# build" => [Faint("# build")],
        "a#b" => [],
        r"\#file" => [],
    }
}

#[test]
fn every_token_is_listed_in_the_order_that_indexes_its_color() {
    for (at, token) in Token::ALL.into_iter().enumerate() {
        assert_eq!(token as usize, at);
        assert_eq!(Token::parse(token.name()), Some(token));
    }
    // The last token, which a token added after it would no longer be.
    assert_eq!(Token::Address as usize + 1, Token::ALL.len());
}
