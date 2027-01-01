//! Our backend over ratatui-crossterm's. It works around 0.1.2 misplacing cells after a VS16 emoji
//! (ratatui#2721), and its cursor show writes its own failure, so ratatui-core's `Terminal` drop
//! never prints one (#2176). Once a newer crate ships, `draw` goes back to forwarding, and the
//! backend, `init` and `restore` stay. See docs/contributing/tui-code.md, "The VS16 backend
//! shim". [`secret_line`] reads a secret from a terminal with echo off (#1817), and [`shown_line`] an
//! answer that is drawn as it is typed.
use crossterm::cursor::Show;
use crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, MouseEventKind};
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use crossterm::{execute, queue};
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use std::io::{self, Stdout, Write, stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

pub struct WideCellBackend<W: Write> {
    inner: CrosstermBackend<W>,
}

impl<W: Write> WideCellBackend<W> {
    pub fn new(writer: W) -> Self {
        Self {
            inner: CrosstermBackend::new(writer),
        }
    }
}

fn cell_width(cell: &Cell) -> u16 {
    u16::try_from(cell.symbol().width()).unwrap_or(u16::MAX)
}

fn has_vs16(cell: &Cell) -> bool {
    cell.symbol().contains('\u{FE0F}')
}

impl<W: Write> Write for WideCellBackend<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Write::flush(&mut self.inner)
    }
}

impl<W: Write> Backend for WideCellBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut batch: Vec<(u16, u16, &'a Cell)> = Vec::new();
        let mut cover: Option<(u16, u16)> = None;

        for (x, y, cell) in content {
            if let Some((cy, cx_end)) = cover.take()
                && y == cy
                && x < cx_end
                && !batch.is_empty()
            {
                self.inner.draw(batch.drain(..))?;
            }
            let w = cell_width(cell);
            if w > 1 && has_vs16(cell) {
                cover = Some((y, x.saturating_add(w)));
            }
            batch.push((x, y, cell));
        }
        if !batch.is_empty() {
            self.inner.draw(batch.drain(..))?;
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor()
    }

    /// Shows the cursor. A failed write is one line on stderr through [`crate::out::err_line`],
    /// which drops a failed write, and the call returns `Ok` all the same (#2176). ratatui-core's
    /// `Terminal` clears its `hidden_cursor` flag only on `Ok`, and its drop shows a hidden cursor
    /// and prints an error from here with std's eprintln macro, which panics on a failed stderr,
    /// where the panic hook aborts. With `Ok` the flag is cleared, so the drop's eprintln never
    /// runs, and the error is printed once, through `err_line`.
    fn show_cursor(&mut self) -> io::Result<()> {
        if let Err(e) = self.inner.show_cursor() {
            crate::out::err_line(format_args!("cockpit-tui: cannot show the cursor: {e}"));
        }
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> io::Result<()> {
        self.inner.set_cursor_position(p)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear()
    }

    fn clear_region(&mut self, t: ClearType) -> io::Result<()> {
        self.inner.clear_region(t)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.inner)
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.inner.append_lines(n)
    }
}

/// Raw mode and the alternate screen on our backend, in place of ratatui's own init, whose panic
/// hook tui/clippy.toml refuses (#2170). Its first step gives [`restore`] to the panic hook
/// ([`crate::panics::on_panic`]), so a panic on any thread restores the terminal before the
/// message and the abort: no unwind reaches a Drop, hence no Drop guard. `paste` turns on
/// bracketed paste, so a paste arrives as one event, not as keys. `mouse` turns on [`mouse`]
/// capture, which every [`restore`] turns off again. A step that fails once raw mode is on runs the
/// same restore before init returns its error, so no caller's error arm restores the terminal
/// (#2188). A failed raw mode restores nothing, as crossterm then stores no mode to put back.
pub fn init(paste: bool, mouse_on: bool) -> io::Result<Terminal<WideCellBackend<Stdout>>> {
    let undo = move || restore(Screen::Stdout, paste);
    crate::panics::on_panic(undo);
    enable_raw_mode()?;
    enter(paste, mouse_on).inspect_err(|_| undo())
}

/// [`init`]'s steps once raw mode is on: the alternate screen, the modes asked for, and the
/// terminal, whose size query can fail too.
fn enter(paste: bool, mouse_on: bool) -> io::Result<Terminal<WideCellBackend<Stdout>>> {
    execute!(stdout(), EnterAlternateScreen)?;
    if paste {
        execute!(stdout(), EnableBracketedPaste)?;
    }
    if mouse_on {
        mouse(true)?;
    }
    Terminal::new(WideCellBackend::new(stdout()))
}

/// Press, release, the wheel and a move with a button held, SGR-encoded. tmux gives a program
/// no drag under ?1000h (#3017). Not crossterm's own capture command: its ?1003h reports every
/// pointer move, a wakeup and a redraw each.
pub const MOUSE_ON: &str = "\x1b[?1002h\x1b[?1006h";
/// Also clears the modes crossterm's capture sets, whoever set them.
pub const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
static MOUSE: AtomicBool = AtomicBool::new(false);

/// Mouse capture on or off; a no-op when it already is. Set-mode sequences
/// only: no query, so no reply for crossterm #1104 to wedge on.
pub fn mouse(on: bool) -> io::Result<()> {
    if MOUSE.swap(on, Ordering::SeqCst) == on {
        return Ok(());
    }
    let mut o = stdout();
    o.write_all(if on { MOUSE_ON } else { MOUSE_OFF }.as_bytes())?;
    o.flush()
}

/// The OSC 52 sequence that puts `text` on the terminal's clipboard. BEL ends
/// it: Termux takes it, and it is one byte shorter than ST.
fn osc52(text: &str) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("\x1b]52;c;");
    for c in text.as_bytes().chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= c.len() {
                B64[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out.push('\x07');
    out
}

/// Copies `text`, and the note that says so of `what`: the one way anything here is copied (#3012).
/// tmux takes it in a buffer and hands it to the terminal of `COCKPIT_CLIENT`, the client the
/// launcher was given. Outside tmux it is OSC 52. No terminal answers, so no note says that one took it.
pub fn copy(text: &str, what: &str) -> Result<String, String> {
    let set = |v: &str| std::env::var(v).ok().filter(|v| !v.is_empty());
    let refused = |e: String| format!("not copied: {e}");
    if set("TMUX").is_none() {
        let mut o = stdout();
        let wrote = o.write_all(osc52(text).as_bytes()).and_then(|()| o.flush());
        return match wrote {
            Ok(()) => Ok(format!("sent {what} to the terminal, which does not say if it took it")),
            Err(e) => Err(refused(e.to_string())),
        };
    }
    match crate::data::tmux_copy(text, set("COCKPIT_CLIENT").as_deref()) {
        Ok(true) => Ok(format!("copied {what} to tmux; your terminal may take it too")),
        Ok(false) => Ok(format!("copied {what} to tmux only: the terminal this was opened from is gone")),
        // a tmux that gave no answer may still copy, so that is not "not copied"
        Err(e) => Err(e.refused_as(refused)),
    }
}

/// The fd crossterm reads keys from: stdin when it is a tty, else /dev/tty,
/// held open by the returned file. A tty that already hung up fails isatty, so
/// with no /dev/tty either it is stdin still.
fn input_fd() -> (Option<std::fs::File>, libc::c_int) {
    // SAFETY: isatty only inspects the descriptor.
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1
        && let Ok(f) = std::fs::File::open("/dev/tty")
    {
        let fd = std::os::fd::AsRawFd::as_raw_fd(&f);
        return (Some(f), fd);
    }
    (None, libc::STDIN_FILENO)
}

/// Drops every key typed but not yet read. Best effort: no tty, nothing to drop.
pub fn flush_input() {
    let (_keep, fd) = input_fd();
    // SAFETY: tcflush only discards the descriptor's queued input.
    unsafe { libc::tcflush(fd, libc::TCIFLUSH) };
}

/// Whether keys wait to be read, and has crossterm look at them. 0.29 leaves some behind a resize, and
/// all past the first 1024 bytes, and is told of them again only when the next key comes, or when the
/// terminal's settings are set, here to what they are. A system that does not tell it then still gets
/// the right answer.
pub fn wake_unread() -> bool {
    let (_keep, fd) = input_fd();
    let mut p = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one pollfd that lives through the call, which does not block.
    let some = unsafe { libc::poll(&mut p, 1, 0) } == 1 && p.revents & libc::POLLIN != 0;
    if some {
        // SAFETY: termios is plain data, set only to what tcgetattr has just filled in.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut t) == 0 {
                libc::tcsetattr(fd, libc::TCSANOW, &t);
            }
        }
    }
    some
}

/// A mouse button is down, by the last word of the terminal.
static DOWN: AtomicBool = AtomicBool::new(false);
/// How long a screen that ends waits for the button to come up. A release that got lost never comes.
const UP: Duration = Duration::from_secs(1);

/// The terminal's next event. Every screen reads through here, so [`restore`] knows whether a button is down.
pub fn read() -> io::Result<Event> {
    let e = event::read()?;
    match &e {
        Event::Mouse(m) if matches!(m.kind, MouseEventKind::Down(_)) => DOWN.store(true, Ordering::SeqCst),
        Event::Mouse(m) if matches!(m.kind, MouseEventKind::Up(_)) => DOWN.store(false, Ordering::SeqCst),
        // a button let go outside a popup sends no release, and who types has let go
        Event::Key(_) => DOWN.store(false, Ordering::SeqCst),
        _ => {}
    }
    Ok(e)
}

/// Waits until no button is down. A popup or a pane that ends between a press and its release leaves the release to
/// the pane under it, and tmux makes that one the active pane (`MouseUp1Pane` in cockpit.tmux): what is typed next
/// would go there.
fn wait_up() {
    let end = Instant::now() + UP;
    while DOWN.load(Ordering::SeqCst) && Instant::now() < end {
        wake_unread();
        match event::poll(Duration::from_millis(50)) {
            Ok(true) if read().is_err() => return,
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return,
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Watch {
    HungUp,
    /// POLLNVAL: the fd is not one poll(2) can watch, so no watch is possible.
    Unwatchable,
    Failed,
}

/// Blocks until `fd` hangs up. events 0: poll wakes only for POLLHUP, POLLERR or POLLNVAL.
pub fn wait_hangup(fd: libc::c_int) -> Watch {
    let mut p = libc::pollfd { fd, events: 0, revents: 0 };
    loop {
        // SAFETY: one live pollfd on the stack.
        let r = unsafe { libc::poll(&mut p, 1, -1) };
        if r < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Watch::Failed;
        }
        if p.revents & libc::POLLNVAL != 0 {
            return Watch::Unwatchable;
        }
        if p.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return Watch::HungUp;
        }
    }
}

/// Every screen's first look at its terminal, before [`init`]: crossterm caches a failed event-reader
/// init forever, so a run with no terminal would paint a screen that ignores every key. From here on
/// the process runs `cleanup` and exits once the terminal hangs up. That watch starts first, as the
/// look itself never returns on a terminal that has just hung up (#3223).
pub fn open_input(cleanup: fn()) -> io::Result<()> {
    exit_on_hangup(cleanup);
    crossterm::event::poll(std::time::Duration::ZERO).map(drop)
}

/// Exits the process once the terminal hangs up. crossterm 0.29 rereads a hung-up
/// tty forever (EOF and EIO are neither WouldBlock nor EINTR), so the loop never runs again.
/// The fd is picked here, before the thread starts.
fn exit_on_hangup(cleanup: fn()) {
    let (keep, fd) = input_fd();
    std::thread::spawn(move || {
        let _keep = keep;
        match wait_hangup(fd) {
            Watch::HungUp => {}
            w => return crate::data::log(&format!("no hangup watch on the terminal: {w:?}")),
        }
        crate::data::log("the terminal hung up: exiting");
        // no release comes from a terminal that is gone
        DOWN.store(false, Ordering::SeqCst);
        cleanup();
        crate::panel::capture::end_all();
        crate::data::gitsafe::drop_in_flight(crate::data::gitsafe::Caller::Thread);
        // SAFETY: nothing is left to flush to a terminal that is gone.
        unsafe { libc::_exit(0) };
    });
}

/// Where a screen draws: stdout for the screens [`init`] opens, /dev/tty for the ones
/// `pick::open_screen` opens, whose stdout carries the answer.
pub enum Screen {
    Stdout,
    Tty,
}

/// Leaves a screen. The terminal restore of every screen: at its exit, in the panic hook, on a
/// hangup watch and after a failed open. It ends no screen while a mouse button is down ([`wait_up`]),
/// but for a panic, whose other threads may still read. Raw mode goes off first, whatever the writer does. Then on
/// the screen's writer mouse capture goes off, bracketed paste with `paste` (the panel's), the
/// cursor is shown, as the hook and the watches drop no `Terminal`, and the alternate screen is
/// left. The first failure is one line on stderr through [`crate::out::err_line`], which drops a
/// failed write, so it never panics (#2170, #2181, #2188).
pub fn restore(screen: Screen, paste: bool) {
    if !std::thread::panicking() {
        wait_up();
    }
    MOUSE.store(false, Ordering::SeqCst);
    let raw = disable_raw_mode();
    let modes = match screen {
        Screen::Stdout => leave(&mut stdout(), paste),
        Screen::Tty => std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/tty")
            .and_then(|mut t| leave(&mut t, paste)),
    };
    if let Err(e) = raw.and(modes) {
        crate::out::err_line(format_args!("cockpit-tui: cannot restore the terminal: {e}"));
    }
}

/// [`restore`]'s writes on the screen's writer.
fn leave(w: &mut impl Write, paste: bool) -> io::Result<()> {
    w.write_all(MOUSE_OFF.as_bytes())?;
    if paste {
        queue!(w, DisableBracketedPaste)?;
    }
    execute!(w, Show, LeaveAlternateScreen)
}

/// #1817: one line from the terminal on `fd`, read with ECHO, ICANON, ECHONL and ISIG off, as
/// rpassword reads a password (<https://docs.rs/rpassword/latest/src/rpassword/unix.rs.html>), so
/// a secret typed or pasted there is never drawn. Enter ends it, and so does Ctrl-D on an empty
/// line. Backspace drops the last byte. Of a line longer than `cap` bytes it keeps `cap` + 1, for
/// the caller to refuse. A terminal that closes mid-line, its read giving end of file after bytes
/// came, is no Enter: Err, so the caller keeps nothing of it (#2553). The saved settings go back on
/// each return, as [`Saved`] goes, and on a panic, through the cleanup the read gives
/// [`crate::panics::on_panic`]. Ctrl-C reaches the read as a byte while ISIG is off: the settings go
/// back first, then this raises SIGINT, whose default action ends the process, as the key would
/// have. A SIGINT, SIGTERM or SIGHUP sent from outside during the read ends the process with echo
/// still off, as nothing handles it: `stty sane` puts the terminal back. Err says why, and holds no
/// byte read.
pub fn secret_line(fd: libc::c_int, cap: usize) -> Result<Vec<u8>, String> {
    match unechoed(fd, cap)? {
        Some(line) => Ok(line),
        None => {
            // SAFETY: raise sends SIGINT to this process, whose default action ends it.
            unsafe { libc::raise(libc::SIGINT) };
            Err(INTERRUPTED.to_string())
        }
    }
}

/// One line from the terminal on `fd`, drawn as it is typed: the terminal's settings stay as they are,
/// so its own Backspace works, and a Ctrl-D after some letters ends nothing. It keeps `cap` + 1 bytes of a longer line and drops the rest, and gives the
/// Errs of [`secret_line`]. Ctrl-C is a SIGINT here. Its handler, the caller's, makes `stopped` true, and
/// the read ends with [`INTERRUPTED`], as it does when `stopped` is true already.
pub fn shown_line(fd: libc::c_int, cap: usize, stopped: impl Fn() -> bool) -> Result<Vec<u8>, String> {
    let next = || match byte(fd) {
        _ if stopped() => Ok(Some(CTRL_C)),
        got => got,
    };
    let line = if stopped() { None } else { line_of(cap, next)? };
    line.ok_or_else(|| INTERRUPTED.to_string())
}

/// The next byte of `fd`, none at end of file.
fn byte(fd: libc::c_int) -> io::Result<Option<u8>> {
    let mut b = 0u8;
    // SAFETY: read writes at most one byte into `b`.
    match unsafe { libc::read(fd, (&raw mut b).cast(), 1) } {
        1 => Ok(Some(b)),
        0 => Ok(None),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The Err for a Ctrl-C of [`secret_line`], for a caller whose SIGINT handler keeps the process alive, and
/// of [`shown_line`].
pub const INTERRUPTED: &str = "interrupted";

/// The settings of the terminal on `fd` as they were, put back when this goes.
struct Saved {
    fd: libc::c_int,
    termios: libc::termios,
}

impl Drop for Saved {
    fn drop(&mut self) {
        // SAFETY: tcsetattr reads the saved settings, which this owns.
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.termios) };
    }
}

/// [`secret_line`]'s read, with the settings back when it returns: the line, or `None` for Ctrl-C.
/// The bytes come one read(2) at a time, with echo and ICANON off, and [`line_of`] makes the line.
fn unechoed(fd: libc::c_int, cap: usize) -> Result<Option<Vec<u8>>, String> {
    // SAFETY: termios is plain integers, so all zeroes is a value of it.
    let mut was: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr writes the terminal's settings into `was`.
    if unsafe { libc::tcgetattr(fd, &mut was) } != 0 {
        return Err(format!("cannot read the terminal's settings: {}", io::Error::last_os_error()));
    }
    // A panic aborts with no unwind to a Drop, so the hook gets the restore too, as `init` gives
    // its own. It stays for the process's life, as init's does, and puts back what was saved here.
    crate::panics::on_panic(move || {
        // SAFETY: tcsetattr reads the saved settings, a copy this cleanup owns.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &was) };
    });
    let _saved = Saved { fd, termios: was };
    let mut quiet = was;
    quiet.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ECHONL | libc::ISIG);
    quiet.c_cc[libc::VMIN] = 1;
    quiet.c_cc[libc::VTIME] = 0;
    // SAFETY: tcsetattr reads `quiet`.
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) } != 0 {
        return Err(format!("cannot turn echo off: {}", io::Error::last_os_error()));
    }
    line_of(cap, || byte(fd))
}

/// The byte of a Ctrl-C.
const CTRL_C: u8 = 0x03;

/// [`line_of`]'s Err for an input that ends mid-line (#2553), whose bytes are no line the user ended. The
/// terminal hung up, which a closed window can show before the process sees its SIGHUP. In [`shown_line`]
/// it may also be a second Ctrl-D: the first one only hands over what was typed.
const CUT: &str = "the input ended before Enter";

/// The line [`unechoed`] or [`shown_line`] reads, one byte from each call of `next`: `Some` byte,
/// `None` at end of file, or the read's error. An interrupted read is read again. Enter ends the line, and so do
/// Ctrl-D and end of file on an empty one; end of file after bytes is [`CUT`]. Ctrl-C is `None`.
/// Backspace drops the last byte, and past `cap` + 1 bytes the rest of the line is read and dropped.
/// Err holds no byte read.
fn line_of(cap: usize, mut next: impl FnMut() -> io::Result<Option<u8>>) -> Result<Option<Vec<u8>>, String> {
    let mut line = vec![];
    loop {
        let b = match next() {
            Ok(Some(b)) => b,
            Ok(None) if line.is_empty() => break,
            Ok(None) => return Err(CUT.to_string()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("cannot read the input: {e}")),
        };
        match b {
            b'\n' | b'\r' => break,
            CTRL_C => return Ok(None),
            0x04 if line.is_empty() => break,
            0x7f | 0x08 => {
                line.pop();
            }
            // Past the cap the rest of the line is read and dropped, so none of it is left for
            // the shell to read.
            _ if line.len() <= cap => line.push(b),
            _ => {}
        }
    }
    Ok(Some(line))
}
