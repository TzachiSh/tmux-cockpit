//! The popup's own switch (#228) when the repo's filter config cannot be read (#2538): the
//! drivers are unknown, so the switch, which checks files out through them, never starts. The
//! one test of this binary puts a fake git first on PATH, under the lock.
mod fake;

use cockpit_tui::{branch, data::branches};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@e", "-c", "commit.gpgsign=false"])
        .args(args);
    assert!(c.status().unwrap().success(), "git {args:?}");
}

#[test]
fn a_switch_whose_filter_config_read_fails_refuses_and_runs_no_filter() {
    let held = fake::env_lock();
    let root = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-act-unread-{}", std::process::id())));
    let (d, marker) = (root.join("r"), root.join("filter-ran"));
    git(&root, &["init", "-q", "-b", "main", d.to_str().unwrap()]);
    std::fs::write(d.join(".gitattributes"), "a filter=mark\n").unwrap();
    std::fs::write(d.join("a"), "main\n").unwrap();
    git(&d, &["add", ".gitattributes", "a"]);
    git(&d, &["commit", "-q", "-m", "main"]);
    git(&d, &["switch", "-q", "-c", "conf"]);
    std::fs::write(d.join("a"), "conf\n").unwrap();
    git(&d, &["commit", "-q", "-am", "conf"]);
    git(&d, &["switch", "-q", "main"]);
    // the planted driver: checking a out through it touches the marker
    let plant = format!("touch '{}'; cat", marker.display());
    git(&d, &["config", "filter.mark.smudge", &plant]);
    git(&d, &["config", "filter.mark.clean", &plant]);
    // a fake git first on PATH kills itself for config and runs the real git for the rest
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path)
        .map(|p| p.join("git"))
        .find(|g| g.is_file())
        .expect("git on PATH");
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake_git = bin.join("git");
    let body = format!(
        "#!/bin/sh\nfor a; do [ \"$a\" = config ] && kill -KILL $$; done\nexec '{}' \"$@\"\n",
        real.display()
    );
    std::fs::write(&fake_git, body).unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut p = std::ffi::OsString::from(&bin);
    p.push(":");
    p.push(&path);
    // SAFETY: the one test of this binary, under the lock it holds
    unsafe { fake::set_var(&held, "PATH", &p) };
    let got = branch::act(d.to_str().unwrap(), b"switch conf");
    unsafe { fake::set_var(&held, "PATH", &path) };
    let want = "cockpit: refusing this repo: git config could not read the filter drivers (no exit code)";
    assert_eq!(got, Err(want.to_string()));
    assert!(!marker.exists(), "the planted driver ran");
    assert_eq!(branches::current(d.to_str().unwrap()).unwrap(), "main");
}
