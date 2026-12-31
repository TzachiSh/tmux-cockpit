//! The `claude -p` call against fake claude scripts. Each test builds its own
//! `Call`, so nothing here touches the process environment.
mod fake;

use cockpit_tui::panel::action::{held, hide_body, read_hidden};
use cockpit_tui::panel::app::{App, Do, View};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, Request, read_dir_ok};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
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

/// #3124: "Reuse it" sends a text and where it was written with their secrets hidden, and to
/// no tool. Only words the text has become places, a wrong change is taken back with one key, and
/// the changes come back after the panel ends. A cut or failed answer leaves the text as it was.
#[test]
fn a_text_is_made_reusable_with_its_secrets_hidden() {
    let one = |kind: &str, old: &str, new: &str| {
        format!("<edit kind=\"{kind}\"><old>{old}</old><new>{new}</new><question>איזה {new}?</question><why>w</why></edit>")
    };
    let all = [
        one("place", "/w/app", "dir"),
        one("place", "v4", "gone"),
        one("place", "[hidden]", "key"),
        one("place", "make check", "check_command"),
        one("wording", "It fails today.", ""),
    ];
    let script = "printf '%s\\n' \"$@\" > \"$D/argv\"\ncat > \"$D/in\"\ncat \"$D/out\"";
    let rig = Rig::new("reuse", script);
    let good = format!("<edits>{}</edits>", all.concat());
    std::fs::write(rig.dir.join("out"), &good).unwrap();
    let key = format!("ghp_{}", "a1B2".repeat(9));
    let bash = Capture {
        cmd: "bash".into(),
        ..Capture::default()
    };
    let mut a = App::new("%3", bash.clone());
    a.cap.work.dir = "/w/app".into();
    let text = format!("In /w/app run make check, token {key}. It fails today. Do not push.");
    a.view = View::Result {
        label: "Prompt".into(),
        text,
        scroll: 0,
    };
    let from = a.view.clone();
    let press = |a: &mut App, codes: &[KeyCode]| codes.iter().for_each(|c| a.key(KeyEvent::from(*c)));
    let call = |a: &mut App| {
        assert_eq!(a.view, View::Busy);
        let _g = FORK.lock().unwrap_or_else(|e| e.into_inner());
        a.launch(&rig.call(10));
        drop(_g);
        assert!(until(|| a.poll()), "no answer in 10 s");
    };
    let ask = |a: &mut App| {
        press(a, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]);
        call(a);
    };
    ask(&mut a);
    let sent = rig.read("in");
    assert!(
        sent.contains("[hidden]") && sent.contains("<folder>/w/app</folder>") && !sent.contains("ghp_"),
        "{sent}"
    );
    assert!(rig.read("argv").contains("--tools\n\n"), "{}", rig.read("argv"));
    let new = |a: &App| a.reuse.as_ref().unwrap().plan().unwrap().marked(["<", ">"]);
    assert_eq!(new(&a), "In <folder> run <check command>, token <secret>. Do not push.");
    // the last change is the wording: back it goes, and a secret's place stays
    press(&mut a, &[KeyCode::Down, KeyCode::Down, KeyCode::Char(' ')]);
    press(&mut a, &[KeyCode::Down, KeyCode::Char(' ')]);
    let kept = "In <folder> run <check command>, token <secret>. It fails today. Do not push.";
    assert_eq!(new(&a), kept);
    // a panel that ends has them, and the next one gets them back as they were
    let state = rig.dir.join("act.state");
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(&*rig.dir, private).unwrap();
    std::fs::write(&state, hide_body(&a, 1_800_000_000).unwrap()).unwrap();
    let own = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    std::fs::set_permissions(&state, own).unwrap();
    let mut b = App::new("%3", bash.clone());
    b.unhide_in(read_hidden(&state, "%3", 1_800_000_000).unwrap(), None);
    assert_eq!(new(&b), kept);
    // a place gets another name, and what is typed in an open change or for the name comes back too
    let write = |a: &mut App, s: &str| s.chars().for_each(|c| a.key(KeyEvent::from(KeyCode::Char(c))));
    let again = |a: &App| {
        std::fs::write(&state, hide_body(a, 1_800_000_000).unwrap()).unwrap();
        let mut b = App::new("%3", bash.clone());
        b.unhide_in(read_hidden(&state, "%3", 1_800_000_000).unwrap(), None);
        b
    };
    press(&mut b, &[KeyCode::Up, KeyCode::Up, KeyCode::Enter]);
    write(&mut b, " x");
    let mut b = again(&b);
    press(&mut b, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]);
    // #3238: "Take back" acts at once, and ^Z opens the change with the words, in the next panel too
    let mut b = again(&b);
    assert!(matches!(b.view, View::Reuse { .. }) && b.again().is_none(), "{:?}", b.view);
    assert_eq!(b.lit, 1, "Enter opens the change that is not finished");
    b.key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert!(b.view == View::Change && held(&b).text().contains("Place: check command x"));
    assert_eq!(b.lit, 0, "Enter does not take it back again");
    // Esc leaves them too, and Enter opens the change again
    press(&mut b, &[KeyCode::Esc]);
    assert!(matches!(b.view, View::Reuse { .. }) && b.again().is_none(), "{:?}", b.view);
    press(&mut b, &[KeyCode::Enter]);
    assert!(b.view == View::Change && held(&b).text().contains("Place: check command x"));
    press(&mut b, &[KeyCode::Backspace, KeyCode::Char('2'), KeyCode::Enter]);
    let kept = kept.replace("check command", "check command 2");
    assert_eq!(new(&again(&b)), kept);
    press(&mut b, &[KeyCode::Enter]);
    write(&mut b, "a page");
    let mut b = again(&b);
    assert!(b.view == View::Name && b.boxes().unwrap().text(0) == "a page");
    let copy = held(&b).text();
    assert!(copy.contains("In <<folder>> run <<check_command_2>>, token <<secret>>."), "{copy}");
    press(&mut b, &[KeyCode::Esc]);
    assert_eq!(new(&b), kept, "the name goes back to the changes");
    // a name that no file can have stays in its box
    press(&mut b, &[KeyCode::Enter]);
    write(&mut b, " v1.2 דף");
    // words picked by hand become a place, which no closed panel and no reply of Claude's takes away
    press(&mut b, &[KeyCode::Esc, KeyCode::Tab, KeyCode::Tab, KeyCode::Enter, KeyCode::End]);
    b.key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
    press(&mut b, &[KeyCode::Enter]);
    write(&mut b, "rule");
    let mut b = again(&b);
    assert_eq!((&b.view, b.boxes().unwrap().text(2)), (&View::Change, "not push"));
    press(&mut b, &[KeyCode::Enter]);
    let kept = kept.replace("not push", "<rule>");
    let body = hide_body(&b, 1_800_000_000).unwrap();
    let mut b = again(&b);
    assert_eq!((new(&b), b.reuse.as_ref().unwrap().name.text(0)), (kept.clone(), "a page v1.2 דף"));
    let mine = "\"mine\":[[[";
    assert!(body.contains(mine));
    std::fs::write(&state, body.replace(mine, "\"mine\":[[[0,9999],[")).unwrap();
    assert!(read_hidden(&state, "%3", 1_800_000_000).is_err(), "a place past the text");
    // a second try with no changes keeps those that were paid for
    std::fs::write(rig.dir.join("out"), "<edits></edits>").unwrap();
    press(&mut b, &[KeyCode::BackTab, KeyCode::Enter]);
    call(&mut b);
    assert_eq!(new(&b), kept);
    std::fs::write(rig.dir.join("out"), &good).unwrap();
    press(&mut b, &[KeyCode::Enter]);
    call(&mut b);
    assert_eq!(new(&b), "In <folder> run <check command>, token <secret>. Do <rule>.");
    // words of a change that was taken back can be picked, and it can't come back over them, nor can a new
    // answer's
    press(&mut b, &[KeyCode::Down, KeyCode::Char(' '), KeyCode::Tab, KeyCode::Enter]);
    press(&mut b, &[KeyCode::Home, KeyCode::Right]);
    (0..2).for_each(|_| b.key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT)));
    press(&mut b, &[KeyCode::Enter]);
    write(&mut b, "job");
    press(&mut b, &[KeyCode::Enter]);
    let longer = "In <folder> <job>, token <secret>. Do <rule>.";
    assert_eq!(new(&b), longer);
    press(&mut b, &[KeyCode::Down, KeyCode::Char(' ')]);
    assert!(b.note.as_ref().unwrap().text.contains("the place job has these words"));
    let mut b = again(&b);
    assert_eq!(new(&b), longer);
    press(&mut b, &[KeyCode::BackTab, KeyCode::Enter]);
    call(&mut b);
    assert_eq!(new(&again(&b)), longer);
    press(&mut b, &[KeyCode::Esc]);
    assert_eq!(b.view, from);
    // #3238: Esc keeps a paid answer, and the button that asked for it opens it again with no call
    let mut b = again(&b);
    press(&mut b, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]);
    assert!(matches!(b.view, View::Reuse { .. }), "{:?}", b.view);
    assert_eq!(new(&b), longer);
    press(&mut b, &[KeyCode::Esc]);
    b.unfinished = None;
    std::fs::write(rig.dir.join("out"), good.strip_suffix("</edits>").unwrap()).unwrap();
    ask(&mut b);
    let said = b.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(b.view == from && b.reuse.is_none() && said.contains("cut off"), "{said}");
    assert_eq!(b.buttons(&b.view)[b.lit].name, "Reuse it", "Enter tries again, and pastes nothing");
}

/// #3164: a template saved with no places gets some, under a second name or in its own place. A name that
/// is taken is asked about, and the file there goes only while it is the one asked about.
#[test]
fn a_saved_template_is_made_reusable_beside_the_old_one() {
    let rig = Rig::new("saved", "cat > \"$D/in\"\ncat \"$D/out\"");
    let place = "<edit kind=\"place\"><old>v3</old><new>version</new><question>Which?</question><why>w</why></edit>";
    std::fs::write(rig.dir.join("out"), format!("<edits>{place}</edits>")).unwrap();
    let mode = |p: &Path, m| std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
    mode(&rig.dir, 0o700);
    let (dir, state) = (rig.dir.join("t"), rig.dir.join("act.state"));
    std::fs::create_dir(&dir).unwrap();
    mode(&dir, 0o700);
    let file = |about: &str| {
        serde_json::json!({"schema_version": 1, "name": "ship", "description": about, "body": ["Ship v3."], "vars": []}).to_string()
    };
    let (old, mine) = (dir.join("ship.json"), file("mine"));
    std::fs::write(&old, &mine).unwrap();
    let open = || {
        let mut a = App::new("%3", Capture::default());
        a.templates = Some(dir.clone());
        a
    };
    let press = |a: &mut App, codes: &[KeyCode]| codes.iter().for_each(|c| a.key(KeyEvent::from(*c)));
    let mut a = open();
    // the saved prompts are the first row of More
    a.lit = a.buttons(&a.view).iter().position(|b| b.act == Do::More).unwrap();
    press(&mut a, &[KeyCode::Enter, KeyCode::Enter]);
    press(&mut a, &[KeyCode::Enter, KeyCode::Tab, KeyCode::Enter]);
    let lock = FORK.lock().unwrap_or_else(|e| e.into_inner());
    a.launch(&rig.call(10));
    drop(lock);
    assert!(until(|| a.poll()), "no answer in 10 s");
    // on to the name, which is the old one's, then to the question
    press(&mut a, &[KeyCode::Enter, KeyCode::Enter]);
    assert!(matches!(&a.view, View::Taken { free, .. } if free.name == "ship-2"), "{:?}", a.view);
    let other = file("theirs");
    std::fs::write(&old, &other).unwrap();
    press(&mut a, &[KeyCode::Tab, KeyCode::Enter]);
    assert!(matches!(a.view, View::Taken { .. }));
    assert_eq!(std::fs::read_to_string(&old).unwrap(), other, "it is not the file asked about");
    // the free name is another panel's by now: this asks about that one, and "Replace" is for it
    let second = dir.join("ship-2.json");
    std::fs::write(&second, "theirs too").unwrap();
    press(&mut a, &[KeyCode::Enter]);
    assert!(
        matches!(&a.view, View::Taken { id, free, .. } if id.name == "ship-2" && free.name == "ship-3"),
        "{:?}",
        a.view
    );
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "theirs too");
    std::fs::remove_file(&second).unwrap();
    // a panel that ends there has the changes and the name
    std::fs::write(&state, hide_body(&a, 1_800_000_000).unwrap()).unwrap();
    mode(&state, 0o600);
    let mut b = open();
    b.unhide_in(read_hidden(&state, "%3", 1_800_000_000).unwrap(), None);
    press(&mut b, &[KeyCode::Enter, KeyCode::Enter]);
    assert_eq!(b.view, View::Fill);
    assert_eq!(std::fs::read_to_string(&old).unwrap(), other);
    assert!(
        std::fs::read_to_string(dir.join("ship-2.json"))
            .unwrap()
            .contains("\"var\": \"version\"")
    );
}
