//! The form that asks for the command of a language server or a formatter, or for a shell.

use std::ops::Range;
use std::path::{Path, PathBuf};

use egui::Ui;
use ui::modal::Note;

use crate::filetype::programs::ProgramSearch;
use crate::filetype::{Kind, overlay};
use crate::system::preferences::stem;
use crate::window::{Scope, Settings, Tool, Window};
use crate::workspace::{FilePath, paths};

#[derive(Default)]
pub(crate) struct ToolForm {
    form: Option<Form>,
}

struct Form {
    /// The kind of the file shown, or none for a shell.
    kind: Option<Kind>,
    /// The files that a new server is picked for.
    scope: Scope,
    /// The folder that the server runs in.
    root: PathBuf,
    tool: Tool,
    command: String,
    focus: Option<Range<usize>>,
    programs: ProgramSearch,
}

impl ToolForm {
    /// Opens the form to edit the tool of `tool`, or to add one from the start of the command `typed`.
    pub(crate) fn open(&mut self, window: &Window, tool: Tool, typed: String) {
        let path = window.tabs.active_path().cloned().unwrap_or_default();
        let kind = window.tabs.kind(&path);
        if kind.is_none() && !matches!(tool, Tool::Shell) {
            return;
        }
        let command = match tool.name() {
            Some(_) => joined(&tool.command()),
            None => typed,
        };
        let end = command.chars().count();
        self.form = Some(Form {
            kind,
            scope: window.scope(&path),
            root: window.folder_of(&path),
            tool,
            command,
            focus: Some(end..end),
            programs: ProgramSearch::default(),
        });
    }

    /// Draws the open form, and gives the shell that it keeps.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        settings: &mut Settings,
        home: Option<&Path>,
    ) -> Option<PathBuf> {
        let form = self.form.as_mut()?;
        let mut open = true;
        let entered = form.draw(ui, &mut open, home);
        let shell = entered.then(|| form.keep(settings)).flatten();
        self.form.take_if(|_| entered || !open);
        shell
    }
}

impl Form {
    /// The command that an empty box restores.
    fn builtin(&self) -> Option<Vec<String>> {
        match &self.tool {
            Tool::Server(server) => overlay::builtin_command(server.as_ref()?.name),
            Tool::Formatter(formatter) => {
                overlay::builtin_formatter_command(formatter.as_ref()?.name)
            }
            Tool::Shell => None,
        }
    }

    fn draw(&mut self, ui: &mut Ui, open: &mut bool, home: Option<&Path>) -> bool {
        let builtin = self.builtin();
        let typed = split(&self.command);
        let program = typed.first().or(builtin.as_ref().and_then(|argv| argv.first())).cloned();
        let query = (self.kind, &*self.root);
        let files = program.as_ref().and_then(|program| {
            self.programs.files(ui.ctx(), query, vec![program.clone()])?.first().cloned()
        });
        let found = program.zip(files);
        let kind = self.kind.map_or("", Kind::name);
        let (title, action, runs) = match (&self.tool, self.tool.name()) {
            (Tool::Server(_), Some(name)) => {
                (format!("Edit `{name}` Language Server"), "Save", RUNS)
            }
            (Tool::Server(_), None) => (format!("New {kind} Language Server"), "Use Server", RUNS),
            (Tool::Formatter(_), Some(name)) => {
                (format!("Edit `{name}` Formatter"), "Save", FORMATS)
            }
            (Tool::Formatter(_), None) => {
                (format!("New {kind} Formatter"), "Use Formatter", FORMATS)
            }
            (Tool::Shell, _) => ("New Shell".into(), "Use Shell", STARTS),
        };
        let used_by = self.tool.name().and_then(|name| match self.tool {
            Tool::Server(_) => used_by(&overlay::served_by(name)),
            Tool::Formatter(_) => used_by(&overlay::formatted_by(name)),
            Tool::Shell => None,
        });
        let shell = matches!(self.tool, Tool::Shell);
        // A shell starts only from a file that was found, since a terminal cannot run without one.
        let blocker = match &found {
            _ if typed.is_empty() && builtin.is_none() => {
                Some((if shell { "Enter a shell" } else { "Enter a command" }, ""))
            }
            Some((_, None)) if shell => Some(("Shell not found", "")),
            None if shell => Some(("Looking for the shell", "")),
            _ => None,
        };
        let placeholder = match builtin.as_deref() {
            Some(builtin) => joined(builtin),
            None if shell => "Name or path".into(),
            None => "Command".into(),
        };
        ui::modal::form(ui, open, (&title, ""), (action, blocker), |ui| {
            ui::modal::command(ui, &mut self.command, &placeholder, self.focus.take());
            match &found {
                Some((_, Some(file))) => {
                    ui::modal::note(ui, Note::Path(&paths::display_path(file, home)));
                }
                Some((program, None)) => {
                    ui::modal::note(ui, Note::Warning(&format!("No `{program}` found on path")));
                }
                // The line stays during the search, so that the form does not jump.
                None => ui::modal::note(ui, Note::Hint(runs)),
            }
            if let Some(used_by) = used_by {
                ui::modal::note(ui, Note::Hint(&used_by));
            }
        })
    }

    /// Saves the command and names a new tool after its program.
    ///
    /// A shell is chosen instead, and its file is returned.
    fn keep(&self, settings: &mut Settings) -> Option<PathBuf> {
        let argv = split(&self.command);
        match (&self.tool, self.tool.name()) {
            (Tool::Shell, _) => {
                let file = self.programs.found()?.first()?.clone()?;
                settings.choose_shell(Some(FilePath::from(file.as_path()).to_string()));
                return Some(file);
            }
            (tool, Some(name)) => {
                let is_custom = !argv.is_empty() && Some(&argv) != self.builtin().as_ref();
                let command = is_custom.then_some(argv);
                match tool {
                    Tool::Server(_) => settings.set_server(&stem(name), command),
                    Tool::Formatter(_) => settings.set_formatter(&stem(name), command),
                    Tool::Shell => {}
                }
            }
            (tool, None) => {
                let name = stem(paths::name(argv.first()?));
                match tool {
                    Tool::Server(_) => {
                        settings.set_server(&name, Some(argv));
                        settings.add_server(&self.scope, &name);
                    }
                    Tool::Formatter(_) => {
                        settings.set_formatter(&name, Some(argv));
                        settings.add_formatter(&self.scope, &name);
                    }
                    Tool::Shell => {}
                }
            }
        }
        None
    }
}

/// The note under a server's command while its program is looked for.
const RUNS: &str = "Runs in the project’s folder without a shell";

/// The note under a shell while its file is looked for.
const STARTS: &str = "Starts in each new terminal";

/// The note under a formatter's command while its program is looked for.
const FORMATS: &str = "Formats from stdin to stdout, with `${file}` as the file’s path";

/// Lists the languages of `kinds` where several share a tool, as in "Used by C, C++ and Objective-C".
fn used_by(kinds: &[Kind]) -> Option<String> {
    let names: Vec<&str> = kinds.iter().map(|kind| kind.name()).collect();
    let (last, first) = names.split_last().filter(|(_, first)| !first.is_empty())?;
    Some(format!("Used by {} and {last}", first.join(", ")))
}

/// Splits a command at its spaces, except between double quotes.
fn split(command: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted) = (Vec::new(), None::<String>, false);
    for c in command.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// Joins the words of a command as [`split`] parts them.
fn joined(words: &[impl AsRef<str>]) -> String {
    let word = |word: &str| match word.is_empty() || word.contains(char::is_whitespace) {
        true => format!("\"{word}\""),
        false => word.to_string(),
    };
    words.iter().map(|w| word(w.as_ref())).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_splits_at_the_spaces_outside_its_quotes() {
        assert_eq!(split("  pylsp  --stdio "), ["pylsp", "--stdio"]);
        let quoted = r#""/Program Files/a" --name="b c" """#;
        assert_eq!(split(quoted), ["/Program Files/a", "--name=b c", ""]);
        assert_eq!(split(&joined(&["/a b/c", "", "d"])), ["/a b/c", "", "d"]);
        assert!(split("  ").is_empty());
    }

    #[test]
    fn a_server_that_several_languages_share_names_them() {
        let used_by = |name| used_by(&overlay::served_by(name));
        assert_eq!(used_by("clangd").as_deref(), Some("Used by C, C++ and Objective-C"));
        assert_eq!(used_by("ty"), None);
    }
}
