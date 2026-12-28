//! Measures these costs of a file to the editor by its size and shape.
//!
//! - `lex`.
//! - The per-frame work of `Window::code`.
//! - A frame of the window with the file open, focused, typed in, searched and pasted into.
//! - The frames that scroll through the text.
//! - A frame that only moves the pointer, and the frames that the window draws of its own accord while idle.
//!
//! Each case runs alone in a release build:
//!
//!     MEASURE=rust_1m cargo test --release -p editor measure -- --ignored --nocapture
//!
//! It prints one line for each phase, and last the lines that `make bench` prints. A phase's line has these parts.
//!
//! - The milliseconds that it took.
//! - The resident memory after it.
//! - The count of its allocations and the bytes that they allocated, in Rust on every thread.
//! - The Rust heap live after the phase, and the most that was live during the phase.
//!
//! With `MEASURE_SITES` naming a phase, such as `MEASURE_SITES="frame idle 1"`, that phase also prints the functions
//! that allocated its bytes, most first. Their names read best in a debug build.
//!
//! A phase still running at 60 s ends the case with "over 60 s", and one holding over 40 GB with "over 40 GB".

// Windows does not give `getrusage`, which measures the memory and the CPU.
#![cfg(unix)]

use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, RawInput};

use crate::document::marks::Semantic;
use crate::document::{Config, Doc};
use crate::features::lsp::Server;
use crate::features::notebook::{Mode, cells};
use crate::features::search::{Corpus, search};
use crate::filetype::{FENCES, Kind};
use crate::system::work;
use crate::testing::{app, folder, selection, stash};
use crate::views::table::{SCAN, jsonl, scan};
use crate::window::{Command, On, Root, TabContent};
use crate::workspace::FilePath;
use crate::workspace::files::{children, list, section_rows, sections};
use crate::workspace::folders::Section;
use lex::{Host, Lang, Template};
use ui::testing::{Screen, Screenshot};

/// The name, file, size and sample language of each case.
///
/// A case pastes the sample of its language, and a case of a language's `_20mb` repeats that sample to its size.
/// A file without a lexer of its own pastes Python's.
const CASES: &[(&str, &str, usize, Lang)] = &[
    ("rust_200", "a.rs", 200, Lang::Rust),
    ("py_200", "a.py", 200, Lang::Python),
    ("rust_10k", "a.rs", 10_000, Lang::Rust),
    ("rust_100k", "a.rs", 100_000, Lang::Rust),
    ("rust_1m", "a.rs", 1_000_000, Lang::Rust),
    ("py_10k", "a.py", 10_000, Lang::Python),
    ("py_100k", "a.py", 100_000, Lang::Python),
    ("py_1m", "a.py", 1_000_000, Lang::Python),
    ("log_100mb", "a.log", 100 << 20, Lang::Log),
    ("minjs_500k", "a.js", 500 << 10, Lang::JavaScript),
    ("minjs_5mb", "a.js", 5 << 20, Lang::JavaScript),
    ("json_deep_1k", "a.json", 1000, Lang::Json),
    ("json_deep_10k", "a.json", 10_000, Lang::Json),
    ("json_deep_100k", "a.json", 100_000, Lang::Json),
    // A page of markup with a script and a style every few lines, which the HTML lexer colors with their own.
    ("html_20k", "a.html", 20_000, Lang::Python),
    // A notebook of cells of 40 lines each, which opens in the notebook view.
    ("nb_100k", "a.py", 100_000, Lang::Python),
    // A notebook whose cells alternate a markdown cell and a code cell of ten lines each, typed in a code cell.
    ("nbmd_100k", "a.py", 100_000, Lang::Python),
    // A Markdown file, which is shown as its document.
    ("md_20k", "a.md", 20_000, Lang::Python),
    // A Markdown file of table rows that each wrap onto many rows, shown as its source.
    ("wraps_400", "a.md", 400, Lang::Python),
    // Files of lines of 50 KB, each short enough to be lexed whole. The JSON Lines are shown as their source.
    ("longhtml_2mb", "a.html", 2 << 20, Lang::Python),
    ("longjs_2mb", "a.js", 2 << 20, Lang::JavaScript),
    ("longjson_2mb", "a.jsonl", 2 << 20, Lang::Json),
    // A Markdown file of one paragraph of links, shown as its document.
    ("mdlinks_3k", "a.md", 3_000, Lang::Python),
    // A TeX file just small enough that its display equations are found and typeset on the frame.
    ("tex_5k", "a.tex", 5_000, Lang::Tex),
    // The same TeX file shown as its paper, which is read and laid out on the frame.
    ("paper_5k", "a.tex", 5_000, Lang::Tex),
    // A CSV file, which is shown as a table.
    ("csv_20mb", "a.csv", 20 << 20, Lang::Python),
    ("csv_2gb", "a.csv", 2 << 30, Lang::Python),
    // A file of JSON Lines, which is shown as a table, as a log or an export writes it.
    ("jsonl_20mb", "a.jsonl", 20 << 20, Lang::Json),
    ("jsonl_2gb", "a.jsonl", 2 << 30, Lang::Json),
    // Languages that `lex` colors at every size.
    ("json_20mb", "a.json", 20 << 20, Lang::Json),
    ("go_20mb", "a.go", 20 << 20, Lang::Go),
    ("java_20mb", "a.java", 20 << 20, Lang::Java),
    ("css_20mb", "a.css", 20 << 20, Lang::Css),
    ("scss_20mb", "a.scss", 20 << 20, Lang::Scss),
    ("less_20mb", "a.less", 20 << 20, Lang::Less),
    ("yaml_20mb", "a.yaml", 20 << 20, Lang::Yaml),
    ("hcl_20mb", "a.tf", 20 << 20, Lang::Hcl),
    ("py_20mb", "a.py", 20 << 20, Lang::Python),
    ("c_20mb", "a.c", 20 << 20, Lang::C),
    ("js_20mb", "a.js", 20 << 20, Lang::JavaScript),
    ("html_20mb", "a.html", 20 << 20, Lang::Html),
    ("rust_20mb", "a.rs", 20 << 20, Lang::Rust),
    ("ruby_20mb", "a.rb", 20 << 20, Lang::Ruby),
    ("lua_20mb", "a.lua", 20 << 20, Lang::Lua),
    ("shell_20mb", "a.sh", 20 << 20, Lang::Shell),
    ("sql_20mb", "a.sql", 20 << 20, Lang::Sql),
    // A dump of SQL large enough to be quickly edited rather than read, as a database's dump is.
    ("sql_200mb", "a.sql", 200 << 20, Lang::Sql),
    ("sql_2gb", "a.sql", 2 << 30, Lang::Sql),
    ("tex_20mb", "a.tex", 20 << 20, Lang::Tex),
    ("rst_20mb", "a.rst", 20 << 20, Lang::Rst),
    ("swift_20mb", "a.swift", 20 << 20, Lang::Swift),
    ("zig_20mb", "a.zig", 20 << 20, Lang::Zig),
    ("objc_20mb", "a.m", 20 << 20, Lang::ObjC),
    ("csharp_20mb", "a.cs", 20 << 20, Lang::CSharp),
    ("wat_20mb", "a.wat", 20 << 20, Lang::Wat),
    ("perl_20mb", "a.pl", 20 << 20, Lang::Perl),
    ("prolog_20mb", "a.prolog", 20 << 20, Lang::Prolog),
    ("haskell_20mb", "a.hs", 20 << 20, Lang::Haskell),
    ("scheme_20mb", "a.scm", 20 << 20, Lang::Scheme),
    ("racket_20mb", "a.rkt", 20 << 20, Lang::Racket),
    ("lisp_20mb", "a.lisp", 20 << 20, Lang::CommonLisp),
    ("clojure_20mb", "a.clj", 20 << 20, Lang::Clojure),
    ("nginx_20mb", "a.nginx", 20 << 20, Lang::Nginx),
    ("caddy_20mb", "a.caddyfile", 20 << 20, Lang::Caddy),
    ("just_20mb", "a.just", 20 << 20, Lang::Just),
    ("apparmor_20mb", "a.apparmor", 20 << 20, Lang::AppArmor),
    ("ini_20mb", "a.service", 20 << 20, Lang::Ini),
    ("lean_100k", "a.lean", 100_000, Lang::Lean),
    ("lean_20mb", "a.lean", 20 << 20, Lang::Lean),
    ("verilog_20mb", "a.sv", 20 << 20, Lang::Verilog),
    ("vhdl_20mb", "a.vhd", 20 << 20, Lang::Vhdl),
    ("coq_20mb", "a.v", 20 << 20, Lang::Coq),
    ("dafny_20mb", "a.dfy", 20 << 20, Lang::Dafny),
    ("gas_20mb", "a.S", 20 << 20, Lang::Gas),
    ("nasm_20mb", "a.asm", 20 << 20, Lang::Nasm),
    ("glsl_20mb", "a.glsl", 20 << 20, Lang::Glsl),
    ("hlsl_20mb", "a.hlsl", 20 << 20, Lang::Hlsl),
    ("metal_20mb", "a.metal", 20 << 20, Lang::Metal),
    ("wgsl_20mb", "a.wgsl", 20 << 20, Lang::Wgsl),
    ("vue_20mb", "a.vue", 20 << 20, Lang::Vue),
    ("svelte_20mb", "a.svelte", 20 << 20, Lang::Svelte),
    ("log_20mb", "a.log", 20 << 20, Lang::Log),
    ("mermaid_20mb", "a.mmd", 20 << 20, Lang::Mermaid),
    // Templates, whose tags are lexed over the text of their host.
    ("hbs_20mb", "a.hbs", 20 << 20, Lang::Template(Template::Handlebars, Host::Html)),
    ("jinja_20mb", "a.jinja", 20 << 20, Lang::Template(Template::Jinja, Host::Html)),
    ("taskfile_20mb", "Taskfile.yml", 20 << 20, Lang::Template(Template::Go, Host::Yaml)),
    ("erb_20mb", "a.html.erb", 20 << 20, Lang::Template(Template::Erb, Host::Html)),
    ("ejs_20mb", "a.ejs", 20 << 20, Lang::Template(Template::Ejs, Host::Html)),
    // A minified file, one line that `lex` colors only near the view.
    ("minjs_20mb", "a.js", 20 << 20, Lang::JavaScript),
    ("minjson_20mb", "a.json", 20 << 20, Lang::Json),
];

/// Picks the sample of `lang` from `lex`.
fn sample(lang: Lang) -> &'static str {
    lex::sample(lang).unwrap_or_else(|| panic!("{lang:?} has no sample in lex/samples"))
}

/// Whether the case `name` repeats the sample of its language.
fn repeats(name: &str) -> bool {
    let size = name.ends_with("_20mb") || name.ends_with("_200mb") || name.ends_with("_2gb");
    size && !["min", "csv", "jsonl"].iter().any(|prefix| name.starts_with(prefix))
}

#[test]
fn every_lexer_with_a_sample_has_a_case_that_repeats_it_in_a_file_of_its_kind() {
    let repeated: Vec<_> = CASES.iter().filter(|(case, ..)| repeats(case)).collect();
    for kind in Kind::TEXT {
        let Some(lang) = kind.lang().filter(|&lang| lex::sample(lang).is_some()) else {
            continue;
        };
        assert!(repeated.iter().any(|(.., sampled)| *sampled == lang), "{lang:?}");
    }
    for (case, file, _, lang) in repeated {
        assert_eq!(Kind::detect(file, sample(*lang)).and_then(Kind::lang), Some(*lang), "{case}");
    }
}

const HTML: &str = r#"<div class="row" id="r">
  <p>Some <em>text</em> and a <a href="/x?y=1">link</a>.</p>
  <script>
    const total = items.map((item) => item.price * 2).reduce((a, b) => a + b, 0);
    document.getElementById("r").textContent = `total ${total}`;
  </script>
  <style>
    .row { display: flex; gap: 4px; color: #333; }
  </style>
</div>
"#;

const PYTHON: &str = r#"import os
from dataclasses import dataclass, field


@dataclass
class Account:
    """A customer's account, with its balance in cents."""

    name: str
    balance: int = 0
    history: list[int] = field(default_factory=list)

    def deposit(self, cents: int) -> None:
        if cents <= 0:
            raise ValueError(f"cannot deposit {cents} cents")
        self.balance += cents
        self.history.append(cents)

    def report(self) -> str:
        # The last few movements, newest first.
        recent = ", ".join(str(c) for c in reversed(self.history[-5:]))
        return f"{self.name}: {self.balance / 100:.2f} ({recent})"


def load(path: str) -> list[Account]:
    accounts = []
    with open(os.path.join("data", path)) as lines:
        for line in lines:
            name, _, cents = line.strip().partition(",")
            account = Account(name)
            account.deposit(int(cents or 1))
            accounts.append(account)
    return sorted(accounts, key=lambda a: a.balance)
"#;

/// A section of prose for a Markdown case.
const MARKDOWN: &str = r#"## Balances {n}
Each account keeps its balance in *cents*, and `deposit` refuses a sum of {n} that is not positive.
The report lists the **five** newest movements of account {n}, newest first.

- `load` reads one account a line, as `name,cents`.
- An account without cents starts with one, as account {n} did.

```python
accounts = load("accounts-{n}.csv")
```
"#;

/// A cell of a Markdown table's row for a case of wrapped lines.
const WIDE_CELL: &str = "| [Loop {n}](#row-{n}) saves **{n}%** of `matmul_{n}` and costs 4.0% to compile, \
                         as the *quick* ten show ";

/// The bytes of each line in a case of long lines.
const LONG_LINE: usize = 50_000;

/// The sizes in bytes of the pastes that a case measures on each side of `Limits::text_size`.
const PASTES: [usize; 2] = [1 << 20, 10 << 20];

/// Repeats the sample of `lang` to at least `size` bytes, for a case to paste.
fn paste(lang: Lang, size: usize) -> String {
    let sample = sample(lang);
    sample.repeat(size.div_ceil(sample.len()))
}

/// Generates `size` lines or bytes of text for the case `name`.
fn text(name: &str, lang: Lang, size: usize) -> String {
    let lines =
        |source: &str| source.lines().cycle().take(size).collect::<Vec<_>>().join("\n") + "\n";
    if repeats(name) {
        let sample = sample(lang);
        return sample.repeat(size.div_ceil(sample.len().max(1)));
    }
    match name.split('_').next() {
        Some("py") => lines(PYTHON),
        Some("rust" | "lean" | "tex") => lines(sample(lang)),
        Some("html") => lines(HTML),
        Some("md") => {
            let sections = (0..).map(|n| MARKDOWN.replace("{n}", &n.to_string()) + "\n");
            sections
                .flat_map(|s| s.lines().map(str::to_owned).collect::<Vec<_>>())
                .take(size)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        }
        Some("wraps") => {
            let cell = |n: usize| WIDE_CELL.replace("{n}", &n.to_string());
            (0..size).map(|n| (n * 12..n * 12 + 12).map(cell).collect::<String>() + "|\n").collect()
        }
        Some(long @ ("longhtml" | "longjs" | "longjson")) => {
            let (start, item, end) = match long {
                "longhtml" => {
                    ("", r#"<div class="c{n}"><a href="/x?{n}">link {n}</a><p>text</p></div>"#, "")
                }
                "longjs" => (
                    "",
                    r#"function a{n}(b,c){for(var i=0;i<b.length;i++){if(x&&i<c){q=a([1,{n}])}}};"#,
                    "",
                ),
                _ => (r#"{"a":["#, r#"{"id":{n},"name":"item {n}","ok":true},"#, "0]}"),
            };
            let count = LONG_LINE / item.len();
            let line = |k: usize| {
                let items =
                    (k * count..(k + 1) * count).map(|n| item.replace("{n}", &n.to_string()));
                format!("{start}{}{end}\n", items.collect::<String>())
            };
            (0..size / LONG_LINE).map(line).collect()
        }
        Some("mdlinks") => (0..size).map(|n| format!("see [l](u{n}) ")).collect::<String>() + "\n",
        Some("nbmd") => {
            let mut cells = String::with_capacity(size * 40);
            let mut code = PYTHON.lines().cycle();
            for n in 0..size / 20 {
                let _ = writeln!(cells, "# %% [markdown]");
                for line in MARKDOWN.replace("{n}", &n.to_string()).lines() {
                    let _ = writeln!(cells, "{}", format!("# {line}").trim_end());
                }
                let _ = writeln!(cells, "# %% Cell {n}");
                (&mut code).take(9).for_each(|line| _ = writeln!(cells, "{line}"));
            }
            cells
        }
        Some("nb") => {
            let mut cells = String::with_capacity(size * 40);
            for (n, line) in PYTHON.lines().cycle().take(size).enumerate() {
                if n % 40 == 0 {
                    let _ = writeln!(cells, "# %% Cell {}", n / 40);
                }
                let _ = writeln!(cells, "{line}");
            }
            cells
        }
        // Rows with a quoted field, some of which hold a comma or an escaped quote, as an export writes them.
        Some("csv") => {
            let mut csv = String::with_capacity(size + 200);
            csv.push_str("id,name,price,ok,note\n");
            for n in 0.. {
                let note = match n % 3 {
                    0 => "\"plain\"",
                    1 => "\"a, b\"",
                    _ => "\"say \"\"hi\"\"\"",
                };
                let _ =
                    writeln!(csv, "{n},item {n},{}.{:02},{},{note}", n % 997, n % 100, n % 2 == 0);
                if csv.len() >= size {
                    break;
                }
            }
            csv
        }
        // Objects whose fields differ by their kind, with one nested and one of prose.
        Some("jsonl") => {
            let mut lines = String::with_capacity(size + 400);
            for n in 0.. {
                let _ = write!(
                    lines,
                    r#"{{"id":{n},"time":"2026-11-30T12:{:02}:{:02}Z","ok":{},"took":{}.{:02},"usage":{{"input":{},"output":{}}}"#,
                    n / 60 % 60,
                    n % 60,
                    n % 2 == 0,
                    n % 997,
                    n % 100,
                    n % 4096,
                    n % 512
                );
                if n % 3 == 0 {
                    let _ =
                        write!(lines, r#","note":"{}say \"hi\" to item {n}""#, "word ".repeat(40));
                }
                lines.push_str("}\n");
                if lines.len() >= size {
                    break;
                }
            }
            lines
        }
        Some("log") => {
            let mut log = String::with_capacity(size + 200);
            for n in 0.. {
                let _ = writeln!(
                    log,
                    "2026-11-30T12:{:02}:{:02}.{:03}Z INFO  [worker-{}] GET /api/v1/items/{n} status=200 latency_ms={}",
                    n / 60_000 % 60,
                    n / 1000 % 60,
                    n % 1000,
                    n % 16,
                    n % 97
                );
                if log.len() >= size {
                    break;
                }
            }
            log
        }
        Some("minjs") => {
            let code = r#"function a(b,c){var d=b.map(function(e){return e*2+c});return{k:"v",n:[1,2,3],d:d}};if(x&&y.z!==null){q=a([1,2],3)}else{q=null};"#;
            // Each copy names its function and numbers its twos, as minified code does not repeat itself.
            let copy =
                |n: usize| code.replace('2', &n.to_string()).replace("a(", &format!("a{n}("));
            (0..size / code.len()).map(copy).collect()
        }
        // One line of objects with no space between them, as an API writes a large response.
        Some("minjson") => {
            let mut json = String::with_capacity(size + 200);
            json.push('[');
            for n in 0.. {
                let _ = write!(
                    json,
                    r#"{{"id":{n},"name":"item {n}","tags":["a","b"],"price":{}.5,"ok":true,"note":null}},"#,
                    n % 997
                );
                if json.len() >= size {
                    break;
                }
            }
            json.pop();
            json + "]\n"
        }
        _ => format!("{}1\n{}", "{\"a\":\n".repeat(size), "}\n".repeat(size)),
    }
}

/// The phase that is running.
static PHASE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// Reads the resident memory of this process in MB from `ps`.
fn resident() -> u64 {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().unwrap_or(0) / 1024
}

/// The system allocator, counting what every thread of the test binary allocates.
struct Counting;

/// Whether allocations are counted.
static TALLYING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The counts of allocations and of their bytes since the last reset.
static ALLOCATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ALLOCATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The bytes live can fall below zero by what was allocated before counting started and freed after.
static LIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static LIVE_PEAK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

#[global_allocator]
static COUNTING: Counting = Counting;

/// Whether the phase that is running records where it allocates.
static SAMPLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The backtraces that a phase took while recording its allocation sites.
///
/// Every allocation of [`BIG`] bytes or more is traced, and one in every [`SAMPLE`] of the others.
static SAMPLES: Mutex<Vec<(std::backtrace::Backtrace, u64, u64)>> = Mutex::new(Vec::new());

/// One allocation in this many is traced.
const SAMPLE: u64 = 16;

/// The size in bytes from which every allocation is traced.
const BIG: u64 = 1 << 20;

thread_local! {
    /// Whether this thread is taking a backtrace.
    static TRACING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Counting {
    fn add(size: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        if !TALLYING.load(Relaxed) {
            return;
        }
        let size = size as u64;
        let count = ALLOCATIONS.fetch_add(1, Relaxed);
        ALLOCATED.fetch_add(size, Relaxed);
        let live = LIVE.fetch_add(size as i64, Relaxed) + size as i64;
        LIVE_PEAK.fetch_max(live, Relaxed);
        let weight = if size >= BIG { 1 } else { SAMPLE };
        if SAMPLING.load(Relaxed) && (size >= BIG || count.is_multiple_of(SAMPLE)) {
            let _ = TRACING.try_with(|tracing| {
                if !tracing.replace(true) {
                    let trace = std::backtrace::Backtrace::force_capture();
                    work::lock(&SAMPLES).push((trace, size, weight));
                    tracing.set(false);
                }
            });
        }
    }

    fn remove(size: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        if TALLYING.load(Relaxed) {
            LIVE.fetch_sub(size as i64, Relaxed);
        }
    }
}

// SAFETY: every call is passed to the system allocator unchanged, and the counts read nothing that it returns.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        Counting::add(layout.size());
        // SAFETY: the caller's guarantees for `layout` are those of the system allocator.
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        Counting::add(layout.size());
        // SAFETY: the caller's guarantees for `layout` are those of the system allocator.
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        Counting::remove(layout.size());
        // SAFETY: `ptr` came from the system allocator with `layout`, as the caller guarantees.
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        // A reallocation counts as one allocation of the new size, and frees the old.
        Counting::remove(layout.size());
        Counting::add(size);
        // SAFETY: `ptr`, `layout` and `size` meet the system allocator's guarantees, as the caller guarantees.
        unsafe { std::alloc::System.realloc(ptr, layout, size) }
    }
}

/// Prints and clears the callers of the traced allocations of phase `name`.
///
/// A site is the innermost function of the editor or of `ui`, with the innermost function of egui or epaint inside it
/// where an allocation came from there.
fn print_sites(case: &str, name: &str) {
    let samples = std::mem::take(&mut *work::lock(&SAMPLES));
    // A method prints as `<editor::window::Window>::draw`, so the leading bracket is dropped. The `ui` crate's symbols start
    // with `ui::`.
    let ours = |f: &str| {
        let f = f.trim_start_matches('<');
        (f.starts_with("editor::") || f.starts_with("ui::")) && !f.starts_with("editor::measure::")
    };
    let theirs = |f: &str| {
        let f = f.trim_start_matches('<');
        f.starts_with("egui::") || f.starts_with("epaint::")
    };
    let mut sites = std::collections::HashMap::<String, (u64, u64)>::new();
    for (trace, size, weight) in &samples {
        // Each frame of a backtrace prints as an index and a function on one line, then its file on the next.
        let text = trace.to_string();
        let functions: Vec<&str> = text
            .lines()
            .filter_map(|line| line.trim().split_once(": ").map(|(_, f)| f))
            .map(|f| f.rsplit_once("::h").map_or(f, |(f, _)| f))
            .collect();
        let at = |pick: &dyn Fn(&str) -> bool| functions.iter().find(|f| pick(f)).copied();
        let site = match (at(&ours), at(&theirs)) {
            (Some(ours), Some(theirs)) => format!("{ours} > {theirs}"),
            (Some(ours), None) => ours.to_string(),
            (None, Some(theirs)) => format!("? > {theirs}"),
            (None, None) => "?".to_string(),
        };
        let (count, bytes) = sites.entry(site).or_default();
        (*count, *bytes) = (*count + weight, *bytes + size * weight);
    }
    let mut sites: Vec<_> = sites.into_iter().collect();
    sites.sort_by_key(|(_, (_, bytes))| std::cmp::Reverse(*bytes));
    for (site, (count, bytes)) in sites.iter().take(25) {
        println!("{case}\t{name}\tsite\t~{}\t~{count} allocs\t{site}", mb(*bytes));
    }
}

/// `bytes` in MB, to one decimal.
fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / f64::from(1 << 20))
}

/// Runs `work` as the phase `name` of `case` and prints what it cost.
///
/// The memory is the resident memory of the process, and the count and bytes of the phase's allocations. Then come
/// the heap live after the phase and the most heap live during the phase.
fn phase<T>(case: &str, name: &str, work: impl FnOnce() -> T) -> T {
    timed(case, name, work).0
}

/// Runs `work` as [`phase`] does, and also returns the milliseconds that it took.
///
/// They leave out what the phase costs after its work, such as the `ps` that reads the memory.
fn timed<T>(case: &str, name: &str, work: impl FnOnce() -> T) -> (T, f64) {
    use std::sync::atomic::Ordering::Relaxed;
    *work::lock(&PHASE) = Some((format!("{case}\t{name}"), Instant::now()));
    let sites = std::env::var("MEASURE_SITES").is_ok_and(|sites| sites == name);
    let (allocations, allocated) = (ALLOCATIONS.load(Relaxed), ALLOCATED.load(Relaxed));
    LIVE_PEAK.store(LIVE.load(Relaxed), Relaxed);
    SAMPLING.store(sites, Relaxed);
    let start = Instant::now();
    let out = std::hint::black_box(work());
    let ms = ms_since(start);
    SAMPLING.store(false, Relaxed);
    if sites {
        print_sites(case, name);
    }
    let (allocations, allocated) =
        (ALLOCATIONS.load(Relaxed) - allocations, ALLOCATED.load(Relaxed) - allocated);
    let [live, peak] =
        [LIVE.load(Relaxed), LIVE_PEAK.load(Relaxed)].map(|b| b.max(0).cast_unsigned());
    *work::lock(&PHASE) = None;
    println!(
        "{case}\t{name}\t{ms:.2} ms\t{} MB\t{allocations} allocs\t{} allocated\tlive {}\tpeak live {}",
        resident(),
        mb(allocated),
        mb(live),
        mb(peak)
    );
    (out, ms)
}

/// The milliseconds since `start`.
fn ms_since(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// Whether `selected`, the names in `MEASURE`, has `case`.
fn chosen(selected: &str, case: &str) -> bool {
    selected.split(',').any(|name| name == case)
}

fn watchdog() {
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let Some((name, start)) = work::lock(&PHASE).clone() else { continue };
            let resident = resident();
            for (over, why) in [
                (start.elapsed() > Duration::from_secs(60), "over 60 s"),
                (resident > 40 << 10, "over 40 GB"),
            ] {
                if over {
                    println!("{name}\t{why}\t{resident} MB");
                    std::process::exit(0);
                }
            }
        }
    });
}

/// One frame of `app` at `time` s that carries `events`, and what it painted.
fn frame(screen: &Screen, app: &mut Root, time: f64, events: Vec<Event>) -> egui::FullOutput {
    let input = RawInput { time: Some(time), ..ui::testing::input_at(screen.size, events) };
    let mut out = screen.ctx.run_ui(input, |ui| app.draw(ui));
    // No window applies the font atlas's changes, which a debug build of epaint asserts are applied.
    out.textures_delta.clear();
    out
}

/// Reads the texts and shapes that the frame `out` painted.
fn screenshot(out: egui::FullOutput) -> Screenshot {
    Screenshot::new(out.shapes)
}

/// Draws frames of `app` 10 ms apart on the clock `time` until `done` is true of one, and returns that frame.
fn drawn_until(
    screen: &Screen,
    app: &mut Root,
    time: &mut f64,
    mut done: impl FnMut(&Root, &Screenshot) -> bool,
) -> Screenshot {
    loop {
        *time += 0.01;
        let shot = screenshot(frame(screen, app, *time, Vec::new()));
        if done(app, &shot) {
            return shot;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Draws one frame of `app` a tenth of a second later that carries `events`.
fn timed_frame(
    (case, screen): (&str, &Screen),
    app: &mut Root,
    time: &mut f64,
    (name, events): (&str, Vec<Event>),
) -> f64 {
    *time += 0.1;
    timed(case, &format!("frame {name}"), || frame(screen, app, *time, events)).1
}

/// Clicks at `at` in `app`.
fn click(screen: &Screen, app: &mut Root, time: &mut f64, at: egui::Pos2) {
    for events in ui::testing::click_frames(at) {
        *time += 0.05;
        frame(screen, app, *time, events);
    }
}

/// A window on the folder `root` and the screen that it draws on.
fn case_window(root: &std::path::Path) -> (Screen, Root) {
    let screen = Screen::new(egui::vec2(1280.0, 840.0));
    let app = app(&screen.ctx, root.to_path_buf());
    (screen, app)
}

/// Removes the folder `root` of a case and the backups of its window.
fn remove_case(root: &std::path::Path) {
    std::fs::remove_dir_all(root).unwrap();
    let _ = std::fs::remove_dir_all(stash(root));
}

#[test]
#[ignore = "a measure, run alone in release with MEASURE naming its case"]
fn measure() {
    watchdog();
    TALLYING.store(true, std::sync::atomic::Ordering::Relaxed);
    let selected = std::env::var("MEASURE").unwrap_or_else(|_| "rust_200".into());
    folders(&selected);
    searches(&selected);
    startups(&selected);
    outputs(&selected);
    cell_runs(&selected);
    terminals(&selected);
    appends(&selected);
    binaries(&selected);
    commands(&selected);
    sizes(&selected);
    for &(case, file, size, sampled) in CASES.iter().filter(|(case, ..)| chosen(&selected, case)) {
        println!("{case}\tstart\t\t{} MB\t{}", resident(), std::env::consts::ARCH);
        let text = phase(case, "generate", || text(case, sampled, size));
        println!("{case}\tsize\t{} bytes\t{} lines", text.len(), text.matches('\n').count());
        // A file of one line, such as minified code, is typed in after a `;` in its middle.
        let half = &text[..text.len() / 2];
        let mut middle = half.rfind('\n').or_else(|| half.rfind(';')).map_or(0, |n| n + 1);
        // A notebook with markdown is typed in the code cell after the middle, so that the cells in view are rendered.
        if case.starts_with("nbmd") {
            let marker = text[middle..].find("# %% Cell").map_or(0, |n| middle + n);
            middle = text[marker..].find('\n').map_or(middle, |n| marker + n + 1);
        }
        // The sixty lines from the middle, which a window shows.
        let view = middle
            ..text[middle..].match_indices('\n').nth(59).map_or(text.len(), |(n, _)| middle + n);
        let root = folder("measure", &[(file, &text)]);
        // With `MEASURE_WINDOW` set, only the window's phases run.
        if std::env::var_os("MEASURE_WINDOW").is_none() {
            // A minified file is one line, which the window lexes only near the view, so it is not lexed whole here.
            // The kind is read from the text, as a `.v` file is Verilog or Coq by its start.
            let lang = Kind::detect(file, &text)
                .and_then(Kind::lang)
                .filter(|_| !case.starts_with("minjs"));
            if let Some(lang) = lang {
                let mut lexed = lex::Lexed::default();
                phase(case, "lex whole", || lexed.update(lang, FENCES, &text));
                let mut typed = text.clone();
                typed.insert(middle, 'x');
                phase(case, "lex one key", || lexed.update(lang, FENCES, &typed));
                for size in PASTES {
                    typed.insert_str(middle, &paste(sampled, size));
                    phase(case, &format!("lex paste {} MB", size >> 20), || {
                        lexed.update(lang, FENCES, &typed)
                    });
                }
                phase(case, "lex view", || {
                    let mut state = lex::LineState::default();
                    for line in text[view.clone()].split('\n') {
                        state = lex::line(lang, state, line).1;
                    }
                });
            }
            phase(case, "Doc::read", || Doc::read(&root, file).unwrap());
            phase(case, "text clone", || text.clone());
            phase(case, "Rope::from_str", || ropey::Rope::from_str(&text));
            phase(case, "indents", || lex::lines::indents(&text, lex::lines::INDENT));
            phase(case, "sides", || lex::lines::sides(&text));
            phase(case, "chars count", || text.chars().count());
            phase(case, "find all of \"e\"", || text.match_indices('e').count());
            phase(case, "server change message", || {
                let change = serde_json::json!({"contentChanges": [{"text": text}]});
                serde_json::to_vec(&change).unwrap().len()
            });
            let mut typed = text.clone();
            phase(case, "String insert", || typed.insert(middle, 'x'));
            drop(typed);
            let rope = ropey::Rope::from_str(&text);
            phase(case, "runnables", || {
                crate::features::runner::runnables(Kind::detect(file, ""), file, &rope).len()
            });
            drop(rope);
            if case.starts_with("py") || case.starts_with("nb") {
                let rope = ropey::Rope::from_str(&text);
                phase(case, "notebook cells", || cells(&rope));
            }
            if case.starts_with("csv") {
                let rope = ropey::Rope::from_str(&text);
                phase(case, "csv scan", || scan(&rope, SCAN, Default::default(), None).len());
            }
            if case.starts_with("jsonl") {
                let rope = ropey::Rope::from_str(&text);
                let found = phase(case, "jsonl scan", || {
                    jsonl::scan(&rope, SCAN, Default::default(), None)
                });
                println!("{case}\trows\t{}", found.len());
            }
            if case.starts_with("log") {
                let csv = text.replace(' ', ",");
                let rope = ropey::Rope::from_str(&csv);
                phase(case, "csv scan", || scan(&rope, SCAN, Default::default(), None).len());
            }
            if case.starts_with("minjs") {
                let fresh = ui::testing::context();
                fresh.run_ui(RawInput::default(), |_| {}).textures_delta.clear();
                for bytes in [1 << 10, 4 << 10, 16 << 10, 64 << 10, 256 << 10] {
                    let font = egui::FontId::monospace(13.0);
                    let job = egui::text::LayoutJob::simple(
                        text[..bytes].to_string(),
                        font,
                        egui::Color32::WHITE,
                        1100.0,
                    );
                    phase(case, &format!("layout line {bytes} B"), || {
                        fresh.fonts_mut(|f| f.layout_job(job))
                    });
                }
            }
        }

        let (screen, mut app) = case_window(&root);
        app.shared.limits.background = Duration::from_secs(600);
        // A server that answers `initialize` asking for incremental changes, then reads and drops what it is sent, so that
        // the frames tell it of each change as they would a real one.
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"textDocumentSync":2}}}"#;
        let fake =
            format!("printf 'Content-Length: {}\r\n\r\n{reply}'; cat > /dev/null", reply.len());
        for kind in [Kind::Rust, Kind::Python] {
            let server = Server::run(
                kind.servers()[0].clone(),
                kind,
                &root,
                &screen.ctx,
                app.shared.limits,
                &["sh", "-c", &fake],
            );
            app.extensions
                .servers
                .insert_server((app.root().to_path_buf(), kind, kind.servers()[0].name), server);
        }
        // The app names each file by its whole path, inside the window's folder.
        let path = app.at(file);
        let file = path.as_str();
        let mut time = 0.0;
        phase(case, "open", || {
            app.open(&screen.ctx, file, true);
            while matches!(app.tabs.tab(file).unwrap().content, TabContent::Loading(..)) {
                frame(&screen, &mut app, time, Vec::new());
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        // The frames from here are drawn on a context that has laid out nothing, as a newly opened file's first is.
        //
        // The app keeps the old context alive, and its cache keeps what its last frame laid out until two more frames
        // pass.
        for _ in 0..2 {
            screen.ctx.run_ui(RawInput::default(), |_| {}).textures_delta.clear();
        }
        let screen = Screen::new(screen.size);
        let (view, doc) = (app.tabs.tab(file).unwrap().id(), app.tabs.doc(file).unwrap());
        let look = phase(case, "look", || app.code_editor(view, doc));
        phase(case, "hash of regions", || egui::Id::unique(&look.regions));
        let id = crate::focus::code_text(app.tabs.tab(file).unwrap().id());
        screen.ctx.memory_mut(|m| m.request_focus(id));
        let middle_char = text[..middle].chars().count();
        app.text(file).set_selection((middle_char, middle_char));
        // A notebook's caret is put in the cell at the middle by revealing it, which focuses the cell's block.
        if case.starts_with("nb") {
            let line = text[..middle].matches('\n').count();
            app.reveal((FilePath::from(file), (line, 0)..(line, 0)), false);
        }
        // A Markdown file is shown as its document, and a TeX file of a paper case as its paper.
        if case.starts_with("md") || case.starts_with("paper") {
            app.window.tabs.tab_mut(app.view(file)).unwrap().preview =
                Some(&crate::views::document::PREVIEW);
        }
        // A CSV file or one of JSON Lines is shown as its table, which is built off the frame.
        let table = match case.split('_').next() {
            Some("csv") => Some(&crate::views::table::CSV),
            Some("jsonl") => Some(&jsonl::JSON_LINES),
            _ => None,
        };
        if table.is_some() {
            app.window.tabs.tab_mut(app.view(file)).unwrap().preview = table;
            phase(case, "frames until table", || {
                drawn_until(&screen, &mut app, &mut time, |_, shot| !shot.has("Opening…"));
            });
            // The table shows the rows of the first part of the text at once, and counts the rest as they are found.
            phase(case, "frames until counted", || {
                drawn_until(&screen, &mut app, &mut time, |_, shot| {
                    !shot.texts().iter().any(|text| text.ends_with("so far…"))
                });
            });
        }
        let shot = phase(case, "frame first", || frame(&screen, &mut app, time, Vec::new()));
        drop(shot);
        time += 0.1;
        let shot = phase(case, "frame again", || frame(&screen, &mut app, time, Vec::new()));
        // Five frames with nothing to do, as the window draws while the file is only looked at.
        let idle = idle_frames((case, &screen), &mut app, &mut time, "idle");
        // The window is idle before the pointer moves over it, which may hover a name and ask its server of it.
        let activity = phase(case, "idle activity", || {
            crate::testing::idle_activity_for(&screen, &mut app, IDLE_WATCH)
        });
        time = time.max(screen.ctx.input(|i| i.time));
        activity_causes(case, &activity);
        let (moves, move_allocations) = pointer_moves((case, &screen), &mut app, &mut time);
        let scrolls = scroll_frames((case, &screen), &mut app, &mut time);
        // The editor's galley, the largest text painted, laid out again on a context that has not seen it.
        let job = (shot.shapes.iter())
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.job.clone()),
                _ => None,
            })
            .max_by_key(|job| job.text.len())
            .unwrap();
        println!("{case}\tsections\t{}", job.sections.len());
        let ppp = shot.pixels_per_point;
        phase(case, "tessellate", || screen.ctx.tessellate(shot.shapes, ppp));
        let fresh = ui::testing::context();
        fresh.run_ui(RawInput::default(), |_| {}).textures_delta.clear();
        let job = (*job).clone();
        let galley = phase(case, "layout", || fresh.fonts_mut(|f| f.layout_job(job.clone())));
        println!("{case}\trows\t{}", galley.rows.len());
        drop(galley);
        phase(case, "layout cached", || fresh.fonts_mut(|f| f.layout_job(job)));
        // Five keys a second and a half apart, unless one costs over 5 s.
        let mut keys = Vec::new();
        for n in 0..5 {
            time += 1.5;
            let (_, ms) = timed(case, &format!("frame key {n}"), || {
                frame(&screen, &mut app, time, vec![Event::Text("x".into())])
            });
            keys.push(ms);
            if ms > 5000.0 {
                break;
            }
            time += 0.1;
            phase(case, &format!("frame after key {n}"), || {
                frame(&screen, &mut app, time, Vec::new())
            });
        }
        // A word near the caret selected, and find opened on it.
        let doc = app.tabs.doc(file).unwrap();
        println!("{case}\ttyped\t{} versions", doc.version());
        let at = selection(&app, file).1;
        let word: String = doc
            .text()
            .chars()
            .skip(at)
            .skip_while(|c| !c.is_alphabetic())
            .take_while(|c| c.is_alphabetic())
            .collect();
        let start = at + doc.text().chars().skip(at).take_while(|c| !c.is_alphabetic()).count();
        app.text(file).set_selection((start, start + word.chars().count()));
        time += 0.1;
        phase(case, &format!("frame find {word}"), || {
            frame(&screen, &mut app, time, vec![ui::testing::key(Key::F, Modifiers::COMMAND)])
        });
        // The frames until the count shows, as the search runs off the frame.
        phase(case, "frames until found", || {
            drawn_until(&screen, &mut app, &mut time, |_, shot| !shot.has("Searching…"));
        });
        time += 0.1;
        phase(case, "frame find again", || frame(&screen, &mut app, time, Vec::new()));
        // Every match of the word replaced, a press opening the replace row and another moving into its box.
        let replace = || vec![ui::testing::key(Key::F, Modifiers::COMMAND | Modifiers::ALT)];
        // The bar is closed first, so that the first press opens it filled with the selected word.
        let escape = vec![ui::testing::key(Key::Escape, Modifiers::NONE)];
        let steps = [escape, Vec::new(), replace(), Vec::new(), replace(), Vec::new()];
        for events in steps.into_iter().chain([vec![Event::Text("Z".into())]]) {
            time += 0.1;
            frame(&screen, &mut app, time, events);
        }
        let version = app.tabs.doc(file).unwrap().version();
        time += 0.1;
        let shot = Screenshot::new(frame(&screen, &mut app, time, Vec::new()).shapes);
        let all = shot.texts.iter().any(|p| p.text == "Replace all");
        if all {
            let click = ui::testing::click(shot.find("Replace all").rect.center());
            phase(case, "frame replace all", || frame(&screen, &mut app, time, click));
            phase(case, "frames until replaced", || {
                while app.tabs.doc(file).is_some_and(|d| d.version() == version) {
                    time += 0.01;
                    frame(&screen, &mut app, time, Vec::new());
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            time += 0.1;
            phase(case, "frame after replace all", || frame(&screen, &mut app, time, Vec::new()));
            phase(case, "undo replace all", || app.text(file).undo(false));
        }
        println!("{case}\treplaced all\t{all}");
        // A save under an `.editorconfig` that trims, which reads the whole text on the frame.
        let trim = Config { trim: Some(true), final_newline: Some(true), ..Default::default() };
        let doc = app.tabs.doc(file).unwrap();
        phase(case, "tidied", || trim.tidied(doc.text()).map(|(range, _)| range));
        phase(case, "Doc::splice one key", || app.text(file).splice(middle..middle, "x"));
        // The peak is read before the tokens and the pastes, so that neither adds to it.
        let peak_before_pastes = peak();
        // A semantic token for every word, as a language server sends, and a warning on every hundredth line.
        // A text past the size that a server is told of has no tokens, so it has no idle frame with them.
        let mut with_tokens = None;
        if text.len() <= app.shared.limits.message_size / 2 {
            let doc = app.tabs.doc_mut(file).unwrap();
            let (mut tokens, mut word) = (Vec::new(), None);
            for (at, c) in doc.text().chars().enumerate() {
                match (c.is_alphanumeric() || c == '_', word) {
                    (true, None) => word = Some(at),
                    (false, Some(start)) => {
                        let meaning = Some(ui::code::Meaning::Function);
                        let semantic = Semantic { meaning, defines: false, foreign: false };
                        tokens.push((start..at, semantic));
                        word = None;
                    }
                    _ => {}
                }
            }
            let lines = doc.text().len_lines();
            let warning = |line: usize| {
                let at = doc.text().line_to_char(line);
                let why = ui::code::Explanation::from(format!("warning {line}"));
                (at..at + 1, ui::code::Meaning::Warning(why))
            };
            let found = (0..lines).step_by(100).map(warning).collect();
            println!(
                "{case}\ttokens\t{} tokens\t{} diagnostics",
                tokens.len(),
                doc.diagnostics().len()
            );
            doc.set_diagnostics(found);
            doc.set_tokens(tokens);
            let (view, doc) = (app.tabs.tab(file).unwrap().id(), app.tabs.doc(file).unwrap());
            phase(case, "look with tokens", || app.code_editor(view, doc).regions.len());
            let idle = idle_frames((case, &screen), &mut app, &mut time, "idle with tokens");
            // Five keys typed at the caret in the middle while every token and finding follows the text.
            let caret = text[..middle].chars().count();
            app.text(file).set_selection((caret, caret));
            screen.ctx.memory_mut(|m| m.request_focus(id));
            time += 0.1;
            frame(&screen, &mut app, time, Vec::new());
            let keys = (0..5).map(|n| {
                let key = (&*format!("key with tokens {n}"), vec![Event::Text("x".into())]);
                timed_frame((case, &screen), &mut app, &mut time, key)
            });
            with_tokens = Some((idle, median(keys.collect())));
            let doc = app.tabs.doc_mut(file).unwrap();
            doc.set_tokens(Vec::new());
            doc.set_diagnostics(Vec::new());
        }
        // Each paste is sent in a frame of its own at the caret in the middle.
        // The code is focused again first, because find has the focus.
        let mut pastes = Vec::new();
        for size in PASTES {
            let insert = paste(sampled, size);
            let caret = text[..middle].chars().count();
            app.text(file).set_selection((caret, caret));
            screen.ctx.memory_mut(|m| m.request_focus(id));
            time += 0.1;
            frame(&screen, &mut app, time, Vec::new());
            time += 1.5;
            let mb = size >> 20;
            let (_, paste_ms) = timed(case, &format!("frame paste {mb} MB"), || {
                frame(&screen, &mut app, time, vec![Event::Paste(insert)])
            });
            let bytes = app.tabs.doc(file).unwrap().text().len_bytes();
            println!("{case}\tafter paste {mb} MB\t{bytes} bytes");
            let after = (&*format!("after paste {mb} MB"), Vec::new());
            pastes.push((mb, paste_ms, timed_frame((case, &screen), &mut app, &mut time, after)));
        }
        remove_case(&root);
        // These are the lines that `make bench` prints.
        //
        // - The median idle frame and key, and the median idle frame with a semantic token for every word.
        // - The median and the slowest frame that scrolls.
        // - The peak memory of the process, which is the case's own only where it ran alone.
        // - The frame of each paste and the frame after it.
        println!("{case}\tbench\tidle {idle:.2} ms");
        println!("{case}\tbench\tpointer move {:.2} ms, {move_allocations} allocs", median(moves));
        let slowest = scrolls.iter().copied().fold(0.0, f64::max);
        println!("{case}\tbench\tscroll {:.2} ms, slowest {slowest:.2} ms", median(scrolls));
        println!("{case}\tbench\t{}", activity_line(&activity));
        println!("{case}\tbench\tkey {:.2} ms", median(keys));
        if let Some((idle, key)) = with_tokens {
            println!("{case}\tbench\tidle with tokens {idle:.2} ms");
            println!("{case}\tbench\tkey with tokens {key:.2} ms");
        }
        println!("{case}\tbench\tpeak {peak_before_pastes} MB");
        for (mb, paste_ms, after_ms) in pastes {
            println!("{case}\tbench\tpaste {mb} MB {paste_ms:.2} ms, frame after {after_ms:.2} ms");
        }
    }
}

/// Picks the median from `times`.
fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// Reads the memory and the CPU that this process has used.
fn usage() -> libc::rusage {
    // SAFETY: `getrusage` only writes the `rusage` that it is given.
    unsafe {
        let mut usage = std::mem::zeroed::<libc::rusage>();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    }
}

/// The most memory that this process has had resident, in MB.
fn peak() -> u64 {
    let usage = usage();
    // macOS counts it in bytes, Linux in KB.
    let kb = if cfg!(target_os = "macos") { usage.ru_maxrss / 1024 } else { usage.ru_maxrss };
    u64::try_from(kb).unwrap_or(0) / 1024
}

/// The name of each folder case and the count of entries in `big`.
///
/// The last is whether an entry is a folder of one file, as a test's folder in `tmp` is, or a file.
const FOLDER_CASES: &[(&str, usize, bool, bool)] = &[
    ("ignored_2k", 2000, true, false),
    ("ignored_100k", 100_000, true, false),
    ("ignored_1m", 1_000_000, true, false),
    ("ignored_folders_20k", 20_000, true, true),
    ("tracked_100k", 100_000, false, false),
    ("tracked_1m", 1_000_000, false, false),
    ("tracked_folders_100k", 100_000, false, true),
];

/// Calls `work` with the numbers below `count` on a thread for each CPU.
fn on_threads(count: usize, work: impl Fn(usize) + Sync) {
    let threads = std::thread::available_parallelism().map_or(8, usize::from);
    let work = &work;
    std::thread::scope(|scope| {
        for first in 0..threads {
            scope.spawn(move || (first..count).step_by(threads).for_each(work));
        }
    });
}

/// Writes `count` entries into `folder` so that they sort by number.
fn fill(folder: &std::path::Path, count: usize, nested: bool) {
    std::fs::create_dir_all(folder).unwrap();
    on_threads(count, |n| {
        let entry = folder.join(format!("f{n:07}"));
        if nested {
            std::fs::create_dir(&entry).unwrap();
            std::fs::write(entry.join("a.txt"), "").unwrap();
        } else {
            std::fs::write(entry, "").unwrap();
        }
    });
}

/// Runs each case of [`FOLDER_CASES`] that `selected` names.
fn folders(selected: &str) {
    for &(case, count, ignored, nested) in
        FOLDER_CASES.iter().filter(|(case, ..)| chosen(selected, case))
    {
        let root = folder("measure-folder", &[("a.txt", "")]);
        if ignored {
            std::fs::write(root.join(".gitignore"), "big/\n").unwrap();
        }
        // Writing a million files takes about a minute, which is not a phase, so that the watchdog leaves it be.
        let start = Instant::now();
        fill(&root.join("big"), count, nested);
        println!("{case}\tgenerate\t{:.2} ms", ms_since(start));
        // With `MEASURE_WINDOW` set, only the window's phases run.
        if std::env::var_os("MEASURE_WINDOW").is_none() {
            // Only the walk, on one thread, without the second reading of each folder that finds what git ignores.
            phase(case, "ignore walk", || {
                ignore::WalkBuilder::new(&root).hidden(false).require_git(false).build().count()
            });
            let mut paths =
                phase(case, "files::list", || list(&root, usize::MAX, &|| false).unwrap().paths);
            // Every file of `big`, which the window lists only up to its limit.
            if ignored {
                let big = children(&root, "big", usize::MAX).unwrap().paths;
                paths.extend(big);
                paths.sort();
            }
            let folder_sections = [Section { path: String::new(), name: "root".into() }];
            let tree = phase(case, "files::tree", || sections(&paths, "", &folder_sections));
            let notes = std::collections::BTreeMap::new();
            let (open, folded) = (|_: &str| true, |_: &str| false);
            let rows = || section_rows(&tree, (&open, &folded), &notes).len();
            phase(case, "files::rows", rows);
        }
        let (screen, mut app) = case_window(&root);
        let mut time = 0.0;
        phase(case, "frames until walked", || {
            drawn_until(&screen, &mut app, &mut time, |app, _| {
                app.extensions.tree.walked.is_some()
            });
        });
        let on = (case, &screen);
        let saves = saves(case, &screen, &mut app, &mut time);
        let shut = idle_frames(on, &mut app, &mut time, "shut");
        let at = screenshot(frame(&screen, &mut app, time, Vec::new())).at("big");
        click(&screen, &mut app, &mut time, at);
        let (mut slowest, mut frames) = (0.0f64, 0);
        phase(case, "frames until listed", || {
            loop {
                time += 0.01;
                let start = Instant::now();
                let out = screenshot(frame(&screen, &mut app, time, Vec::new()));
                (slowest, frames) = (slowest.max(ms_since(start)), frames + 1);
                if out.has("f0000000") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        println!("{case}\tslowest of {frames} frames until listed\t{slowest:.2} ms");
        let open = idle_frames(on, &mut app, &mut time, "open");
        // Files written into `big` and removed again, as a build or a test run does, while the window draws.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let churn = {
            let (stop, big) = (stop.clone(), root.join("big"));
            std::thread::spawn(move || {
                let mut n = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let path = big.join(format!("churn{}", n % 50));
                    let _ = if n % 100 < 50 {
                        std::fs::write(&path, "")
                    } else {
                        std::fs::remove_file(&path)
                    };
                    n += 1;
                }
                n
            })
        };
        let mut churned = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            time += 0.016;
            let frame_start = Instant::now();
            frame(&screen, &mut app, time, Vec::new());
            churned.push(ms_since(frame_start));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let writes = churn.join().unwrap();
        let worst = churned.iter().copied().fold(0.0, f64::max);
        let count = churned.len();
        let middle = median(churned);
        println!(
            "{case}\tchurn\t{writes} writes\t{count} frames\tmedian {middle:.2} ms\tworst {worst:.2} ms"
        );
        // A filter typed a key a frame, each key narrowing the tree to fewer paths, and then erased a key a frame.
        let at = screenshot(frame(&screen, &mut app, time, Vec::new())).at("Filter files");
        click(&screen, &mut app, &mut time, at);
        let typed = "f00012";
        let erase = || ui::testing::key(Key::Backspace, Modifiers::NONE);
        let keys: Vec<_> =
            typed.chars().map(|c| (format!("type {c}"), Event::Text(c.into()))).collect();
        let erasures: Vec<_> = (0..typed.len()).map(|n| (format!("erase {n}"), erase())).collect();
        let mut filtered = Vec::new();
        let mut press = |app: &mut Root, time: &mut f64, name: String, key: Event| {
            filtered.push(timed_frame(on, app, time, (&format!("filter {name}"), vec![key])));
        };
        for (name, key) in keys {
            press(&mut app, &mut time, name, key);
        }
        // The frames until the tree shows what the whole filter matches, which a job finds off the frame. Its first match is
        // `f0001200`, a file or a folder.
        let first = "f0001200";
        phase(case, "frames until filtered", || {
            drawn_until(&screen, &mut app, &mut time, |_, shot| {
                shot.has(first) && !shot.has("f0000000")
            });
        });
        for (name, key) in erasures {
            press(&mut app, &mut time, name, key);
        }
        // A query of Go to File that matches no path checks them all, and one that matches every path also ranks them
        // all before it keeps the best. Past `Limits::frame_files` a job matches them off the frame of the key.
        let opener = ui::testing::key(Key::P, Modifiers::COMMAND);
        time += 0.1;
        frame(&screen, &mut app, time, vec![opener]);
        // Paints frames until Go to File shows the matches of its query, and gives the last frame.
        let settle = |app: &mut Root, time: &mut f64| {
            drawn_until(&screen, app, time, |app, _| {
                let palette = &app.extensions.palette;
                let query = palette.query.as_str();
                palette.matching.is_none()
                    && palette.found.as_ref().is_some_and(|f| f.query == query)
            })
        };
        settle(&mut app, &mut time);
        let search = |app: &mut Root, time: &mut f64, query: &str, every: bool| {
            let (mut keyed, mut matched) = (Vec::new(), Vec::new());
            for n in 0..5 {
                let start = Instant::now();
                let key = (&*format!("go to {query} key {n}"), vec![Event::Text(query.into())]);
                keyed.push(timed_frame(on, app, time, key));
                let out = phase(case, &format!("frames until go to {query} matched {n}"), || {
                    settle(app, time)
                });
                matched.push(ms_since(start));
                let empty = out.has("No matches.");
                assert!(empty != every, "{query}: {:?}", out.texts());
                for _ in query.chars() {
                    *time += 0.1;
                    frame(&screen, app, *time, vec![erase()]);
                }
                settle(app, time);
            }
            (median(keyed), median(matched))
        };
        let (plain, plain_matched) = search(&mut app, &mut time, "f00012x", false);
        let (starred, starred_matched) = search(&mut app, &mut time, "f*0012x", false);
        // Go to File leaves out an ignored folder's files, so the query matches every file only where they are tracked.
        let (every, every_matched) = search(&mut app, &mut time, "f", !ignored);
        // A key typed on from that query matches only among the files that it matched, and keeps a tenth of them.
        let (mut narrowed, mut narrowed_matched) = (Vec::new(), Vec::new());
        for n in 0..5 {
            time += 0.1;
            frame(&screen, &mut app, time, vec![Event::Text("f".into())]);
            settle(&mut app, &mut time);
            let start = Instant::now();
            let key = (&*format!("go to f000 key {n}"), vec![Event::Text("000".into())]);
            narrowed.push(timed_frame(on, &mut app, &mut time, key));
            phase(case, &format!("frames until go to f000 matched {n}"), || {
                settle(&mut app, &mut time)
            });
            narrowed_matched.push(ms_since(start));
            for _ in 0..4 {
                time += 0.1;
                frame(&screen, &mut app, time, vec![erase()]);
            }
            settle(&mut app, &mut time);
        }
        drop(app);
        remove_case(&root);
        println!("{case}\tbench\t{saves}");
        println!("{case}\tbench\tshut {shut:.2} ms");
        println!("{case}\tbench\topen {open:.2} ms");
        println!("{case}\tbench\tfilter {:.2} ms", median(filtered));
        println!("{case}\tbench\tgo to key {plain:.2} ms, matched {plain_matched:.2} ms");
        let starred = format!("key {starred:.2} ms, matched {starred_matched:.2} ms");
        println!("{case}\tbench\tgo to with a star {starred}");
        println!(
            "{case}\tbench\tgo to every file key {every:.2} ms, matched {every_matched:.2} ms"
        );
        let (narrowed, narrowed_matched) = (median(narrowed), median(narrowed_matched));
        let narrowed = format!("key {narrowed:.2} ms, matched {narrowed_matched:.2} ms");
        println!("{case}\tbench\tgo to typing on to a tenth {narrowed}");
        println!("{case}\tbench\tpeak {} MB", peak());
    }
}

/// Counts the milliseconds of CPU that every thread of the process has used.
fn cpu_ms() -> f64 {
    let usage = usage();
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.0;
    ms(usage.ru_utime) + ms(usage.ru_stime)
}

/// Whether the tree of `app` has no change to take and no walk running.
fn tree_settled(app: &Root) -> bool {
    let tree = &app.extensions.tree;
    let touched = work::lock(&tree.touched).is_empty();
    let rest = !tree.stirred && !tree.reread_due && tree.folders_to_check.is_empty();
    touched && tree.walk.is_none() && rest
}

/// Whether the file at `path` is open in `app` and the tree has settled.
fn ready(app: &Root, path: &str) -> bool {
    tree_settled(app) && app.tabs.doc(path).is_some()
}

/// The cases of a log that grows on disk.
/// The names and the sizes in bytes of the Rust files of [`sizes`].
const SIZE_CASES: &[(&str, usize)] = &[
    ("size_256k", 256 << 10),
    ("size_512k", 512 << 10),
    ("size_1m", 1 << 20),
    ("size_2m", 2 << 20),
    ("size_4m", 4 << 20),
];

/// Runs each case of [`SIZE_CASES`] that `selected` names, to weigh the services that a text's size turns off.
///
/// Each phase is a cost that its service pays again after a key, and the line gives its median of five.
///
///   - The hunks against the index's text, on the frame.
///   - The conflicts, on the frame.
///   - The semantic tokens of every word moved through one key and stored, on the frame.
///   - Git's blame of the text in a repository of one commit, off the frame.
fn sizes(selected: &str) {
    use crate::features::git::{conflicts, diff};
    for &(case, size) in SIZE_CASES.iter().filter(|(case, ..)| chosen(selected, case)) {
        let sample = sample(Lang::Rust);
        let mut index = sample.repeat(size / sample.len() + 1);
        index.truncate(index[..size].rfind('\n').map_or(size, |n| n + 1));
        println!("{case}\tsize\t{} bytes\t{} lines", index.len(), index.matches('\n').count());
        let root = folder("measure-size", &[("a.rs", &index)]);
        let git = |args: &[&str]| {
            let mut command = std::process::Command::new("git");
            command.args(["-c", "user.name=Mira Chen", "-c", "user.email=mira@example.com"]);
            command.args(["-c", "commit.gpgsign=false"]).args(args).current_dir(&root);
            command.env_remove("GIT_DIR").env_remove("GIT_WORK_TREE");
            command
        };
        for args in [&["init", "-q"][..], &["add", "."], &["commit", "-qm", "Start"]] {
            assert!(git(args).status().unwrap().success());
        }
        let (screen, mut app) = case_window(&root);
        let path = app.at("a.rs");
        app.open(&screen.ctx, &path, true);
        let mut time = 0.0;
        while matches!(app.tabs.tab(&path).unwrap().content, TabContent::Loading(..)) {
            time += 0.01;
            frame(&screen, &mut app, time, Vec::new());
            std::thread::sleep(Duration::from_millis(5));
        }
        let old: Vec<String> = diff::lines(&index).into_iter().map(String::from).collect();
        let doc = app.tabs.doc(&path).unwrap();
        let (before, rope) = (doc.version(), doc.text().clone());
        let mut tokens = Vec::new();
        let (mut word, mut line, mut column) = (None, 0, 0);
        for c in index.chars() {
            match (c.is_alphanumeric() || c == '_', word) {
                (true, None) => word = Some(column),
                (false, Some(start)) => {
                    let semantic = Semantic {
                        meaning: Some(ui::code::Meaning::Function),
                        defines: false,
                        foreign: false,
                    };
                    tokens.push(((line, start), (line, column), semantic));
                    word = None;
                }
                _ => {}
            }
            (line, column) = if c == '\n' { (line + 1, 0) } else { (line, column + 1) };
        }
        println!("{case}\ttokens\t{} tokens", tokens.len());
        let middle = index[..index.len() / 2].rfind('\n').map_or(0, |n| n + 1);
        app.text(&path).splice(middle..middle, "x");
        let mut runs: [Vec<f64>; 4] = Default::default();
        for n in 0..5 {
            let doc = app.tabs.doc(&path).unwrap();
            runs[0].push(
                timed(case, &format!("hunks {n}"), || {
                    let text = doc.text().to_string();
                    diff::hunks(&old, &diff::lines(&text))
                })
                .1,
            );
            runs[1].push(
                timed(case, &format!("conflicts {n}"), || conflicts(&doc.text().to_string())).1,
            );
            {
                let cloned = timed(case, &format!("probe clone {n}"), || tokens.clone()).0;
                let mut spans: Vec<_> = timed(case, &format!("probe char_at {n}"), || {
                    cloned
                        .into_iter()
                        .map(|(start, end, meaning)| {
                            let [start, end] = [start, end]
                                .map(|at| crate::document::doc::char_at(&rope, at, false));
                            (start..end.max(start + 1), meaning)
                        })
                        .collect()
                })
                .0;
                timed(case, &format!("probe sort {n}"), || spans.sort_by_key(|(r, _)| r.start));
                let doc = app.tabs.doc_mut(&path).unwrap();
                timed(case, &format!("probe set {n}"), || doc.set_tokens(spans));
                println!(
                    "{case}\tprobe\tsize_of token {}",
                    std::mem::size_of::<(std::ops::Range<usize>, Semantic)>()
                );
            }
            let doc = app.tabs.doc_mut(&path).unwrap();
            runs[2].push(
                timed(case, &format!("tokens {n}"), || {
                    let regions = doc.regions(before, tokens.clone(), false);
                    doc.set_tokens(regions);
                })
                .1,
            );
            runs[3].push(
                timed(case, &format!("blame {n}"), || {
                    let args = ["blame", "--incremental", "--contents", "-", "--", "a.rs"];
                    let mut child = git(&args)
                        .stdin(std::process::Stdio::piped())
                        .stdout(std::process::Stdio::piped())
                        .spawn()
                        .unwrap();
                    let mut stdin = child.stdin.take().unwrap();
                    let bytes = rope.to_string();
                    let writer = std::thread::spawn(move || {
                        use std::io::Write as _;
                        stdin.write_all(bytes.as_bytes())
                    });
                    let out = child.wait_with_output().unwrap();
                    writer.join().unwrap().unwrap();
                    out.stdout.len()
                })
                .1,
            );
        }
        let [hunks, conflicts, tokens, blame] = runs.map(median);
        println!(
            "{case}\tbench\thunks {hunks:.2} ms\tconflicts {conflicts:.2} ms\ttokens {tokens:.2} ms\tblame {blame:.2} ms"
        );
        drop(app);
        remove_case(&root);
    }
}

const APPEND_CASES: &[(&str, usize)] = &[
    ("append_log_20mb", 20_000_000),
    ("append_jsonl_20mb", 20_000_000),
    ("append_jsonl_500mb", 500_000_000),
];

/// Runs each case of [`APPEND_CASES`] that `selected` names.
///
/// The view shows the end of the log, so that it follows each line, or shows the table of a log of JSON Lines.
/// The line gives these medians:
///
///   - the time from the write until the line is in the text, and counted in the table, and the tree settles;
///   - the CPU of every thread in that time;
///   - the slowest frame in that time.
fn appends(selected: &str) {
    for &(case, size) in APPEND_CASES.iter().filter(|(case, ..)| chosen(selected, case)) {
        let root = folder("measure-append", &[]);
        let table = case.starts_with("append_jsonl");
        let (name, line) = match table {
            true => (
                "app.jsonl",
                "{\"time\":\"2026-12-14T09:30:00Z\",\"path\":\"/items\",\"ms\":12.5}\n",
            ),
            false => ("app.log", "2026-12-14T09:30:00.000Z INFO request 0000000 served in 12 ms\n"),
        };
        let mut rows = size / line.len();
        std::fs::write(root.join(name), line.repeat(rows)).unwrap();
        let (screen, mut app) = case_window(&root);
        let path = app.at(name);
        app.open(&screen.ctx, &path, true);
        let mut time = 0.0;
        drawn_until(&screen, &mut app, &mut time, |app, _| ready(app, &path));
        let end = app.tabs.doc(&path).unwrap().text().len_chars();
        app.text(name).set_selection((end, end));
        // The table counts its rows in the status line.
        let has_count = |out: egui::FullOutput, rows: usize| {
            let count = format!("{} rows", crate::window::thousands(rows));
            !table || screenshot(out).has(&count)
        };
        if table {
            app.window.tabs.tab_mut(app.view(name)).unwrap().preview = Some(&jsonl::JSON_LINES);
            phase(case, "frames until counted", || {
                while !has_count(frame(&screen, &mut app, time, Vec::new()), rows) {
                    time += 0.016;
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
        }
        for _ in 0..10 {
            time += 0.016;
            frame(&screen, &mut app, time, Vec::new());
        }
        let (mut waits, mut cpus, mut slowest) = (Vec::new(), Vec::new(), Vec::new());
        for n in 0..5 {
            let added = match table {
                true => format!("{{\"path\":\"/appended/{n}\"}}\n"),
                false => format!("2026-12-14T09:31:00.000Z INFO appended {n}\n"),
            };
            rows += 1;
            let length = app.tabs.doc(&path).unwrap().text().len_bytes() + added.len();
            let (start, cpu, mut worst) = (Instant::now(), cpu_ms(), 0.0_f64);
            phase(case, &format!("append {n}"), || {
                let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
                std::io::Write::write_all(&mut file, added.as_bytes()).unwrap();
                crate::testing::notice(&app, name);
                let grown = |app: &Root| app.tabs.doc(&path).unwrap().text().len_bytes() == length;
                let mut shown = false;
                while !(shown && grown(&app) && tree_settled(&app)) {
                    time += 0.016;
                    let at = Instant::now();
                    let out = frame(&screen, &mut app, time, Vec::new());
                    worst = worst.max(ms_since(at));
                    shown = has_count(out, rows);
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            waits.push(ms_since(start));
            cpus.push(cpu_ms() - cpu);
            slowest.push(worst);
        }
        let (wait, cpu, slowest) = (median(waits), median(cpus), median(slowest));
        println!(
            "{case}\tbench\tappend {wait:.2} ms, {cpu:.2} ms of CPU, slowest frame {slowest:.2} ms"
        );
        println!("{case}\tbench\tpeak {} MB", peak());
        drop(app);
        remove_case(&root);
    }
}

/// Saves `a.txt` a few times and returns a bench line of its cost.
///
/// Each save types into the open file and presses ⌘S, and the watcher's change is passed on at once. The line gives
/// the medians of the walks that a save started, the CPU of every thread and the frames until the tree settled.
fn saves(case: &str, screen: &Screen, app: &mut Root, time: &mut f64) -> String {
    let path = app.at("a.txt");
    app.open(&screen.ctx, &path, true);
    drawn_until(screen, app, time, |app, _| ready(app, &path));
    let (mut walks, mut cpus, mut frame_counts) = (Vec::new(), Vec::new(), Vec::new());
    for n in 0..5 {
        app.text("a.txt").splice(0..0, "y");
        let (walked, cpu) = (app.extensions.tree.walks, cpu_ms());
        let mut frame_count = 0;
        phase(case, &format!("save {n}"), || {
            let save = ui::testing::key(Key::S, Modifiers::COMMAND);
            *time += 0.016;
            frame(screen, app, *time, vec![save]);
            while app.tabs.doc(&path).is_some_and(Doc::dirty) {
                *time += 0.016;
                frame(screen, app, *time, Vec::new());
            }
            crate::testing::notice(app, "a.txt");
            loop {
                *time += 0.016;
                frame(screen, app, *time, Vec::new());
                frame_count += 1;
                if tree_settled(app) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        walks.push((app.extensions.tree.walks - walked) as f64);
        cpus.push(cpu_ms() - cpu);
        frame_counts.push(f64::from(frame_count));
        // The watcher's own change of the save arrives later, and is taken before the next save.
        std::thread::sleep(Duration::from_millis(300));
        drawn_until(screen, app, time, |app, _| tree_settled(app));
    }
    let (walks, cpu, frames) = (median(walks), median(cpus), median(frame_counts));
    format!("save {walks:.0} walks, {cpu:.2} ms of CPU, {frames:.0} frames until settled")
}

/// The name of each case of a binary file and the count of its entries.
const BINARY_CASES: &[(&str, usize)] =
    &[("tar_100k", 99_000), ("zip_40k", 40_000), ("gif_900", 900), ("mp4_10k", 10_000)];

/// Writes the binary file of `case` with `count` entries.
fn binary_file(case: &str, count: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    match case {
        "tar_100k" => {
            for n in 0..count {
                let mut header = [0; 512];
                let mut put = |at: usize, text: &str| {
                    header[at..at + text.len()].copy_from_slice(text.as_bytes());
                };
                put(0, &format!("folder/file-{n:06}.txt"));
                put(100, "0000644\0");
                put(108, "0000765\0");
                put(116, "0000024\0");
                put(124, "00000000010\0");
                put(136, "14500000000\0");
                put(148, "        ");
                put(156, "0");
                put(257, "ustar\x0000");
                let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
                header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
                bytes.extend(header);
                bytes.extend([b'x'; 8]);
                bytes.extend([0; 504]);
            }
            bytes.extend([0; 1024]);
        }
        "zip_40k" => {
            let mut central = Vec::new();
            for n in 0..count {
                let name = format!("folder/file-{n:06}.txt");
                let at = bytes.len() as u32;
                // The version, the flags, the method, the time, the date, the CRC, both sizes and both lengths.
                let mut shared = [20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0x5B].to_vec();
                shared.extend(0x8CDC_1683u32.to_le_bytes());
                shared.extend([8u32, 8].map(u32::to_le_bytes).concat());
                shared.extend([name.len() as u16, 0].map(u16::to_le_bytes).concat());
                bytes.extend(b"PK\x03\x04");
                bytes.extend(&shared);
                bytes.extend(name.as_bytes());
                bytes.extend([b'x'; 8]);
                central.extend(b"PK\x01\x02\x14\0");
                central.extend(shared);
                central.extend([0; 10]);
                central.extend(at.to_le_bytes());
                central.extend(name.as_bytes());
            }
            let start = bytes.len() as u32;
            bytes.extend(&central);
            bytes.extend(b"PK\x05\x06\0\0\0\0");
            bytes.extend([count as u16; 2].map(u16::to_le_bytes).concat());
            bytes.extend([central.len() as u32, start].map(u32::to_le_bytes).concat());
            bytes.extend([0; 2]);
        }
        "gif_900" => {
            bytes.extend(b"GIF89a\x80\x02\xE0\x01\x80\0\0\0\0\0\xFF\xFF\xFF");
            for _ in 0..count {
                bytes.extend(b"\x21\xF9\x04\0\x0A\0\0\0");
                bytes.extend(b"\x2C\0\0\0\0\x80\x02\xE0\x01\0\x08");
                for _ in 0..50 {
                    bytes.push(255);
                    bytes.extend([0x55; 255]);
                }
                bytes.push(0);
            }
            bytes.push(0x3B);
        }
        _ => {
            let boxed = |kind: &[u8; 4], body: &[u8]| {
                [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
            };
            bytes.extend(boxed(b"ftyp", b"isom\0\0\x02\0isomiso6"));
            for n in 0..count as u32 {
                let run = [[0u32, 25], [0, 0]].concat().into_iter().flat_map(u32::to_be_bytes);
                let track = [
                    boxed(b"tfhd", &[0u32, 1].map(u32::to_be_bytes).concat()),
                    boxed(b"tfdt", &[0, n * 1000].map(u32::to_be_bytes).concat()),
                    boxed(b"trun", &run.collect::<Vec<_>>()),
                ];
                let header = boxed(b"mfhd", &[0, n + 1].map(u32::to_be_bytes).concat());
                let fragment = [header, boxed(b"traf", &track.concat())].concat();
                bytes.extend(boxed(b"moof", &fragment));
                bytes.extend(boxed(b"mdat", &[0; 1024]));
            }
        }
    }
    bytes
}

/// Runs each case of [`BINARY_CASES`] that `selected` names.
///
/// The first line is of a read of the file's fields:
///
///   - the time and the peak heap;
///   - the count of all the fields and of those at the first level;
///   - the bytes that it left unread.
///
/// The second line is of the window:
///
///   - the time until it shows the bytes;
///   - the time until it has the fields;
///   - its slowest frame.
///
/// The third line is of the frames of its Structure tab.
fn binaries(selected: &str) {
    fn count(field: &dissect::Field) -> usize {
        1 + field.children.iter().map(count).sum::<usize>()
    }
    for &(case, entries) in BINARY_CASES.iter().filter(|(case, ..)| chosen(selected, case)) {
        let root = folder("measure-binary", &[]);
        // No type has the extension, so the file opens in the hex view and every reader is tried on it.
        let path = root.join("a.unknown");
        std::fs::write(&path, binary_file(case, entries)).unwrap();
        let readers = [dissect::image, dissect::archive, dissect::executable, dissect::media];
        let live = LIVE.load(std::sync::atomic::Ordering::Relaxed);
        let (field, ms) =
            timed(case, "fields", || readers.iter().find_map(|reader| reader(&path)).unwrap());
        let peak_heap = LIVE_PEAK.load(std::sync::atomic::Ordering::Relaxed) - live;
        let unread = field.children.iter().filter(|child| child.name == "Unread");
        let unread: u64 = unread.map(|child| child.range.end - child.range.start).sum();
        println!(
            "{case}\tbench\tfields {ms:.2} ms, heap {}, {} fields, {} at the first level, {unread} bytes unread",
            mb(peak_heap.max(0).cast_unsigned()),
            count(&field),
            field.children.len(),
        );
        fn first_unread(field: &dissect::Field) -> Option<&dissect::Field> {
            field
                .is_unread()
                .then_some(field)
                .or_else(|| field.children.iter().find_map(first_unread))
        }
        if let Some(unread) = first_unread(&field) {
            let (_, ms) = timed(case, "load", || unread.load(&path));
            println!("{case}\tbench\tfields inside one field {ms:.2} ms");
        }
        drop(field);
        let (screen, mut app) = case_window(&root);
        let file = app.at("a.unknown");
        app.open(&screen.ctx.clone(), &file, true);
        let (start, mut time, mut worst, mut shown) = (Instant::now(), 0.0, 0.0_f64, None);
        let view = app.view("a.unknown");
        loop {
            time += 0.016;
            let at = Instant::now();
            frame(&screen, &mut app, time, Vec::new());
            worst = worst.max(ms_since(at));
            let content = &app.tabs.tab_by_id(view).unwrap().content;
            if content.view().is_some_and(crate::views::hex::is_hex) {
                shown.get_or_insert_with(|| ms_since(start));
            }
            if app.window.has_fields(view) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        println!(
            "{case}\tbench\tbytes shown {:.2} ms, fields shown {:.2} ms, slowest frame {worst:.2} ms",
            shown.unwrap(),
            ms_since(start)
        );
        app.run_command(&screen.ctx.clone(), Command::OpenStructure, On::View(view));
        let frames: Vec<f64> = (0..10)
            .map(|n| {
                let name = format!("structure {n}");
                timed_frame((case, &screen), &mut app, &mut time, (&name, Vec::new()))
            })
            .collect();
        let first = frames[0];
        println!(
            "{case}\tbench\tstructure tab first frame {first:.2} ms, then {:.2} ms",
            median(frames)
        );
        drop(app);
        remove_case(&root);
    }
}

/// The output cases of a notebook that end in whether the cell runs in Python.
const OUTPUT_CASES: &[(&str, usize, usize, bool)] = &[
    ("output_100k", 100_000, 0, false),
    ("output_1m", 1_000_000, 0, false),
    ("run_print_1m", 1_000_000, 0, true),
    ("output_images_200", 0, 200, false),
    ("run_images_200", 0, 200, true),
];

/// Encodes a PNG of the size of a figure that matplotlib draws.
fn figure_png() -> Vec<u8> {
    let pixels = image::RgbaImage::from_fn(640, 480, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x * y) % 251) as u8, 255])
    });
    let mut bytes = Vec::new();
    pixels.write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes)).unwrap();
    bytes
}

/// Runs the cases of [`OUTPUT_CASES`] that `selected` names.
///
/// The cell prints a number on each line, or shows the PNG of [`figure_png`] through `_repr_png_` as many times as the
/// case has images.
///
/// A saved case times the open until its output shows, and then an idle frame with the output in view. A case that
/// runs times the run from its key until the cell ends, the slowest frame meanwhile, and then an idle frame.
fn outputs(selected: &str) {
    for &(case, lines, images, runs) in
        OUTPUT_CASES.iter().filter(|(case, ..)| chosen(selected, case))
    {
        let root = folder("measure-output", &[]);
        let printed: Vec<String> = (0..lines).map(|n| format!("{n}\n")).collect();
        let figure = figure_png();
        std::fs::write(root.join("figure.png"), &figure).unwrap();
        let encoded = {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.encode(&figure)
        };
        let figure_output = serde_json::json!({"output_type": "display_data", "metadata": {},
            "data": {"image/png": encoded, "text/plain": "<Figure size 640x480 with 1 Axes>"}});
        let outputs = match (runs, images) {
            (true, _) => serde_json::json!([]),
            (false, 0) => {
                serde_json::json!([{"output_type": "stream", "name": "stdout", "text": printed}])
            }
            (false, images) => serde_json::json!(vec![figure_output; images]),
        };
        let source = match images {
            0 => serde_json::json!([format!("for n in range({lines}):\n"), "    print(n)"]),
            _ => serde_json::json!([
                "class Figure:\n",
                "    def _repr_png_(self):\n",
                "        return figure\n",
                "figure = open('figure.png', 'rb').read()\n",
                format!("for n in range({images}):\n"),
                "    display(Figure())",
            ]),
        };
        let mut notebook = serde_json::json!({
            "cells": [{
                "cell_type": "code", "execution_count": 1, "metadata": {}, "outputs": [],
                "source": source,
            }],
            "metadata": {}, "nbformat": 4, "nbformat_minor": 5,
        });
        // The outputs are moved in and written as they are serialized, and dropped before the editor opens them.
        notebook["cells"][0]["outputs"] = outputs;
        let file = std::io::BufWriter::new(std::fs::File::create(root.join("a.ipynb")).unwrap());
        serde_json::to_writer(file, &notebook).unwrap();
        drop((notebook, encoded));
        let (screen, mut app) = case_window(&root);
        let on = (case, &screen);
        let path = app.at("a.ipynb");
        let mut time = 0.0;
        // The output is one text that ends with the last line that the cell printed, since a long one shows its end.
        let last = format!("\n{}", lines.saturating_sub(1));
        let has_output = |shot: &Screenshot| {
            match images {
            0 => shot.texts.iter().any(|p| p.text.ends_with(&last)),
            _ => shot.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default())
            }),
        }
        };
        let open = phase(case, "open until shown", || {
            let start = Instant::now();
            app.open(&screen.ctx, &path, true);
            if runs {
                while app
                    .tabs
                    .tab(&path)
                    .is_none_or(|t| matches!(t.content, TabContent::Loading(..)))
                {
                    time += 0.01;
                    frame(&screen, &mut app, time, Vec::new());
                }
                return ms_since(start);
            }
            drawn_until(&screen, &mut app, &mut time, |_, shot| has_output(shot));
            ms_since(start)
        });
        let mut run = None;
        if runs {
            run = Some(phase(case, "run until ended", || {
                let start = Instant::now();
                let view = app.tabs.tab(&path).unwrap().id();
                app.extensions.notebook.start(&mut app.window, view, (None, Mode::All));
                let (mut frames, mut slowest) = (0, 0.0f64);
                while frames == 0
                    || app.tabs.doc(&path).is_some_and(|d| app.extensions.notebook.running(d.id()))
                {
                    time += 0.01;
                    let at = Instant::now();
                    frame(&screen, &mut app, time, Vec::new());
                    slowest = slowest.max(ms_since(at));
                    frames += 1;
                    std::thread::sleep(Duration::from_millis(1));
                }
                (ms_since(start), frames, slowest)
            }));
            drawn_until(&screen, &mut app, &mut time, |_, shot| has_output(shot));
        }
        let idle = idle_frames(on, &mut app, &mut time, "idle with output");
        drop(app);
        remove_case(&root);
        match run {
            Some((done, frames, slowest)) => {
                println!(
                    "{case}\tbench\trun {done:.0} ms, slowest of {frames} frames {slowest:.2} ms"
                );
            }
            None => println!("{case}\tbench\topen {open:.2} ms"),
        }
        println!("{case}\tbench\tidle with output {idle:.2} ms");
        println!("{case}\tbench\tpeak {} MB", peak());
    }
}

/// The cells of the case `run_cells_200`.
const RUN_CELLS: usize = 200;

/// Runs all cells of a notebook in which every cell binds a new dict, if `selected` names `run_cells_200`.
///
/// The kernel lists every name after a cell ends, so the names to list grow as the run goes.
fn cell_runs(selected: &str) {
    let case = "run_cells_200";
    if !chosen(selected, case) {
        return;
    }
    let cells: String = (0..RUN_CELLS)
        .map(|n| format!("# %%\nv{n} = {{'n': {n}, 'items': list(range(100))}}\n"))
        .collect();
    let root = folder("measure-cells", &[("a.py", &cells)]);
    let (screen, mut app) = case_window(&root);
    let on = (case, &screen);
    let path = app.at("a.py");
    let mut time = 0.0;
    app.open(&screen.ctx, &path, true);
    while app.tabs.tab(&path).is_none_or(|t| matches!(t.content, TabContent::Loading(..))) {
        time += 0.01;
        frame(&screen, &mut app, time, Vec::new());
    }
    let (done, frames, slowest) = phase(case, "run until ended", || {
        let start = Instant::now();
        let view = app.tabs.tab(&path).unwrap().id();
        app.extensions.notebook.start(&mut app.window, view, (None, Mode::All));
        let (mut frames, mut slowest) = (0, 0.0f64);
        while frames == 0
            || app.tabs.doc(&path).is_some_and(|d| app.extensions.notebook.running(d.id()))
        {
            time += 0.01;
            let at = Instant::now();
            frame(&screen, &mut app, time, Vec::new());
            slowest = slowest.max(ms_since(at));
            frames += 1;
            std::thread::sleep(Duration::from_millis(1));
        }
        (ms_since(start), frames, slowest)
    });
    let idle = idle_frames(on, &mut app, &mut time, "idle after run");
    drop(app);
    remove_case(&root);
    println!("{case}\tbench\trun {done:.0} ms, slowest of {frames} frames {slowest:.2} ms");
    println!("{case}\tbench\tidle after run {idle:.2} ms");
    println!("{case}\tbench\tpeak {} MB", peak());
}

/// The cases of a terminal. [`terminal_output`] makes the bytes of each.
const TERMINAL_CASES: &[&str] =
    &["term_plain_10mb", "term_sgr_10mb", "term_tui_1k", "term_images_200", "term_image_4k"];

/// The bytes that the program of the terminal case `case` prints.
///
/// - `term_plain_10mb` prints plain lines.
/// - `term_sgr_10mb` prints the colored lines of a compiler.
/// - `term_tui_1k` redraws a full screen of colored cells on the alternate screen, each redraw in a synchronized update.
/// - `term_images_200` sends PNGs in chunks with the kitty graphics protocol, then rows of Unicode placeholders.
/// - `term_image_4k` sends one PNG of 3840 by 2160 pixels, as a screenshot is, in chunks.
fn terminal_output(case: &str) -> Vec<u8> {
    let mut out = String::new();
    match case {
        "term_plain_10mb" => {
            let mut n = 0;
            while out.len() < 10 << 20 {
                let _ = writeln!(
                    out,
                    "{n:07} the quick brown fox jumps over the lazy dog, again and again"
                );
                n += 1;
            }
        }
        "term_sgr_10mb" => {
            let mut n = 0;
            while out.len() < 10 << 20 {
                let _ = write!(
                    out,
                    "\x1b[1m\x1b[32m   Compiling\x1b[0m crate-{n} v0.1.0 (/src/crate-{n})\n\
                     \x1b[1m\x1b[33mwarning\x1b[0m\x1b[1m: unused variable: `value_{n}`\x1b[0m\n\
                     \x1b[1m\x1b[34m  --> \x1b[0msrc/lib.rs:{n}:9\n"
                );
                n += 1;
            }
        }
        "term_tui_1k" => {
            out.push_str("\x1b[?1049h");
            for redraw in 0..1000 {
                out.push_str("\x1b[?2026h\x1b[H");
                for row in 0..40 {
                    for block in 0..12 {
                        let color = (redraw + row + block) % 216 + 16;
                        let _ =
                            write!(out, "\x1b[38;5;{color}m{:>9} ", redraw * 31 + row * 7 + block);
                    }
                    out.push_str("\x1b[0m\r\n");
                }
                out.push_str("\x1b[?2026l");
            }
            out.push_str("\x1b[?1049l");
        }
        "term_images_200" => {
            use base64::Engine as _;
            let encoded = base64::engine::general_purpose::STANDARD.encode(figure_png());
            let chunks: Vec<&str> = (encoded.as_bytes().chunks(4096))
                .map(|chunk| std::str::from_utf8(chunk).unwrap())
                .collect();
            for image in 0..200 {
                for (n, chunk) in chunks.iter().enumerate() {
                    let more = u8::from(n + 1 < chunks.len());
                    match n {
                        0 => {
                            let _ = write!(
                                out,
                                "\x1b_Ga=T,f=100,i={},q=2,c=20,r=6,m={more};{chunk}\x1b\\",
                                image + 1
                            );
                        }
                        _ => {
                            let _ = write!(out, "\x1b_Gm={more};{chunk}\x1b\\");
                        }
                    }
                }
                out.push_str("\r\n");
            }
            let _ = write!(out, "\x1b_Ga=p,U=1,i=1,c=20,r=6,q=2\x1b\\\x1b[38;5;1m");
            // The marks of the rows 0 to 5, from kitty's list.
            let marks = ['\u{305}', '\u{30D}', '\u{30E}', '\u{310}', '\u{312}', '\u{33D}'];
            for row in 0..200 {
                let mark = marks[row % 6];
                let _ = writeln!(out, "\u{10EEEE}{mark}{}\r", "\u{10EEEE}".repeat(19));
            }
            out.push_str("\x1b[39m");
        }
        "term_image_4k" => {
            use base64::Engine as _;
            let pixels = image::RgbaImage::from_fn(3840, 2160, |x, y| {
                let shade = ((x * 7 + y * 13) ^ (x * y)) as u8;
                image::Rgba([shade, (x / 15) as u8, (y / 9) as u8, 255])
            });
            let mut png = std::io::Cursor::new(Vec::new());
            pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
            let encoded = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
            let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
            for (n, chunk) in chunks.iter().enumerate() {
                let more = u8::from(n + 1 < chunks.len());
                let chunk = std::str::from_utf8(chunk).unwrap();
                let keys = if n == 0 { "a=T,f=100,q=2,c=40," } else { "" };
                let _ = write!(out, "\x1b_G{keys}m={more};{chunk}\x1b\\");
            }
            out.push_str("\r\n");
        }
        _ => panic!("{case} is not a terminal case"),
    }
    out.into_bytes()
}

/// Runs each case of [`TERMINAL_CASES`] that `selected` names, and prints these costs.
///
/// - The screen alone reading the bytes, a frame's worth of bytes at a time.
/// - A window's terminal from the line that runs `cat` on the bytes until the line after them shows.
/// - The slowest frame of that run.
/// - An idle frame with the output shown.
fn terminals(selected: &str) {
    for &case in TERMINAL_CASES.iter().filter(|case| chosen(selected, case)) {
        let output = phase(case, "generate", || terminal_output(case));
        let limits = crate::system::Limits::default();
        let colors = crate::features::terminal::screen::Colors::default();
        let mut screen = crate::features::terminal::screen::Screen::new(120, 40, 10_000, colors);
        screen.resize(120, 40, (16, 34));
        screen.limit_images(limits.image_budget);
        let feed_cpu = cpu_ms();
        let feed = timed(case, "feed", || {
            for chunk in output.chunks(limits.frame_bytes) {
                screen.feed(chunk);
            }
            // The window decodes images off the frame, and this phase counts that work too.
            for (key, encoded) in screen.take_undecoded() {
                screen.deliver(key, encoded.decode(limits.image_budget));
            }
        })
        .1;
        let feed_cpu = cpu_ms() - feed_cpu;
        drop(screen);
        let root = folder("measure-terminal", &[]);
        std::fs::write(root.join("output"), &output).unwrap();
        let (screen, mut app) = case_window(&root);
        let on = (case, &screen);
        let mut time = 0.0;
        app.run_command(&screen.ctx, Command::NewTerminal, On::Shown);
        let path = app.window.tabs.active_path().map(FilePath::to_string).unwrap_or_default();
        drawn_until(&screen, &mut app, &mut time, |app, _| {
            app.extensions.terminals.text(&path).contains('$')
        });
        // The shell works out the marker, so the line that it runs does not show the marker.
        let line = "cat output; echo bench-$((1+1))-done";
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let cat_cpu = cpu_ms();
        let (cat, frames, slowest) = phase(case, "cat until shown", || {
            let start = Instant::now();
            let (mut frames, mut slowest) = (0, 0.0f64);
            let mut events = vec![Event::Text(line.into()), enter.clone()];
            loop {
                time += 0.016;
                let at = Instant::now();
                let out = frame(&screen, &mut app, time, std::mem::take(&mut events));
                slowest = slowest.max(ms_since(at));
                frames += 1;
                // A row draws its text with the blank cells after it.
                if screenshot(out).texts.iter().any(|text| text.text.contains("bench-2-done")) {
                    return (ms_since(start), frames, slowest);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let cat_cpu = cpu_ms() - cat_cpu;
        let idle = idle_frames(on, &mut app, &mut time, "idle with output");
        drop(app);
        remove_case(&root);
        let rate = output.len() as f64 / f64::from(1 << 20) / (feed / 1000.0);
        println!("{case}\tbench\tfeed {feed:.0} ms, {feed_cpu:.0} ms of CPU, {rate:.0} MB/s");
        println!(
            "{case}\tbench\tcat {cat:.0} ms, {cat_cpu:.0} ms of CPU, slowest of {frames} frames {slowest:.2} ms"
        );
        println!("{case}\tbench\tidle with output {idle:.2} ms");
        println!("{case}\tbench\tpeak {} MB", peak());
    }
}

/// The cases of a window's start.
///
/// Its folder is not in a git repository. Its `.venv` has a `.gitignore` of `*`.
const STARTUP_CASES: &[(&str, usize, Option<&str>)] =
    &[("startup_venv", 20_000, None), ("startup_notebook", 20_000, Some("a.py"))];

/// The count of times that a case of a window's start opens its window.
const STARTS: usize = 5;

/// Runs the cases of [`STARTUP_CASES`] that `selected` names and times these spans.
///
/// - `Window::new`, with the case's file opened where it has one.
/// - Its first frame.
/// - From `Window::new` until the tree shows the folder's file.
fn startups(selected: &str) {
    for &(case, count, file) in STARTUP_CASES.iter().filter(|(case, ..)| chosen(selected, case)) {
        let root = folder("measure-startup", &[("a.txt", "")]);
        std::fs::write(root.join("a.py"), text("nb_2k", Lang::Python, 2000)).unwrap();
        let venv = root.join(".venv");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::write(venv.join(".gitignore"), "*\n").unwrap();
        fill(&venv.join("lib/site-packages"), count, true);
        let screen = Screen::new(egui::vec2(1280.0, 840.0));
        let (mut news, mut firsts, mut walks) = (Vec::new(), Vec::new(), Vec::new());
        for n in 0..STARTS {
            let start = Instant::now();
            let (mut app, new) = timed(case, &format!("new {n}"), || {
                let mut app = app(&screen.ctx, root.clone());
                if let Some(file) = file {
                    app.open(&screen.ctx, &app.at(file), true);
                }
                app
            });
            news.push(new);
            let mut time = n as f64 * 100.0;
            let (out, first) = timed(case, &format!("first frame {n}"), || {
                screenshot(frame(&screen, &mut app, time, Vec::new()))
            });
            firsts.push(first);
            if !out.has("a.txt") {
                drawn_until(&screen, &mut app, &mut time, |app, _| {
                    app.extensions.tree.walked.is_some()
                });
            }
            walks.push(ms_since(start));
            drop(app);
            let _ = std::fs::remove_dir_all(stash(&root));
        }
        std::fs::remove_dir_all(&root).unwrap();
        let slowest = news.iter().copied().fold(0.0, f64::max);
        println!("{case}\tbench\tnew {:.2} ms, slowest {slowest:.2} ms", median(news));
        println!("{case}\tbench\tfirst frame {:.2} ms", median(firsts));
        println!("{case}\tbench\twalked {:.2} ms", median(walks));
        println!("{case}\tbench\tpeak {} MB", peak());
    }
}

/// The cases of a workspace search that end in their count of files.
///
/// Each line but that of the rare word has `value` twice, so that a search of it counts more matches than
/// [`crate::features::search::MOST`]. The rare word `needle_token` makes 5,000 matches, which a replace previews and writes.
const SEARCH_CASES: &[(&str, usize, usize, usize)] =
    &[("search_10k", 10_000, 100, 2), ("search_100k", 100_000, 20, 20)];

/// Generates file `n` of `lines` lines with `needle_token` on its middle line where `rare` divides `n`.
fn source(n: usize, lines: usize, rare: usize) -> String {
    let mut text = String::with_capacity(lines * 48);
    for line in 0..lines {
        if line == lines / 2 && n.is_multiple_of(rare) {
            writeln!(text, "    let needle_token = value_{line}.clone(); // {n}").unwrap();
        } else {
            let before = line.saturating_sub(1);
            writeln!(text, "    let value_{line} = compute(value_{before}, {n});").unwrap();
        }
    }
    text
}

/// Writes the files of a workspace search's case into a folder per thousand under `root/src`.
fn sources(root: &std::path::Path, count: usize, lines: usize, rare: usize) {
    on_threads(count, |n| {
        let folder = root.join(format!("src/m{:03}", n / 1000));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("f{n:06}.rs")), source(n, lines, rare)).unwrap();
    });
}

/// Times a search of `query` until it counts `count`.
///
/// The times are in milliseconds:
///
/// - the frame of the key that types it;
/// - from that key until the search counts `count`;
/// - the slowest frame between.
///
/// ⇧⌘F first focuses the query with its text selected, so that the key replaces it.
fn search_for(
    (case, screen): (&str, &Screen),
    app: &mut Root,
    time: &mut f64,
    (query, count): (&str, (usize, usize)),
) -> (f64, f64, f64) {
    let opener = ui::testing::key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT);
    for events in [vec![opener], Vec::new()] {
        *time += 0.1;
        frame(screen, app, *time, events);
    }
    let start = Instant::now();
    let typed = (&*format!("search {query} key"), vec![Event::Text(query.into())]);
    let key = timed_frame((case, screen), app, time, typed);
    let (mut slowest, mut frames) = (0.0f64, 0);
    phase(case, &format!("frames until {query} searched"), || {
        loop {
            *time += 0.01;
            let frame_start = Instant::now();
            let out = screenshot(frame(screen, app, *time, Vec::new()));
            let ms = ms_since(frame_start);
            (slowest, frames) = (slowest.max(ms), frames + 1);
            if let Some(counts) = app.extensions.search.counts() {
                assert_eq!(counts, count, "{query}: {:?}", out.texts());
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let done = ms_since(start);
    println!("{case}\tslowest of {frames} frames until {query} searched\t{slowest:.2} ms");
    (key, done, slowest)
}

/// Times five idle frames of `app` and returns their median.
fn idle_frames(on: (&str, &Screen), app: &mut Root, time: &mut f64, name: &str) -> f64 {
    let frames = (0..5).map(|n| timed_frame(on, app, time, (&format!("{name} {n}"), Vec::new())));
    median(frames.collect())
}

/// Times only the search job over the files under `root`.
fn search_job(case: &str, root: &std::path::Path) {
    let listing = list(root, usize::MAX, &|| false).unwrap();
    let paths = std::sync::Arc::new(listing.paths);
    for word in ["value", "needle_token"] {
        let query = ui::code::Query { text: word.into(), ..Default::default() };
        let corpus = Corpus {
            folders: vec![root.to_owned()],
            paths: paths.clone(),
            ignored: listing.ignored.clone(),
            open: crate::features::search::Open::new(),
        };
        let ctx = egui::Context::default();
        phase(case, &format!("search job {word}"), || {
            let mut work =
                work::Work::start(&ctx, None, move |job| search(&corpus, &query, "", job));
            let mut files = 0;
            while work.outcome().is_none() {
                files += work.take().iter().map(Vec::len).sum::<usize>();
                std::thread::sleep(Duration::from_millis(1));
            }
            files
        });
    }
}

/// How long a case watches its idle window for wakes from other threads.
const IDLE_WATCH: Duration = Duration::from_secs(2);

/// Times five frames of `app` that move the pointer over the window's middle.
fn pointer_moves(
    (case, screen): (&str, &Screen),
    app: &mut Root,
    time: &mut f64,
) -> (Vec<f64>, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut times, mut allocations) = (Vec::new(), Vec::new());
    let middle = (screen.size / 2.0).to_pos2();
    for n in 0..5 {
        let at = middle + egui::vec2(n as f32 * 7.0, n as f32 * 3.0);
        let before = ALLOCATIONS.load(Relaxed);
        let moved = (&*format!("pointer move {n}"), vec![Event::PointerMoved(at)]);
        times.push(timed_frame((case, screen), app, time, moved));
        allocations.push(ALLOCATIONS.load(Relaxed) - before);
    }
    allocations.sort_unstable();
    (times, allocations[allocations.len() / 2])
}

/// Times the frames of `app` that scroll down through its text and back up.
fn scroll_frames((case, screen): (&str, &Screen), app: &mut Root, time: &mut f64) -> Vec<f64> {
    let mut times = Vec::new();
    for n in 0..120 {
        *time += 1.0 / 60.0;
        let toward = if n < 60 { -60.0 } else { 60.0 };
        let events = vec![ui::testing::wheel(toward)];
        let (_, ms) =
            timed(case, &format!("frame scroll {n}"), || frame(screen, app, *time, events));
        times.push(ms);
    }
    times
}

/// Formats the bench line of what a window did while idle.
fn activity_line(activity: &crate::testing::IdleActivity) -> String {
    let settled = if activity.settled { "" } else { ", unsettled" };
    format!(
        "idle {:.0} wakeups a minute, {} from other threads{settled}",
        activity.wakeups_per_minute(),
        activity.background
    )
}

/// Prints the causes of each frame or wake of the idle window, most first.
fn activity_causes(case: &str, activity: &crate::testing::IdleActivity) {
    let mut causes: Vec<_> = activity.causes.iter().collect();
    causes.sort_by(|a, b| b.1.cmp(a.1));
    for (cause, count) in causes {
        println!("{case}\tidle cause\t{count}\t{cause}");
    }
}

/// Runs each case of [`SEARCH_CASES`] in `selected`.
fn searches(selected: &str) {
    for &(case, count, lines, rare) in
        SEARCH_CASES.iter().filter(|(case, ..)| chosen(selected, case))
    {
        let root = folder("measure-search", &[("a.txt", "")]);
        let start = Instant::now();
        sources(&root, count, lines, rare);
        println!("{case}\tgenerate\t{:.2} ms", ms_since(start));
        // With `MEASURE_WINDOW` set, only the window's phases run.
        if std::env::var_os("MEASURE_WINDOW").is_none() {
            search_job(case, &root);
        }
        let (screen, mut app) = case_window(&root);
        let on = (case, &screen);
        let mut time = 0.0;
        phase(case, "frames until walked", || {
            drawn_until(&screen, &mut app, &mut time, |app, _| {
                app.extensions.tree.walked.is_some()
            });
        });
        let found = count / rare;
        // The line of the rare word has `value` once, in place of twice.
        let common = count * lines * 2 - found;
        let (common_key, common_done, common_worst) =
            search_for(on, &mut app, &mut time, ("value", (common, count)));
        let results = idle_frames(on, &mut app, &mut time, "results idle");
        let (rare_key, rare_done, _) =
            search_for(on, &mut app, &mut time, ("needle_token", (found, found)));
        // F4 steps the page to the first match.
        let f4 = vec![ui::testing::key(Key::F4, Modifiers::NONE)];
        let step = timed_frame(on, &mut app, &mut time, ("step", f4));
        // ⇧⌘H shows the search again with its replace row, and focuses the replacement.
        let replace = ui::testing::key(Key::H, Modifiers::COMMAND | Modifiers::SHIFT);
        for events in [vec![replace], vec![Event::Text("pin_token".into())]] {
            time += 0.1;
            frame(&screen, &mut app, time, events);
        }
        let preview = idle_frames(on, &mut app, &mut time, "preview idle");
        time += 0.1;
        let page = screenshot(frame(&screen, &mut app, time, Vec::new()));
        // The confirmation opens on the frame after the click.
        click(&screen, &mut app, &mut time, page.at("Replace all"));
        time += 0.1;
        let confirm = screenshot(frame(&screen, &mut app, time, Vec::new()));
        let question = format!("Replace {found} matches in {found} files?");
        assert!(confirm.has(&question), "{confirm:?}");
        let start = Instant::now();
        let replace = ("replace confirmed", confirm.click("Replace"));
        let confirmed = timed_frame(on, &mut app, &mut time, replace);
        let toast = format!("Replaced in {found} files");
        phase(case, "frames until replaced", || {
            drawn_until(&screen, &mut app, &mut time, |_, shot| {
                assert!(start.elapsed() < Duration::from_secs(10), "{shot:?}");
                shot.has(&toast)
            });
        });
        let written = ms_since(start);
        let sample = std::fs::read_to_string(root.join(format!("src/m000/f{rare:06}.rs"))).unwrap();
        assert!(sample.contains("let pin_token"), "{sample}");
        drop(app);
        remove_case(&root);
        println!(
            "{case}\tbench\tsearch {common} matches key {common_key:.2} ms, done {common_done:.2} ms, worst frame {common_worst:.2} ms"
        );
        println!("{case}\tbench\tresults idle {results:.2} ms");
        println!(
            "{case}\tbench\tsearch {found} matches key {rare_key:.2} ms, done {rare_done:.2} ms"
        );
        println!("{case}\tbench\tstep {step:.2} ms");
        println!("{case}\tbench\tpreview idle {preview:.2} ms");
        println!(
            "{case}\tbench\treplace {found} files confirm {confirmed:.2} ms, written {written:.2} ms"
        );
        println!("{case}\tbench\tpeak {} MB", peak());
    }
}

/// The SVG that the case of the window's commands opens.
const ACTS_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#48c"/><circle cx="100" cy="50" r="40" fill="#fc4"/></svg>"##;

/// The notebook of one code cell that the case of the window's commands types in.
const ACTS_NOTEBOOK: &str = r#"{"cells": [{"cell_type": "code", "execution_count": null, "metadata": {}, "outputs": [], "source": ["x = 1"]}], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;

/// The rounds of asking whether every command runs.
const COMMAND_ROUNDS: u32 = 20_000;

/// Measures what the window's commands cost and prints these lines.
///
/// - The time of one call of `Window::runs` for a command on the image and on the Rust file.
/// - The median frame of a key that zooms the image, and the median idle frame of the image and of the Rust file.
/// - The idle frames that ask for another frame at once, which an idle window never does.
///   They are counted after the zoom of the image and after a key in the Rust file and in a notebook.
/// - The wakeups a minute of the idle window after each of these, with the wakes from other threads.
fn commands(selected: &str) {
    let case = "commands";
    if !chosen(selected, case) {
        return;
    }
    let rust = text("rust_200", Lang::Rust, 200);
    let files = [("a.svg", ACTS_SVG), ("a.rs", &*rust), ("a.ipynb", ACTS_NOTEBOOK)];
    let root = folder("measure-commands", &files);
    let (screen, mut app) = case_window(&root);
    let (svg, rs) = (app.at("a.svg"), app.at("a.rs"));
    let ctx = screen.ctx.clone();
    let mut time = 0.0;
    app.open(&ctx, &rs, true);
    phase(case, "frames until the Rust file shows", || {
        drawn_until(&screen, &mut app, &mut time, |app, _| app.tabs.doc(&rs).is_some());
    });
    let rs_idle = idle_frames((case, &screen), &mut app, &mut time, "idle rs");
    app.open(&ctx, &svg, true);
    phase(case, "frames until drawn", || {
        drawn_until(&screen, &mut app, &mut time, |_, shot| shot.has("200 × 100"));
    });
    let commands: Vec<_> = every_command();
    let runs_ns = |on: On| {
        let start = Instant::now();
        let mut count = 0usize;
        for _ in 0..COMMAND_ROUNDS {
            for &command in &commands {
                count += usize::from(std::hint::black_box(&app).runs(command, on));
            }
        }
        let calls = f64::from(COMMAND_ROUNDS) * commands.len() as f64;
        std::hint::black_box(count);
        start.elapsed().as_secs_f64() * 1e9 / calls
    };
    let (runs_svg, runs_rs) = (runs_ns(On::View(app.view(&svg))), runs_ns(On::View(app.view(&rs))));
    let svg_idle = idle_frames((case, &screen), &mut app, &mut time, "idle svg");
    let mut keys = Vec::new();
    for n in 0..20 {
        let key = if n % 2 == 0 { Key::Equals } else { Key::Minus };
        let zoom = (&*format!("zoom {n}"), vec![ui::testing::key(key, Modifiers::COMMAND)]);
        keys.push(timed_frame((case, &screen), &mut app, &mut time, zoom));
    }
    // The zoom eases for a moment, so the idle frames start a second after the last key.
    time += 1.0;
    let svg_hurried = hurried(&screen, &mut app, &mut time);
    let svg_activity = crate::testing::idle_activity_for(&screen, &mut app, IDLE_WATCH);
    time = time.max(screen.ctx.input(|i| i.time));
    app.open(&ctx, &rs, true);
    frame(&screen, &mut app, time, vec![Event::Text("x".into())]);
    let rs_hurried = hurried(&screen, &mut app, &mut time);
    let rs_activity = crate::testing::idle_activity_for(&screen, &mut app, IDLE_WATCH);
    time = time.max(screen.ctx.input(|i| i.time));
    let notebook = app.at("a.ipynb");
    app.open(&ctx, &notebook, true);
    drawn_until(&screen, &mut app, &mut time, |app, _| app.tabs.doc(&notebook).is_some());
    frame(&screen, &mut app, time, vec![Event::Text("x".into())]);
    let notebook_hurried = hurried(&screen, &mut app, &mut time);
    let notebook_activity = crate::testing::idle_activity_for(&screen, &mut app, IDLE_WATCH);
    drop(app);
    remove_case(&root);
    println!(
        "{case}\tbench\truns per command {runs_svg:.1} ns on the image, {runs_rs:.1} ns on Rust"
    );
    println!("{case}\tbench\tzoom key {:.2} ms", median(keys));
    println!("{case}\tbench\tidle {svg_idle:.2} ms on the image, {rs_idle:.2} ms on Rust");
    println!(
        "{case}\tbench\tidle frames that repaint at once {svg_hurried} of 20 on the image, \
         {rs_hurried} on Rust and {notebook_hurried} on a notebook after a key"
    );
    for (on, activity) in
        [("the image", svg_activity), ("Rust", rs_activity), ("a notebook", notebook_activity)]
    {
        activity_causes(case, &activity);
        println!("{case}\tbench\t{} on {on}", activity_line(&activity));
    }
}

/// Counts the idle frames that ask to repaint at once.
///
/// egui follows a frame with input, or a wake such as a job's end, with one more frame.
/// So the count starts after the first frame that does not ask, waiting up to 10 s for work such as a server's start.
fn hurried(screen: &Screen, app: &mut Root, time: &mut f64) -> usize {
    let mut at_once = |step: f64| {
        *time += step;
        let out = frame(screen, app, *time, Vec::new());
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay == Duration::ZERO
    };
    let start = Instant::now();
    while at_once(0.01) && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    (0..20).filter(|_| at_once(0.5)).count()
}

/// Every command of the window, in the order of its table.
fn every_command() -> Vec<Command> {
    Command::ALL.to_vec()
}
