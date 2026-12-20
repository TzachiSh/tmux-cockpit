//! Our backend over ratatui-crossterm's. It works around 0.1.2 misplacing cells after a VS16 emoji
//! (ratatui#2721), and its cursor show writes its own failure, so ratatui-core's `Terminal` drop
//! never prints one (#2176). Once a newer crate ships, `draw` goes back to forwarding, and the
//! backend, `init` and `restore` stay. See docs/contributing/tui-code.md, "The VS16 backend
//! shim". [`secret_line`] reads a secret from a terminal with echo off (#1817).
use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use crossterm::{execute, queue};
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use std::io::{self, Stdout, Write, stdout};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Press, release and the wheel, SGR-encoded. Not crossterm's own capture command:
/// its ?1003h reports every pointer move, a wakeup and a redraw each.
pub const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1006h";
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
/// it: tmux and Termux both take it, and it is one byte shorter than ST.
pub fn osc52(text: &str) -> String {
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

/// Writes [`osc52`] to the terminal; tmux passes it on only under `set-clipboard on`.
pub fn copy(text: &str) -> io::Result<()> {
    let mut o = stdout();
    o.write_all(osc52(text).as_bytes())?;
    o.flush()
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

/// Exits the process once the terminal hangs up. crossterm 0.29 rereads a hung-up
/// tty forever (EOF and EIO are neither WouldBlock nor EINTR), so the loop never runs again.
/// Call it early: the fd is picked here, before the thread starts.
pub fn exit_on_hangup(cleanup: fn()) {
    let (keep, fd) = input_fd();
    std::thread::spawn(move || {
        let _keep = keep;
        match wait_hangup(fd) {
            Watch::HungUp => {}
            w => return crate::data::log(&format!("no hangup watch on the terminal: {w:?}")),
        }
        crate::data::log("the terminal hung up: exiting");
        cleanup();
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
/// hangup watch and after a failed open. Raw mode goes off first, whatever the writer does. Then on
/// the screen's writer mouse capture goes off, bracketed paste with `paste` (the panel's), the
/// cursor is shown, as the hook and the watches drop no `Terminal`, and the alternate screen is
/// left. The first failure is one line on stderr through [`crate::out::err_line`], which drops a
/// failed write, so it never panics (#2170, #2181, #2188).
pub fn restore(screen: Screen, paste: bool) {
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

/// [`secret_line`]'s Err for a Ctrl-C, for a caller whose SIGINT handler keeps the process alive.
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
    line_of(cap, || {
        let mut b = 0u8;
        // SAFETY: read writes at most one byte into `b`.
        match unsafe { libc::read(fd, (&raw mut b).cast(), 1) } {
            1 => Ok(Some(b)),
            0 => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    })
}

/// [`line_of`]'s Err for a terminal that closed mid-line (#2553). With ICANON off a read gives end
/// of file only on a terminal that hung up, and a closed window can give it before the process sees
/// its SIGHUP, so the bytes before it are no line the user ended.
const CLOSED: &str = "the terminal closed before Enter";

/// The line [`unechoed`] reads, one byte from each call of `next`: `Some` byte, `None` at end of
/// file, or the read's error. An interrupted read is read again. Enter ends the line, and so do
/// Ctrl-D and end of file on an empty one; end of file after bytes is [`CLOSED`]. Ctrl-C is `None`.
/// Backspace drops the last byte, and past `cap` + 1 bytes the rest of the line is read and dropped.
/// Err holds no byte read.
fn line_of(cap: usize, mut next: impl FnMut() -> io::Result<Option<u8>>) -> Result<Option<Vec<u8>>, String> {
    let mut line = vec![];
    loop {
        let b = match next() {
            Ok(Some(b)) => b,
            Ok(None) if line.is_empty() => break,
            Ok(None) => return Err(CLOSED.to_string()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("cannot read the input: {e}")),
        };
        match b {
            b'\n' | b'\r' => break,
            0x03 => return Ok(None),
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Modifier;
    use std::os::fd::AsRawFd;

    /// The absolute move Crossterm emits for `MoveTo(x, y)`.
    fn move_to(x: u16, y: u16) -> String {
        format!("\x1b[{};{}H", y + 1, x + 1)
    }

    fn render(content: Vec<(u16, u16, Cell)>) -> Vec<u8> {
        let mut sink: Vec<u8> = Vec::new();
        {
            let refs: Vec<(u16, u16, &Cell)> = content.iter().map(|(x, y, c)| (*x, *y, c)).collect();
            let mut b = WideCellBackend::new(&mut sink);
            b.draw(refs.into_iter()).expect("draw into an in-memory writer");
        }
        sink
    }

    fn cell(symbol: &str) -> Cell {
        let mut c = Cell::default();
        c.set_symbol(symbol);
        c
    }

    fn count(hay: &[u8], needle: &str) -> usize {
        let n = needle.as_bytes();
        let (mut i, mut total) = (0, 0);
        while i + n.len() <= hay.len() {
            if &hay[i..i + n.len()] == n {
                total += 1;
                i += n.len();
            } else {
                i += 1;
            }
        }
        total
    }

    fn contains(hay: &[u8], needle: &str) -> bool {
        count(hay, needle) > 0
    }

    #[test]
    fn osc52_is_base64_between_the_introducer_and_bel() {
        assert_eq!(osc52(""), "\x1b]52;c;\x07");
        assert_eq!(osc52("f"), "\x1b]52;c;Zg==\x07");
        assert_eq!(osc52("fo"), "\x1b]52;c;Zm8=\x07");
        assert_eq!(osc52("foo"), "\x1b]52;c;Zm9v\x07");
        assert_eq!(osc52("héllo\n"), "\x1b]52;c;aMOpbGxvCg==\x07");
    }

    #[test]
    fn mouse_off_clears_every_mode_on_turns_on() {
        for m in ["1000", "1006"] {
            assert!(MOUSE_ON.contains(&format!("?{m}h")) && MOUSE_OFF.contains(&format!("?{m}l")));
        }
        assert!(!MOUSE_ON.contains("1003"), "no motion reports");
    }

    #[test]
    fn the_watch_fires_on_a_hangup_and_never_on_an_fd_it_cannot_poll() {
        let mut fds = [0; 2];
        // SAFETY: a fresh pipe; both ends are closed below.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let rd = fds[0];
        let w = std::thread::spawn(move || wait_hangup(rd));
        // SAFETY: the write end is ours; closing it hangs up the read end.
        unsafe { libc::close(fds[1]) };
        assert_eq!(w.join().unwrap(), Watch::HungUp);
        // SAFETY: as above.
        unsafe { libc::close(rd) };
        // far past any open fd, so no parallel test can own it: POLLNVAL
        assert_eq!(wait_hangup(999_999), Watch::Unwatchable);
    }

    #[test]
    fn a_pty_whose_master_closes_hangs_up() {
        let (mut m, mut s) = (0, 0);
        // SAFETY: openpty writes two fds; the null name, termios and size are allowed.
        let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
        assert_eq!(r, 0);
        let w = std::thread::spawn(move || wait_hangup(s));
        // SAFETY: the master is ours.
        unsafe { libc::close(m) };
        assert_eq!(w.join().unwrap(), Watch::HungUp);
        // SAFETY: as above.
        unsafe { libc::close(s) };
    }

    #[test]
    fn vs16_trailing_cell_gets_an_absolute_move_and_keeps_its_style() {
        // ⌨️ (width 2) at x=0 covers x=1, where the changed cell is bold and
        // non-space, so a fabricated Print(" ") would show in the bytes.
        let glyph = "\u{2328}\u{FE0F}";
        let mut z = cell("z");
        z.modifier = Modifier::BOLD;
        let out = render(vec![(0, 0, cell(glyph)), (1, 0, z), (2, 0, cell("x"))]);

        assert!(contains(&out, &move_to(0, 0)), "glyph start needs its own move");
        assert!(contains(&out, glyph), "the glyph must be printed");
        assert_eq!(count(&out, &move_to(1, 0)), 1, "exactly one MoveTo(1,0) for the trailing cell");
        assert!(!contains(&out, &move_to(2, 0)), "x=2 rides the relative advance from x=1");
        assert_eq!(count(&out, "z"), 1, "the real trailing symbol survives, exactly once");
        assert!(contains(&out, "\x1b[1m"), "the trailing cell's bold reaches the wire");
    }

    /// An ordinary wide glyph is already safe: the diff yields x+2, which is
    /// non-contiguous, so the inner backend emits the move by itself.
    #[test]
    fn cjk_is_left_alone_and_nothing_is_dropped() {
        let out = render(vec![(1, 0, cell("中")), (3, 0, cell("x"))]);
        assert!(contains(&out, "中"), "the CJK glyph must be printed");
        assert!(contains(&out, "x"), "the following cell must not be dropped");
        assert!(contains(&out, &move_to(3, 0)), "x+2 is non-contiguous, so it gets a move");
    }

    #[test]
    fn ascii_run_uses_only_the_initial_move() {
        let out = render(vec![(0, 0, cell("a")), (1, 0, cell("b")), (2, 0, cell("c"))]);
        assert!(contains(&out, &move_to(0, 0)), "initial MoveTo(0,0)");
        assert!(!contains(&out, &move_to(1, 0)), "a contiguous run must not re-position");
        assert!(!contains(&out, &move_to(2, 0)), "a contiguous run must not re-position");
    }

    const CHILD: &str = "backend::tests::child";

    /// The child half of the two rows below, run by `crate::panics::tests::run`. With
    /// `PANICS_CHILD` unset it returns, so a plain run passes it. Each mode installs the hook first,
    /// as main does, and draws once on a terminal over this backend whose writer is /dev/null, so
    /// the draw hides the cursor. It then points that writer at /dev/full, and `cursor` points
    /// stderr there too. It drops the terminal, whose drop shows the hidden cursor, and ends with
    /// exit 5, which only a drop that returned reaches. Any other mode fails before the hook is in.
    #[test]
    fn child() {
        let Ok(how) = std::env::var("PANICS_CHILD") else {
            return;
        };
        assert!(["cursor", "cursor-line"].contains(&how.as_str()), "no child mode {how:?}");
        crate::panics::install();
        let null = std::fs::File::options().write(true).open("/dev/null").unwrap();
        let fd = null.as_raw_fd();
        // a fixed area: a full screen asks for the size of a terminal the child does not have
        let fixed = ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 1, 1)),
        };
        let mut term = Terminal::with_options(WideCellBackend::new(null), fixed).unwrap();
        term.draw(|_| {}).unwrap();
        let full = std::fs::File::options().write(true).open("/dev/full").unwrap();
        // SAFETY: dup2 points an fd this process holds open at another one it holds open.
        unsafe {
            libc::dup2(full.as_raw_fd(), fd);
            if how == "cursor" {
                libc::dup2(full.as_raw_fd(), libc::STDERR_FILENO);
            }
        }
        drop(term);
        // SAFETY: _exit ends the process at once and runs nothing of it.
        unsafe { libc::_exit(5) };
    }

    /// #2176: a terminal that hid the cursor, dropped on a writer and a stderr that both fail, ends
    /// with its own exit and no signal. ratatui-core's drop shows the hidden cursor and prints a
    /// failed show with std's eprintln macro, which panics on the full stderr, where the hook
    /// aborts. The backend writes the failure through out::err_line, which drops the line, and
    /// returns Ok, so the drop prints nothing.
    #[test]
    fn a_drawn_terminal_whose_cursor_show_fails_on_a_full_stderr_ends_with_no_signal() {
        let (status, _, _) = crate::panics::tests::run(CHILD, "cursor");
        assert_eq!(status.code(), Some(5), "{status:?}");
    }

    /// #2176: the same with a stderr that takes the write. The failed show is one line, in the
    /// crate's own words, and the drop adds none.
    #[test]
    fn a_drawn_terminal_whose_cursor_show_fails_says_why_on_stderr() {
        let (status, _, err) = crate::panics::tests::run(CHILD, "cursor-line");
        assert_eq!(status.code(), Some(5), "{status:?} {err}");
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.starts_with("cockpit-tui: cannot show the cursor: "), "{err}");
    }

    /// #2553: `line_of`'s reads in turn: each byte of `typed`, then `then`, then end of file.
    fn reads(typed: &[u8], then: Vec<io::Result<Option<u8>>>) -> impl FnMut() -> io::Result<Option<u8>> {
        let mut steps = typed.iter().map(|&b| Ok(Some(b))).chain(then).collect::<Vec<_>>().into_iter();
        move || steps.next().unwrap_or(Ok(None))
    }

    #[test]
    fn a_terminal_closed_mid_line_gives_no_line() {
        let got = line_of(64, reads(b"zzSECRET", vec![Ok(None)]));
        assert_eq!(got, Err(CLOSED.to_string()));
        assert!(!got.unwrap_err().contains("zz"));
    }

    #[test]
    fn a_terminal_closed_before_a_byte_gives_an_empty_line() {
        assert_eq!(line_of(64, reads(b"", vec![Ok(None)])), Ok(Some(vec![])));
    }

    #[test]
    fn enter_ends_the_line() {
        assert_eq!(line_of(64, reads(b"abc\r", vec![])), Ok(Some(b"abc".to_vec())));
        assert_eq!(line_of(64, reads(b"abc\n", vec![])), Ok(Some(b"abc".to_vec())));
    }

    #[test]
    fn an_interrupted_read_is_read_again() {
        let then = vec![Err(io::ErrorKind::Interrupted.into()), Ok(Some(b'c')), Ok(Some(b'\n'))];
        assert_eq!(line_of(64, reads(b"ab", then)), Ok(Some(b"abc".to_vec())));
    }

    #[test]
    fn ctrl_c_gives_no_line() {
        assert_eq!(line_of(64, reads(b"ab\x03", vec![])), Ok(None));
    }
}
