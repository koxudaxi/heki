//! Everything a command prints. The macros here take the place of the standard library's in the
//! whole crate: those panic when a stream takes no more text (`heki rule --all | head`).
//!
//! The command goes on then, and what it would still print goes nowhere: its exit code says what
//! it found, whoever reads the report, and no fix or baseline stays half written.

use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;
use std::sync::OnceLock;

/// The first error of a write, after which the stream takes no more text.
static STDOUT: OnceLock<io::Error> = OnceLock::new();
static STDERR: OnceLock<io::Error> = OnceLock::new();

struct Stream<W: Write> {
    to: W,
    stopped: &'static OnceLock<io::Error>,
}

impl<W: Write> Stream<W> {
    fn unless_stopped(&mut self, write: impl FnOnce(&mut W) -> io::Result<()>) -> io::Result<()> {
        if self.stopped.get().is_none()
            && let Err(e) = write(&mut self.to)
        {
            _ = self.stopped.set(e);
        }
        Ok(())
    }
}

impl<W: Write> Write for Stream<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes).map(|()| bytes.len())
    }

    // The standard streams lose the error of a short write in the default loop over `write`.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.unless_stopped(|to| to.write_all(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.unless_stopped(W::flush)
    }
}

/// What a short write left in the buffer is written while its command still prints: a flush at the
/// end of the process would wait for the lock the language server's own writer may hold.
impl<W: Write> Drop for Stream<W> {
    fn drop(&mut self) {
        _ = self.flush();
    }
}

pub(crate) fn stdout() -> impl Write {
    Stream {
        to: io::stdout().lock(),
        stopped: &STDOUT,
    }
}

pub(crate) fn stderr() -> impl Write {
    Stream {
        to: io::stderr().lock(),
        stopped: &STDERR,
    }
}

/// Whether a stream takes no more text: a command that only ends when it is interrupted ends then.
pub(crate) fn stopped() -> bool {
    STDOUT.get().is_some() || unseen()
}

/// Whether a question on stderr reaches nobody.
pub(crate) fn unseen() -> bool {
    STDERR.get().is_some()
}

/// Print what the parser of the command line answers: the help, the version, or an error.
pub(crate) fn print_answer(answer: &clap::Error) -> ExitCode {
    if let Err(e) = answer.print() {
        _ = STDOUT.set(e);
    }
    drop(stdout());
    ExitCode::from(if answer.use_stderr() { 2 } else { 0 })
}

/// The exit code of a command that ended with `code`. Output that is lost, not left unread by a
/// reader that has gone, is an error (a full disk).
pub(crate) fn end(code: ExitCode) -> ExitCode {
    let errors = [&STDOUT, &STDERR].into_iter().filter_map(OnceLock::get);
    let Some(e) = { errors }.find(|e| e.kind() != ErrorKind::BrokenPipe) else {
        return code;
    };
    _ = writeln!(stderr(), "error: cannot write the output: {e}");
    ExitCode::from(2)
}

pub(crate) fn print(text: std::fmt::Arguments<'_>, mut stream: impl Write) {
    _ = stream.write_fmt(text);
}

macro_rules! print {
    ($($text:tt)*) => {
        $crate::streams::print(format_args!($($text)*), $crate::streams::stdout())
    };
}

macro_rules! println {
    () => { print!("\n") };
    ($($text:tt)*) => { print!("{}\n", format_args!($($text)*)) };
}

macro_rules! eprint {
    ($($text:tt)*) => {
        $crate::streams::print(format_args!($($text)*), $crate::streams::stderr())
    };
}

macro_rules! eprintln {
    () => { eprint!("\n") };
    ($($text:tt)*) => { eprint!("{}\n", format_args!($($text)*)) };
}
