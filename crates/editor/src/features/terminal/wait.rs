//! The programs whose whole job is to wait.
//!
//! A row matches only arguments under which its program never starts another, so that a match never hides work.

use std::path::Path;
use std::time::Duration;

use crate::system::pty::Usage;

/// The share of one core under which a group that printed nothing counts as idle.
const IDLE_SHARE: f64 = 0.01;

/// The share of one core over which an idle group counts as busy again.
///
/// It is far above [`IDLE_SHARE`] so that a short burst, such as a server's answer to one request, keeps the hourglass.
const BUSY_SHARE: f64 = 0.2;

/// Whether a group is idle at the sample `after`, given the sample `before` that came `window` earlier.
///
/// A change to the group's processes counts as work. `printed` tells whether the group printed between the samples,
/// which keeps a busy group busy but does not wake an idle one.
pub(crate) fn idle(
    was_idle: bool,
    before: &Usage,
    after: &Usage,
    window: Duration,
    printed: bool,
) -> bool {
    if before.ids != after.ids || window.is_zero() {
        return false;
    }
    let share =
        after.processor.saturating_sub(before.processor).as_secs_f64() / window.as_secs_f64();
    match was_idle {
        true => share < BUSY_SHARE,
        false => !printed && share < IDLE_SHARE,
    }
}

/// Whether the program that `arguments` start with only waits.
pub(crate) fn waits(arguments: &[String]) -> bool {
    let Some((program, rest)) = arguments.split_first() else { return false };
    match Path::new(program).file_name().and_then(|name| name.to_str()) {
        Some("sleep") => true,
        Some("tail") => rest.iter().any(|argument| watches(argument)),
        Some("caffeinate") => caffeinates(rest),
        _ => false,
    }
}

/// Whether `argument` makes `tail` watch its file for new lines.
fn watches(argument: &str) -> bool {
    matches!(argument, "-f" | "-F" | "--follow") || argument.starts_with("--follow=")
}

/// Whether `caffeinate` with `arguments` keeps the Mac awake without a program to run.
fn caffeinates(arguments: &[String]) -> bool {
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let Some(letters) = argument.strip_prefix('-') else { return false };
        // `-t` takes a count of seconds and `-w` a process's id, in the same argument or the next.
        let known = match letters.strip_prefix(['t', 'w']) {
            Some("") => rest.next().is_some_and(|number| digits(number)),
            Some(number) => digits(number),
            None => !letters.is_empty() && letters.chars().all(|letter| "dimsu".contains(letter)),
        };
        if !known {
            return false;
        }
    }
    true
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::{idle, waits};
    use crate::system::pty::Usage;
    use std::time::Duration;

    fn usage(ids: &[u32], millis: u64) -> Usage {
        Usage { ids: ids.to_vec(), processor: Duration::from_millis(millis) }
    }

    #[test]
    fn a_group_that_neither_prints_nor_computes_becomes_idle() {
        let window = Duration::from_secs(5);
        assert!(idle(false, &usage(&[7], 100), &usage(&[7], 110), window, false));
        assert!(!idle(false, &usage(&[7], 100), &usage(&[7], 110), window, true));
        assert!(!idle(false, &usage(&[7], 100), &usage(&[7], 400), window, false));
        assert!(!idle(false, &usage(&[7], 100), &usage(&[7, 8], 100), window, false));
    }

    #[test]
    fn an_idle_group_wakes_only_for_sustained_work_or_new_processes() {
        let window = Duration::from_secs(5);
        assert!(idle(true, &usage(&[7], 0), &usage(&[7], 300), window, true));
        assert!(!idle(true, &usage(&[7], 0), &usage(&[7], 2000), window, false));
        assert!(!idle(true, &usage(&[7], 0), &usage(&[7, 9], 0), window, false));
    }

    fn line(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn sleep_and_a_followed_tail_wait() {
        for text in [
            "sleep 30",
            "/bin/sleep 1",
            "tail -f log",
            "tail -n 20 -F log",
            "tail --follow=name log",
        ] {
            assert!(waits(&line(text)), "{text}");
        }
    }

    #[test]
    fn a_tail_that_reads_its_file_once_does_not_wait() {
        for text in ["tail log", "tail -n +2 huge.csv", "tail -r log"] {
            assert!(!waits(&line(text)), "{text}");
        }
    }

    #[test]
    fn caffeinate_waits_only_without_a_program_to_run() {
        for text in
            ["caffeinate", "caffeinate -t 3600 -d", "caffeinate -di -t3600", "caffeinate -w 42 -s"]
        {
            assert!(waits(&line(text)), "{text}");
        }
        for text in [
            "caffeinate -i make test",
            "caffeinate -t",
            "caffeinate -t soon",
            "caffeinate -x",
            "caffeinate --",
        ] {
            assert!(!waits(&line(text)), "{text}");
        }
    }

    #[test]
    fn a_program_without_a_row_does_not_wait() {
        for text in ["timeout 60 sleep 30", "nice sleep 30", "watch date", "make test", ""] {
            assert!(!waits(&line(text)), "{text}");
        }
    }
}
