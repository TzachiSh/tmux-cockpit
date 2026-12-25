//! #1817: `accounts token` takes the setup-token the owner pastes, with no claude and no real
//! token. The tests run the built binary on a pipe and on a pty this process opens, each with a
//! made-up token, and check that no byte of it reaches stdout, stderr or the terminal.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";

/// A made-up token of 108 characters after `prefix`'s shape, told apart by `tag`.
fn made(prefix: &str, tag: &str) -> String {
    let head = format!("{prefix}zzFAKE{tag}");
    let tail: String = (0..108 - head.len()).map(|i| ALPHA[(i * 7 + tag.len()) % 64] as char).collect();
    head + &tail
}

/// A made-up `oat01-` token.
fn fake(tag: &str) -> String {
    made("sk-ant-oat01-", tag)
}

/// No 12 characters of `token` in a row are in `shown`.
fn hidden(shown: &str, token: &str) -> bool {
    let t: Vec<char> = token.chars().collect();
    t.windows(12).all(|w| !shown.contains(&w.iter().collect::<String>()))
}

/// A fresh folder named after `tag`, with a home that lists account `2`.
fn rig(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cockpit-accounts-token-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("h/.claude-2")).unwrap();
    std::fs::create_dir_all(dir.join("h/.claude")).unwrap();
    dir
}

/// `cockpit-tui accounts token 2` with only `rig`'s home, its config folder and PATH.
fn token_cmd(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.args(["accounts", "token", "2"])
        .env_clear()
        .env("HOME", dir.join("h"))
        .env("XDG_CONFIG_HOME", dir.join("c"))
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: signal is async-signal-safe. A runner that ignores SIGINT must not hide that the
    // binary raises it.
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        })
    };
    c
}

/// Account 2's token file under `dir`.
fn token_file(dir: &Path) -> PathBuf {
    dir.join("c/tmux-cockpit/tokens/2")
}

/// The child's exit, or `None` when it has not ended within 10 s and is killed.
fn wait(child: &mut Child) -> Option<ExitStatus> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(s) = child.try_wait().unwrap() {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// What the child wrote on stdout and on stderr.
fn outputs(child: &mut Child) -> (String, String) {
    let (mut out, mut err) = (String::new(), String::new());
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    (out, err)
}

/// `input` piped to `accounts token 2` in `rig(tag)`: the exit, stdout, stderr and the folder.
fn piped(tag: &str, input: &[u8]) -> (Option<ExitStatus>, String, String, PathBuf) {
    let dir = rig(tag);
    let mut child = token_cmd(&dir).stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(input);
    drop(stdin);
    let status = wait(&mut child);
    let (out, err) = outputs(&mut child);
    (status, out, err, dir)
}

/// The settings of the terminal on `fd`.
fn settings(fd: &impl AsRawFd) -> libc::termios {
    // SAFETY: termios is plain integers, so all zeroes is a value of it.
    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr writes the settings into t.
    assert_eq!(unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut t) }, 0);
    t
}

/// Whether two settings are the same in every flag and control character.
fn same(a: &libc::termios, b: &libc::termios) -> bool {
    (a.c_iflag, a.c_oflag, a.c_cflag, a.c_lflag, a.c_cc) == (b.c_iflag, b.c_oflag, b.c_cflag, b.c_lflag, b.c_cc)
}

/// What `accounts token 2` did with its stdin on a pty, `keys` typed once it has turned canonical
/// input off: its exit, stdout and stderr, what the pty echoed back, whether the settings are as
/// they were before, the bytes it left unread, and the folder.
struct OnTty {
    status: Option<ExitStatus>,
    out: String,
    err: String,
    echoed: Vec<u8>,
    put_back: bool,
    unread: libc::c_int,
    dir: PathBuf,
}

fn on_tty(tag: &str, keys: &[u8]) -> OnTty {
    let dir = rig(tag);
    let (mut m, mut s) = (0, 0);
    // SAFETY: openpty writes two fds; the null name, termios and size are allowed.
    let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
    assert_eq!(r, 0);
    // SAFETY: openpty made both fds, and each is owned once from here.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
    let before = settings(&slave);
    let mut child = token_cmd(&dir).stdin(Stdio::from(slave.try_clone().unwrap())).spawn().unwrap();
    let start = Instant::now();
    while settings(&slave).c_lflag & libc::ICANON != 0 && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: fcntl sets a flag on the master, which is ours.
    unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    // The keys go in as the pty takes them, as the line discipline holds 4096 bytes at most.
    let mut sent = 0;
    while sent < keys.len() && start.elapsed() < Duration::from_secs(20) {
        let rest = &keys[sent..];
        // SAFETY: write reads at most rest.len() bytes of rest.
        let n = unsafe { libc::write(master.as_raw_fd(), rest.as_ptr().cast(), rest.len()) };
        if n > 0 {
            sent += n as usize;
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(sent, keys.len(), "the pty took {sent} of {} bytes", keys.len());
    let status = wait(&mut child);
    let (out, err) = outputs(&mut child);
    let put_back = same(&before, &settings(&slave));
    let mut unread: libc::c_int = 0;
    // SAFETY: FIONREAD writes the count of bytes waiting on the slave into unread.
    assert_eq!(unsafe { libc::ioctl(slave.as_raw_fd(), libc::FIONREAD, &mut unread) }, 0);
    let mut echoed = vec![];
    let mut buf = [0u8; 4096];
    loop {
        // SAFETY: read writes at most buf.len() bytes into buf.
        let n = unsafe { libc::read(master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        echoed.extend_from_slice(&buf[..n as usize]);
    }
    OnTty {
        status,
        out,
        err,
        echoed,
        put_back,
        unread,
        dir,
    }
}

const PROMPT: &str = "Paste 2's setup-token, then press Enter: \n";

/// On a terminal it asks on stderr, reads the pasted token with echo off, so the pty echoes no byte
/// back, keeps it, and puts the terminal's settings back as they were (#1817).
#[test]
fn on_a_terminal_the_token_is_read_with_echo_off_and_the_settings_put_back() {
    let t = fake("tty");
    let r = on_tty("tty", format!("{t}\r").as_bytes());
    let kept = std::fs::read_to_string(token_file(&r.dir)).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&r.dir);
    assert!(r.status.is_some_and(|s| s.success()), "{}", r.err);
    assert_eq!(String::from_utf8_lossy(&r.echoed), "");
    assert!(r.put_back);
    assert_eq!(kept, format!("{t}\n"));
    assert_eq!(r.err, PROMPT);
    assert!(hidden(&r.out, &t));
}
