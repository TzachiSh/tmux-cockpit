// The safe write of a fake command for a test to exec, so a fork cannot make that exec fail
// ETXTBSY. The tests' `fake` module loads it as `mod exec`, and the lib's test modules take
// the same file by `include!` (#2698): a `#[path]` on a mod inside an inline `mod tests` of a
// non-mod.rs file resolves under a `<file>/tests/` folder that does not exist.
//
// A child forked by any thread holds a copy of every fd its parent had open
// until it execs, and the kernel refuses to exec a file that has a writer. A
// fake this process wrote itself is busy for as long as any such child lives.
// A rename does not help: the new name points at the same file, and the
// child's fd still writes to it. So the bytes go to a side file, a `cp` child
// writes the file that runs, and this process never opens that file for writing.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn beside(path: &Path, ext: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

/// `body` as an executable at `path`, replacing whatever was there.
pub fn write_exec(path: &Path, body: &str) {
    let src = beside(path, ".src");
    std::fs::write(&src, body).unwrap();
    copy_exec(&src, path);
    std::fs::remove_file(&src).unwrap();
}

/// A copy of `from` as an executable at `to`, replacing whatever was there: a `cp`
/// child writes it beside `to`, and it is renamed in, so this process never opens
/// the file that runs for writing (#541, #1339).
#[allow(dead_code)]
pub fn copy_exec(from: &Path, to: &Path) {
    let new = beside(to, ".new");
    let st = std::process::Command::new("cp").arg(from).arg(&new).status().unwrap();
    assert!(st.success(), "cp {} {}: {st}", from.display(), new.display());
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A new file under the old name: a fake still running keeps the one it had.
    std::fs::rename(&new, to).unwrap();
}
