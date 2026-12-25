//! What a failed wait says (#2459), on the lib, where no main has put SIGCHLD back to its default.
//! Each test runs this binary again as its own child with SIGCHLD ignored, so the kernel reaps
//! every child it starts and each wait fails with ECHILD (waitpid(2)); no other test thread sees
//! that disposition. The binary's own main resets it (panics::sigchld_default), so a parent that
//! ignores SIGCHLD no longer breaks its waits. No test runs the binary under such a parent.
mod fake;

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// This binary again, for `child` alone, with SIGCHLD ignored and `envs` set.
fn ignored(child: &str, envs: &[(&str, &std::ffi::OsStr)]) -> Output {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", child, "--test-threads=1", "--nocapture"])
        .env("UNWAITED_CHILD", "1")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::null());
    for (k, v) in envs {
        c.env(k, v);
    }
    // SAFETY: signal is async-signal-safe and takes no handler here.
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        })
    };
    c.output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// #2459: layout plan's tmux is `true`, which exits at once: its wait fails, and the refusal names
/// that, never a tmux that did not answer.
#[test]
fn a_tmux_whose_wait_fails_is_named_so_not_as_one_that_did_not_answer() {
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-unwaited-tmux-{}", std::process::id())));
    let tmux = which("true");
    let state = dir.join("state");
    let o = ignored(
        "layout_plan_child",
        &[
            ("COCKPIT_TMUX", tmux.as_os_str()),
            ("HOME", dir.as_os_str()),
            ("XDG_STATE_HOME", state.as_os_str()),
        ],
    );
    let err = text(&o.stderr);
    assert!(err.contains("tmux is not reachable: tmux could not be waited for: "), "{err}");
    assert!(!err.contains("did not answer"), "{err}");
}

/// #2459: diffstat on a clean repo whose git's wait fails says so and exits 1, never "timed out"
/// (exit 3).
#[test]
fn a_git_whose_wait_fails_says_so_and_exits_1() {
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-unwaited-git-{}", std::process::id())));
    let repo = dir.join("repo");
    let ok = Command::new("git").args(["init", "-q"]).arg(&repo).status().unwrap().success()
        && Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "first",
            ])
            .status()
            .unwrap()
            .success();
    assert!(ok, "the repo");
    let o = ignored("diffstat_child", &[("UNWAITED_REPO", repo.as_os_str())]);
    let (out, err) = (text(&o.stdout), text(&o.stderr));
    assert!(
        err.lines()
            .any(|l| l.starts_with("cockpit-tui: diffstat: git could not be waited for: ")),
        "{err}"
    );
    assert!(out.contains("rc=1"), "{out} {err}");
}

/// The first test's child: layout plan latest, as the binary runs it. Run alone it does nothing.
#[test]
fn layout_plan_child() {
    if std::env::var_os("UNWAITED_CHILD").is_none() {
        return;
    }
    let args: Vec<String> = ["plan", "latest"].map(String::from).to_vec();
    println!("rc={}", cockpit_tui::layout::main(&args));
}

/// The second test's child: diffstat of `UNWAITED_REPO`. Run alone it does nothing.
#[test]
fn diffstat_child() {
    let (Some(_), Some(repo)) = (std::env::var_os("UNWAITED_CHILD"), std::env::var_os("UNWAITED_REPO")) else {
        return;
    };
    println!(
        "rc={}",
        cockpit_tui::data::gitsafe::diffstat(&[repo.to_string_lossy().into_owned()])
    );
}

/// `name` as PATH finds it.
fn which(name: &str) -> std::path::PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| Path::new(p).is_file())
        .expect("on PATH")
}
