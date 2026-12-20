//! `cockpit-tui accounts token <account>` (#1817): the setup-token that the owner copied from
//! `claude setup-token`, kept in that account's token file, [`token_path`]. `claude setup-token`
//! draws the token on its own screen for a person to copy, and has no flag that prints it anywhere
//! else, so the owner pastes it here. The owner chose this on 2026-12-08, after a parser of the
//! command's screen leaked in three review rounds of #2254:
//! <https://github.com/TzachiSh/tmux-cockpit/issues/1817#issuecomment-7518847166>.
//!
//! On a terminal it asks for the token on stderr and reads one line with echo off through
//! [`secret_line`](crate::backend::secret_line), which puts the terminal's settings back after
//! Enter, Ctrl-D, Ctrl-C and a panic. Else it reads stdin to its end. It takes at most [`CAP`]
//! bytes. The input, trimmed, must be one setup-token ([`token_in`]). No byte of the input is ever
//! printed: each refusal is fixed words. Add account's window takes its paste through the same
//! flow, [`keep`], after its `claude setup-token` step.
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
const API_KEY: &str = "the input is an API key, not a setup-token";
const SESSION_KEY: &str = "the input is a claude.ai browser session key, not a setup-token";
/// Two keys pasted by mistake for a setup-token, by how they start, each with its own refusal in
/// place of [`NOT_ONE`]: an Anthropic API key, and a claude.ai browser session key.
const WRONG_KINDS: &[(&str, &str)] = &[("sk-ant-api", API_KEY), ("sk-ant-sid", SESSION_KEY)];
const LONG: &str = "the input is longer than a setup-token can be";

/// A character a token is made of after its prefix: ASCII letters, digits, `_` and `-`.
fn is_piece(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The setup-token that `input` is, trimmed of the whitespace around it: one of `PREFIXES`,
/// then one or more characters of `is_piece`. Each refusal is fixed words: one of
/// [`WRONG_KINDS`] for an input that starts as that key does, else [`NOT_ONE`].
pub fn token_in(input: &[u8]) -> Result<String, &'static str> {
    let text = std::str::from_utf8(input).map_err(|_| NOT_ONE)?.trim();
    if text.is_empty() {
        return Err(EMPTY);
    }
    match PREFIXES.iter().find_map(|p| text.strip_prefix(p)) {
        Some(body) if !body.is_empty() && body.chars().all(is_piece) => Ok(text.to_string()),
        _ => Err(WRONG_KINDS
            .iter()
            .find(|(start, _)| text.starts_with(start))
            .map_or(NOT_ONE, |&(_, why)| why)),
    }
}

/// What the owner gives on stdin, at most [`CAP`] bytes: one line typed or pasted on a terminal,
/// asked for on stderr and read with echo off by [`secret_line`](crate::backend::secret_line), or
/// else all of stdin.
fn input(account: &str) -> Result<Vec<u8>, String> {
    // SAFETY: isatty only asks about fd 0.
    let read = if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1 {
        let mut all = vec![];
        std::io::stdin()
            .lock()
            .take(CAP as u64 + 1)
            .read_to_end(&mut all)
            .map_err(|e| format!("cannot read the input: {e}"))?;
        all
    } else {
        let _ = write!(std::io::stderr(), "Paste {account}'s setup-token, then press Enter: ");
        let line = crate::backend::secret_line(libc::STDIN_FILENO, CAP);
        // Enter was not echoed, so this ends the prompt's line.
        crate::out::err_line("");
        line?
    };
    if read.len() > CAP {
        return Err(LONG.to_string());
    }
    Ok(read)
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

/// Account `account`'s token file, [`token_path`] under this process's `XDG_CONFIG_HOME` and `HOME`.
/// Err with neither. [`capture`]'s, and `accounts switch`'s, which hands the path to the account mod
/// (#1817).
pub(crate) fn path_for(account: &str) -> Result<PathBuf, String> {
    let var = |k| std::env::var(k).ok();
    token_path(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), account)
        .ok_or_else(|| "no config folder: neither XDG_CONFIG_HOME nor HOME is an absolute path".to_string())
}

/// Why the account mod would refuse a token file whose stat it could not take.
const MISSING: &str = "the file is missing or not reachable";

/// What [`refusal`] reads of the token file and of its folder: the kind of entry, links not
/// followed, its permission bits, its owner and its size, and for [`kept`]'s sig its inode and
/// mtime.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Meta {
    kind: Kind,
    mode: u32,
    uid: u32,
    size: u64,
    ino: u64,
    mtime: i64,
    mtime_ns: i64,
}

/// The kind of entry [`Meta`] holds, links not followed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    File,
    Dir,
    Link,
    Other,
}

impl Meta {
    fn of(m: &std::fs::Metadata) -> Meta {
        use std::os::unix::fs::MetadataExt;
        let t = m.file_type();
        let kind = if t.is_symlink() {
            Kind::Link
        } else if t.is_file() {
            Kind::File
        } else if t.is_dir() {
            Kind::Dir
        } else {
            Kind::Other
        };
        Meta {
            kind,
            mode: m.mode() & 0o7777,
            uid: m.uid(),
            size: m.size(),
            ino: m.ino(),
            mtime: m.mtime(),
            mtime_ns: m.mtime_nsec(),
        }
    }
}

/// #2334: why a token file of metadata `file` in a folder of metadata `dir` is refused, for user
/// `me`, or `None`. The one rule for it: the switch asks it through [`kept`] before it bills a
/// pane, and the account mod through `accounts kept` ([`kept_main`]) before and after it reads
/// the file. The token is never read here: whether the file holds a setup-token is left to the
/// mod, which refuses it at the pane's next prompt and says so.
fn refusal(file: Meta, dir: Meta, me: u32) -> Option<String> {
    let why = match () {
        _ if file.kind == Kind::Link => "it is a symbolic link".to_string(),
        _ if file.kind != Kind::File => "not a regular file".to_string(),
        _ if file.size == 0 => "the file is empty".to_string(),
        _ if file.mode != 0o600 => format!("file mode {:o}, not 600", file.mode),
        _ if file.uid != me => "the file is not owned by this user".to_string(),
        _ if dir.kind != Kind::Dir => "its folder is a symbolic link or not a folder".to_string(),
        _ if dir.mode != 0o700 => format!("folder mode {:o}, not 700", dir.mode),
        _ if dir.uid != me => "the folder is not owned by this user".to_string(),
        _ => return None,
    };
    Some(why)
}

/// #2334: [`refusal`] of the token file at `path` and its folder, as they are on disk now, links
/// not followed, for this process's user. `Ok` holds the file's sig,
/// `file|<mode>|<owner>|<size>|<inode>|<mtime>.<ns>`, which the mod compares before and after its
/// read, and `Err` why it is refused. A path that is not absolute or holds a control character is
/// [`MISSING`], as is a file or folder that cannot be read.
pub(crate) fn kept(path: &Path) -> Result<String, String> {
    use std::os::unix::ffi::OsStrExt;
    if !path.is_absolute() || path.as_os_str().as_bytes().iter().any(u8::is_ascii_control) {
        return Err(MISSING.to_string());
    }
    let meta = |p: &Path| std::fs::symlink_metadata(p).ok().map(|m| Meta::of(&m));
    let (Some(f), Some(d)) = (meta(path), path.parent().and_then(meta)) else {
        return Err(MISSING.to_string());
    };
    match refusal(f, d, crate::store::euid()) {
        Some(why) => Err(why),
        None => Ok(format!(
            "file|{:o}|{}|{}|{}|{}.{:09}",
            f.mode, f.uid, f.size, f.ino, f.mtime, f.mtime_ns
        )),
    }
}

/// `cockpit-tui accounts kept <file>` (#2334): [`kept`] of `file` on one line of stdout, the
/// sig with exit 0 or why with exit 1. agent-state's token-kept runs it for the account mod. A line
/// that cannot be printed is said on stderr, with exit 1 and nothing on stdout the mod can take.
pub(crate) fn kept_main(file: &str) -> i32 {
    let (line, rc) = match kept(Path::new(file)) {
        Ok(sig) => (sig, 0),
        Err(why) => (why, 1),
    };
    let mut so = std::io::stdout().lock();
    match writeln!(so, "{line}").and_then(|()| so.flush()) {
        Ok(()) => rc,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: accounts: kept: cannot print: {e}"));
            1
        }
    }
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

/// Why [`keep`] wrote nothing. None holds a byte of the input.
#[derive(Debug, PartialEq)]
pub(crate) enum NotKept {
    /// The input was empty, Enter alone.
    Empty,
    /// The input was not one setup-token, and [`token_in`]'s refusal of it.
    NotOne(&'static str),
    /// The input could not be read, was too long, `go` said stop, or [`place`] refused, and why.
    Failed(String),
}

impl std::fmt::Display for NotKept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotKept::Empty => f.write_str(EMPTY),
            NotKept::NotOne(why) => f.write_str(why),
            NotKept::Failed(why) => f.write_str(why),
        }
    }
}

/// One setup-token for `account` into `path`: the token from [`input`], checked by [`token_in`]
/// and kept by [`place`]; the token kept. `go` is asked once the input is read and before
/// anything is written: false writes nothing (#1817). A window closed mid-line ends the read with
/// its Err first (#2553), so `go` guards a paste that Enter ended just before a hangup, a race no
/// row can reach. The one flow of [`capture`] and of Add account's setup-token step.
pub(crate) fn keep(account: &str, path: &Path, go: impl Fn() -> bool) -> Result<String, NotKept> {
    let read = input(account).map_err(NotKept::Failed)?;
    if !go() {
        return Err(NotKept::Failed("the window was closed".into()));
    }
    let token = match token_in(&read) {
        Ok(t) => t,
        Err(EMPTY) => return Err(NotKept::Empty),
        Err(why) => return Err(NotKept::NotOne(why)),
    };
    place(path, &token).map_err(NotKept::Failed)?;
    Ok(token)
}

/// `cockpit-tui accounts token <account>`: [`keep`] into [`token_path`], and where it went on
/// stdout. Err, with nothing written, for no config folder and for a name that is no account, both
/// before stdin is read, and for each refusal of [`keep`].
pub(crate) fn capture(account: &str) -> Result<(), String> {
    let path = path_for(account)?;
    let listed = crate::data::accounts::read()?.accounts;
    super::account_run(&listed, account)?;
    keep(account, &path, || true).map_err(|why| format!("nothing was written: {why}"))?;
    crate::out::line(format_args!(
        "cockpit-tui: accounts: {account}'s token is in {}",
        crate::store::shown(&path)
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u32 = 1000;
    const FILE: Meta = Meta {
        kind: Kind::File,
        mode: 0o600,
        uid: ME,
        size: 108,
        ino: 42,
        mtime: 1_700_000_000,
        mtime_ns: 0,
    };
    const DIR: Meta = Meta {
        kind: Kind::Dir,
        mode: 0o700,
        uid: ME,
        ..FILE
    };

    /// #1817: `input`'s refusal by [`token_in`], checked to hold no byte of the secret part.
    fn refused_without(input: &str) -> &'static str {
        let why = token_in(input.as_bytes()).unwrap_err();
        assert!(!why.contains("zzSECRET"), "{why}");
        why
    }

    #[test]
    fn token_in_names_an_api_key() {
        assert_eq!(refused_without("sk-ant-api03-zzSECRETzz"), API_KEY);
        assert_eq!(refused_without("  sk-ant-api03-zzSECRETzz\n"), API_KEY);
    }

    #[test]
    fn token_in_names_a_browser_session_key() {
        assert_eq!(refused_without("sk-ant-sid01-zzSECRETzz"), SESSION_KEY);
        assert_eq!(refused_without("\tsk-ant-sid01-zzSECRETzz \n"), SESSION_KEY);
    }

    /// Any other input that is no setup-token keeps the one refusal: another prefix, a key with
    /// text before it, a cut prefix, and bytes that are not UTF-8.
    #[test]
    fn token_in_refuses_other_input_as_not_one() {
        for input in [
            "sk-ant-oat03-zzSECRETzz",
            "key: sk-ant-api03-zzSECRETzz",
            "export X=sk-ant-sid01-zzSECRETzz",
            "zzSECRET",
            "sk-ant-ap",
        ] {
            assert_eq!(refused_without(input), NOT_ONE, "{input}");
        }
        assert_eq!(token_in(b"sk-ant-api03-\xff"), Err(NOT_ONE));
    }

    #[test]
    fn refusal_takes_a_private_file_in_a_private_folder() {
        assert_eq!(refusal(FILE, DIR, ME), None);
    }

    #[test]
    fn refusal_names_each_case() {
        let why = |f: Meta, d: Meta| refusal(f, d, ME);
        let cases = [
            (why(Meta { kind: Kind::Link, ..FILE }, DIR), "it is a symbolic link"),
            (why(Meta { kind: Kind::Dir, ..FILE }, DIR), "not a regular file"),
            (why(Meta { kind: Kind::Other, ..FILE }, DIR), "not a regular file"),
            (why(Meta { size: 0, ..FILE }, DIR), "the file is empty"),
            (why(Meta { mode: 0o644, ..FILE }, DIR), "file mode 644, not 600"),
            (why(Meta { mode: 0o4600, ..FILE }, DIR), "file mode 4600, not 600"),
            (why(Meta { mode: 0, ..FILE }, DIR), "file mode 0, not 600"),
            (why(Meta { uid: ME + 1, ..FILE }, DIR), "the file is not owned by this user"),
            (
                why(FILE, Meta { kind: Kind::Link, ..DIR }),
                "its folder is a symbolic link or not a folder",
            ),
            (
                why(FILE, Meta { kind: Kind::File, ..DIR }),
                "its folder is a symbolic link or not a folder",
            ),
            (why(FILE, Meta { mode: 0o750, ..DIR }), "folder mode 750, not 700"),
            (why(FILE, Meta { uid: ME + 1, ..DIR }), "the folder is not owned by this user"),
            // the file's first refusal wins
            (
                why(
                    Meta {
                        size: 0,
                        mode: 0o644,
                        ..FILE
                    },
                    DIR,
                ),
                "the file is empty",
            ),
            (
                why(
                    Meta {
                        mode: 0o644,
                        uid: ME + 1,
                        ..FILE
                    },
                    Meta { mode: 0o755, ..DIR },
                ),
                "file mode 644, not 600",
            ),
            (
                why(
                    FILE,
                    Meta {
                        mode: 0o755,
                        uid: ME + 1,
                        ..DIR
                    },
                ),
                "folder mode 755, not 700",
            ),
        ];
        for (got, want) in cases {
            assert_eq!(got.as_deref(), Some(want));
        }
    }

    /// A private folder under the temp folder, for one test, and its token file `2` holding
    /// `body` at mode 0600.
    fn tokens(name: &str, body: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("cockpit-{name}-{}", std::process::id()));
        let dir = root.join("tokens");
        std::fs::create_dir_all(&dir).unwrap();
        set(&dir, 0o700);
        let file = dir.join("2");
        std::fs::write(&file, body).unwrap();
        set(&file, 0o600);
        (root, file)
    }

    fn set(p: &Path, m: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    }

    #[test]
    fn kept_reads_the_disk() {
        use std::os::unix::fs::MetadataExt;
        let (root, file) = tokens("kept", "x\n");
        let dir = file.parent().unwrap().to_path_buf();
        let m = std::fs::metadata(&file).unwrap();
        let sig = format!(
            "file|600|{}|2|{}|{}.{:09}",
            crate::store::euid(),
            m.ino(),
            m.mtime(),
            m.mtime_nsec()
        );
        assert_eq!(kept(&file), Ok(sig));
        set(&file, 0o644);
        assert_eq!(kept(&file), Err("file mode 644, not 600".to_string()));
        set(&file, 0o600);
        set(&dir, 0o755);
        assert_eq!(kept(&file), Err("folder mode 755, not 700".to_string()));
        set(&dir, 0o700);
        let link = dir.join("3");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(kept(&link), Err("it is a symbolic link".to_string()));
        std::fs::write(&file, "").unwrap();
        assert_eq!(kept(&file), Err("the file is empty".to_string()));
        // a relative path, here one to cargo test's own manifest, and a path with a control
        // character, here to a private file, are refused before they are looked at
        let tab = dir.join("a\tb");
        std::fs::write(&tab, "x\n").unwrap();
        set(&tab, 0o600);
        for p in [dir.join("4"), PathBuf::from("./Cargo.toml"), tab] {
            assert_eq!(kept(&p), Err(MISSING.to_string()), "{}", p.display());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn kept_sig_moves_with_a_rewrite_of_the_same_size() {
        let (root, file) = tokens("kept-sig", "x\n");
        let before = kept(&file).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&file, "y\n").unwrap();
        let after = kept(&file).unwrap();
        assert_ne!(before, after);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
