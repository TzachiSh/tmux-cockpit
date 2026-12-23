//! `cockpit-tui panes <names>` (#2718): the one pane listing for the scripts, by named fields.
//! The listing's reads, cuts and refusals through a stand-in tmux that answers list-panes with the
//! rows given, cut in each of the first `STUB_CUTS` listings ([`fake::LISTED`]), and the fields
//! tmux fills on a real tmux, a private `-L` server, never the user's.
mod fake;

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const USAGE: &str =
    "usage: cockpit-tui panes <name>[,<name>...], each once, from id state review session agent made bill_mod bill bill_file bill_said\n";

/// One stand-in row: id, the glob flag, state, review, session, made, command, as the verb's
/// listing orders them, with the four bill fields empty before the command.
fn row(f: [&str; 7]) -> String {
    let [id, glob, state, review, session, made, command] = f;
    [id, glob, state, review, session, made, "", "", "", "", command].join("\u{1f}")
}

/// `cockpit-tui panes <args>` with list-panes answering `rows`, each cut in the first `cuts`
/// listings, and show-option answering `glob`, or failing for `None`: its exit, stdout and
/// stderr.
fn run(tag: &str, args: &[&str], rows: &str, cuts: u32, glob: Option<&str>) -> (Option<i32>, String, String) {
    run_to(tag, args, rows, cuts, glob, Stdio::piped())
}

/// [`run`], its stdout going to `stdout`.
fn run_to(tag: &str, args: &[&str], rows: &str, cuts: u32, glob: Option<&str>, stdout: Stdio) -> (Option<i32>, String, String) {
    ran(tag, args, rows, cuts, glob, stdout).0
}

/// [`run_to`], with the lines the verb wrote to its log, `COCKPIT_LOG`, each without its stamp
/// (#2699).
fn ran(tag: &str, args: &[&str], rows: &str, cuts: u32, glob: Option<&str>, stdout: Stdio) -> ((Option<i32>, String, String), Vec<String>) {
    let t = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("panes-{tag}-{}", std::process::id())));
    std::fs::create_dir_all(t.join("bin")).unwrap();
    let s = t.display();
    std::fs::write(t.join("rows"), rows).unwrap();
    let show = match glob {
        Some(g) => format!("printf '%s' '{g}'"),
        None => "exit 1".to_string(),
    };
    // not named tmux, as the test guard (data::refuses) refuses a plain `tmux` that would reach a
    // caller's server
    fake::stub_tmux(
        &t.join("bin/panes-tmux"),
        &format!(
            "{listed}case \"$1\" in\n\
             list-panes) listed \"$@\" < '{s}/rows' ;;\n\
             show-option) {show} ;;\n\
             esac\n",
            listed = fake::LISTED
        ),
    );
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    // no controlling terminal, as the scripts run it from run-shell
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    };
    let out = c
        .arg("panes")
        .args(args)
        .env("COCKPIT_TMUX", format!("{s}/bin/panes-tmux"))
        .env("HOME", s.to_string())
        .env("XDG_STATE_HOME", format!("{s}/state"))
        .env("STUB_CUTS", cuts.to_string())
        .env("STUB_CUTN", format!("{s}/cutn"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("COCKPIT_LOG", format!("{s}/tui.log"))
        .stdin(Stdio::null())
        .stdout(stdout)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let log = std::fs::read_to_string(t.join("tui.log")).unwrap_or_default();
    let log = log.lines().map(|l| l.split_once(' ').map_or(l, |(_, s)| s).to_string()).collect();
    ((out.status.code(), text(&out.stdout), text(&out.stderr)), log)
}

fn two_rows() -> String {
    let claude = row(["%1", "1", "needs-input", "sent", "s1", "", "claude"]);
    let shell = row(["%2", "0", "needs-input", "pending", "s2", "", "bash"]);
    format!("{claude}\n{shell}\n")
}

/// #2718: a listing tmux cut at its first two reads is read again, and the third, whole, gives
/// every pane. Before, tmux-jump's own list-panes took a cut listing as it came: a pane whose row
/// was cut was not there, and a jump went past a pane that needed you.
#[test]
fn a_listing_cut_twice_is_read_again_and_gives_every_pane() {
    let want = "%1\n%2\n".to_string();
    assert_eq!(
        run("cut2", &["id"], &two_rows(), 2, Some("|claude|")),
        (Some(0), want, String::new())
    );
}

/// #2718: a listing tmux cut at each of its three reads is no listing: exit 1 with why, and no
/// row, so tmux-jump says so and moves nothing. Each cut writes its line in the log, labelled
/// `panes listing` (#2699).
#[test]
fn a_listing_cut_at_each_read_exits_1_and_says_why() {
    let (said, log) = ran("cut3", &["id,state,review"], &two_rows(), 99, Some("|claude|"), Stdio::piped());
    assert_eq!(
        said,
        (
            Some(1),
            String::new(),
            "cockpit-tui: panes: tmux cut the pane listing three times\n".to_string()
        )
    );
    let want = [
        "tmux cut panes listing -, try 1 of 3",
        "tmux cut panes listing -, try 2 of 3",
        "tmux cut the panes listing - three times",
    ];
    assert_eq!(log, want);
}

/// #2718: with state or agent asked, an empty agent list refuses, as every field would say no
/// agent runs: tmux-jump would say no agent needs you, and writes_elsewhere would read no session
/// as live. id and session need no list.
#[test]
fn an_empty_agent_list_refuses_the_agent_fields_alone() {
    let why =
        "cockpit-tui: panes: the agent list, @cockpit_agents_glob, is empty: cockpit.tmux sets it, so load the plugin in the tmux config\n";
    for (tag, names) in [("empty", "id,state"), ("empty-agent", "id,agent")] {
        assert_eq!(
            run(tag, &[names], &two_rows(), 0, Some("")),
            (Some(1), String::new(), why.to_string()),
            "{names}"
        );
    }
    let want = "%1\u{1f}s1\n%2\u{1f}s2\n".to_string();
    assert_eq!(
        run("empty-id", &["id,session"], &two_rows(), 0, Some("")),
        (Some(0), want, String::new())
    );
}

/// #2718: session is every pane's and agent the board's rule, 1 or 0, as writes_elsewhere asks
/// them. Before, writes_elsewhere read tmux's list itself and took a cut row as no live session.
#[test]
fn session_and_agent_read_every_pane_by_the_boards_rule() {
    let rows = two_rows() + &row(["%3", "0", "", "", "s3", "", "2.1.3"]) + "\n";
    let want = "%1\u{1f}s1\u{1f}1\n%2\u{1f}s2\u{1f}0\n%3\u{1f}s3\u{1f}1\n".to_string();
    assert_eq!(
        run("session-agent", &["id,session,agent"], &rows, 0, Some("|claude|")),
        (Some(0), want, String::new())
    );
}

/// #2718: with review asked, an agent list tmux did not answer refuses, as an empty one does.
#[test]
fn an_unread_agent_list_refuses_the_agent_fields() {
    let why = "cockpit-tui: panes: tmux did not answer the read of the agent list, @cockpit_agents_glob\n";
    assert_eq!(
        run("unread", &["review"], &two_rows(), 0, None),
        (Some(1), String::new(), why.to_string())
    );
}

/// #2718: a pane whose command is version-shaped, as a live claude renames itself, runs an agent
/// though the glob does not name it: its state and review are read. Before, tmux-jump
/// read the state only where the glob named the command, so such a claude waiting on you was
/// never jumped to.
#[test]
fn a_version_shaped_command_runs_an_agent_without_the_glob() {
    let rows = row(["%3", "0", "needs-input", "sent", "s3", "", "2.1.3"]) + "\n";
    assert_eq!(
        run("version", &["id,state,review"], &rows, 0, Some("|claude|")),
        (Some(0), "%3\u{1f}needs-input\u{1f}sent\n".to_string(), String::new())
    );
}

/// #2718: no names, a name the verb does not know, one asked twice, or two arguments is usage.
/// command and glob are not known: no caller asks them.
#[test]
fn a_name_unknown_repeated_or_missing_is_usage() {
    for (tag, args) in [
        ("none", &[][..]),
        ("blank", &[""][..]),
        ("unknown", &["id,pane_pid"][..]),
        ("glob", &["id,glob"][..]),
        ("command", &["id,command"][..]),
        ("twice", &["id,id"][..]),
        ("two", &["id", "state"][..]),
    ] {
        assert_eq!(
            run(tag, args, &two_rows(), 0, Some("|claude|")),
            (Some(2), String::new(), USAGE.to_string()),
            "{tag}"
        );
    }
}

/// #2718: a stdout that takes no write, `/dev/full`: the rows are not printed, so the exit is 1
/// and stderr names why. A closed stdout would not do, as Rust's stdout takes EBADF as written.
#[test]
fn panes_says_when_it_cannot_print() {
    let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
        eprintln!("SKIP: no /dev/full");
        return;
    };
    let why = "cockpit-tui: panes: cannot print: No space left on device (os error 28)\n";
    assert_eq!(
        run_to("full", &["id"], &two_rows(), 0, Some("|claude|"), Stdio::from(full)),
        (Some(1), String::new(), why.to_string())
    );
}

/// #2718: on a real tmux each name reads its own field: the state and the session with each
/// newline, tab and `\x1f` as a space (the class of `data::clean_option!`), so the value splits
/// no row or field, state and review only on the pane that runs an agent by the glob, so a mark
/// left on a shell is not read, and agent 1 there and 0 on the shell. made, the board's resume
/// token (#2746), is read on every pane, cleaned the same way.
#[test]
fn each_name_reads_its_field_on_a_real_tmux() {
    fake::fixed_env();
    let sock = format!("cockpit-panes-{}", std::process::id());
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(&sock));
    let dir_s = dir.canonicalize().unwrap().display().to_string();
    let mut server = fake::Server::new(&sock);
    if !server.start(|c| {
        c.args(["new-session", "-d", "-s", "t", "-c", &dir_s, "sleep 300"]);
    }) {
        eprintln!("SKIP: no tmux to run");
        return;
    }
    let tmux = |args: &[&str]| {
        let out = Command::new("tmux").args(["-L", &sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    };
    tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    // a copy of bash named `name`, so tmux reports that name, waited for until it runs so
    let pane = |name: &str| {
        let bin = Path::new(&dir_s).join(name);
        fake::copy_exec(Path::new("/bin/bash"), &bin);
        // exec: a default shell that is dash forks the last command instead (#895)
        let cmd = format!("exec {} -c 'sleep 300; :'", bin.display());
        let p = tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "t:", "-c", &dir_s, &cmd]);
        let argv = fake::started(&bin);
        fake::settle(&sock, &p, name, &argv.iter().map(String::as_str).collect::<Vec<_>>());
        p
    };
    let claude = pane("claude");
    let shell = pane("shellx");
    for (p, state, review, session) in [(&claude, "a\nb\tc\u{1f}d", "sent", "u\tv"), (&shell, "needs-input", "pending", "w")] {
        tmux(&["set-option", "-p", "-t", p, "@panestate", state]);
        tmux(&["set-option", "-p", "-t", p, "@cockpit_review", review]);
        tmux(&["set-option", "-p", "-t", p, "@cockpit_session", session]);
    }
    tmux(&["set-option", "-p", "-t", &shell, "@cockpit_made", "m\n1"]);
    // #2774: the bill's fields are the pane's on a shell too
    for (opt, value) in [
        ("@cockpit_bill_mod", "held"),
        ("@cockpit_bill", "2"),
        ("@cockpit_bill_file", "/t/2"),
        ("@cockpit_bill_said", "on\n2"),
    ] {
        tmux(&["set-option", "-p", "-t", &shell, opt, value]);
    }
    let panes = |names: &str| {
        Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .args(["panes", names])
            .env("COCKPIT_TMUX", format!("tmux -L {sock}"))
            .env_remove("TMUX")
            .output()
            .unwrap()
    };
    let (out, bill) = (
        panes("id,state,review,session,agent,made"),
        panes("id,bill_mod,bill,bill_file,bill_said"),
    );
    server.stop();
    let line = |out: &std::process::Output, p: &str| {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines().find(|l| l.starts_with(&format!("{p}\u{1f}"))).map(String::from)
    };
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        line(&out, &claude),
        Some(format!("{claude}\u{1f}a b c d\u{1f}sent\u{1f}u v\u{1f}1\u{1f}"))
    );
    assert_eq!(line(&out, &shell), Some(format!("{shell}\u{1f}\u{1f}\u{1f}w\u{1f}0\u{1f}m 1")));
    assert_eq!(bill.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&bill.stderr));
    assert_eq!(line(&bill, &shell), Some(format!("{shell}\u{1f}held\u{1f}2\u{1f}/t/2\u{1f}on 2")));
    assert_eq!(line(&bill, &claude), Some(format!("{claude}\u{1f}\u{1f}\u{1f}\u{1f}")));
}
