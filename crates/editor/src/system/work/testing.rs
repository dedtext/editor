use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const ENV_ISOLATED: &str = "EDITOR_TEST_ISOLATED";

/// Whether the test `name` such as `tests::quits` is to run its body here.
///
/// Outside the process that [`isolated`] starts for it, this runs `name` in a process of its own, fails where that
/// fails, and returns false.
///
/// A test that calls [`super::end_all`] ends every process group that this process started, which under `cargo test`
/// include the servers and runs of every other concurrent test.
pub fn isolated(name: &str) -> bool {
    if std::env::var(ENV_ISOLATED).as_deref() == Ok(name) {
        return true;
    }
    let args = ["--exact", name, "--test-threads=1", "--nocapture"];
    let out = std::env::current_exe()
        .and_then(|exe| Command::new(exe).args(args).env(ENV_ISOLATED, name).output());
    let (passed, output) = match &out {
        Ok(out) => {
            let (stdout, stderr) =
                (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            (out.status.success(), format!("{stdout}{stderr}"))
        }
        Err(e) => (false, format!("the test binary did not start again: {e}")),
    };
    // Exactly the one test ran, as a name that matched none would pass too.
    assert!(passed && output.contains("1 passed"), "{name} alone:\n{output}");
    false
}

/// Makes this process end the groups of every `Work` when it exits.
///
/// A dropped `Work` ends its groups on a thread, and a test process can exit before that thread runs.
#[cfg(unix)]
pub(crate) fn end_groups_at_exit() {
    extern "C" fn end() {
        let groups = super::lock(&super::GROUPS);
        super::group::kill(&groups);
        // The lock is never released, so no other thread starts a process before the exit.
        std::mem::forget(groups);
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: `end` is a function that lives as long as the process and does not unwind.
    ONCE.call_once(|| _ = unsafe { libc::atexit(end) });
}

/// Counts a job with a deadline as running until it is dropped.
pub(crate) struct Running(Arc<AtomicUsize>);

impl Running {
    pub(crate) fn start(ctx: &egui::Context) -> Running {
        let count = running_count(ctx);
        count.fetch_add(1, Ordering::SeqCst);
        Running(count)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn running_count(ctx: &egui::Context) -> Arc<AtomicUsize> {
    let id = egui::Id::unique("work::testing::Running");
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Arc<AtomicUsize>>(id).clone())
}

/// Counts the running jobs that wake `ctx` and have a deadline.
///
/// A job without a deadline is left out, since it may run for as long as its window, as a language server does.
pub fn running(ctx: &egui::Context) -> usize {
    running_count(ctx).load(Ordering::SeqCst)
}
