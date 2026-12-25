//! The local store (#1020), each guarantee on a scratch root under TMPDIR, never
//! the developer's state. A row that needs a process-wide setting (umask,
//! RLIMIT_FSIZE) runs in a child of this binary, so it cannot touch the others.
mod fake;

use cockpit_tui::store::{FILE_MAX, Key, LocalStore, PutError, Revision, Store, euid, own_dir, root_from};
use serde_json::json;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

/// A hang guard only a red run pays for: a green call returns at once.
const CAP: Duration = Duration::from_secs(30);
const CHILD: &str = "COCKPIT_STORE_TEST_CHILD";

fn scratch(name: &str) -> fake::Scratch {
    fake::fixed_env();
    fake::Scratch::fresh(std::env::temp_dir().join(format!("store-{name}-{}", std::process::id())))
}

fn key(s: &str) -> Key {
    Key::new(s).unwrap()
}

/// The store one level below the scratch dir, so the store makes its own folder.
fn local(dir: &Path) -> LocalStore {
    LocalStore::new(dir.join("store")).unwrap()
}

/// `f` on a thread of its own; `None` when it has not returned within CAP.
fn bounded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(CAP).ok()
}

/// `path`'s flock, made here so the row does not lean on the put making it. Polled
/// up to CAP: a child another row forks keeps a dropped lock's fd until it execs.
fn hold(path: &Path) -> std::fs::File {
    let f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .unwrap();
    let t0 = std::time::Instant::now();
    // SAFETY: flock on an fd this function owns.
    while unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        assert!(t0.elapsed() < CAP, "no flock on {} within {CAP:?}", path.display());
        std::thread::sleep(Duration::from_millis(5));
    }
    f
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().mode() & 0o777
}

/// This binary again, running only [`child_job`] with `job` on `root`.
fn child(job: &str, root: &Path) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "child_job", "--test-threads=1", "--quiet", "--nocapture"]);
    c.env(CHILD, format!("{job} {}", root.display()));
    c
}

fn told(out: &Output) -> String {
    let (o, e) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    format!("child: {}\nstdout:\n{o}\nstderr:\n{e}", out.status)
}

/// umask 000, and the kernel's SIGXFSZ kill on a write past `bytes`: a writer
/// stopped dead part-way through a write.
fn die_past(bytes: libc::rlim_t) {
    let lim = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    // SAFETY: plain syscalls; this child runs one test on one thread.
    unsafe {
        libc::umask(0);
        libc::signal(libc::SIGXFSZ, libc::SIG_DFL);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &lim), 0);
    }
}

/// 50 puts in a row while another thread forks children that wait 200 ms
/// before their exec; exits 5 if any put found the key busy.
fn forking_puts(s: &LocalStore, k: &Key) {
    use std::os::unix::process::CommandExt;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let forker = std::thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            let mut c = Command::new("true");
            // SAFETY: the hook only sleeps, which is async-signal-safe.
            unsafe {
                c.pre_exec(|| {
                    std::thread::sleep(Duration::from_millis(200));
                    Ok(())
                })
            };
            let _ = c.status();
        }
    });
    let (s, mut rev, mut busy) = (s.clone().with_lock_wait(Duration::from_millis(20)), None, 0);
    for i in 0..50 {
        match s.put_if_revision(k, &json!(i), rev) {
            Ok(r) => rev = Some(r),
            Err(PutError::Busy) => busy += 1,
            Err(e) => panic!("put {i}: {e}"),
        }
    }
    stop.store(true, Ordering::Relaxed);
    forker.join().unwrap();
    eprintln!("busy {busy} of 50");
    std::process::exit(if busy == 0 { 0 } else { 5 });
}

/// `n` threads put against `rev` at once; what each got.
fn race_round(s: &LocalStore, k: &Key, rev: Revision, n: usize) -> Vec<Result<Revision, PutError>> {
    let go = Arc::new(Barrier::new(n));
    let hs: Vec<_> = (0..n)
        .map(|w| {
            let (s, k, go) = (s.clone(), k.clone(), go.clone());
            std::thread::spawn(move || {
                go.wait();
                s.put_if_revision(&k, &json!({ "w": w }), Some(rev))
            })
        })
        .collect();
    hs.into_iter().map(|h| h.join().unwrap()).collect()
}

/// A thread reading `k` until told to stop; how many reads found no value.
fn reader(s: &LocalStore, k: &Key, stop: &Arc<AtomicBool>) -> std::thread::JoinHandle<usize> {
    let (s, k, stop) = (s.clone(), k.clone(), stop.clone());
    std::thread::spawn(move || {
        let torn = AtomicUsize::new(0);
        while !stop.load(Ordering::Relaxed) {
            if s.get(&k).is_none() {
                torn.fetch_add(1, Ordering::Relaxed);
            }
        }
        torn.into_inner()
    })
}

#[test]
fn own_dir_refuses_a_link_a_file_and_a_folder_others_can_enter() {
    let t = scratch("ownno");
    let (link, f, wide) = (t.join("link"), t.join("f"), t.join("wide"));
    let me = std::fs::metadata(&*t).unwrap().uid();
    own_dir(&t.join("real"), me).unwrap();
    let real = Err(format!(
        "{} is not a private folder: it belongs to uid {me}: pick another path",
        t.join("real").display()
    ));
    assert_eq!(own_dir(&t.join("real"), me + 1), real);
    std::os::unix::fs::symlink(t.join("real"), &link).unwrap();
    assert_eq!(
        own_dir(&link, me),
        Err(format!(
            "{} is not a private folder: it is a symbolic link: remove it or pick another path",
            link.display()
        ))
    );
    std::fs::write(&f, "").unwrap();
    assert_eq!(
        own_dir(&f, me),
        Err(format!(
            "{} is not a private folder: it is not a folder: remove it or pick another path",
            f.display()
        ))
    );
    std::fs::create_dir(&wide).unwrap();
    std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        own_dir(&wide, me),
        Err(format!("{} is not a private folder: it has mode 755: chmod 700 it", wide.display()))
    );
    let under = f.join("x");
    assert_eq!(
        own_dir(&under, me),
        Err(format!(
            "cannot make {}: {}",
            under.display(),
            std::io::Error::from_raw_os_error(libc::ENOTDIR)
        ))
    );
}

/// One put of `agent.a` in a store rooted at `root`, an error as its line.
fn put_at(root: &Path) -> Result<Revision, String> {
    let s = LocalStore::new(root).unwrap();
    s.put_if_revision(&key("agent.a"), &json!(1), None).map_err(|e| e.to_string())
}
