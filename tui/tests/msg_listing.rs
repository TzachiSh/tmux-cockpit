//! #2718: `msg who` reads its list of the panes through the one pane listing, so a listing tmux's
//! format time limit cut is read again, and one cut at each of its three reads is refused with
//! why. `send` checks its `<to>` against the same list. Here through a stand-in tmux that answers
//! list-panes with pane %1's row, cut in each of the first `STUB_CUTS` listings
//! ([`fake::LISTED`]). who's label column (#2683) is read off the same listing.
mod fake;

use cockpit_tui::data::Field;
use std::path::Path;
use std::process::{Command, Stdio};

/// `msg who` from pane %1, with %1's row cut in the first `cuts` listings: its exit, stdout,
/// stderr and how many listings it made.
fn who(tag: &str, cuts: u32) -> (Option<i32>, String, String, usize) {
    who_as(tag, cuts, "", true, &[])
}

/// [`who`], %1 publishing `sess`, its row holding the fields `more` sets too, and with `listed`
/// false the read of the agent list failing, as a tmux that does not answer it.
fn who_as(tag: &str, cuts: u32, sess: &str, listed: bool, more: &[(Field, &str)]) -> (Option<i32>, String, String, usize) {
    let t = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("msg-listing-{tag}-{}", std::process::id())));
    std::fs::create_dir_all(t.join("bin")).unwrap();
    let s = t.display();
    let mut set = vec![
        (Field::Id, "%1"),
        (Field::Wher, "t:0"),
        (Field::Name, "win"),
        (Field::Cmd, "bash"),
        (Field::Pid, "101"),
        (Field::Win, "@1"),
        (Field::Sess, sess),
    ];
    set.extend_from_slice(more);
    let row = fake::board_row_at(&set);
    let glob = if listed { "printf '|claude|codex|'" } else { "exit 1" };
    std::fs::write(t.join("rows"), row + "\n").unwrap();
    // not named tmux: who needs TMUX set, and the test guard refuses a plain `tmux` with TMUX set
    // and no -L or -S (data::refuses), so nothing would run
    fake::stub_tmux(
        &t.join("bin/msg-tmux"),
        &format!(
            "{listed}case \"$1\" in\n\
             list-panes) echo >> '{s}/listings'; listed \"$@\" < '{s}/rows' ;;\n\
             show-option) {glob} ;;\n\
             esac\n",
            listed = fake::LISTED
        ),
    );
    // no agent in the pane's process tree: no proc under the root, and a ps that lists none
    fake::write_exec(&t.join("bin/ps"), "#!/bin/sh\n");
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["msg", "who"])
        .env("PATH", format!("{s}/bin:{}", std::env::var("PATH").unwrap_or_default()))
        .env("COCKPIT_TMUX", format!("{s}/bin/msg-tmux"))
        .env("TMUX", "/s/default,1,0")
        .env("TMUX_PANE", "%1")
        .env("HOME", s.to_string())
        .env("CLAUDE_CONFIG_DIR", format!("{s}/.claude"))
        .env("XDG_STATE_HOME", format!("{s}/state"))
        .env("COCKPIT_PROC_DIR", format!("{s}/proc"))
        .env("STUB_CUTS", cuts.to_string())
        .env("STUB_CUTN", format!("{s}/cutn"))
        .env_remove("COCKPIT_LOG")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let listings = std::fs::read_to_string(t.join("listings")).unwrap_or_default().lines().count();
    (out.status.code(), text(&out.stdout), text(&out.stderr), listings)
}

/// #2718: a listing whose row tmux's time limit cut is read again, and the pane is in the list.
/// Before, the cut row was left out, and who refused its own pane as no pane of the server.
#[test]
fn a_listing_cut_once_is_read_again_and_who_finds_its_pane() {
    assert_eq!(who("cutonce", 1), (Some(0), String::new(), String::new(), 2));
}

/// #2718: a listing cut at each of its three reads is refused with why, in the listing's own
/// words. Before, who refused with "pane %1 is not a pane of this tmux server", which it is.
#[test]
fn a_listing_cut_at_each_read_is_refused_with_why() {
    let why = "cockpit-tui: msg: cannot list the panes of this tmux server: tmux cut the pane listing three times\n";
    assert_eq!(who("cutall", 3), (Some(1), String::new(), why.to_string(), 3));
}

/// #2683: who's last field is the label `cockpit-tui label` gives the pane, and empty while tmux
/// does not answer the read of the agent list, which one line on stderr then says, after the list.
#[test]
fn who_ends_each_line_with_the_label_and_leaves_it_empty_while_the_agent_list_is_unread() {
    const SESS: &str = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
    let fields = |out: &str| {
        out.lines()
            .map(|l| l.split('\t').map(String::from).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    let (code, out, err, _) = who_as("labeled", 0, SESS, true, &[]);
    let lines = fields(&out);
    assert_eq!((code, lines.len(), err.as_str()), (Some(0), 1, ""), "{out}");
    assert_eq!(
        (lines[0].len(), lines[0][0].as_str(), lines[0][3].as_str()),
        (4, "3f2a9c0d1e4b4a678c9d0e1f2a3b4c5d", "t:0 · win")
    );
    let (code, out, err, _) = who_as("unlabeled", 0, SESS, false, &[]);
    let unread = fields(&out);
    let said = "cockpit-tui: msg: who leaves a label empty: tmux did not answer the read of the agent list, @cockpit_agents_glob\n";
    assert_eq!((code, err.as_str()), (Some(0), said), "{out}");
    assert_eq!(unread.len(), 1, "{out}");
    assert_eq!((unread[0].len(), unread[0][3].as_str()), (4, ""), "{out}");
    assert_eq!(unread[0][..3], lines[0][..3], "the other fields stay as they were");
}

/// #2467: who names a shell pane's folder by the one rule, @cockpit_dir when it is a folder, else
/// its cwd, never @cockpit_cwd, the hook cwd a claude that ran in the pane left behind. Before,
/// who named that stale folder.
#[test]
fn who_names_a_shell_panes_cwd_not_an_old_hook_cwd() {
    const SESS: &str = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
    let d = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("msg-listing-dirs-{}", std::process::id())));
    let (cwd, hook) = (d.join("cwd"), d.join("hook"));
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&hook).unwrap();
    let (cwd, hook) = (cwd.display().to_string(), hook.display().to_string());
    let (code, out, err, _) = who_as("hookcwd", 0, SESS, true, &[(Field::Path, &cwd), (Field::Cwd, &hook)]);
    let line: Vec<&str> = out.trim_end_matches('\n').split('\t').collect();
    assert_eq!((code, err.as_str(), line.len()), (Some(0), "", 4), "{out}");
    assert_eq!(line[2], cwd, "{out}");
}
