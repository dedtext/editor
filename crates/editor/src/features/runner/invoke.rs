//! The invocation of a program that a key runs.

use std::path::PathBuf;

/// `env` with the variables that ask a program to color piped output.
///
/// The variables differ by the tool that reads them:
///
/// - Cargo reads `CARGO_TERM_COLOR`, and passes it on to rustc;
/// - Node, pytest and Python's rich read `FORCE_COLOR`;
/// - clap, CMake and BSD tools read `CLICOLOR_FORCE`.
pub(crate) fn colored(env: &[(&str, &str)]) -> Vec<(String, String)> {
    let color = [("CARGO_TERM_COLOR", "always"), ("FORCE_COLOR", "1"), ("CLICOLOR_FORCE", "1")];
    color.iter().chain(env).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The program, arguments, folder and environment of a process that a key runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Invocation {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) dir: PathBuf,
    pub(crate) env: Vec<(String, String)>,
    /// The root module that a plan of a child module runs in.
    pub(crate) origin: Option<Box<Origin>>,
}

/// The root module that a plan of a child module runs in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Origin {
    pub(crate) root: PathBuf,
    /// The address of each call of the child from the root module, such as `module.vpc`.
    pub(crate) calls: Vec<String>,
}

impl Invocation {
    /// `program` with `args` in `dir`.
    pub(crate) fn new(program: impl Into<String>, args: Vec<String>, dir: PathBuf) -> Invocation {
        let env = colored(&[("PYTHONUNBUFFERED", "1")]);
        Invocation { program: program.into(), args, dir, env, origin: None }
    }

    /// The command with the variable `name` set to `value` in its environment.
    pub(crate) fn with(mut self, name: &str, value: &str) -> Invocation {
        self.env.push((name.to_string(), value.to_string()));
        self
    }
}
