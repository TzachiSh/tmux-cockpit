//! `cockpit-tui accounts token <account>` (#1817): the setup-token that the owner copied from
//! `claude setup-token`, kept in that account's token file, [`token_path`]. `claude setup-token`
//! draws the token on its own screen for a person to copy, and has no flag that prints it anywhere
//! else, so the owner pastes it here. The owner chose this on 2026-12-08, after a parser of the
//! command's screen leaked in three review rounds of #2254:
//! <https://github.com/TzachiSh/tmux-cockpit/issues/1817#issuecomment-7518847166>.
//!
//! On a terminal it asks for the token on stderr and reads one line with echo off
//! (`read_hidden`), and puts the terminal's settings back on every way out, Ctrl-C included.
//! Else it reads stdin to its end, at most [`CAP`] bytes. The input, trimmed, must be one
//! setup-token ([`token_in`]). No byte of the input is ever printed: each refusal is fixed words.
//!
//! The token goes to its file and nowhere else: never argv, the environment, a log or a tmux
//! option. The folder is a private folder ([`own_leaf`](crate::store::own_leaf)), and the file is
//! written 0600 through a temp file renamed into place
//! ([`replace_file`](crate::store::replace_file)). The owner answered that the cockpit may keep one
//! setup-token per pool account in a 0600 file on 2026-12-08:
//! <https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7511011223>.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The most bytes of input read. A setup-token is about 108.
pub const CAP: usize = 4096;
/// What a setup-token starts with: `oat01-`, and `oat02-` too since Claude Code 2.1.332.
const PREFIXES: [&str; 2] = ["sk-ant-oat01-", "sk-ant-oat02-"];
/// Why an input is refused. No refusal holds a byte of the input.
const EMPTY: &str = "the input is empty";
const NOT_ONE: &str = "the input is not one setup-token";
const LONG: &str = "the input is longer than a setup-token can be";

/// A character a token is made of after its prefix: ASCII letters, digits, `_` and `-`.
fn is_piece(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The setup-token that `input` is, trimmed of the whitespace around it: one of `PREFIXES`,
/// then one or more characters of `is_piece`. Each refusal is fixed words.
pub fn token_in(input: &[u8]) -> Result<String, &'static str> {
    let text = std::str::from_utf8(input).map_err(|_| NOT_ONE)?.trim();
    if text.is_empty() {
        return Err(EMPTY);
    }
    match PREFIXES.iter().find_map(|p| text.strip_prefix(p)) {
        Some(body) if !body.is_empty() && body.chars().all(is_piece) => Ok(text.to_string()),
        _ => Err(NOT_ONE),
    }
}

/// How a read from the terminal ended.
enum Typed {
    Line(Vec<u8>),
    /// Ctrl-C, which reaches the read as a byte while ISIG is off.
    Interrupt,
}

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

/// One line from the terminal on `fd`, with ECHO, ICANON, ECHONL and ISIG off, as rpassword reads a
/// password (https://docs.rs/rpassword/latest/src/rpassword/unix.rs.html). Enter ends it, and so
/// does Ctrl-D on an empty line. Backspace drops the last byte. Ctrl-C ends it as
/// [`Typed::Interrupt`], for the caller to raise SIGINT once the settings are back. Every return
/// puts the settings back first, as [`Saved`] goes.
fn read_hidden(fd: libc::c_int) -> Result<Typed, String> {
    // SAFETY: termios is plain integers, so all zeroes is a value of it.
    let mut was: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr writes the terminal's settings into `was`.
    if unsafe { libc::tcgetattr(fd, &mut was) } != 0 {
        return Err(format!("cannot read the terminal's settings: {}", std::io::Error::last_os_error()));
    }
    let _saved = Saved { fd, termios: was };
    let mut quiet = was;
    quiet.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ECHONL | libc::ISIG);
    quiet.c_cc[libc::VMIN] = 1;
    quiet.c_cc[libc::VTIME] = 0;
    // SAFETY: tcsetattr reads `quiet`.
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) } != 0 {
        return Err(format!("cannot turn echo off: {}", std::io::Error::last_os_error()));
    }
    let mut line = vec![];
    loop {
        let mut b = 0u8;
        // SAFETY: read writes at most one byte into `b`.
        match unsafe { libc::read(fd, (&raw mut b).cast(), 1) } {
            1 => {}
            0 => break,
            _ => {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("cannot read the input: {e}"));
            }
        }
        match b {
            b'\n' | b'\r' => break,
            0x03 => return Ok(Typed::Interrupt),
            0x04 if line.is_empty() => break,
            0x7f | 0x08 => {
                line.pop();
            }
            _ if line.len() < CAP => line.push(b),
            _ => return Err(LONG.to_string()),
        }
    }
    Ok(Typed::Line(line))
}

/// What the owner gives on stdin: one line typed or pasted on a terminal, asked for on stderr, or
/// else all of stdin, at most [`CAP`] bytes.
fn input(account: &str) -> Result<Vec<u8>, String> {
    // SAFETY: isatty only asks about fd 0.
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1 {
        let mut all = vec![];
        std::io::stdin()
            .lock()
            .take(CAP as u64 + 1)
            .read_to_end(&mut all)
            .map_err(|e| format!("cannot read the input: {e}"))?;
        return if all.len() > CAP { Err(LONG.to_string()) } else { Ok(all) };
    }
    let _ = write!(std::io::stderr(), "Paste {account}'s setup-token, then press Enter: ");
    let typed = read_hidden(libc::STDIN_FILENO);
    // Enter was not echoed, so this ends the prompt's line.
    crate::out::err_line("");
    match typed? {
        Typed::Line(line) => Ok(line),
        Typed::Interrupt => {
            // SAFETY: raise sends SIGINT to this process, whose default action ends it.
            unsafe { libc::raise(libc::SIGINT) };
            Err("interrupted".to_string())
        }
    }
}

/// Account `account`'s token file: `tmux-cockpit/tokens/<account>` in the config folder of
/// [`xdg_dir`](crate::store::xdg_dir), `XDG_CONFIG_HOME` else `~/.config`. `None` with neither.
pub fn token_path(config_home: Option<&str>, home: Option<&str>, account: &str) -> Option<PathBuf> {
    Some(
        crate::store::xdg_dir(config_home, home, ".config")?
            .join("tmux-cockpit/tokens")
            .join(account),
    )
}

/// `token` as the whole of `path`, a line, in its private folder: made when missing, refused when
/// it is no private folder of this user, and the file written 0600 through `<account>~tmp` beside it.
pub fn place(path: &Path, token: &str) -> Result<(), String> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(format!("{} is no file path", crate::store::shown(path)));
    };
    crate::store::own_leaf(dir, crate::store::euid())?;
    let tmp = dir.join(format!("{}~tmp", name.to_string_lossy()));
    crate::store::replace_file(dir, &tmp, path, format!("{token}\n").as_bytes())
        .map_err(|(p, e)| format!("cannot write {}: {e}", crate::store::shown(&p)))
}

/// `cockpit-tui accounts token <account>`: the token from [`input`], checked by [`token_in`],
/// kept by [`place`] in [`token_path`], and where it went on stdout. Err, with nothing written,
/// for no config folder and for a name that is no account, both before stdin is read, for an input
/// that cannot be read, and for each refusal of [`token_in`] and [`place`].
pub(crate) fn capture(account: &str) -> Result<(), String> {
    let var = |k| std::env::var(k).ok();
    let path = token_path(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), account)
        .ok_or("no config folder: neither XDG_CONFIG_HOME nor HOME is an absolute path")?;
    let listed = crate::data::accounts::read()?.accounts;
    super::account_run(&listed, account)?;
    let token = input(account)
        .and_then(|i| token_in(&i).map_err(str::to_string))
        .map_err(|why| format!("nothing was written: {why}"))?;
    place(&path, &token).map_err(|why| format!("nothing was written: {why}"))?;
    crate::out::line(format_args!(
        "cockpit-tui: accounts: {account}'s token is in {}",
        crate::store::shown(&path)
    ));
    Ok(())
}
