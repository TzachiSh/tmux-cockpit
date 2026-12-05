//! Every stdout line that a print macro used to print goes through [`line()`] or [`print()`]
//! (#2156). std's println macro panics when its write fails, and the panic hook turns that panic
//! into SIGABRT and a core file, as `cockpit-tui --json | head -1` met once head had gone. std
//! ignores SIGPIPE before main, so a write to a pipe with no reader fails with `BrokenPipe` and
//! ends nothing by itself. Here it ends the process with exit 0 and no line, as ripgrep and bat
//! end. Any other failed write ends it with exit 1 and `cockpit-tui: cannot print: <error>` on
//! stderr. lib.rs and main.rs deny clippy's `print_stdout`, so no print macro comes back. The
//! verbs that write stdout themselves (pick, files, branch, resume, `accounts dirs`, msg, layout,
//! hook) keep their own writes and exits (#2164).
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

/// Writes `text` on the locked stdout and flushes it, so a failed write shows here and not at the
/// exit, where std drops the error. A reader that has gone ends the process with exit 0 and no
/// line. Any other error ends it with exit 1 after the line that says why, written by `writeln!`
/// with its result dropped, as msg's exit code writes its line: `eprintln!` panics when stderr
/// fails too, and that panic would abort.
fn put(text: fmt::Arguments<'_>) {
    let mut stdout = io::stdout().lock();
    match stdout.write_fmt(text).and_then(|()| stdout.flush()) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => {
            let _ = writeln!(io::stderr(), "cockpit-tui: cannot print: {e}");
            std::process::exit(1);
        }
    }
}
