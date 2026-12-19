//! #1817: `accounts token` takes the setup-token the owner pastes, with no claude and no real
//! token. The tests run the built binary on a pipe and on a pty this process opens, each with a
//! made-up token, and check that no byte of it reaches stdout, stderr or the terminal.
use cockpit_tui::fleet::accounts_token::{place, token_path};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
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

/// What a refusal of `why` prints: on stderr alone, and no byte of the input.
fn refused(tag: &str, input: &[u8], why: &str) {
    let (status, out, err, dir) = piped(tag, input);
    let file = token_file(&dir).exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(status.and_then(|s| s.code()), Some(1), "{err}");
    assert_eq!(
        (out.as_str(), err.as_str()),
        ("", format!("cockpit-tui: accounts: nothing was written: {why}\n").as_str())
    );
    assert!(!file);
}

/// An `oat01-` and an `oat02-` token from a pipe are kept, trimmed, 0600 in a 0700 folder, with
/// no prompt, and stdout holds only where they went (#1817).
#[test]
fn an_oat01_and_an_oat02_token_from_a_pipe_are_kept_with_no_prompt() {
    for prefix in ["sk-ant-oat01-", "sk-ant-oat02-"] {
        let t = made(prefix, "pipe");
        let (status, out, err, dir) = piped(&prefix[7..12], format!("  {t}\n").as_bytes());
        let file = token_file(&dir);
        let kept = std::fs::read_to_string(&file).unwrap_or_default();
        let modes = [&file, &file.parent().unwrap().to_path_buf()]
            .map(|p| std::fs::metadata(p).map(|m| m.permissions().mode() & 0o777).unwrap_or(0));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.is_some_and(|s| s.success()), "{prefix}: {err}");
        assert_eq!(kept, format!("{t}\n"));
        assert_eq!(modes, [0o600, 0o700]);
        assert_eq!(out, format!("cockpit-tui: accounts: 2's token is in {}\n", file.display()));
        assert_eq!(err, "");
    }
}

/// An input that is not one setup-token, a wrong prefix or text around a token, is refused, and
/// no byte of it is shown (#1817). An API key and a claude.ai browser session key each get their
/// own refusal.
#[test]
fn a_wrong_prefix_or_text_around_a_token_is_refused() {
    let t = fake("cap");
    for (tag, input, why) in [
        ("api", made("sk-ant-api03-", "cap"), "the input is an API key, not a setup-token"),
        (
            "sid",
            made("sk-ant-sid01-", "cap"),
            "the input is a claude.ai browser session key, not a setup-token",
        ),
        ("oat3", made("sk-ant-oat03-", "cap"), "the input is not one setup-token"),
        ("text", format!("token: {t}"), "the input is not one setup-token"),
    ] {
        assert!(hidden(&format!("cockpit-tui: accounts: nothing was written: {why}"), &input));
        refused(tag, input.as_bytes(), why);
    }
}

/// Two tokens are refused, and neither is shown (#1817).
#[test]
fn two_tokens_are_refused() {
    refused(
        "two",
        format!("{}\n{}\n", fake("cap"), fake("cap2nd")).as_bytes(),
        "the input is not one setup-token",
    );
}

/// An empty input, or one of blanks alone, is refused (#1817).
#[test]
fn an_empty_input_is_refused() {
    refused("empty", b"", "the input is empty");
    refused("blank", b" \n\t\n", "the input is empty");
}

/// An input over the cap is refused, a token padded past it too (#1817).
#[test]
fn an_input_over_the_cap_is_refused() {
    let input = format!("{}{}", fake("cap"), " ".repeat(5000));
    refused("long", input.as_bytes(), "the input is longer than a setup-token can be");
}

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

/// Ctrl-C on the terminal puts its settings back, then ends the process by SIGINT, with nothing
/// written and no byte typed shown (#1817). The read is `backend::secret_line`.
#[test]
fn ctrl_c_on_a_terminal_puts_the_settings_back_and_ends_by_sigint() {
    let t = fake("intr");
    let r = on_tty("intr", format!("{}\x03", &t[..40]).as_bytes());
    let file = token_file(&r.dir).exists();
    let _ = std::fs::remove_dir_all(&r.dir);
    assert_eq!(r.status.and_then(|s| s.signal()), Some(libc::SIGINT), "{}", r.err);
    assert!(r.put_back);
    assert_eq!(String::from_utf8_lossy(&r.echoed), "");
    // SIGINT ends it before the newline that ends the prompt's line.
    assert_eq!((r.out.as_str(), r.err.as_str()), ("", PROMPT.trim_end_matches('\n')));
    assert!(!file);
}

/// Ctrl-D on an empty line ends the read as an empty input, which is refused, and the settings
/// are put back (#1817).
#[test]
fn ctrl_d_on_an_empty_line_puts_the_settings_back_and_is_refused() {
    let r = on_tty("eof", b"\x04");
    let file = token_file(&r.dir).exists();
    let _ = std::fs::remove_dir_all(&r.dir);
    assert_eq!(r.status.and_then(|s| s.code()), Some(1), "{}", r.err);
    assert!(r.put_back);
    assert_eq!(
        r.err,
        format!("{PROMPT}cockpit-tui: accounts: nothing was written: the input is empty\n")
    );
    assert_eq!(r.out, "");
    assert!(!file);
}

/// A paste on the terminal longer than the cap is refused, none of it is echoed, and the rest of
/// the line past the cap is read and dropped, so nothing is left for the shell (#1817).
#[test]
fn a_paste_over_the_cap_on_a_terminal_is_refused_and_read_to_its_end() {
    let keys = format!("{}{}\r", fake("long"), "A".repeat(5000));
    let r = on_tty("long-tty", keys.as_bytes());
    let file = token_file(&r.dir).exists();
    let _ = std::fs::remove_dir_all(&r.dir);
    assert_eq!(r.status.and_then(|s| s.code()), Some(1), "{}", r.err);
    assert_eq!(r.unread, 0);
    assert!(r.put_back);
    assert_eq!(r.echoed.len(), 0);
    assert_eq!(
        (r.out.as_str(), r.err.as_str()),
        (
            "",
            format!("{PROMPT}cockpit-tui: accounts: nothing was written: the input is longer than a setup-token can be\n").as_str()
        )
    );
    assert!(!file);
}

/// The child half of `a_panic_during_the_terminal_read_puts_the_settings_back`. With
/// `TOKEN_PANIC_CHILD` unset it returns, so a plain run passes it. Set, it installs the panic hook,
/// opens a pty, gives the hook a cleanup that writes whether the pty's settings are as they were,
/// and reads a line there with `backend::secret_line`. A thread panics once canonical input is
/// off, so the panic comes inside the read. The hook runs its cleanups newest first, so the read's
/// restore runs before the cleanup looks. An alarm ends a child stuck in the read after 20 s.
#[test]
fn a_child_that_panics_inside_the_terminal_read() {
    if std::env::var_os("TOKEN_PANIC_CHILD").is_none() {
        return;
    }
    // SAFETY: alarm only arms this process's own timer.
    unsafe { libc::alarm(20) };
    cockpit_tui::panics::install();
    let (mut m, mut s) = (0, 0);
    // SAFETY: openpty writes two fds; the null name, termios and size are allowed.
    let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
    assert_eq!(r, 0);
    // SAFETY: openpty made both fds, and each is owned once from here, for the process's life.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
    let before = settings(&slave);
    let fd = slave.as_raw_fd();
    cockpit_tui::panics::on_panic(move || {
        // SAFETY: fd is the pty's slave, open until the process ends.
        let now = settings(&unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) });
        let word = if same(&before, &now) { "zz put back" } else { "zz left changed" };
        let _ = writeln!(std::io::stderr(), "{word}");
    });
    std::thread::spawn(move || {
        let start = Instant::now();
        while settings(&slave).c_lflag & libc::ICANON != 0 && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("zz inside the read");
    });
    let _ = cockpit_tui::backend::secret_line(fd, 64);
    drop(master);
    std::process::exit(3);
}

/// A panic inside the terminal read puts the settings back before the process ends by SIGABRT:
/// the read gives its restore to the panic hook, as no unwind reaches its Drop guard (#1817).
#[test]
fn a_panic_during_the_terminal_read_puts_the_settings_back() {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args([
        "--exact",
        "a_child_that_panics_inside_the_terminal_read",
        "--test-threads=1",
        "--nocapture",
    ])
    .env("TOKEN_PANIC_CHILD", "1")
    .stdin(Stdio::null());
    // SAFETY: setrlimit is async-signal-safe and reads one struct: no core file for a meant abort.
    unsafe {
        c.pre_exec(|| {
            libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
            Ok(())
        })
    };
    let o = c.output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.signal(), Some(libc::SIGABRT), "{:?} {err}", o.status);
    assert!(err.contains("zz inside the read"), "{err}");
    assert!(err.contains("zz put back"), "{err}");
}

#[test]
fn a_token_folder_with_group_or_other_bits_is_refused_and_nothing_is_written() {
    let dir = std::env::temp_dir().join(format!("cockpit-accounts-token-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tokens = dir.join("tmux-cockpit/tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o755)).unwrap();
    let file = tokens.join("2");
    let got = place(&file, &fake("cap"));
    let left = std::fs::read_dir(&tokens).unwrap().count();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        Err(format!(
            "{} is not a private folder: it has mode 755: chmod 700 it",
            tokens.display()
        ))
    );
    assert_eq!(left, 0);
}

#[test]
fn the_token_file_is_under_xdg_config_home_else_home_config() {
    let p = |c, h| token_path(c, h, "2").map(|p| p.display().to_string());
    assert_eq!(p(Some("/c"), Some("/h")), Some("/c/tmux-cockpit/tokens/2".to_string()));
    assert_eq!(p(Some("c"), Some("/h")), Some("/h/.config/tmux-cockpit/tokens/2".to_string()));
    assert_eq!(p(None, Some("/h")), Some("/h/.config/tmux-cockpit/tokens/2".to_string()));
    assert_eq!(p(None, Some("h")), None);
}
