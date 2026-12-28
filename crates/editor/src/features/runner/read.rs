//! The reader of what a test run printed.
//!
//! Each tool is read from its plain text:
//!
//! - pytest `-v --tb=short` prints `path::test PASSED`, and under each failure's header its frames and `E` lines;
//! - libtest prints `test name ... ok` and `thread 'name' panicked at file:line:column:`, and rustc prints `--> file`;
//! - `go test -v` prints `=== RUN`, `--- PASS: name` and `file.go:line: message` under the test that logged it;
//! - a Terraform plan prints `# address will be created` for each change, and `on main.tf line 3` under an `Error:`;
//! - TeX with `-file-line-error` prints `./main.tex:12: message`, which Tectonic prints after `error: `;
//! - `brew bundle` prints `Using name`, or `Installing name` and then `Installing name has failed!` where it fails.

use ui::RunState;

/// The reader of a tool's output.
pub(crate) type Reader = fn(&mut Results, &str);

/// A line where a test failed, or where its code did not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    /// The file as the tool printed it, relative to a folder that the tool chose.
    pub(crate) file: String,
    /// The line from 0.
    pub(crate) line: usize,
    pub(crate) message: String,
    /// The test that failed there.
    pub(crate) test: Option<String>,
    /// The words that the failure's card says before the failure's line, such as `panicked at`.
    pub(crate) verb: &'static str,
}

/// The findings of the lines of a run so far.
#[derive(Debug, Default)]
pub(crate) struct Results {
    /// The reader of the output when more than its outcome counts.
    reader: Option<Reader>,
    /// The outcome of every test by the name that the tool prints, in the order that the tests first ended.
    pub(crate) outcomes: Vec<(String, RunState)>,
    pub(crate) failures: Vec<Failure>,
    /// The test that the lines are about, such as pytest's failure header or Go's `=== RUN`.
    pub(crate) current: Option<String>,
    /// The message of a compile error whose location comes on a later line.
    pub(crate) error: Option<String>,
    /// The count of further lines that continue the last failure's message.
    pub(crate) continued: usize,
    /// Each change of a plan by the printed address and the action.
    pub(crate) changes: Vec<(String, String)>,
    /// Whether a plan ended.
    pub(crate) planned: bool,
}

/// The file, the line from 0 and the rest of a line that starts with a location, such as `src/a.rs:3:9: text`.
pub(crate) fn located(text: &str) -> Option<(&str, usize, &str)> {
    let (file, rest) = text.trim_start().split_once(':')?;
    if file.is_empty() || file.contains(char::is_whitespace) || !file.contains('.') {
        return None;
    }
    let (line, rest) = rest.split_once(':').unwrap_or((rest, ""));
    let line: usize = line.parse().ok()?;
    // A column, where one follows the line.
    let rest = match rest.split_once(':') {
        Some((column, after)) if column.parse::<usize>().is_ok() => after,
        _ => rest,
    };
    Some((file, line.saturating_sub(1), rest.trim()))
}

impl Results {
    pub(crate) fn new(reader: Option<Reader>) -> Results {
        Results { reader, ..Results::default() }
    }

    /// Notes that `name` ended as `state`.
    pub(crate) fn ended(&mut self, name: &str, state: RunState) {
        match self.outcomes.iter_mut().find(|(n, _)| n == name) {
            Some((_, was)) if *was != RunState::Failed => *was = state,
            Some(_) => {}
            None => self.outcomes.push((name.to_string(), state)),
        }
    }

    /// Notes a failure of `test` at `file` and `line`.
    ///
    /// A traceback prints the frames of a test's file from the outermost in, so the last is where it failed.
    pub(crate) fn failed(
        &mut self,
        test: Option<String>,
        (file, line): (&str, usize),
        message: &str,
    ) {
        let same = |f: &&mut Failure| f.test.is_some() && f.test == test && f.file == file;
        match self.failures.iter_mut().find(same) {
            Some(failure) => failure.line = line,
            None => {
                let (file, message) = (file.to_string(), message.to_string());
                self.failures.push(Failure { file, line, message, test, verb: "failed at" });
            }
        }
    }

    /// Reads one line of the output.
    pub(crate) fn read(&mut self, line: &str) {
        if let Some(read) = self.reader {
            read(self, line);
        }
    }

    /// Returns how the tests named `name` and the tests below it ended.
    pub(crate) fn outcome(&self, name: &str) -> Option<RunState> {
        let states: Vec<RunState> = (self.outcomes.iter())
            .filter(|(n, _)| n == name || n.strip_prefix(name).is_some_and(|r| r.starts_with("::")))
            .map(|(_, state)| *state)
            .collect();
        let any = |state| states.contains(&state);
        match () {
            () if states.is_empty() => None,
            () if any(RunState::Failed) => Some(RunState::Failed),
            () if any(RunState::Running) => Some(RunState::Running),
            () => Some(RunState::Passed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_location_needs_a_file_with_an_extension_and_a_line_and_skips_a_column() {
        assert_eq!(located("src/a.rs:3:9: text"), Some(("src/a.rs", 2, "text")));
        assert_eq!(located("    calc_test.go:11: got 2"), Some(("calc_test.go", 10, "got 2")));
        assert_eq!(located("note: run with"), None);
        assert_eq!(located("http://x.y:80"), None);
    }
}
