//! The spinner of a slow phase of a command, on stderr: one line, a frame and the phase, drawn
//! in place. It shows only once the phase has run for [`DELAY`], so a fast or cached run never
//! shows it, and only to a person watching a terminal: stderr is a terminal, `CI` is unset, and
//! `TERM` is not `dumb`. It is erased before anything else is printed: when its guard is
//! dropped (the phase ends, an early return, an error) and around every warning and error heki
//! prints ([`hidden`]). It never writes to stdout, so no output format changes.

use std::io::{IsTerminal as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a phase runs before its spinner shows.
const DELAY: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(80);
const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Test hook: the spinner shows at once, whatever stderr is, with its first frame drawn when
/// the phase starts. Not a setting.
const NOW_ENV: &str = "HEKI_PROGRESS_NOW";
/// Back to the start of the line, and erase it.
const ERASE: &str = "\r\x1b[2K";

/// The line of `phase` at the `tick`-th frame: drawn over the one before it.
fn line(tick: usize, phase: &str) -> String {
    format!("\r{} {phase}\x1b[K", FRAMES[tick % FRAMES.len()])
}

/// `count` of `noun`, with the thousands grouped as people read them (`2,867 files`).
pub(crate) fn counted(count: usize, noun: &str) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let plural = if count == 1 { "" } else { "s" };
    format!("{grouped} {noun}{plural}")
}

/// Whether a person watches stderr.
fn watched() -> bool {
    let dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
    std::io::stderr().is_terminal() && std::env::var_os("CI").is_none() && !dumb
}

struct State {
    phase: String,
    /// Whether the line is on the terminal now.
    shown: bool,
}

struct Shared {
    state: Mutex<State>,
    done: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn draw(&self, tick: usize) {
        let mut state = self.state();
        let _ = write!(std::io::stderr(), "{}", line(tick, &state.phase));
        state.shown = true;
    }
}

/// Erase the line of `state` when it shows.
fn erase(state: &mut State) {
    if state.shown {
        let _ = write!(std::io::stderr(), "{ERASE}");
        state.shown = false;
    }
}

/// The spinner on stderr now, which [`hidden`] erases.
static CURRENT: Mutex<Option<Arc<Shared>>> = Mutex::new(None);

fn current() -> MutexGuard<'static, Option<Arc<Shared>>> {
    CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `print`, which writes to stderr, with the spinner's line erased; the spinner draws it
/// again below on its next frame.
pub(crate) fn hidden<R>(print: impl FnOnce() -> R) -> R {
    let shared = current().clone();
    let Some(shared) = shared else {
        return print();
    };
    let mut state = shared.state();
    erase(&mut state);
    print()
}

/// The guard of a phase's spinner: dropping it stops the spinner and erases its line.
pub(crate) struct Spinner {
    running: Option<(Arc<Shared>, JoinHandle<()>)>,
}

impl Spinner {
    /// The spinner of `phase`, shown after [`DELAY`] to a person watching a terminal.
    pub(crate) fn start(phase: impl Into<String>) -> Self {
        let delay = match std::env::var_os(NOW_ENV) {
            Some(_) => Some(Duration::ZERO),
            None => watched().then_some(DELAY),
        };
        match delay {
            Some(delay) => Self::after(phase.into(), delay),
            None => Self { running: None },
        }
    }

    /// The spinner of `phase`, shown after `delay`: at once, with its first frame, when it is
    /// zero.
    fn after(phase: String, delay: Duration) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                phase,
                shown: false,
            }),
            done: AtomicBool::new(false),
        });
        if delay.is_zero() {
            shared.draw(0);
        }
        *current() = Some(Arc::clone(&shared));
        let spinning = Arc::clone(&shared);
        let thread = std::thread::spawn(move || spin(&spinning, delay));
        Self {
            running: Some((shared, thread)),
        }
    }

    /// Say that the phase is now `phase`.
    pub(crate) fn phase(&self, phase: &str) {
        if let Some((shared, _)) = &self.running {
            phase.clone_into(&mut shared.state().phase);
        }
    }
}

/// Draw a frame every [`TICK`] from `delay` on, until the phase ends.
fn spin(shared: &Shared, delay: Duration) {
    let shows_at = Instant::now() + delay;
    let mut tick = 1;
    while !shared.done.load(Ordering::Acquire) {
        if Instant::now() >= shows_at {
            shared.draw(tick);
            tick += 1;
        }
        std::thread::park_timeout(TICK);
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        let Some((shared, thread)) = self.running.take() else {
            return;
        };
        shared.done.store(true, Ordering::Release);
        thread.thread().unpark();
        let _ = thread.join();
        *current() = None;
        erase(&mut shared.state());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_a_frame_and_the_phase_drawn_over_the_last_one() {
        assert_eq!(line(0, "Analyzing 3 files"), "\r⠋ Analyzing 3 files\x1b[K");
        assert_eq!(line(11, "x"), "\r⠙ x\x1b[K");
    }

    #[test]
    fn counts_group_their_thousands() {
        for (count, expected) in [
            (0, "0 files"),
            (1, "1 file"),
            (999, "999 files"),
            (2867, "2,867 files"),
            (1_234_567, "1,234,567 files"),
        ] {
            assert_eq!(counted(count, "file"), expected);
        }
    }

    /// A spinner that runs draws frames and follows its phase; one stopped before its delay
    /// never draws, and leaves nothing to erase.
    #[test]
    fn a_spinner_draws_only_after_its_delay_and_erases_its_line() {
        let shown = Spinner::after("one".to_owned(), Duration::ZERO);
        shown.phase("two");
        std::thread::sleep(TICK * 4);
        let shared = Arc::clone(&shown.running.as_ref().unwrap().0);
        assert_eq!(shared.state().phase, "two");
        assert_eq!(hidden(|| 1), 1);
        drop(shown);
        assert!(!shared.state().shown);
        let early = Spinner::after("never".to_owned(), Duration::from_secs(60));
        let shared = Arc::clone(&early.running.as_ref().unwrap().0);
        drop(early);
        assert!(!shared.state().shown);
        assert!(current().is_none());
        assert_eq!(hidden(|| 2), 2);
    }
}
