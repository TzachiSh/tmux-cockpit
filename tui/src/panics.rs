//! The process's one panic hook (#2119). The release profile unwinds, so that the hook dispatcher
//! catches a plugin's panic: it runs each plugin's `on` through [`in_plugin`]. Every other panic
//! ends the process by SIGABRT, as `panic = "abort"` ended it: [`install`]'s hook runs the cleanups
//! given to [`on_panic`], newest first, then the hook before it, std's default, which prints the
//! message, then [`std::process::abort`]. A screen that takes the terminal gives its restore to
//! [`on_panic`] (`backend::init`, `pick::open_screen`, `Push::start`) and sets no hook of its own:
//! between a `take_hook` and a `set_hook` std's default hook is in, and a panic on another thread
//! there would end that thread alone (#2125). So a panic outside a plugin, on any thread, restores,
//! prints and dies, in that order, and outside a plugin's own frames no unwind reaches a `Drop`.
//! [`catch_signals`] is how a process catches a signal that is to end it in its own time.
use std::cell::Cell;
use std::panic::UnwindSafe;
use std::sync::{Mutex, PoisonError};

/// One cleanup the hook runs before the message.
type Cleanup = Box<dyn Fn() + Send>;

/// The cleanups, oldest first. [`on_panic`] adds one and nothing takes one out, so each stays for
/// the process's life, as a hook set over another did. The hook runs them under this lock, and
/// three rules of std 1.88 keep that safe:
///
/// - Re-entry. On a thread that already holds it, `lock` "will not return on the second call (it
///   might panic or deadlock, for example)"
///   ([Mutex::lock](https://doc.rust-lang.org/1.88.0/std/sync/struct.Mutex.html#method.lock)), so
///   nothing may panic while the lock is held. [`on_panic`] holds it for one `Vec::push` of a box
///   made before it, and a push that finds no memory does not unwind: the default is to "print a
///   message to standard error and abort the process"
///   ([handle_alloc_error](https://doc.rust-lang.org/1.88.0/std/alloc/fn.handle_alloc_error.html)).
/// - A cleanup's own panic. std does not run the hook again for it: a panic while the hook runs
///   prints "thread panicked while processing panic. aborting." and aborts
///   ([panicking.rs:801-822](https://doc.rust-lang.org/1.88.0/src/std/panicking.rs.html#801-822)).
///   The process still dies by SIGABRT, and the later cleanups and the message are skipped.
/// - Poisoning. "a mutex is considered poisoned whenever a thread panics while holding the mutex"
///   ([Mutex](https://doc.rust-lang.org/1.88.0/std/sync/struct.Mutex.html)), and a guard poisons
///   on its drop only when a panic began after it was taken
///   ([poison.rs:125 and :133](https://doc.rust-lang.org/1.88.0/src/std/sync/poison.rs.html#125)).
///   The hook takes its guard while its thread panics, and never drops it, as the process aborts.
///   On a plugin's panic it returns before it takes the lock. [`on_panic`]'s guard sees no panic,
///   as above. So the lock is never poisoned. Each lock still reads through
///   [`PoisonError::into_inner`], as std reads its own hook lock on the panic path
///   ([panicking.rs:824](https://doc.rust-lang.org/1.88.0/src/std/panicking.rs.html#824)). That
///   reads this same list, never a second one.
static CLEANUPS: Mutex<Vec<Cleanup>> = Mutex::new(Vec::new());

thread_local! {
    /// Whether this thread runs a plugin inside [`in_plugin`]. A thread the plugin spawns has its
    /// own flag, never set, so a panic there aborts.
    static IN_PLUGIN: Cell<bool> = const { Cell::new(false) };
    /// The caught panic's place, `file:line:col`, from the hook to [`in_plugin`].
    static AT: Cell<Option<String>> = const { Cell::new(None) };
}

/// Sets the process's panic hook. A panic inside [`in_plugin`] leaves its place for the
/// dispatcher's fault, and the hook returns, so the unwind reaches the catch. Every other panic
/// runs the cleanups, newest first, then the hook before it, then [`std::process::abort`]. main
/// calls it first, before any thread starts.
pub fn install() {
    let message = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A flag that cannot be read counts as outside a plugin, so the panic aborts.
        if IN_PLUGIN.try_with(Cell::get) == Ok(true) {
            let at = info.location().map(ToString::to_string);
            // AT holds a String, so the thread's exit destroys it. From then on every plugin call
            // on that thread aborts, panic or not: in_plugin's AT.take() is with(Cell::take) (std
            // 1.88 library/std/src/thread/local.rs:442), which panics on a destroyed key (:279-281)
            // with the flag clear. A plugin that panics there aborts here first, with its message.
            if AT.try_with(|a| a.set(at)).is_ok() {
                return;
            }
        }
        let cleanups = CLEANUPS.lock().unwrap_or_else(PoisonError::into_inner);
        for f in cleanups.iter().rev() {
            f();
        }
        // abort runs no Drop: the scans' scratch dirs go here (#2387)
        crate::data::gitsafe::drop_in_flight(crate::data::gitsafe::Caller::Thread);
        message(info);
        std::process::abort();
    }));
}

/// Puts SIGCHLD back to its default, so a wait for a child this process starts can reap it
/// (#2459). An ignored disposition survives exec: "During an execve(2), the dispositions of
/// handled signals are reset to the default; the dispositions of ignored signals are left
/// unchanged" (signal(7)), as POSIX asks of exec ("Signals set to be ignored by the calling process
/// image shall be set to be ignored by the new process image"). With SIGCHLD ignored, children
/// "do not become zombies" and every wait fails with ECHILD (waitpid(2), NOTES), so a parent that
/// ignores it would break each wait here. main calls it second, before any child starts, and the
/// children it starts inherit the default too.
pub fn sigchld_default() {
    // SAFETY: SIG_DFL is a disposition signal takes; no handler runs.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
}

/// Sets `handler` for each signal of `sigs` by sigaction, with an empty mask and no flags: the one
/// way the poller (#2219) and the login window (#1817) catch a signal. With no SA_RESTART, a call
/// blocked as one comes, such as ppoll or waitid, returns EINTR, so the caller sees it. exec puts a
/// caught signal back to its default in a child, where SIG_IGN would stay. `handler` runs in signal
/// context, so it only stores an atomic or makes another async-signal-safe call.
pub(crate) fn catch_signals(sigs: &[libc::c_int], handler: extern "C" fn(libc::c_int)) {
    for &s in sigs {
        // SAFETY: a zeroed sigaction has no flags and no mask; sigemptyset and sigaction write
        // only into it and the process's table. The handler's own safety is its caller's, above.
        unsafe {
            let mut a: libc::sigaction = std::mem::zeroed();
            a.sa_sigaction = handler as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut a.sa_mask);
            libc::sigaction(s, &a, std::ptr::null_mut());
        }
    }
}

/// Gives `f` to the hook, which runs it on a panic on any thread, before the message. The newest
/// runs first, so the terminal restore of a screen opened after `Push::start` runs before the
/// board's channel cleanup, the order #2119 gives.
pub fn on_panic(f: impl Fn() + Send + 'static) {
    let f: Cleanup = Box::new(f);
    CLEANUPS.lock().unwrap_or_else(PoisonError::into_inner).push(f);
}

/// Runs `f`, a plugin's call, under the one catch in tui/src. A panic in `f` is `Err`, with its
/// place, or `None` for an unwind that ran no hook. It takes the place after each call, so no
/// place outlives the call it came from. The flag is set around `f` alone, so a panic in the
/// dispatcher around it, or on a thread `f` spawns, still aborts. By std 1.88:
///
/// - The hook runs first: "If a custom panic hook has been set, it will be invoked before the panic
///   is caught, before unwinding"
///   ([catch_unwind](https://doc.rust-lang.org/1.88.0/std/panic/fn.catch_unwind.html)). The hook
///   returns for a plugin, and the unwind reaches the catch.
/// - `resume_unwind` "Triggers a panic without invoking the panic hook"
///   ([resume_unwind](https://doc.rust-lang.org/1.88.0/std/panic/fn.resume_unwind.html)), hence
///   the `None`.
/// - A panic that cannot unwind, such as a `Drop` that panics while the plugin unwinds, still
///   aborts: std prints "thread caused non-unwinding panic. aborting."
///   ([panicking.rs:850-855](https://doc.rust-lang.org/1.88.0/src/std/panicking.rs.html#850-855)).
/// - The payload drops after the flag is clear, as dropping it "may in turn panic!"
///   (catch_unwind), and that panic aborts.
/// - `f` is `UnwindSafe` with no `AssertUnwindSafe`: a plugin is `RefUnwindSafe`, so it holds no
///   `Cell` a caught panic could leave half written.
pub(crate) fn in_plugin<R>(f: impl FnOnce() -> R + UnwindSafe) -> Result<R, Option<String>> {
    IN_PLUGIN.set(true);
    let r = std::panic::catch_unwind(f);
    IN_PLUGIN.set(false);
    let at = AT.take();
    r.map_err(|_| at)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, ExitStatus, Stdio};

    fn worker() {
        panic!("zz worker");
    }

    /// The pty of `tty`, `raw` and `open`, one set-up for the three. openpty makes it 24 by 80, and
    /// TIOCSCTTY makes it the controlling terminal of this session leader, which `run`'s setsid leaves
    /// with none. The `open` argument runs then, with the slave's fd. With `detach`, TIOCNOTTY gives
    /// the terminal up again and sends SIGHUP to the foreground group (man 2const TIOCSCTTY). The pty
    /// stays open, but with no controlling terminal an open of /dev/tty fails with ENXIO. Both fds
    /// stay open for the process's life. A step that fails exits 4. Before any of it, an alarm bounds
    /// the child: its SIGALRM ends a child stuck on the pty after 60 s, whose row is then red on that
    /// status, where `run`'s wait would hold the suite until the CI job's 30 minutes ran out (man 2
    /// alarm). The alarm stays with this process, as a process it forks does not inherit one.
    fn on_pty<T>(open: impl FnOnce(libc::c_int) -> T, detach: bool) -> T {
        // SAFETY: alarm only arms this process's own timer.
        unsafe { libc::alarm(60) };
        let (mut master, mut slave) = (0, 0);
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty writes two fds and reads the size; the null name and termios are allowed.
        // TIOCSCTTY reads its int argument.
        let taken = unsafe {
            libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) == 0
                && libc::ioctl(slave, libc::TIOCSCTTY, 0) == 0
        };
        if !taken {
            std::process::exit(4);
        }
        let opened = open(slave);
        // SAFETY: TIOCNOTTY takes no argument, on an fd of this session's terminal.
        if detach && unsafe { libc::ioctl(slave, libc::TIOCNOTTY) } != 0 {
            std::process::exit(4);
        }
        opened
    }

    /// The mode of the terminal on `fd`, as `raw` and `open` write it: `zz cooked` with canonical
    /// input on, `zz raw` with it off.
    fn pty_mode(fd: libc::c_int) -> &'static str {
        // SAFETY: termios is plain integers, so all zeroes is a value of it.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: tcgetattr writes the terminal's settings into t, which it may borrow.
        match unsafe { libc::tcgetattr(fd, &mut t) } {
            0 if (t.c_lflag & libc::ICANON) != 0 => "zz cooked",
            0 => "zz raw",
            _ => "zz no termios",
        }
    }

    /// The test `child` of this binary run again with `PANICS_CHILD` set to `how`, in a session of
    /// its own and with no core file: its exit status, stdout and stderr.
    pub(crate) fn run(child: &str, how: &str) -> (ExitStatus, String, String) {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", child, "--test-threads=1", "--nocapture"])
            .env("PANICS_CHILD", how)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: setsid and setrlimit are async-signal-safe, and setrlimit reads one struct. With
        // no controlling terminal, `screen` cannot take a real one. No core file for an abort that
        // is meant.
        unsafe {
            c.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
                Ok(())
            })
        };
        let o = c.output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status, text(&o.stdout), text(&o.stderr))
    }
}
