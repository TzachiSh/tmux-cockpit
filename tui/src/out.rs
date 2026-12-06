//! Every line that a print macro used to print goes through here (#2156, #2165). std's print
//! macros panic when their write fails, and the panic hook turns that panic into SIGABRT and a core
//! file, as `cockpit-tui --json | head -1` met once head had gone.
//!
//! A stdout line goes through [`line()`] or [`print()`]. std ignores SIGPIPE before main, so a
//! write to a pipe with no reader fails with `BrokenPipe` and ends nothing by itself. Here it ends
//! the process with exit 0 and no line, as ripgrep and bat end. Any other failed write ends it with
//! exit 1 and `cockpit-tui: cannot print: <error>` on stderr. The verbs that write stdout
//! themselves (pick, files, branch, resume, `accounts dirs`, msg, layout, hook) keep their own
//! writes and exits (#2164).
//!
//! A stderr line goes through [`err_line()`], which drops a failed write: the line is lost and the
//! exit code stays. lib.rs and main.rs deny clippy's `print_stdout` and `print_stderr`, so no print
//! macro comes back. One stderr write is not this crate's: `ratatui::restore()` prints a failed
//! restore with std's eprintln macro, so a restore that fails on a failed stderr still ends the
//! process by SIGABRT (#2170). It is called in `backend::restore`, at the board's exit in
//! `board::run`, at the info screen's exit in `info::main`, and on the terminal's hangup thread:
//! `info::main` passes it to `backend::exit_on_hangup`, which runs it there before it exits.
use std::fmt::{self, Display};
use std::io::{self, ErrorKind, Write};

/// `text` and a newline on stdout, in place of std's println macro.
pub fn line(text: impl Display) {
    put(format_args!("{text}\n"));
}

/// `text` on stdout as it is, with no newline, in place of std's print macro: a prompt, or a text
/// that ends in its own newline.
pub fn print(text: impl Display) {
    put(format_args!("{text}"));
}

/// `text` and a newline on stderr, in place of std's eprintln macro. A failed write is dropped: the
/// line is lost and the caller goes on to its own exit code, where std's macro panics and the panic
/// hook turns that panic into SIGABRT. stderr is not buffered, so there is nothing to flush, and
/// `writeln!` on it holds the stderr lock for the whole line, as std's macro does.
pub fn err_line(text: impl Display) {
    let _ = writeln!(io::stderr(), "{text}");
}

/// Writes `text` on the locked stdout and flushes it, so a failed write shows here and not at the
/// exit, where std drops the error. A reader that has gone ends the process with exit 0 and no
/// line. Any other error ends it with exit 1 after the line that says why, through [`err_line()`].
fn put(text: fmt::Arguments<'_>) {
    let mut stdout = io::stdout().lock();
    match stdout.write_fmt(text).and_then(|()| stdout.flush()) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => {
            err_line(format_args!("cockpit-tui: cannot print: {e}"));
            std::process::exit(1);
        }
    }
}
