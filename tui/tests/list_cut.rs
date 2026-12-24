//! #2718: `cockpit-tui --json` and `cockpit-tui sessions` read the panes through the one pane
//! listing, so a listing tmux's format time limit cut at each of its three reads is no list: each
//! exits with why, in the listing's own words. Here through a stand-in tmux that answers list-panes
//! with the rows given, cut in each of the first `STUB_CUTS` listings ([`fake::LISTED`]).
mod fake;

use cockpit_tui::data::Field;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// `cockpit-tui <args>` with list-panes answering `rows`, each cut in the first `cuts`
/// listings, or failing with `fail` on its stderr when `fail` is not empty: its exit, stdout and
/// stderr, and the lines it wrote to its log, `COCKPIT_LOG`, each without its stamp (#2699).
fn run(tag: &str, args: &[&str], rows: &str, cuts: u32, fail: &str) -> ((Option<i32>, String, String), Vec<String>) {
    let t = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("list-cut-{tag}-{}", std::process::id())));
    std::fs::create_dir_all(t.join("bin")).unwrap();
    let s = t.display();
    std::fs::write(t.join("rows"), rows).unwrap();
    std::fs::write(t.join("fail"), fail).unwrap();
    // #2699: `state sweep` walks a window, and the poll's start reads no pid, the poll not off and
    // a dir recorded, so it goes on to its dirs' listing
    let sweep = args.first() == Some(&"state");
    if sweep {
        std::fs::write(t.join("sweep"), "").unwrap();
    }
    // not named tmux, as the test guard (data::refuses) refuses a plain `tmux` that would reach a
    // caller's server
    fake::stub_tmux(
        &t.join("bin/cut-tmux"),
        &format!(
            "{listed}case \"$1\" in\n\
             list-panes) [ ! -s '{s}/fail' ] || {{ cat '{s}/fail' >&2; exit 1; }}; listed \"$@\" < '{s}/rows' ;;\n\
             show-option) printf '|claude|codex|' ;;\n\
             list-windows) [ ! -e '{s}/sweep' ] || printf '@1\\n' ;;\n\
             display-message) [ ! -e '{s}/sweep' ] || printf '||1|\\n' ;;\n\
             esac\n",
            listed = fake::LISTED
        ),
    );
    // no agent in a pane's process tree: no proc under the root, and a ps that lists none
    fake::write_exec(&t.join("bin/ps"), "#!/bin/sh\n");
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    // no controlling terminal, so a picker that goes on to draw finds no /dev/tty and exits
    // rather than take the terminal the tests run in
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    };
    if sweep {
        c.env_remove("COCKPIT_NO_AUTOSTART");
    }
    let out = c
        .args(args)
        .env("PATH", format!("{s}/bin:{}", std::env::var("PATH").unwrap_or_default()))
        .env("COCKPIT_TMUX", format!("{s}/bin/cut-tmux"))
        .env("HOME", s.to_string())
        .env("CLAUDE_CONFIG_DIR", format!("{s}/.claude"))
        .env("XDG_STATE_HOME", format!("{s}/state"))
        .env("COCKPIT_PROC_DIR", format!("{s}/proc"))
        .env("STUB_CUTS", cuts.to_string())
        .env("STUB_CUTN", format!("{s}/cutn"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("COCKPIT_LOG", format!("{s}/tui.log"))
        .env_remove("COCKPIT_ACTION")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let log = std::fs::read_to_string(t.join("tui.log")).unwrap_or_default();
    let log = log.lines().map(|l| l.split_once(' ').map_or(l, |(_, s)| s).to_string()).collect();
    ((out.status.code(), text(&out.stdout), text(&out.stderr)), log)
}

/// The three lines a listing labelled `label` writes in the log when tmux cut it at each read.
fn cut_lines(label: &str) -> Vec<String> {
    vec![
        format!("tmux cut {label} -, try 1 of 3"),
        format!("tmux cut {label} -, try 2 of 3"),
        format!("tmux cut the {label} - three times"),
    ]
}

/// #2718: `--json` with every read of the listing cut exits 1 with why, and prints no list.
/// Before, the cut row was left out, and it printed `[]` and exit 0, as for a server with no agent.
/// Each cut writes its line in the log, with the fleet listing's label (#2699).
#[test]
fn json_with_the_listing_cut_at_each_read_exits_1_and_says_why() {
    let row = fake::board_row_at(&[
        (Field::Id, "%1"),
        (Field::Wher, "t:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "running"),
        (Field::Pid, "101"),
        (Field::Win, "@1"),
    ]);
    let why = "cockpit-tui: tmux cut the pane listing three times\n";
    let (said, log) = run("json", &["--json"], &(row + "\n"), 99, "");
    assert_eq!(said, (Some(1), String::new(), why.to_string()));
    assert_eq!(log, cut_lines("fleet listing"));
}

/// #2718: the sessions popup with every read of the listing cut exits 2 with why before it opens.
/// Before, the cut row was left out, and it went on to open a list without that session. Each cut
/// writes its line in the log, with the sessions listing's label (#2699).
#[test]
fn sessions_with_the_listing_cut_at_each_read_exits_2_and_says_why() {
    let rec = ["$1", "1", "100", "0", "1", "%1", "1", "running", "", "", "win", "s"].join("\u{1f}");
    let why = "cockpit-tui: sessions: tmux cut the pane listing three times\n";
    let (said, log) = run("sessions", &["sessions"], &(rec + "\n"), 99, "");
    assert_eq!(said, (Some(2), String::new(), why.to_string()));
    assert_eq!(log, cut_lines("sessions listing"));
}

/// #2699: `state sweep` goes on to the poll's start, whose list of recorded dirs is the pane
/// listing labelled `poll dirs`: cut at each read, it writes its three lines in the log.
#[test]
fn a_sweep_whose_dirs_listing_is_cut_at_each_read_logs_poll_dirs() {
    let rec = fake::board_row_at(&[(Field::Id, "%1"), (Field::Cmd, "bash"), (Field::Win, "@1")]);
    let (_, log) = run("sweep", &["state", "sweep"], &(rec + "\n"), 99, "");
    assert_eq!(log, cut_lines("poll dirs"));
}

/// #2718: the sessions popup on a list-panes call that fails exits 2 with tmux's own words, as
/// `data::listing_why` gives a failed call, where it said "tmux is not reachable" before
/// `sessions::fetch` read through the one pane listing.
#[test]
fn sessions_on_a_failed_call_exits_2_with_tmuxs_words() {
    let why = "cockpit-tui: sessions: no server running on /t/s\n";
    assert_eq!(
        run("sessions-fail", &["sessions"], "", 0, "no server running on /t/s").0,
        (Some(2), String::new(), why.to_string())
    );
}
