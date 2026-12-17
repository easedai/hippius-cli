//! What `hippius sandbox create` prints when SIGINT or SIGTERM ends it once the launch may have
//! been sent (tenet 4): without it, Ctrl-C after the launch left a billed sandbox and printed
//! nothing, not even its id (#228). And what a foreground `hippius sandbox exec` prints when one
//! ends it while the command runs in the sandbox, where the command goes on running (#234).
//!
//! `hippius` otherwise installs no signal handler. Here one is installed only once the launch or
//! the command is about to go out, so an interrupt before then still ends `hippius` the default
//! way, having sent nothing. After it, the signal prints the failure armed last, its record of what was done
//! on stdout included, and then `hippius` dies by that same signal, as the default action would,
//! so a shell loop or a supervisor sees the interrupt and stops. A signal that was ignored when
//! `hippius` started (a background job's SIGINT, a `nohup`) stays ignored on Linux, and SIGHUP is
//! never caught.

use std::sync::{Mutex, Once, PoisonError};

use hippius::Error;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::output::{self, Mode};

/// The failure a signal prints, set by [`report_on_signal`] and cleared when its [`Armed`] drops.
static REPORT: Mutex<Option<(Mode, Error)>> = Mutex::new(None);

/// Starts the thread that waits for the signals, once.
static WATCH: Once = Once::new();

/// Until the guard it returns is dropped, SIGINT or SIGTERM prints `error` as
/// [`output::failure`] prints it, then ends `hippius` by the signal. A later call replaces
/// `error`. A signal ignored when `hippius` started is left ignored on Linux; when the handler cannot be
/// installed, the signals keep their default action, as before.
pub(crate) fn report_on_signal(mode: Mode, error: Error) -> Armed {
    #[cfg(test)]
    ARMED_HERE.with_borrow_mut(|armed| armed.push(Some(error.message().to_owned())));
    *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = Some((mode, error));
    WATCH.call_once(|| {
        let ignored = ignored_signals();
        let caught: Vec<i32> = [SIGINT, SIGTERM]
            .into_iter()
            .filter(|&signal| !is_set(ignored, signal))
            .collect();
        drop(Signals::new(caught).map(|mut signals| {
            std::thread::spawn(move || end(signals.forever().next()));
        }));
    });
    Armed
}

/// Clears the armed report when dropped: a signal from then on ends `hippius` printing nothing,
/// as the default action does. The command drops it before it returns, so the failure or the
/// document it returns is printed alone.
#[derive(Debug)]
#[must_use = "the report is disarmed when this is dropped"]
pub(crate) struct Armed;

impl Drop for Armed {
    fn drop(&mut self) {
        #[cfg(test)]
        ARMED_HERE.with_borrow_mut(|armed| armed.push(None));
        *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
thread_local! {
    /// What this thread armed (the failure's message) and disarmed (`None`), in order. The
    /// armed report is process-wide, and other tests arm theirs in parallel, so a test reads
    /// this to see what the command it ran armed, and when.
    static ARMED_HERE: std::cell::RefCell<Vec<Option<String>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Takes what this thread armed and disarmed since the last call ([`ARMED_HERE`]).
#[cfg(test)]
pub(crate) fn take_armed_here() -> Vec<Option<String>> {
    ARMED_HERE.with_borrow_mut(std::mem::take)
}

/// Prints the armed failure, if any, and ends `hippius` by `signal`. `None` (the signals were
/// closed, which nothing does) reads as SIGINT.
fn end(signal: Option<i32>) {
    let signal = signal.unwrap_or(SIGINT);
    let report = REPORT.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((mode, error)) = report {
        output::failure(mode, &error);
    }
    die(signal);
}

/// Dies by `signal`, its default action restored, as if no handler had caught it; exits with
/// `128 +` its number, what a shell reports for it, only if that returns.
#[cfg(not(coverage))]
#[expect(
    clippy::exit,
    reason = "the signal ends the run from this thread while `main` still waits on the launch"
)]
fn die(signal: i32) {
    drop(signal_hook::low_level::emulate_default_handler(signal));
    std::process::exit(128 + signal);
}

/// Under `cargo llvm-cov`, exits with `128 +` the signal's number instead: a process that dies by
/// a signal writes no coverage profile, so the lines of the run that printed the report would
/// count as never run. The e2e tests take either ending as the signal.
#[cfg(coverage)]
#[expect(
    clippy::exit,
    reason = "the signal ends the run from this thread while `main` still waits on the launch"
)]
fn die(signal: i32) {
    std::process::exit(128 + signal);
}

/// Whether `signal` is set in `mask`, a signal mask whose bit `n - 1` stands for signal `n`.
fn is_set(mask: u64, signal: i32) -> bool {
    (mask >> (signal - 1)) & 1 == 1
}

/// The signals this process ignores, as a mask ([`is_set`]): the `SigIgn` line of
/// `/proc/self/status`, or none when it cannot be read.
#[cfg(target_os = "linux")]
fn ignored_signals() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| sig_ign(&status))
        .unwrap_or(0)
}

/// No signal reads as ignored where `/proc` is missing (macOS): std and the safe crates cannot
/// read a signal's disposition, and macOS's `ps -o sigignore=` does not report it, so there an
/// ignored SIGINT or SIGTERM is caught once the launch is sent.
#[cfg(not(target_os = "linux"))]
fn ignored_signals() -> u64 {
    0
}

/// The mask of the `SigIgn:` line of a `/proc/<pid>/status` document.
#[cfg(any(target_os = "linux", test))]
fn sig_ign(status: &str) -> Option<u64> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ignored_mask_is_read_from_proc_status() {
        let status = "Name:\thippius\nSigBlk:\t0000000000000000\nSigIgn:\t0000000000000002\n";
        let mask = sig_ign(status).unwrap();
        assert!(is_set(mask, SIGINT));
        assert!(!is_set(mask, SIGTERM));
        assert_eq!(sig_ign("Name:\thippius\n"), None);
        assert_eq!(sig_ign("SigIgn:\tzz\n"), None);
    }
}
