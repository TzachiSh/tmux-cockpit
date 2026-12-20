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
//! macro comes back. A failed terminal restore goes through it too: `backend::restore` writes the
//! first failure of its steps, for every screen, and tui/clippy.toml refuses the ratatui functions
//! that print one with eprintln or set a hook that does (#2170, #2181).
//! A failed cursor show goes through it too: `WideCellBackend::show_cursor` writes the error and
//! returns `Ok`, so ratatui-core's `Terminal` drop never prints it with that macro (#2176).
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

/// `b` on stdout as it is, for bytes that need not be UTF-8: `nested-repos`' NUL-ended paths
/// (#2585). Written and flushed as [`print()`] writes.
pub fn bytes(b: &[u8]) {
    write_then(|s| s.write_all(b));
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
    write_then(|s| s.write_fmt(text));
}

/// [`put()`]'s write, `w` on the locked stdout, then its flush and its ends.
fn write_then(w: impl FnOnce(&mut io::StdoutLock<'static>) -> io::Result<()>) {
    let mut stdout = io::stdout().lock();
    match w(&mut stdout).and_then(|()| stdout.flush()) {
        Ok(()) => {}
        // --json and --rows print with scans still running, and an exit runs no Drop (#2387)
        Err(e) if e.kind() == ErrorKind::BrokenPipe => {
            crate::data::gitsafe::drop_in_flight(crate::data::gitsafe::Caller::Thread);
            std::process::exit(0)
        }
        Err(e) => {
            err_line(format_args!("cockpit-tui: cannot print: {e}"));
            crate::data::gitsafe::drop_in_flight(crate::data::gitsafe::Caller::Thread);
            std::process::exit(1);
        }
    }
}
