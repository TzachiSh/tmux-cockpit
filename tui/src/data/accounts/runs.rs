//! Who runs on an account's folder, also outside tmux. Two ways: a claude's own environment, and the `sessions/` files that
//! Claude Code keeps in the folder, each only while its pid is still the process that wrote it. A claude in a container, or
//! on another computer that shares the home folder, is seen by neither.
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// A process on the folder.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Runs {
    pub(crate) pid: u32,
    /// The pid of the tmux server and the pane that it was started in, None outside tmux.
    pub(crate) pane: Option<(u32, String)>,
    /// The folder it works in, None when that is not known.
    pub(crate) cwd: Option<PathBuf>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Found {
    /// Each claude: a rename waits until they have ended.
    pub(crate) claudes: Vec<Runs>,
    /// Each shell that would start its next claude on the folder. It is named and hinders nothing.
    pub(crate) shells: Vec<Runs>,
}

const SHELLS: [&str; 8] = ["bash", "zsh", "fish", "sh", "dash", "ksh", "tcsh", "nu"];

fn name(p: &[u8]) -> &str {
    Path::new(OsStr::from_bytes(p))
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
}

/// Whether a process with this program and these words is Claude Code: its own program, or node with its script.
fn is_claude(exe: &[u8], cmd: &[&[u8]]) -> bool {
    let has = |p: &[u8], what: &[u8]| p.windows(what.len()).any(|w| w == what);
    let word = |w: &&[u8]| name(w) == "claude" || has(w, b"/claude-code/");
    name(exe) == "claude" || has(exe, b"/claude/versions/") || cmd.iter().take(2).any(word)
}

/// Field `n` of process `pid`'s stat: 4 is its parent, 22 its start in clock ticks. The name before them can hold spaces and brackets.
fn stat(pid: u32, n: usize) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(n - 3).map(String::from)
}

/// Whether cockpit's own poller started `pid`, a `claude agents` that ends with it.
fn polls(pid: u32) -> bool {
    stat(pid, 4).is_some_and(|parent| crate::poll::alive(&parent))
}

/// Every claude and every shell of this user on `folder`. Err when `/proc` or the folder's `sessions/` cannot be listed, as
/// nobody can say then that nothing runs there.
pub(crate) fn on(folder: &Path) -> Result<Found, String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let want = real(folder);
    // SAFETY: it reads one number of this process.
    let me = unsafe { libc::geteuid() };
    let (mut claudes, mut shells) = (BTreeMap::new(), Vec::new());
    let list = std::fs::read_dir("/proc").map_err(|e| format!("cannot list the running programs: {e}"))?;
    for d in list.flatten() {
        let Some(pid) = d.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let at = |f: &str| d.path().join(f);
        // one that ends meanwhile runs no more
        if !d.metadata().is_ok_and(|m| m.uid() == me) {
            continue;
        }
        let Ok(env) = std::fs::read(at("environ")) else { continue };
        let var = |k: &str| {
            env.split(|b| *b == 0)
                .find_map(|e| e.strip_prefix(k.as_bytes())?.strip_prefix(b"="))
        };
        if var("CLAUDE_CONFIG_DIR").is_none_or(|v| real(Path::new(OsStr::from_bytes(v))) != want) {
            continue;
        }
        let exe = std::fs::read_link(at("exe")).unwrap_or_default();
        let cmd = std::fs::read(at("cmdline")).unwrap_or_default();
        let cmd: Vec<&[u8]> = cmd.split(|b| *b == 0).collect();
        let one = Runs {
            pid,
            pane: var("TMUX").zip(var("TMUX_PANE")).and_then(|(server, pane)| {
                let (server, pane) = (std::str::from_utf8(server).ok()?, std::str::from_utf8(pane).ok()?);
                Some((server.rsplit(',').nth(1)?.parse().ok()?, pane.to_string()))
            }),
            cwd: std::fs::read_link(at("cwd")).ok(),
        };
        let exe = exe.as_os_str().as_bytes();
        if polls(pid) {
            continue;
        }
        if is_claude(exe, &cmd) {
            claudes.insert(pid, one);
        } else if SHELLS.contains(&name(exe)) {
            shells.push(one);
        }
    }
    match std::fs::read_dir(folder.join("sessions")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot list the sessions of the account: {e}")),
        Ok(files) => {
            for f in files.flatten() {
                let Ok(text) = std::fs::read(f.path()) else { continue };
                let Ok(s) = serde_json::from_slice::<serde_json::Value>(&text) else {
                    continue;
                };
                let Some(pid) = s["pid"].as_u64().and_then(|p| u32::try_from(p).ok()) else {
                    continue;
                };
                let wrote = s["procStart"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| s["procStart"].as_u64().map(|n| n.to_string()));
                // a file with no start cannot be told from one of a process before, so its pid counts while it is there
                if stat(pid, 22).is_some_and(|now| wrote.is_none_or(|w| w == now)) {
                    let cwd = s["cwd"].as_str().map(PathBuf::from);
                    claudes.entry(pid).or_insert(Runs { pid, pane: None, cwd });
                }
            }
        }
    }
    Ok(Found {
        claudes: claudes.into_values().collect(),
        shells,
    })
}
