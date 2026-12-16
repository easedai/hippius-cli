//! What `hippius sandbox create` prints when SIGINT or SIGTERM ends it once the launch may have
//! been sent (tenet 4): without it, Ctrl-C after the launch left a billed sandbox and printed
//! nothing, not even its id (#228).
//!
//! `hippius` otherwise installs no signal handler. Here one is installed only once the launch is
//! about to go out, so an interrupt before then still ends `hippius` the default way, having
//! sent nothing. After it, the signal prints the failure armed last, its record of what was done
//! on stdout included, and ends `hippius` with the status a shell reports for the signal (130
//! for SIGINT, 143 for SIGTERM), as the default action would.

use std::sync::{Mutex, Once, PoisonError};

use hippius::Error;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::output::{self, Mode};

/// The failure a signal prints, set by [`report_on_signal`].
static REPORT: Mutex<Option<(Mode, Error)>> = Mutex::new(None);

/// Starts the thread that waits for the signals, once.
static WATCH: Once = Once::new();

/// From now on, SIGINT or SIGTERM prints `error` as [`output::failure`] prints it and ends
/// `hippius` with the status a shell reports for that signal. A later call replaces `error`. When
/// the handler cannot be installed, the signals keep their default action, as before.
pub(crate) fn report_on_signal(mode: Mode, error: Error) {
    *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = Some((mode, error));
    WATCH.call_once(|| {
        drop(Signals::new([SIGINT, SIGTERM]).map(|mut signals| {
            std::thread::spawn(move || end(signals.forever().next()));
        }));
    });
}

/// Prints the armed failure and exits as the default action of `signal` would have, `128 +` its
/// number. `None` (the signals were closed, which nothing does) reads as SIGINT.
#[expect(
    clippy::exit,
    reason = "the signal ends the run from this thread while `main` still waits on the launch"
)]
fn end(signal: Option<i32>) {
    let report = REPORT.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((mode, error)) = report {
        output::failure(mode, &error);
    }
    std::process::exit(128 + signal.unwrap_or(SIGINT));
}
