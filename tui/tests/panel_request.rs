//! The `claude -p` call against fake claude scripts. Each test builds its own
//! `Call`, so nothing here touches the process environment.
mod fake;

use cockpit_tui::panel::app::{App, View};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, Request, read_dir_ok};
use cockpit_tui::panel::template::Form;
use crossterm::event::{KeyCode, KeyEvent};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// A fork made while another test holds a fake open for writing carries that fd
/// to its exec, and the fake then fails ETXTBSY: writes and spawns take turns.
static FORK: Mutex<()> = Mutex::new(());

fn spawn_with(call: &Call, p: &Profile, prompt: &str) -> Request {
    let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
    Request::spawn_with(call, p, "S", prompt, "default")
}

/// Polled, never slept for: gives up after 10 s.
fn until(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..1000 {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

struct Rig {
    dir: PathBuf,
}

impl Rig {
    fn new(tag: &str, script: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("cockpit-panel-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("claude");
        // `$D` is the fake's own folder, read from `$0` and never written into
        // the script, and every use is quoted: a space in the path once sent
        // a redirect to a file beside TMPDIR (#911).
        let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
        fake::write_exec(&p, &format!("#!/bin/sh\nD=${{0%/*}}\n{script}\n"));
        Rig { dir }
    }

    fn call(&self, timeout: u64) -> Call {
        Call {
            claude: self.dir.join("claude").display().to_string(),
            timeout: Duration::from_secs(timeout),
            dir: Some(self.dir.join("cache")),
            effort: Effort::Medium,
        }
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn answer(req: &mut Request) -> Result<String, Fail> {
    let mut got = None;
    assert!(
        until(|| {
            got = req.poll();
            got.is_some()
        }),
        "no answer in 10 s"
    );
    got.unwrap()
}

// ---------------------------------------------------------------- profiles (#365)

/// read_only's `--disallowedTools`: the writers, then the owner's secret paths
/// (#365 finding 6). `//` anchors a pattern at `/`: a bare `**/.env` is relative
/// to the cwd, the cache dir, and would leave a repo's `.env` readable.
const DENY: &str = "Bash,Edit,Write,NotebookEdit,Agent,Read(~/.ssh/**),Read(~/.aws/**),Read(~/.gnupg/**),\
Read(~/.claude/.credentials.json),Read(~/.claude*.json*),Read(~/.claude/.claude*.json*),Read(~/.claude/.config.json*),\
Read(~/.claude/backups/**),\
Read(~/.config/gh/**),Read(~/.git-credentials),Read(~/.netrc),\
Read(~/.docker/config.json),Read(~/.kube/**),Read(~/.npmrc),Read(~/.pypirc),Read(~/.config/gcloud/**),\
Read(//**/.env),Read(//**/.env.*)";

/// The ask's cap in these tests: long enough never to fire.
const CAP: Duration = Duration::from_secs(300);

const ECHO_ARGV: &str = "printf '%s\\n' \"$@\" > \"$D/argv\"\npwd > \"$D/cwd\"\necho ok";

/// [`ECHO_ARGV`] for a reading call: the same argv and cwd, and `ok` in claude's
/// result event, the one line a reading call's answer comes from (#1881).
fn echo_argv_stream() -> String {
    let ok = fake::result_event("ok\n");
    format!("printf '%s\\n' \"$@\" > \"$D/argv\"\npwd > \"$D/cwd\"\ncat <<'EV'\n{ok}\nEV")
}

/// The argv after `-p` and the system prompt file, one per line.
fn argv_after_prompt(rig: &Rig) -> Vec<String> {
    let argv = rig.read("argv");
    let args: Vec<String> = argv.lines().map(String::from).collect();
    let at = args.iter().position(|a| a == "--system-prompt-file").expect("a system prompt file");
    args[at + 2..].to_vec()
}

/// The text profile is today's call, byte for byte: `spawn` and `spawn_with(TEXT)` agree.
#[test]
fn the_text_profile_is_todays_argv() {
    let rig = Rig::new("text", ECHO_ARGV);
    let mut req = spawn_with(&rig.call(30), &Profile::TEXT, "p");
    assert_eq!(answer(&mut req), Ok("ok\n".into()));
    assert_eq!(
        argv_after_prompt(&rig),
        [
            "--tools",
            "",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--effort",
            "medium",
            "--disable-slash-commands"
        ]
    );
    let cwd = std::fs::canonicalize(rig.call(30).dir.unwrap()).unwrap();
    assert_eq!(rig.read("cwd").trim(), cwd.display().to_string());
}

/// Read-only: three tools and no allow rule, the writers denied, no prompt to wait
/// on, the permission mode pinned, claude's events out (stream-json), slash commands
/// off, and the cwd the profile's.
#[test]
fn the_read_only_profile_reads_and_never_writes() {
    let rig = Rig::new("ro", &echo_argv_stream());
    let repo = rig.dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mut req = spawn_with(&rig.call(30), &Profile::read_only(repo.clone(), false, 0.5, CAP), "p");
    assert_eq!(answer(&mut req), Ok("ok\n".into()));
    let repo_s = repo.display().to_string();
    assert_eq!(
        argv_after_prompt(&rig),
        [
            "--tools",
            "Read,Grep,Glob",
            "--disallowedTools",
            DENY,
            "--permission-prompts",
            "none",
            "--permission-mode",
            "dontAsk",
            "--settings",
            "{\"disableAllHooks\":true}",
            "--add-dir",
            &repo_s,
            "--max-budget-usd",
            "0.5",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--effort",
            "medium",
            "--disable-slash-commands"
        ]
    );
    // review-432's blocker: a cwd in the repo loads its .claude/settings.json,
    // whose hooks, env and apiKeyHelper run in -p. The repo goes in by --add-dir.
    let cwd = rig.read("cwd").trim().to_string();
    assert_eq!(cwd, std::fs::canonicalize(rig.call(30).dir.unwrap()).unwrap().display().to_string());
    assert_ne!(cwd, std::fs::canonicalize(&repo).unwrap().display().to_string());
}

/// No profile reaches a writer: every read-only one denies all five.
#[test]
fn every_read_only_profile_denies_the_writers() {
    for research in [false, true] {
        let p = Profile::read_only(PathBuf::from("/"), research, 0.5, CAP);
        for t in ["Bash", "Edit", "Write", "NotebookEdit", "Agent"] {
            assert!(
                p.deny.iter().any(|d| d == t) && !p.tools.contains(&t) && !p.allow.iter().any(|a| a == t),
                "{t}, research {research}"
            );
        }
    }
}

/// claude's text budget stop is the typed one, its cap read from claude's line.
#[test]
fn a_text_budget_stop_is_typed() {
    let rig = Rig::new("budget", "echo 'Error: Exceeded USD budget (0.01)'\nexit 1");
    let mut req = spawn_with(&rig.call(30), &Profile::TEXT, "p");
    assert_eq!(answer(&mut req), Err(Fail::Budget { limit_usd: 0.01 }));
}

/// A skill's text can ask for a shell or git (#428: git in a folder can rewrite its
/// index, and a submodule's filter driver runs). The argv itself holds the line: no
/// read-only profile offers Bash or approves it, and every one denies it by rule.
#[test]
fn no_read_only_argv_offers_bash_and_every_one_denies_it() {
    for research in [false, true] {
        let rig = Rig::new(&format!("nobash{research}"), &echo_argv_stream());
        let mut req = spawn_with(&rig.call(30), &Profile::read_only(rig.dir.clone(), research, 0.5, CAP), "p");
        assert_eq!(answer(&mut req), Ok("ok\n".into()));
        let args = argv_after_prompt(&rig);
        let value = |flag: &str| {
            let at = args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("no {flag}: {args:?}"));
            args[at + 1].split(',').map(String::from).collect::<Vec<_>>()
        };
        assert!(!value("--tools").iter().any(|t| t.starts_with("Bash")), "research {research}");
        assert!(
            !args.contains(&"--allowedTools".into()) || !value("--allowedTools").iter().any(|t| t.starts_with("Bash")),
            "--allowedTools offers Bash, research {research}"
        );
        assert!(value("--disallowedTools").contains(&"Bash".to_string()), "research {research}");
    }
}

/// Finding 6, the owner's call: every read-only profile denies the secret paths,
/// each as its own rule (a Read rule covers Grep and Glob too, probed).
#[test]
fn every_read_only_profile_denies_the_secret_paths() {
    let rules = [
        "Read(~/.ssh/**)",
        "Read(~/.aws/**)",
        "Read(~/.gnupg/**)",
        "Read(~/.claude/.credentials.json)",
        "Read(~/.claude*.json*)",
        "Read(~/.claude/.claude*.json*)",
        "Read(~/.claude/.config.json*)",
        "Read(~/.claude/backups/**)",
        "Read(~/.config/gh/**)",
        "Read(~/.git-credentials)",
        "Read(~/.netrc)",
        "Read(~/.docker/config.json)",
        "Read(~/.kube/**)",
        "Read(~/.npmrc)",
        "Read(~/.pypirc)",
        "Read(~/.config/gcloud/**)",
        "Read(//**/.env)",
        "Read(//**/.env.*)",
    ];
    for research in [false, true] {
        let p = Profile::read_only(PathBuf::from("/r"), research, 0.5, CAP);
        for r in rules {
            assert!(p.deny.iter().any(|d| d == r), "{r}, research {research}");
        }
    }
    assert!(Profile::TEXT.deny.is_empty(), "the panel's own calls are as they were");
}

// ------------------------------------------------------------- read_dir_ok

/// A `read_dir_ok` refusal with the quoted folder cut off its front, `None`
/// when it does not start with it. The folder's path can hold any word a test
/// looks for, so a test compares what is left whole, and whether the folder is
/// quoted is part of the check (#910).
fn said<'a>(why: &'a str, dir: &Path) -> Option<&'a str> {
    let shown = format!("{:?} ", dir.display().to_string());
    why.strip_prefix(shown.as_str())
}

/// The whole read-dir check, one row per refusal. `--add-dir` of `/`, home or a
/// folder above home opens all of home; a glob character is refused though no
/// rule holds the path today, in case one does again (owner's call).
#[test]
fn read_dir_ok_refuses_each_class() {
    use std::os::unix::ffi::OsStrExt;
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let root = "the root folder holds every file; refused";
    let is_home = "is your home folder or holds it; refused";
    let glob = "holds a glob character; refused";
    let unsafe_char = "holds a control, bidi, line separator or paragraph separator character; refused";
    let not_utf8 = PathBuf::from(std::ffi::OsStr::from_bytes(b"/r/a\xff"));
    let home_slash = PathBuf::from(format!("{}/", home.display()));
    // Whether the refusal starts with the quoted folder, or is the message whole.
    let (quoted, whole) = (true, false);
    let rows: [(&str, PathBuf, bool, &str); 16] = [
        ("root", PathBuf::from("/"), whole, root),
        ("root, doubled", PathBuf::from("//"), whole, root),
        ("home", home.clone(), quoted, is_home),
        ("home, trailing slash", home_slash, quoted, is_home),
        ("home through ..", home.join("x/.."), quoted, is_home),
        ("above home", home.parent().unwrap_or(Path::new("/")).to_path_buf(), quoted, is_home),
        ("a star", PathBuf::from("/r/a*"), quoted, glob),
        ("braces", PathBuf::from("/r/a{b,c}"), quoted, glob),
        ("question mark", PathBuf::from("/r/a?b"), quoted, glob),
        ("brackets", PathBuf::from("/r/[ab]"), quoted, glob),
        ("backslash", PathBuf::from("/r/a\\b"), quoted, glob),
        ("empty", PathBuf::new(), whole, "the folder name is empty; refused"),
        ("not UTF-8", not_utf8, quoted, "is not UTF-8; refused"),
        ("bidi", PathBuf::from("/r/a\u{202e}b"), quoted, unsafe_char),
        ("line separator", PathBuf::from("/r/a\u{2028}b"), quoted, unsafe_char),
        ("paragraph separator", PathBuf::from("/r/a\u{2029}b"), quoted, unsafe_char),
    ];
    for (row, d, quotes, says) in rows {
        let why = read_dir_ok(&d).expect_err(row);
        let got = if quotes { said(&why, &d) } else { Some(why.as_str()) };
        assert_eq!(got, Some(says), "{row}: {why}");
    }
}

/// A link to home is home: the check reads where a folder leads, too.
#[test]
fn read_dir_ok_refuses_a_link_to_home() {
    let rig = Rig::new("homelink", ECHO_ARGV);
    let link = rig.dir.join("h");
    std::os::unix::fs::symlink(std::env::var_os("HOME").expect("HOME"), &link).unwrap();
    let why = read_dir_ok(&link).expect_err("a link to home");
    assert_eq!(said(&why, &link), Some("is your home folder or holds it; refused"), "{why}");
}

/// #2922: `p` on a new template sends the text and its folder with their secrets hidden, and to no
/// tool. What comes back joins the rows ticked: not a value the text has not got, nor a hidden
/// one, nor one whose name is taken. An answer that is none changes nothing.
#[test]
fn the_values_of_a_text_are_asked_with_its_secrets_hidden() {
    let one = |v: &str, n: &str| format!("<value><text>{v}</text><name>{n}</name><question>איזה {n}?</question></value>");
    let all = [
        ("/w/app/src", "src"),
        ("v3", "rel"),
        ("v4", "gone"),
        ("[hidden]", "key"),
        ("make check", "folder"),
        ("eploy", "part"),
    ]
    .map(|(v, n)| one(v, n));
    let script = "printf '%s\\n' \"$@\" > \"$D/argv\"\ncat > \"$D/in\"\ncat \"$D/out\"";
    let rig = Rig::new("values", script);
    std::fs::write(rig.dir.join("out"), all.join("\n")).unwrap();
    let key = format!("ghp_{}", "a1B2".repeat(9));
    let mut a = App::new("%3", Capture::default());
    let text = format!("in /w/app/src deploy v3 with make check, token {key}");
    (a.view, a.form) = (View::Form, Some(Form::new(text.clone(), "/w/app".into())));
    let ask = |a: &mut App| {
        a.key(KeyEvent::from(KeyCode::Char('p')));
        assert_eq!(a.view, View::Busy);
        let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
        a.launch(&rig.call(10));
        drop(_g);
        assert!(until(|| a.poll()), "no answer in 10 s");
        assert_eq!(a.view, View::Form);
        a.note.as_ref().unwrap().text.clone()
    };
    let said = ask(&mut a);
    let sent = rig.read("in");
    assert!(
        sent.contains("[hidden]") && sent.contains("<folder>/w/app</folder>") && !sent.contains("ghp_"),
        "{sent}"
    );
    assert!(rig.read("argv").contains("--tools\n\n"), "{}", rig.read("argv"));
    let rows = |a: &App| -> Vec<(bool, String)> { a.form.as_ref().unwrap().rows.iter().map(|r| (r.on, r.value.clone())).collect() };
    assert_eq!(rows(&a), [(true, "/w/app".into()), (true, "v3".into())], "{said}");
    assert!(
        said.starts_with("1 value added; left out: 1 with a secret, 2 not in the text")
            && said.ends_with("1 over every place of a value in the list"),
        "{said}"
    );
    std::fs::write(rig.dir.join("out"), "I would rather not.").unwrap();
    let was = rows(&a);
    assert!(ask(&mut a).contains("cannot be read"));
    assert_eq!(rows(&a), was);
    // a p held down through the call asks no second time, and the answer's note stays
    a.key(KeyEvent::from(KeyCode::Char('p')));
    a.key(KeyEvent::from(KeyCode::Char('p')));
    a.reply(Err(Fail::Failed("claude: No such file (os error 2)".into())));
    a.key(KeyEvent::from(KeyCode::Char('p')));
    let said = a.note.as_ref().map(|n| n.text.as_str()).unwrap_or_default();
    assert!(a.view == View::Form && said.contains("not installed"), "{said}");
}
