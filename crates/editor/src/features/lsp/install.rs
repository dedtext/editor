//! The run of the command that installs a missing language server.
//!
//! The command runs without a shell and in a session of its own, so it has no terminal and no input. A command that
//! asks for a password, as `sudo` does, then fails rather than waiting, and its toast still offers the copy.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::filetype::{self, Install};
use crate::system::work::{self, Outcome, Stdin, Work};

use crate::features::lsp::LanguageServers;
use crate::window::{Shared, Window};

/// The installs that run and the ones that finished.
pub(crate) struct Installs {
    /// The last line that each running install printed.
    running: HashMap<&'static str, (Work<()>, Arc<Mutex<String>>)>,
    /// The last line of each install that ended.
    ///
    /// A server still missing after an install that exited with 0 says that its program is not on the `PATH`.
    ended: HashMap<&'static str, String>,
    /// The program and arguments that run a command.
    pub(crate) argv: fn(&str) -> Vec<String>,
}

impl Default for Installs {
    fn default() -> Installs {
        let argv = |command: &str| command.split_whitespace().map(str::to_string).collect();
        Installs { running: HashMap::new(), ended: HashMap::new(), argv }
    }
}

impl Installs {
    /// Whether the command of `install` runs now.
    pub(super) fn running(&self, install: Option<Install>) -> bool {
        matches!(install, Some(Install::Command(command)) if self.running.contains_key(command))
    }

    /// The last line that the install of `install` printed, or the line that says how it ended.
    pub(super) fn line(&self, install: Option<Install>) -> Option<String> {
        let Some(Install::Command(command)) = install else { return None };
        match self.running.get(command) {
            Some((_, line)) => Some(work::lock(line).clone()).filter(|line| !line.is_empty()),
            None => self.ended.get(command).cloned(),
        }
    }

    /// Offers a copyable of `install` that runs `install` when it is a command.
    pub(super) fn offer<T>(&self, install: Install, value: T) -> ui::Offer<T> {
        match install {
            Install::Command(_) => ui::Offer::Run { value, running: self.running(Some(install)) },
            Install::Guide(_) => ui::Offer::Open,
        }
    }
}

impl LanguageServers {
    /// Resolves which missing server serves `on`.
    fn missing_of(&self, window: &Window, on: &str) -> Option<filetype::Server> {
        let server = self.server_of(window, on).filter(|server| server.missing().is_some())?;
        Some(server.spec().clone()).filter(|spec| matches!(spec.install, Install::Command(_)))
    }

    /// Whether the server of the file `on` of `tabs` is missing and has a command that installs it.
    pub(crate) fn offers_install(&self, window: &Window, on: &str) -> bool {
        self.missing_of(window, on).is_some()
    }

    /// Whether the server of the file `on` of `tabs` is missing and has a command to install it that does not run yet.
    pub(crate) fn installable(&self, window: &Window, on: &str) -> bool {
        self.missing_of(window, on).is_some_and(|spec| !self.installs.running(Some(spec.install)))
    }

    /// Runs the command that installs the server of the file `on`, in the folder of a server that misses it.
    pub(crate) fn install_of(&mut self, ctx: &egui::Context, window: &mut Window, on: &str) {
        if let Some(spec) = self.missing_of(window, on) {
            self.install(ctx, &mut window.shared, &spec);
        }
    }

    /// Runs the install of `spec` in the folder of a server that misses it.
    ///
    /// The folder matters to rustup, which installs into the toolchain that the folder pins.
    pub(crate) fn install(
        &mut self,
        ctx: &egui::Context,
        shared: &mut Shared,
        spec: &filetype::ServerSpec,
    ) {
        let install @ Install::Command(command) = spec.install else { return };
        if self.installs.running(Some(install)) {
            return;
        }
        let missing = |(_, server): &(&super::ServerId, &super::Server)| {
            server.spec().install == install && server.missing().is_some()
        };
        let Some(((root, ..), _)) = self.servers.iter().find(missing) else { return };
        let root = root.clone();
        let argv = (self.installs.argv)(command);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (program, args) = argv.split_first().unwrap_or((&"", &[]));
        let process = work::command(program, args, &root);
        // Either stream may hold the last line, and a pipe that nobody reads would stop a chatty install.
        let line = Arc::new(Mutex::new(String::new()));
        let (printed, logged, waker) = (line.clone(), line.clone(), work::Waker::new(ctx));
        let keep = move |last: &Mutex<String>, text: String| {
            if !text.trim().is_empty() {
                *work::lock(last) = text.trim().to_string();
                waker.wake();
            }
        };
        let each = keep.clone();
        let work = Work::start(ctx, None, move |job| {
            let each = Box::new(move |text| each(&logged, text));
            let mut process = job.spawn_logged(process, Stdin::Closed, Some(each))?;
            work::lines(process.stdout()?, |text| {
                keep(&printed, text);
                !job.cancelled()
            })?;
            process.wait()
        });
        self.installs.running.insert(command, (work, line));
        self.installs.ended.remove(command);
        shared.toasts.take_back_copyable(command);
    }

    /// Runs the install of the server whose toast offered `command`.
    pub(crate) fn install_command(
        &mut self,
        ctx: &egui::Context,
        shared: &mut Shared,
        command: &str,
    ) {
        let installs = |spec: &&filetype::Server| spec.install.text() == command;
        let spec = self.servers.values().map(super::Server::spec).find(installs).cloned();
        if let Some(spec) = spec {
            self.install(ctx, shared, &spec);
        }
    }

    /// Keeps the outcome of each ended install and restarts the servers that missed it.
    ///
    /// A failed install is also toasted, with its command to copy or run again.
    pub(crate) fn finish_installs(&mut self, ctx: &mut Window) {
        let mut ended = Vec::new();
        for (command, (work, _)) in &mut self.installs.running {
            work.take();
            match work.outcome() {
                Some(Outcome::Done) => ended.push((*command, Ok(()))),
                Some(Outcome::Failed(why)) => ended.push((*command, Err(why.clone()))),
                Some(_) => ended.push((*command, Err("it was stopped".to_string()))),
                None => {}
            }
        }
        for (command, outcome) in ended {
            self.installs.running.remove(command);
            let install = Install::Command(command);
            let installs =
                |(_, server): &(&super::ServerId, &super::Server)| server.spec().install == install;
            let ids: Vec<_> =
                self.servers.iter().filter(installs).map(|(id, _)| id.clone()).collect();
            match outcome {
                Ok(()) => {
                    let unpathed = format!(
                        "`{command}` finished, but its program is not on the editor's `PATH`"
                    );
                    self.installs.ended.insert(command, unpathed);
                    for id in ids {
                        let Some(server) = self.server_mut(&id) else { continue };
                        if server.missing().is_some() {
                            server.restart();
                            self.forget_served(ctx, &id);
                        }
                    }
                }
                Err(why) => {
                    self.installs.ended.insert(command, why.clone());
                    let message = format!("Could not install the language server\n{why}");
                    let offer = self.installs.offer(install, ());
                    ctx.shared.toasts.push_copyable(Err(message), Some((command, offer)));
                }
            }
        }
    }
}
