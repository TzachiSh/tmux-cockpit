//! `cockpit-tui diffstat` with a git variable inherited. The diff count builds
//! `:(literal)` and `:(exclude,literal)` pathspecs, and the GIT_*_PATHSPECS
//! variables change what those match (#673); others move the object store or
//! the attributes git reads (#683). Each test sets one on the child alone,
//! never on this process, and wants the count plain git gives with none set.
use std::path::PathBuf;
use std::process::Command;

/// Every variable that changes how git reads a pathspec.
const PATHSPEC_VARS: [&str; 4] = [
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
];

/// A throwaway repo under the temp dir, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(tag: &str) -> Repo {
        let name = format!("cockpit-gitsafe-env-{tag}-{}", std::process::id());
        let d = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let r = Repo(d);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    /// Plain git in the repo, with no pathspec variable even if this process has one.
    fn git(&self, args: &[&str]) -> Vec<u8> {
        let mut c = Command::new("git");
        for v in PATHSPEC_VARS {
            c.env_remove(v);
        }
        let o = c
            .arg("-C")
            .arg(&self.0)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.0.join(name), body).unwrap();
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "c"]);
    }

    /// Plain git's count: added and deleted lines off `diff HEAD`, files off `ls-files -o`.
    fn reference(&self) -> (u64, u64, u64) {
        let numstat = String::from_utf8(self.git(&["diff", "HEAD", "--numstat"])).unwrap();
        let field = |l: &str, k: usize| l.split('\t').nth(k).unwrap().parse::<u64>().unwrap();
        let col = |k: usize| numstat.lines().map(|l| field(l, k)).sum();
        let others = self.git(&["ls-files", "-o", "--exclude-standard", "-z"]);
        (col(0), col(1), others.split(|b| *b == 0).filter(|p| !p.is_empty()).count() as u64)
    }

    /// diffstat's exit status and its first three fields, with each of `env` set to 1.
    fn diffstat(&self, env: &[&str]) -> (i32, Option<(u64, u64, u64)>) {
        let pairs: Vec<(&str, &str)> = env.iter().map(|v| (*v, "1")).collect();
        self.diffstat_with(&pairs)
    }

    /// [`Repo::diffstat`] with `env` set on the child only, and the runner's own
    /// git config kept out, as [`Repo::git`] keeps it out of the reference.
    fn diffstat_with(&self, env: &[(&str, &str)]) -> (i32, Option<(u64, u64, u64)>) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
        for v in PATHSPEC_VARS {
            c.env_remove(v);
        }
        c.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
        c.envs(env.iter().copied());
        let o = c.arg("diffstat").arg(&self.0).output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let n: Vec<u64> = out.split('\t').take(3).filter_map(|f| f.parse().ok()).collect();
        (o.status.code().unwrap_or(-1), (n.len() == 3).then(|| (n[0], n[1], n[2])))
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `A` (one line) and `a` (two) committed, then a plain `mv A B`: the count
/// takes A's lines through `base_lines`, a `:(literal)A` pathspec.
fn moved_capital_a(tag: &str) -> Repo {
    let r = Repo::new(tag);
    r.write("A", "1\n");
    r.write("a", "1\n2\n");
    r.commit();
    std::fs::rename(r.0.join("A"), r.0.join("B")).unwrap();
    r
}

/// `core` and `f` committed and each given a line, and an untracked sparse
/// `Core` past the hashing cap: the diff runs with `:(exclude,literal)Core`.
fn big_capital_core(tag: &str) -> Repo {
    let r = Repo::new(tag);
    r.write("core", "1\n");
    r.write("f", "x\n");
    r.commit();
    r.write("core", "1\n2\n");
    r.write("f", "x\ny\n");
    std::fs::File::create(r.0.join("Core")).unwrap().set_len(33 * 1024 * 1024).unwrap();
    r
}

/// `f` committed with one line and given a second: plain git counts `+1 -0`.
fn one_line_added(tag: &str) -> Repo {
    let r = Repo::new(tag);
    r.write("f", "1\n");
    r.commit();
    r.write("f", "1\n2\n");
    r
}

/// An executable at `.git/<name>` that touches `.git/<name>.ran` when run:
/// in the git dir, so neither the count nor plain git's reference sees it.
fn marker_script(r: &Repo, name: &str, tail: &str) -> (String, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let p = r.0.join(".git").join(name);
    std::fs::write(&p, format!("#!/bin/sh\ntouch \"$0.ran\"\n{tail}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ran = r.0.join(".git").join(format!("{name}.ran"));
    (p.display().to_string(), ran)
}

/// A clean filter injected by GIT_CONFIG_PARAMETERS for a tracked file the
/// repo's attributes route through it: the no_filters scan reads env config
/// too, and blanks it.
#[test]
fn a_filter_from_config_parameters_inherited_never_runs() {
    let r = Repo::new("cfgparams-filter");
    r.write(".gitattributes", "f filter=envf\n");
    r.write("f", "1\n");
    r.commit();
    r.write("f", "1\n2\n");
    let (clean, ran) = marker_script(&r, "clean", "cat\n");
    let params = format!("'filter.envf.clean'='{clean}'");
    assert_eq!(r.diffstat_with(&[("GIT_CONFIG_PARAMETERS", &params)]), (0, Some(r.reference())));
    assert!(!ran.exists(), "the injected clean filter ran");
}

/// [`one_line_added`] with `f`'s committed blob replaced under `<base><blob>`
/// by a three-line one: through it, plain git's `+1 -0` reads `+2 -3` (#730).
fn blob_replaced_under(tag: &str, base: &str) -> Repo {
    let r = one_line_added(tag);
    let old = String::from_utf8(r.git(&["rev-parse", "HEAD:f"])).unwrap();
    std::fs::write(r.0.join(".git/swap"), "x\ny\nz\n").unwrap();
    let new = String::from_utf8(r.git(&["hash-object", "-w", ".git/swap"])).unwrap();
    r.git(&["update-ref", &format!("{base}{}", old.trim()), new.trim()]);
    r
}
