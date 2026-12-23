//! The data layer's caches, classifier and pane reads, driven through PATH
//! shims: no real tmux, no real ps, no clock assertion and no sleep. Every
//! fixture is a literal, so a failure names one behaviour and not the box.
mod fake;

use cockpit_tui::data::gitsafe::{NoFilters, SAFE, no_filters, tree_stat};
use cockpit_tui::data::{
    Field, Pane, State, git_facts, list_fleet, list_panes, preview, screen, split_cursor, subagents::take_unread, view,
};
use fake::write_exec;
use ratatui::style::Color;
use std::fs::{FileTimes, OpenOptions};
use std::path::{Path, PathBuf};

/// `vars` set under fake's lock, whose token this keeps, and put back when it drops.
struct Env<'a> {
    old: Vec<(&'static str, Option<String>)>,
    held: fake::Held<'a>,
}

impl<'a> Env<'a> {
    fn set(held: fake::Held<'a>, vars: &[(&'static str, String)]) -> Self {
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: fake's environment lock is held for the whole lifetime of this guard.
            unsafe { fake::set_var(held.token(), k, v) };
        }
        Env { old, held }
    }
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        let held = self.held.token();
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(held, k, v),
                    None => fake::remove_var(held, k),
                }
            }
        }
    }
}

/// PATH, HOME and COCKPIT_* are process-global while cargo runs tests on threads, so
/// every rig holds fake's environment lock for its lifetime and puts the vars back.
pub struct Rig {
    dir: PathBuf,
    env: Env<'static>,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        // the runner unset the caller's log, cache and state, which a lookup uses (#1066);
        // checked under the lock, as a sibling sets COCKPIT_LOG under it (#1089, #1110)
        let lock = fake::env_lock();
        fake::checked_state_held(&lock);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let d = dir.display().to_string();
        // capture-pane with no fixture is the dead-pane case: exit 1, no stdout. list-panes gives
        // the rows as each listing asks for them (#2718).
        fake::stub_tmux(
            &dir.join("bin/tmux"),
            &format!(
                "{listed}case \"$1\" in\n\
                 list-panes) listed \"$@\" < {d}/rows ;;\n\
                 show-option) case \"$*\" in *@cockpit_warn_5h*) echo 5h >> {d}/warn_reads; [ ! -e {d}/warn_fail_5h ] || exit 1; \
                 cat {d}/warn_5h 2>/dev/null || : ;; \
                 *@cockpit_warn_7d*) echo 7d >> {d}/warn_reads; [ ! -e {d}/warn_fail_7d ] || exit 1; \
                 cat {d}/warn_7d 2>/dev/null || : ;; \
                 *) printf '|claude|codex|aider|cursor|opencode|gemini|crush|' ;; esac ;;\n\
                 capture-pane) [ -f {d}/cap ] || exit 1; cat {d}/cap ;;\n\
                 esac\n",
                listed = fake::LISTED
            ),
        );
        write_exec(&dir.join("bin/ps"), &format!("#!/bin/sh\ncat {d}/ps\n"));
        write_exec(&dir.join("bin/claude"), &format!("#!/bin/sh\necho 1 >> {d}/forks\nprintf '[]'\n"));
        // git fails: loc and diff are another lane's business, and a real repo
        // under $TMPDIR would make these rows depend on the box.
        write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
        std::fs::write(dir.join("rows"), "").unwrap();
        std::fs::write(dir.join("ps"), "").unwrap();
        let env = Env::set(
            fake::Held::Own(lock),
            &[
                ("PATH", format!("{d}/bin:{}", std::env::var("PATH").unwrap_or_default())),
                ("COCKPIT_TMUX", format!("{d}/bin/tmux")),
                // no proc under it: the walk falls back to the fake `ps`, not the box's pids
                ("COCKPIT_PROC_DIR", format!("{d}/proc")),
                ("HOME", d),
                ("COCKPIT_READONLY", "1".into()),
            ],
        );
        fake::assert_claude_is_the_rigs(&dir);
        Rig { dir, env }
    }

    /// The token of fake's lock, which the rig holds for its life.
    fn held(&self) -> &fake::EnvHeld {
        self.env.held.token()
    }

    /// The fake's list-panes rows, each padded to FIELDS' count as tmux prints it (#1374).
    fn rows(&self, rows: &[String]) {
        let padded: Vec<String> = rows.iter().map(String::as_str).map(fake::board_whole).collect();
        self.rows_as_is(&padded);
    }

    /// The rows as given, unpadded: only for a row deliberately short of FIELDS (#1374),
    /// never a second way to write a normal row.
    fn rows_as_is(&self, rows: &[String]) {
        std::fs::write(self.dir.join("rows"), rows.join("\n") + "\n").unwrap();
    }

    /// A fake proc root: `(pid, comm, children)`; the walk reads it, not `ps`.
    fn proc(&self, procs: &[(&str, &str, &str)]) {
        let root = self.dir.join("proc");
        std::fs::create_dir_all(root.join("self/task")).unwrap();
        for (pid, comm, kids) in procs {
            let d = root.join(pid);
            std::fs::create_dir_all(d.join("task").join(pid)).unwrap();
            std::fs::write(d.join("task").join(pid).join("children"), kids).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
        }
    }

    fn ps(&self, table: &str) {
        std::fs::write(self.dir.join("ps"), table).unwrap();
    }

    /// `$HOME/.claude/projects/<slug>/<sess>.jsonl`; the slug of `/w` is `-w`.
    fn transcript(&self, sess: &str, body: &str) -> PathBuf {
        self.transcript_in("-w", sess, body)
    }

    fn transcript_in(&self, slug: &str, sess: &str, body: &str) -> PathBuf {
        self.transcript_under(".claude", slug, sess, body)
    }

    /// `$HOME/<cfg>/projects/<slug>/<sess>.jsonl`: a transcript of the account whose dir is `cfg`.
    fn transcript_under(&self, cfg: &str, slug: &str, sess: &str, body: &str) -> PathBuf {
        let dir = self.dir.join(format!("{cfg}/projects/{slug}"));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{sess}.jsonl"));
        std::fs::write(&p, body).unwrap();
        p
    }

    /// #1814: the accounts under the rig's HOME: `.claude`, which is `main`, and each
    /// `.claude-<name>` in `names`. `.claude-9.old` is made too, its name outside the rule, so it
    /// is no account.
    fn accounts(&self, names: &[&str]) {
        for d in [".claude", ".claude-9.old"] {
            std::fs::create_dir_all(self.dir.join(d)).unwrap();
        }
        names.iter().for_each(|n| self.claude_dir(n));
    }

    /// #1814: the account folder `.claude-<name>` under the rig's HOME.
    fn claude_dir(&self, name: &str) {
        std::fs::create_dir_all(self.dir.join(format!(".claude-{name}"))).unwrap();
    }

    /// #1602: `@cockpit_warn_5h` and `@cockpit_warn_7d`, as the fake's show-option prints them. A
    /// file not there is an option not set: the fake prints nothing and exits 0, as tmux does.
    fn lines(&self, five: &str, week: &str) {
        std::fs::write(self.dir.join("warn_5h"), five).unwrap();
        std::fs::write(self.dir.join("warn_7d"), week).unwrap();
    }

    /// #1602: the fake's show-option of either warning line fails, as a tmux that cannot answer.
    fn lines_unreadable(&self) {
        self.line_fails("5h");
        self.line_fails("7d");
    }

    /// #1709: the fake's show-option of the one line `line`, `5h` or `7d`, fails.
    fn line_fails(&self, line: &str) {
        std::fs::write(self.dir.join(format!("warn_fail_{line}")), "").unwrap();
    }

    /// #1709: after [`Rig::line_fails`], the fake's show-option of `line` answers again.
    fn line_answers(&self, line: &str) {
        std::fs::remove_file(self.dir.join(format!("warn_fail_{line}"))).unwrap();
    }

    /// #1602: the warning lines the fake was asked for, `5h` and `7d`, in order.
    fn lines_read(&self) -> String {
        std::fs::read_to_string(self.dir.join("warn_reads")).unwrap_or_default()
    }

    fn capture(&self, body: &str) {
        std::fs::write(self.dir.join("cap"), body).unwrap();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One `list-panes -F` row: 13 `\037` fields, `-` where the option is unset.
fn row_at(id: &str, wher: &str, cmd: &str, state: &str, sess: &str, pid: &str, path: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, wher),
        (Field::Name, "win"),
        (Field::Cmd, cmd),
        (Field::State, state),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, sess),
        (Field::Path, path),
        (Field::Pid, pid),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ])
}

fn row(id: &str, cmd: &str, state: &str, sess: &str, pid: &str) -> String {
    row_at(id, "w:0", cmd, state, sess, pid, "/w")
}

fn get<'a>(ps: &'a [Pane], id: &str) -> &'a Pane {
    ps.iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("{id} missing from {:?}", ps.iter().map(|p| &p.id).collect::<Vec<_>>()))
}

fn ids(ps: &[Pane]) -> Vec<&str> {
    ps.iter().map(|p| p.id.as_str()).collect()
}

/// A transcript re-read after an untouched `(len, mtime)` is the 0.1 s-per-tick
/// bill the gate exists to avoid. The second line is rewritten in place at the
/// same byte length with the mtime restored, so only a re-read can see it.
#[test]
fn an_unchanged_transcript_is_not_reread() {
    let r = Rig::new("mtime");
    let p = r.transcript(
        "s1",
        "{\"type\":\"user\",\"timestamp\":\"2026-08-27T00:00:00.000Z\",\"message\":{\"content\":\"go\"}}\n\
         {\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{\"command\":\"echo one\"}}]}}\n",
    );
    r.rows(&[row("%1", "claude", "running", "s1", "100")]);

    assert_eq!(get(&list_panes().unwrap(), "%1").doing, "Bash: echo one");

    let md = std::fs::metadata(&p).unwrap();
    let before = std::fs::read_to_string(&p).unwrap();
    let poisoned = before.replace("echo one", "echo two");
    assert_eq!(poisoned.len(), before.len(), "the poison must not move the length");
    std::fs::write(&p, &poisoned).unwrap();
    OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_times(FileTimes::new().set_modified(md.modified().unwrap()))
        .unwrap();

    assert_eq!(
        get(&list_panes().unwrap(), "%1").doing,
        "Bash: echo one",
        "the tail was parsed again although (len, mtime) never moved"
    );
}

/// Rule 72: the classifier is the process tree. Claude renames itself to its
/// version, so `pane_current_command` reads `node` or a version string on a live
/// agent and a plain shell on one that has exited.
#[test]
fn agent_panes_come_from_the_process_tree_and_not_from_a_name() {
    let r = Rig::new("tree");
    // 200/201: a shell whose child renamed itself to its version. 202: the
    // agent exited, only the shell is left. 203: the shell of a session named
    // for claude, which minted a bogus row under the string heuristic.
    r.ps("200 1 -bash\n201 200 2_1_246\n202 1 zsh\n203 1 zsh\n");
    r.rows(&[
        row("%1", "node", "-", "s1", "200"),
        row("%2", "zsh", "-", "s2", "202"),
        row_at("%3", "henosis-claude-resume:0", "zsh", "-", "s3", "203", "/w"),
    ]);

    assert_eq!(ids(&list_panes().unwrap()), ["%1"]);
}

/// #492: with a proc root, the tree comes from `children` files and `ps` is not
/// asked: the fake `ps` here lists only a shell, so a verdict of "agent" can
/// only have come from the grandchild under /proc.
#[test]
fn a_pane_tree_is_walked_under_proc_and_ps_is_not_asked() {
    let r = Rig::new("procwalk");
    r.ps("");
    r.proc(&[
        ("400", "bash", "401 "),
        ("401", "sh", "402 "),
        ("402", "2.1.318", ""),
        ("410", "zsh", ""),
    ]);
    r.rows(&[row("%1", "bash", "-", "s1", "400"), row("%2", "zsh", "-", "s2", "410")]);

    assert_eq!(ids(&list_panes().unwrap()), ["%1"]);
}

/// A `ps` row can name itself as its own parent (pid 1, a reparented zombie);
/// the walk queued it forever and the tick never returned.
#[test]
fn a_self_parenting_ps_row_does_not_wedge_the_walk() {
    let r = Rig::new("cycle");
    r.ps("300 300 claude\n301 300 sh\n");
    r.rows(&[row("%1", "claude", "running", "-", "300")]);

    assert_eq!(ids(&list_panes().unwrap()), ["%1"]);
}

/// Rule 73: `capture-pane` exit 1 with empty stdout is a dead pane, and a blank
/// preview would draw it as a live, idle one.
#[test]
fn a_dead_pane_is_an_error_and_not_a_blank_preview() {
    let r = Rig::new("gone");
    assert_eq!(preview("%9", 5), None);

    r.capture("one\ntwo\nthree\n");
    assert_eq!(preview("%9", 2).as_deref(), Some("two\nthree"));
}

/// Rule 73's other half: the preview cap is a byte offset into text that is
/// valid UTF-8 but not ASCII, and slicing mid-glyph panics. Every char here is
/// three bytes, so the cut lands inside one.
#[test]
fn the_preview_cap_snaps_to_a_char_boundary() {
    let r = Rig::new("snap");
    r.capture(&"€".repeat(30_000));

    let p = preview("%9", 200).unwrap();
    assert!(p.len() <= 64 * 1024, "preview not capped: {} bytes", p.len());
    assert!(p.chars().all(|c| c == '€'), "the cut split a glyph");
    assert_eq!(p.len() % 3, 0);
}

/// #284: ansi-to-tui drops the rest of a line after an OSC 8 link ending in
/// `ESC \`, the form tmux emits, so every OSC goes, whatever ends it.
#[test]
fn the_preview_drops_osc_sequences_whatever_ends_them() {
    let r = Rig::new("osc");
    r.capture("pre \x1b]8;;https://ex.com\x1b\\LINK\x1b]8;;\x1b\\ after\nb \x1b]8;;u\x07L\x1b]8;;\x07 z\n\x1b]0;title\x07t\n");
    assert_eq!(preview("%9", 5).as_deref(), Some("pre LINK after\nb L z\nt"));
}

/// #284: the 64 KB cap can land inside an escape, whose tail then reads as
/// text; a cut starts at the next line instead.
#[test]
fn a_cap_inside_an_escape_starts_at_the_next_line() {
    let r = Rig::new("cut");
    // 116 bytes a line with its newline: the cut lands 3 bytes into an escape
    let line = format!("\x1b[38;5;196m{}\x1b[0m", "x".repeat(100));
    r.capture(&vec![line.as_str(); 1000].join("\n"));
    let p = preview("%9", 1000).unwrap();
    assert!(p.len() <= 64 * 1024, "{} bytes", p.len());
    assert!(p.split('\n').all(|l| l == line), "a cut line: {:?}", &p[..24]);
}

// ---------------------------------------------- the right pane's view (#284)

/// A visible screen of `h` rows: `body` from the top, blank rows below.
fn scr(body: &[&str], h: usize) -> String {
    let mut rows: Vec<String> = body.iter().map(|s| s.to_string()).collect();
    rows.resize(h, String::new());
    rows.join("\n")
}

#[test]
fn a_short_screen_is_drawn_from_the_top_as_the_pane_shows_it() {
    // a cleared terminal: the prompt on row 0, the cursor after it
    assert_eq!(view(&scr(&["$ "], 40), Some(0), 20), "$ ");
    // a short shell: three rows used, the cursor on the next
    assert_eq!(view(&scr(&["$ ls", "a b", "$ "], 40), Some(2), 20), "$ ls\na b\n$ ");
}

#[test]
fn a_taller_screen_with_the_cursor_at_the_bottom_shows_the_bottom() {
    let rows: Vec<String> = (0..40).map(|k| format!("r{k}")).collect();
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    let v = view(&scr(&refs, 40), Some(39), 5);
    assert_eq!(v, "r35\nr36\nr37\nr38\nr39");
}

#[test]
fn a_cursor_below_the_text_in_a_taller_screen_stays_in_view() {
    // text to row 25, the cursor on row 30 past blank rows: the view ends there
    let rows: Vec<String> = (0..=25).map(|k| format!("r{k}")).collect();
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    let v = view(&scr(&refs, 40), Some(30), 10);
    let got: Vec<&str> = v.split('\n').collect();
    assert_eq!(got.len(), 10);
    assert_eq!((got[0], got[4], got[9]), ("r21", "r25", ""), "rows 21-30, the cursor's row last");
}

#[test]
fn a_hidden_cursor_ends_the_view_at_the_last_row_with_text() {
    let rows: Vec<String> = (0..=25).map(|k| format!("r{k}")).collect();
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_eq!(view(&scr(&refs, 40), None, 3), "r23\nr24\nr25");
    assert_eq!(view(&scr(&[], 40), None, 3), "", "nothing on screen, no cursor: nothing");
}

#[test]
fn a_claude_code_screen_shows_its_input_box() {
    // output on top, the box near the bottom with the cursor in it, a status line under it
    let mut rows: Vec<String> = (0..30).map(|k| format!("output {k}")).collect();
    rows.extend(["╭────╮".into(), "│ > ▏│".into(), "╰────╯".into(), "  ? for shortcuts".into()]);
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    // Claude Code hides the terminal's cursor and draws its own
    let v = view(&scr(&refs, 40), None, 6);
    assert_eq!(v, "output 28\noutput 29\n╭────╮\n│ > ▏│\n╰────╯\n  ? for shortcuts");
}

/// 40 rows, every one with text, `r0`..`r39`: a full-screen TUI.
fn full() -> String {
    (0..40).map(|k| format!("r{k}")).collect::<Vec<_>>().join("\n")
}

#[test]
fn a_vim_like_screen_with_the_cursor_near_the_top_shows_the_top() {
    // vim on line 2 of a full screen: tmux's py = 1 - 20/3, clamped to 0
    let v = view(&full(), Some(1), 20);
    let got: Vec<&str> = v.split('\n').collect();
    assert_eq!((got.len(), got[0], got[1]), (20, "r0", "r1"), "the cursor row shows");
}

#[test]
fn a_visible_cursor_mid_screen_sits_a_third_down_the_view() {
    // cursor on row 20, 21 rows shown: the view starts at 20 - 21/3 = 13
    let v = view(&full(), Some(20), 21);
    let got: Vec<&str> = v.split('\n').collect();
    assert_eq!((got[0], got[7], got.len()), ("r13", "r20", 21), "the cursor is row 7 of 21");
}

#[test]
fn a_hidden_cursor_on_a_full_screen_shows_its_last_rows() {
    // htop: no cursor, text to the last row
    assert_eq!(view(&full(), None, 3), "r37\nr38\nr39");
}

#[test]
fn a_row_of_colour_only_is_no_text() {
    let s = scr(&["text", "\x1b[48;5;236m      \x1b[0m"], 10);
    assert_eq!(view(&s, None, 5), "text", "an SGR-painted blank row is not content");
}

#[test]
fn the_cursor_line_ends_the_capture() {
    assert_eq!(split_cursor("a\nb\n\n1 2\n"), Some(("a\nb\n", Some(2))));
    assert_eq!(split_cursor("a\n0 7\n"), Some(("a", None)), "a hidden cursor");
    assert_eq!(split_cursor("a\nb\n"), None, "no cursor line: not a capture we asked for");
    assert_eq!(split_cursor(""), None);
}

/// #284: `screen` reads the capture and its cursor line from one tmux call,
/// drops OSC sequences, picks the view and caps it.
#[test]
fn screen_reads_the_view_off_one_capture() {
    let r = Rig::new("scr");
    r.capture("pre \x1b]8;;u\x1b\\LINK\x1b]8;;\x1b\\ after\nnext\n\n\n1 3\n");
    assert_eq!(
        screen("%9", 10).as_deref(),
        Some("pre LINK after\nnext\n\n"),
        "OSC out, the view to the cursor's row"
    );
    r.capture("a\nb\n");
    assert_eq!(screen("%9", 10), None, "no cursor line: not the capture asked for");
}

#[test]
fn a_screen_over_the_cap_keeps_its_newest_rows_where_they_were() {
    let r = Rig::new("scrcap");
    let line = format!("\x1b[38;5;196m{}\x1b[0m", "x".repeat(100));
    r.capture(&format!("{}\n0 0\n", vec![line.as_str(); 1000].join("\n")));
    let v = screen("%9", 1000).unwrap();
    let rows: Vec<&str> = v.split('\n').collect();
    assert!(v.len() <= 64 * 1024 + 1000, "{} bytes", v.len());
    assert_eq!(rows.len(), 1000, "the rows the cap took are blank, not gone");
    assert!(rows[0].is_empty() && rows[999] == line, "{:?} .. {:?}", rows[0], rows[999]);
    assert!(rows.iter().all(|l| l.is_empty() || *l == line), "no row cut inside an escape");
}

/// Rules 22, 66 and 67: what the tail says when the hooks said nothing. `doing`
/// prefers the command over the description; an AskUserQuestion is open until a
/// `tool_result` closes it; an interrupt ends the turn without closing one.
#[test]
fn the_transcript_lifecycle_drives_state_when_the_hooks_are_silent() {
    let r = Rig::new("life");
    r.ps("100 1 claude\n");
    let user =
        |t: &str, c: &str| format!("{{\"type\":\"user\",\"timestamp\":\"2026-08-27T00:00:{t}.000Z\",\"message\":{{\"content\":{c}}}}}\n");
    let ask = |t: &str, id: &str| {
        format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:{t}.000Z\",\"message\":{{\"stop_reason\":\"tool_use\",\
             \"content\":[{{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"AskUserQuestion\",\"input\":{{\"question\":\"which?\"}}}}]}}}}\n"
        )
    };
    // The real interrupt row is the array form: 36 of the 38 on this box, the
    // two string ones being /compact continuations that quote the phrase.
    let interrupt = user(
        "30",
        "[{\"type\":\"text\",\"text\":\"[Request interrupted by user for tool use]\"}]",
    );
    let interrupt_str = user("30", "\"[Request interrupted by user]\"");

    r.transcript("ask", &(user("00", "\"go\"") + &ask("01", "tu1")));
    r.transcript(
        "answered",
        &(user("00", "\"go\"") + &ask("01", "tu1") + &user("09", "[{\"type\":\"tool_result\",\"tool_use_id\":\"tu1\",\"content\":\"A\"}]")),
    );
    // The `end_turn` row is not the last row in a live file: attachment and
    // custom-title rows land after it and must not reopen the turn.
    r.transcript(
        "done",
        "{\"type\":\"assistant\",\"timestamp\":\"2020-01-01T00:00:00.000Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"all set\"}]}}\n\
         {\"type\":\"attachment\",\"timestamp\":\"2026-08-27T00:00:00.000Z\"}\n\
         {\"type\":\"custom-title\",\"timestamp\":\"2026-08-27T00:00:01.000Z\"}\n",
    );
    r.transcript(
        "stopped",
        &(user("00", "\"go\"")
            + "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\
               \"content\":[{\"type\":\"tool_use\",\"id\":\"t9\",\"name\":\"Bash\",\"input\":{\"description\":\"nap\",\"command\":\"sleep 100\"}}]}}\n"
            + &interrupt),
    );
    r.transcript("stopped-asking", &(user("00", "\"go\"") + &ask("01", "tu5") + &interrupt));
    r.transcript(
        "stopped-str",
        &(user("00", "\"go\"")
            + "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\
               \"content\":[{\"type\":\"tool_use\",\"id\":\"t8\",\"name\":\"Bash\",\"input\":{\"command\":\"sleep 1\"}}]}}\n"
            + &interrupt_str),
    );
    // <task-notification and friends are written by the harness, not typed:
    // 48 of 278 string user rows on this box, after the turn already ended.
    r.transcript(
        "injected",
        &("{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"end_turn\",\
           \"content\":[{\"type\":\"text\",\"text\":\"all set\"}]}}\n"
            .to_string()
            + &user("30", "\"<task-notification>a background task finished</task-notification>\"")),
    );
    r.rows(&[
        row("%1", "node", "-", "ask", "100"),
        row("%2", "node", "-", "answered", "100"),
        row("%3", "node", "-", "done", "100"),
        row("%4", "node", "-", "stopped", "100"),
        row("%5", "node", "-", "stopped-asking", "100"),
        row("%6", "node", "running", "done", "100"),
        row("%7", "node", "-", "injected", "100"),
        row("%8", "node", "-", "stopped-str", "100"),
    ]);
    let ps = list_panes().unwrap();

    assert_eq!(get(&ps, "%1").state, "needs-input", "an unanswered AskUserQuestion");
    assert_eq!(get(&ps, "%2").state, "running", "a tool_result closed the question");
    assert_eq!(get(&ps, "%3").state, "done", "end_turn, with later non-assistant rows");
    assert_eq!(get(&ps, "%4").state, "done", "the interrupt ended the turn");
    assert_eq!(get(&ps, "%5").state, "needs-input", "the interrupt left the question open");
    assert_eq!(get(&ps, "%6").state, "running", "@panestate outranks the transcript");
    // #1725: the board offers the switch only on the hooks' own state
    assert!(get(&ps, "%3").state_from_transcript, "the transcript gave %3 its done");
    assert!(!get(&ps, "%6").state_from_transcript, "%6's running is the hooks'");

    let done = get(&ps, "%3");
    assert_eq!(done.said, "all set");
    assert!(
        done.since > done.idle_since,
        "since must come off the assistant row ({:?}), not the newest row ({:?})",
        done.since,
        done.idle_since
    );

    let stopped_str = get(&ps, "%8");
    assert_eq!(stopped_str.state, "done", "the string interrupt form still terminates a turn");
    assert_eq!(stopped_str.asked, "go", "the string interrupt row is not a human turn either");

    let injected = get(&ps, "%7");
    assert_eq!(injected.state, "done", "a machine-injected row is not a new human turn");
    assert_eq!(injected.asked, "", "and it is not what the human asked");

    let stopped = get(&ps, "%4");
    assert_eq!(stopped.doing, "Bash: sleep 100", "command outranks description");
    assert_eq!(stopped.asked, "go", "the interrupt row is not a human turn");
}

/// Rule 70: the project slug maps every non-`[A-Za-z0-9-]` **byte** to `-`, not
/// every char, so a two-byte glyph in the cwd becomes two dashes. Per char the
/// path is one dash short and the session reads as having no transcript at all.
#[test]
fn a_non_ascii_cwd_finds_its_transcript() {
    let r = Rig::new("slug");
    r.transcript_in("-w--", "s1", BASH_ROW);
    r.rows(&[row_at("%1", "w:0", "claude", "running", "s1", "100", "/w\u{e9}")]);

    assert_eq!(get(&list_panes().unwrap(), "%1").doing, "Bash: echo one");
}

/// Rule 69: the window is >= 256 KB. At 64 KB a transcript busy enough to fill
/// it hides the open question behind its own padding, and the escalation never
/// fires because the small window did find *a* row -- just not that one.
#[test]
fn an_open_question_further_back_than_64k_is_still_found() {
    let r = Rig::new("window");
    r.ps("100 1 claude\n");
    let pad: String = (0..300)
        .map(|i| {
            format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:01:00.000Z\",\"message\":{{\"stop_reason\":\"tool_use\",\
                 \"content\":[{{\"type\":\"tool_use\",\"id\":\"p{i}\",\"name\":\"Bash\",\"input\":{{\"command\":\"{}\"}}}}]}}}}\n",
                "x".repeat(300)
            )
        })
        .collect();
    assert!(pad.len() > 64 * 1024 && pad.len() < 256 * 1024, "padding is {} bytes", pad.len());
    let ask = "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\
               \"content\":[{\"type\":\"tool_use\",\"id\":\"tu1\",\"name\":\"AskUserQuestion\",\"input\":{\"question\":\"which?\"}}]}}\n";
    r.transcript("s1", &(ask.to_string() + &pad));
    r.rows(&[row("%1", "node", "-", "s1", "100")]);

    assert_eq!(get(&list_panes().unwrap(), "%1").state, "needs-input");
}

const BASH_ROW: &str = "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\
     \"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{\"command\":\"echo one\"}}]}}\n";

/// A real repo under $TMPDIR, with fake's environment lock held so no Rig's git shim is
/// on PATH, and the box's own git config kept out.
struct Repo {
    dir: PathBuf,
    env: Env<'static>,
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let lock = fake::env_lock();
        let vars = [("GIT_CONFIG_GLOBAL", "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM", "1".into())];
        let env = Env::set(fake::Held::Own(lock), &vars);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo { dir, env };
        r.git(&["init", "-q", "-b", "main", "."]);
        r.write("f", "a\n");
        r.git(&["add", "-A"]);
        r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);
        r
    }

    /// git with TERM at its default and unblocked: the planted process filter is
    /// ended by a TERM from git, and with TERM ignored its `cat` and this git wait
    /// on each other for good (#1075). [`KEEPS_TERM`] set skips the reset.
    fn git(&self, args: &[&str]) -> std::process::Output {
        let mut c = std::process::Command::new("git");
        if std::env::var_os(KEEPS_TERM).is_none() {
            fake::at_default(&mut c, &[libc::SIGTERM]);
        }
        c.arg("-C").arg(&self.dir).args(args).output().unwrap()
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.dir.join(name), body).unwrap();
    }

    fn path(&self) -> String {
        self.dir.display().to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `prefix r`'s fleet test fixture (tests/run.sh, "+4 -0  ?3 new"): one tracked
/// line plus three one-line untracked files, the files counted once as new.
#[test]
fn the_diff_counts_untracked_files_like_prefix_r() {
    let r = Repo::new("stat");
    let name = r.dir.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(git_facts(&r.path()), (format!("{name}⑂main"), "clean".into(), r.path()));

    r.write("f", "a\nb\n");
    r.write("new1.txt", "x\n");
    r.write("new2.txt", "y\n");
    r.write("new3.txt", "z\n");
    // #454, the owner's pick: tracked lines only; prefix r's shell tree_diff still
    // counts the untracked lines, so the two differ here by design
    assert_eq!(git_facts(&r.path()).1, "+1 -0  ?3 new");
    let st = String::from_utf8_lossy(&r.git(&["status", "--porcelain"]).stdout).into_owned();
    assert!(st.contains("?? new1.txt"), "the stat touched the real index: {st}");
}

/// The agent owns its repo's config, and the board runs git in it: a planted
/// fsmonitor hook or filter driver must never run.
#[test]
fn planted_git_config_never_runs() {
    let r = Repo::new("plant");
    let marker = r.dir.join("../cockpit-tui-pwned-".to_string() + &std::process::id().to_string());
    let m = marker.display().to_string();
    let plant = |name: &str| {
        let p = r.dir.join(".git").join(name);
        write_exec(&p, &format!("#!/bin/sh\necho {name} >> '{m}'\ncat \"${{1:--}}\"\n"));
        p.display().to_string()
    };
    r.write("t", "a\n");
    r.write("g", "a\n");
    r.git(&["add", "t", "g"]);
    r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "t"]);
    r.git(&["config", "core.fsmonitor", &plant("fsmonitor")]);
    r.git(&["config", "filter.evil.clean", &plant("filter")]);
    r.git(&["config", "filter.evil.required", "true"]);
    r.git(&["config", "filter.proc.process", &plant("process")]);
    r.git(&["config", "diff.evil.textconv", &plant("textconv")]);
    r.git(&["config", "diff.external", &plant("external")]);
    r.write(".gitattributes", "f filter=evil\nt filter=proc\ng diff=evil\n");
    r.write("f", "a\nb\n");
    r.write("g", "b\n");
    // a tracked file touched but not changed: only a re-hash can tell, and it runs t's filter
    let touch = |secs: u64| {
        let t = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
        std::fs::File::options()
            .write(true)
            .open(r.dir.join("t"))
            .unwrap()
            .set_modified(t)
            .unwrap();
    };
    touch(100);

    // the control: plain git runs every plant, so each one is live
    r.git(&["ls-files", "-m"]);
    r.git(&["diff", "--numstat", "HEAD"]);
    // g alone: a patch of f would die in its required filter before reaching g
    r.git(&["diff", "HEAD", "--", "g"]);
    r.git(&["diff", "--no-ext-diff", "HEAD", "--", "g"]);
    let ran = std::fs::read_to_string(&marker).unwrap_or_default();
    for p in ["fsmonitor", "filter", "process", "textconv", "external"] {
        assert!(ran.contains(p), "the {p} plant never fired: {ran:?}");
    }
    std::fs::remove_file(&marker).unwrap();
    touch(200); // the control's diff may have refreshed the real index

    let (_, pm, _) = git_facts(&r.path());
    // #454: tracked lines only; the untracked file is `?1 new`
    assert_eq!(diffstat(&[&r.path()]).0, "2\t1\t1\t+2 -1  ?1 new\n");
    assert!(
        !marker.exists(),
        "a fetch ran planted config: {:?}",
        std::fs::read_to_string(&marker)
    );
    // f gains a line, g changes one, and the untracked .gitattributes is the one new
    // file, its lines no longer counted (#454)
    assert_eq!(pm, "+2 -1  ?1 new", "the hardened diff still measures the tree");
}

/// Set by [`forced_child`] alone, for the child of
/// [`a_forced_hang_of_the_planted_filter_is_ended_once_it_forms`], so that its git keeps
/// the ignored TERM it was handed and hangs, and for #1206's row, whose child runs no
/// git. A reader must not copy it into a row that means to pass (#1075).
const KEEPS_TERM: &str = "COCKPIT_TEST_GIT_KEEPS_TERM";

/// How long a handed run of the planted row may take: it passes in under a second,
/// so this bounds a hang and measures nothing (#1075).
const HANG_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the forced row waits for its hang to form. The planted row reaches its
/// first filtered git after a dozen plain ones, well under a second on an idle box, so
/// 10 s holds at four times slower and more. Only a red waits it out (#1075).
const FORM_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether `f` holds within `bound`, polled.
fn until(bound: std::time::Duration, mut f: impl FnMut() -> bool) -> bool {
    let t0 = std::time::Instant::now();
    while !f() {
        if t0.elapsed() >= bound {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    true
}

/// Whether `pid` is a process of this user's, read from /proc.
fn ours(pid: i32) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid cannot fail and touches no memory.
    let me = unsafe { libc::getuid() };
    std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == me)
}

/// Whether `pid` is ours, its comm `git`, and an argument of its cmdline `dir` whole.
fn a_git_in(pid: i32, dir: &str) -> bool {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let named = cmd.split(|&b| b == 0).any(|a| a == dir.as_bytes());
    ours(pid) && comm.trim_end() == "git" && named
}

/// Pids with `pred`, read from /proc.
fn pids_where(pred: impl Fn(i32) -> bool) -> Vec<i32> {
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let pids = all.filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok());
    pids.filter(|&p| pred(p)).collect()
}

/// Ends a handed child's hung git in `dir`, and with it the filter it waits on,
/// which then sees its stdin close. Each pid is read again as that git right
/// before the kill, and is left alone if the read fails or no longer matches.
fn end_hung_gits(dir: &str) {
    for pid in pids_where(|p| a_git_in(p, dir)) {
        if a_git_in(pid, dir) {
            // SAFETY: a pid read just now as our own git working in this row's folder.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// How many processes of ours have a cwd under `dir`, once none is left or after a
/// poll of [`HANG_BOUND`]. `dir` must have its links resolved, as the kernel gives a
/// cwd. A zombie has no cwd and is not counted.
fn left_under(dir: &Path) -> usize {
    let under = |p: i32| ours(p) && std::fs::read_link(format!("/proc/{p}/cwd")).is_ok_and(|c| c.starts_with(dir));
    until(HANG_BOUND, || pids_where(under).is_empty());
    pids_where(under).len()
}

/// Whether the hang has formed in `dir`: a cat of ours working there with TERM
/// ignored, and a git of ours naming `dir` waiting on its child (#1075). `dir` is
/// resolved, so a cwd, which the kernel gives resolved, and git's cmdline, which
/// holds the TMPDIR the row handed down, both carry this one form.
fn hang_formed(dir: &str) -> bool {
    let read = |p: i32, f: &str| std::fs::read_to_string(format!("/proc/{p}/{f}")).unwrap_or_default();
    let term = 1u64 << (libc::SIGTERM - 1);
    let ignores_term = |p: i32| {
        let st = read(p, "status");
        let bits = st.lines().find_map(|l| l.strip_prefix("SigIgn:"));
        bits.and_then(|b| u64::from_str_radix(b.trim(), 16).ok())
            .is_some_and(|b| b & term != 0)
    };
    let in_dir = |p: i32| std::fs::read_link(format!("/proc/{p}/cwd")).is_ok_and(|c| c == Path::new(dir));
    let cat = |p: i32| ours(p) && read(p, "comm").trim_end() == "cat" && in_dir(p) && ignores_term(p);
    let waiting = |p: i32| a_git_in(p, dir) && read(p, "wchan") == "do_wait";
    !pids_where(cat).is_empty() && !pids_where(waiting).is_empty()
}

/// [`planted_git_config_never_runs`] in this binary handed an ignored and blocked
/// TERM, with a TMPDIR of its own: the run, and how many of the processes it
/// started are left once any hung git is ended.
fn planted_row_handed() -> (Result<u32, String>, usize) {
    let name = format!("cockpit-tui-handed-git-held-{}", std::process::id());
    let tmp = fake::Scratch::fresh(std::env::temp_dir().join(name));
    // resolved once and used for all: the child's TMPDIR, so git's cmdline, and each cwd
    let canon = std::fs::canonicalize(&*tmp).unwrap();
    let env = [("TMPDIR", canon.to_str().unwrap())];
    let row = ["planted_git_config_never_runs"];
    let run = fake::handed(&row, &[libc::SIGTERM], &env, HANG_BOUND);
    for e in std::fs::read_dir(&canon).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("cockpit-tui-git-plant-") {
            end_hung_gits(e.path().to_str().unwrap());
        }
    }
    (run, left_under(&canon))
}

/// #1075: the planted row passes in a binary started with TERM ignored and blocked,
/// held there by its own git's reset, and leaves nothing behind.
#[test]
fn planted_git_config_never_runs_in_a_binary_handed_an_ignored_term() {
    let (run, left) = planted_row_handed();
    assert_eq!((run.as_ref().err(), left), (None, 0), "{run:?}");
}

/// `row` of this binary in a child started with TERM ignored and [`KEEPS_TERM`] set, so
/// its git skips the reset, with `tmp` for its TMPDIR, `env` set for it alone, and no
/// stdio: the forced row's child. Spawned under fake's lock, held for the spawn alone,
/// so it takes no write a sibling holds under it, as a data rig's PATH with its failing
/// `git` first (#1206).
fn forced_child(row: &str, tmp: &Path, env: &[(&str, &str)]) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", row])
        .env("TMPDIR", tmp)
        .env(KEEPS_TERM, "1")
        .envs(env.iter().copied());
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    let ignore = || {
        // SAFETY: signal is async-signal-safe, and nothing here allocates.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        Ok(())
    };
    // SAFETY: `ignore` makes one async-signal-safe call and allocates nothing.
    fake::spawn(unsafe { c.pre_exec(ignore) }.stderr(std::process::Stdio::null())).unwrap()
}

/// #1075: the hang the reset prevents, forced in a child of this binary started with
/// TERM ignored and the reset skipped, forms; once it has, the child is killed, and the
/// clean-up leaves none of its processes.
#[test]
fn a_forced_hang_of_the_planted_filter_is_ended_once_it_forms() {
    let name = format!("cockpit-tui-handed-git-forced-{}", std::process::id());
    let tmp = fake::Scratch::fresh(std::env::temp_dir().join(name));
    // resolved once and used for all: the child's TMPDIR, so git's cmdline, and each cwd
    let canon = std::fs::canonicalize(&*tmp).unwrap();
    let mut child = forced_child("planted_git_config_never_runs", &canon, &[]);
    let plant = format!("cockpit-tui-git-plant-{}", child.id());
    let dir = canon.join(&plant);
    let dir = dir.to_str().unwrap();
    let formed = until(FORM_BOUND, || hang_formed(dir));
    // our own unreaped child: the pid cannot have been recycled
    child.kill().unwrap();
    child.wait().unwrap();
    end_hung_gits(dir);
    let left = left_under(&canon);
    let why = "git no longer hangs here: no git waited on a planted cat ignoring TERM";
    assert!(formed, "{why} within {FORM_BOUND:?}");
    assert_eq!(left, 0, "the clean-up left processes of the forced hang");
}

/// The child half of the row below, [`fake::sees_no_canary`] by this name in this binary.
const SEES_NO_CANARY: &str = "a_child_sees_no_canary";

#[test]
fn a_child_sees_no_canary() {
    fake::sees_no_canary();
}

/// #1206: a child [`forced_child`] starts while a sibling holds fake's lock with a
/// variable set, as a data rig holds its PATH, waits for the lock to start, so it never
/// takes that value. Without the fix the row is red unless the box stalls the starting
/// thread past [`fake::POLLS`] (about 5 s), when the canary is gone before the spawn.
/// With the fix it cannot go red by luck: the child cannot start while the row holds the
/// lock. Each green run waits out [`fake::POLLS`] once.
#[test]
fn a_forced_child_starts_once_a_writer_lets_go() {
    let name = format!("cockpit-tui-forced-canary-{}", std::process::id());
    let tmp = fake::Scratch::fresh(std::env::temp_dir().join(name));
    let started = tmp.join("started");
    let (dir, at) = (tmp.to_path_buf(), started.to_str().unwrap().to_string());
    let got = fake::beside_a_held_canary(&started, move || {
        let st = forced_child(SEES_NO_CANARY, &dir, &[(fake::STARTED, &at)]).wait();
        match st {
            Ok(st) if st.success() => Ok(()),
            st => Err(format!("{st:?}")),
        }
    });
    assert_eq!(got, (false, Ok(())));
}

/// The board may start with a dotfiles setup's GIT_DIR, or one of its kin, in
/// its environment: a row's name, branch, diff count and root stay the pane repo's.
#[test]
fn an_inherited_git_variable_never_moves_a_boards_row() {
    let r = Repo::new("redirect");
    // tracked past the cap: only the inherited index makes it look untracked, so big
    std::fs::File::create(r.dir.join("core"))
        .unwrap()
        .set_len(33 * 1024 * 1024)
        .unwrap();
    r.git(&["add", "core"]);
    r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "core"]);
    let other = r.dir.join(".git/other"); // inside .git: never in the pane repo's tree
    let o = other.display().to_string();
    let git = |args: &[&str]| assert!(r.git(&[&["-C", o.as_str()][..], args].concat()).status.success());
    std::fs::create_dir_all(&other).unwrap();
    git(&["init", "-q", "-b", "elsewhere"]);
    std::fs::write(other.join("g"), "x\n").unwrap();
    git(&["add", "-A"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "other"]);
    let want = git_facts(&r.path());
    assert_eq!(want.1, "clean", "{want:?}");
    let rows = [
        ("GIT_DIR", format!("{o}/.git")),
        ("GIT_WORK_TREE", o.clone()),
        ("GIT_COMMON_DIR", format!("{o}/.git")),
        ("GIT_INDEX_FILE", format!("{o}/.git/index")),
    ];
    let moved: Vec<&str> = rows
        .into_iter()
        .filter(|(var, val)| {
            let _e = Env::set(fake::Held::Lent(r.env.held.token()), &[(var, val.clone())]);
            git_facts(&r.path()) != want
        })
        .map(|(var, _)| var)
        .collect();
    assert_eq!(moved, Vec::<&str>::new(), "these moved the row");
}

fn stat(r: &Repo) -> Option<(u64, u64, u64, String)> {
    tree_stat(&r.path(), &r.dir.join(".git").display().to_string()).ok()
}

fn diffstat(args: &[&str]) -> (String, i32) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("diffstat")
        .args(args)
        .output()
        .unwrap();
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.status.code().unwrap_or(-1))
}

/// `git diff HEAD` fails on an unborn HEAD, and that failure used to read as
/// "clean" for a tree full of new files.
#[test]
fn an_unborn_repo_with_new_files_is_not_clean() {
    let r = Repo::new("unborn");
    std::fs::remove_dir_all(r.dir.join(".git")).unwrap();
    r.git(&["init", "-q", "-b", "main", "."]);
    r.write("g", "x\ny\n");
    // #454: in an unborn repo every file is untracked: `?2 new`, no lines
    assert_eq!(stat(&r), Some((0, 0, 2, "+0 -0  ?2 new".into())));
    assert_eq!(git_facts(&r.path()).1, "+0 -0  ?2 new");
    // staged and otherwise untouched: only the index has it, tree_diff's --cached leg
    r.git(&["add", "-A"]);
    // #454: staged, they are tracked: their lines count, and nothing is untracked
    assert_eq!(stat(&r), Some((3, 0, 0, "+3 -0".into())));
}

/// Past BIGCAP a file is never hashed, but it is still a change.
#[test]
fn a_file_over_the_cap_counts_dirty() {
    let r = Repo::new("big");
    // sparse: the size is what the cap reads, and no 33 MB lands on disk
    std::fs::File::create(r.dir.join("core"))
        .unwrap()
        .set_len(33 * 1024 * 1024)
        .unwrap();
    // #657 review: untracked, it is `?1 new` whatever its size
    assert_eq!(stat(&r), Some((0, 0, 1, "+0 -0  ?1 new".into())));
}

/// The git dir is read off `.git`, which in a linked worktree is a file.
#[test]
fn diffstat_reads_a_linked_worktree_and_refuses_a_non_repo() {
    let r = Repo::new("wt");
    let wt = r.dir.join("wt");
    r.git(&["worktree", "add", "-q", "-b", "side", &wt.display().to_string()]);
    std::fs::write(wt.join("n"), "x\n").unwrap();
    // #454: an untracked file is `?1 new`, its line no `+1`
    assert_eq!(diffstat(&[&wt.display().to_string()]), ("0\t0\t1\t+0 -0  ?1 new\n".into(), 0));
    assert_eq!(diffstat(&[&r.dir.join(".git").display().to_string()]), (String::new(), 1));
}

/// git.sh keeps a static copy of SAFE, pinned to `cockpit-tui git-flags` by tests/run.sh.
#[test]
fn the_flag_lists() {
    assert_eq!(
        SAFE.join(" "),
        concat!(
            "--no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.pager=cat -c log.showSignature=false",
            " -c protocol.allow=never -c protocol.file.allow=never -c protocol.ssh.allow=never -c protocol.git.allow=never",
            " -c protocol.http.allow=never -c protocol.https.allow=never -c protocol.ext.allow=never"
        )
    );
    let r = Repo::new("flags");
    assert_eq!(no_filters(&r.path()), Ok(Vec::new()));
    r.git(&["config", "filter.lfs.clean", "git-lfs clean -- %f"]);
    r.git(&["config", "filter.a.b.process", "x"]);
    assert_eq!(
        no_filters(&r.path()).unwrap().join(" "),
        "-c filter.a.b.clean= -c filter.a.b.smudge= -c filter.a.b.process= -c filter.a.b.required=false \
         -c filter.lfs.clean= -c filter.lfs.smudge= -c filter.lfs.process= -c filter.lfs.required=false"
    );
}

/// git splits `-c` at the first `=`, so no `-c` can blank a driver named `a=b`:
/// a repo that declares one is refused, and its planted clean never runs.
#[test]
fn a_filter_driver_named_with_an_equals_sign_is_refused() {
    let r = Repo::new("eqdrv");
    let pwned = r.dir.join("PWNED");
    r.write(".gitattributes", "x filter=a=b\n");
    r.write("x", "hi\n");
    r.git(&["config", "filter.a=b.clean", &format!("touch {}", pwned.display())]);
    // what blanking it would look like: git reads that as filter.a, and the plant runs
    r.git(&["-c", "filter.a=b.clean=", "add", "x"]);
    assert!(pwned.exists(), "the plant never fired under a blanked -c, so this proves nothing");
    std::fs::remove_file(&pwned).unwrap();

    assert_eq!(no_filters(&r.path()), Err(NoFilters::Planted));
    assert_eq!(stat(&r), None, "a refused driver is a failure, not a count");
    assert_eq!(diffstat(&[&r.path()]), (String::new(), 1));
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["git-flags", "--filters", &r.path()])
        .output()
        .unwrap();
    assert_eq!((o.stdout.is_empty(), o.status.code()), (true, Some(1)));
    assert!(!pwned.exists(), "the planted clean ran");
}

/// A HEAD that resolves but cannot be diffed is a broken repo, not an unborn
/// one: the unborn fallback would count the index and call that the diff.
#[test]
fn a_broken_head_is_a_failure_not_unborn() {
    let r = Repo::new("broken");
    r.write("f", "a\nb\n");
    let tree = String::from_utf8_lossy(&r.git(&["rev-parse", "HEAD^{tree}"]).stdout)
        .trim()
        .to_string();
    std::fs::remove_file(r.dir.join(".git/objects").join(&tree[..2]).join(&tree[2..])).unwrap();
    assert_eq!(stat(&r), None);
}

/// A partial clone fetches a missing blob on demand, and the fetch runs the
/// repo's own remote.origin.uploadpack.
#[test]
fn a_missing_blob_never_lazy_fetches() {
    let r = Repo::new("lazy");
    let marker = r.dir.join("../cockpit-tui-lazy-".to_string() + &std::process::id().to_string());
    write_exec(
        &r.dir.join(".git/up"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );
    let blob = String::from_utf8_lossy(&r.git(&["rev-parse", "HEAD:f"]).stdout).trim().to_string();
    std::fs::remove_file(r.dir.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
    r.git(&["config", "core.repositoryformatversion", "1"]);
    r.git(&["config", "extensions.partialClone", "origin"]);
    r.git(&["config", "remote.origin.url", &r.dir.join("../nowhere").display().to_string()]);
    r.git(&["config", "remote.origin.uploadpack", &r.dir.join(".git/up").display().to_string()]);
    r.write("f", "b\n");

    r.git(&["diff", "--numstat", "HEAD"]); // the control
    assert!(marker.exists(), "the plant never fired");
    std::fs::remove_file(&marker).unwrap();

    assert_eq!(diffstat(&[&r.path()]), (String::new(), 1));
    assert!(!marker.exists(), "diffstat ran the planted uploadpack");

    // git < 2.44 ignores GIT_NO_LAZY_FETCH, so only the protocol pin is left,
    // and a planted protocol.file.allow=always must not reopen it.
    r.git(&["config", "protocol.file.allow", "always"]);
    r.git(&["diff", "--numstat", "HEAD"]);
    assert!(marker.exists(), "the plant never fired under protocol.file.allow");
    std::fs::remove_file(&marker).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let shim = r.dir.join(".git/oldgit");
    std::fs::create_dir_all(&shim).unwrap();
    write_exec(
        &shim.join("git"),
        &format!("#!/bin/sh\nunset GIT_NO_LAZY_FETCH\nPATH='{path}' exec git \"$@\"\n"),
    );
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.path()])
        .env("PATH", format!("{}:{path}", shim.display()))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(!marker.exists(), "diffstat ran the planted uploadpack on an old git");

    // A remote helper the repo names gets past the per-protocol pin.
    let helpers = r.dir.join(".git/helpers");
    std::fs::create_dir_all(&helpers).unwrap();
    write_exec(
        &helpers.join("git-remote-foo"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );
    r.git(&["config", "protocol.foo.allow", "always"]);
    r.git(&["config", "remote.origin.url", "foo::x"]);
    let hpath = format!("{}:{path}", helpers.display());
    std::process::Command::new("git")
        .args(["-C", &r.path(), "diff", "--numstat", "HEAD"])
        .env("PATH", &hpath)
        .output()
        .unwrap();
    assert!(marker.exists(), "the planted remote helper never fired");
    std::fs::remove_file(&marker).unwrap();
    write_exec(
        &shim.join("git"),
        &format!("#!/bin/sh\nunset GIT_NO_LAZY_FETCH\nPATH='{hpath}' exec git \"$@\"\n"),
    );
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["diffstat", &r.path()])
        .env("PATH", format!("{}:{path}", shim.display()))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(!marker.exists(), "diffstat ran the planted remote helper on an old git");
}

/// The 13th field is `#{window_id}`, which the board's kill checks against.
#[test]
fn the_window_id_is_the_thirteenth_field() {
    let r = Rig::new("winid");
    r.ps("400 1 claude\n");
    r.rows(&[row("%1", "claude", "running", "-", "400")]);
    let ps = list_panes().unwrap();
    assert_eq!(ps[0].win, "@1");
}

/// #2544: the list-panes count lines in `log`, each without its time stamp.
fn list_counts(log: &Path) -> Vec<String> {
    let said = std::fs::read_to_string(log).unwrap_or_default();
    said.lines()
        .filter(|l| l.contains(" list-panes: skipped "))
        .map(|l| l.split_once(' ').map_or(l, |(_, t)| t).to_string())
        .collect()
}

/// #2544: the board's fetch drops a row whose pane id (`%1x`) or window id (`@x`) breaks its
/// rule, keeps the good row, and logs one line that counts both.
#[test]
fn the_fleet_read_drops_rows_whose_ids_are_not_tmux_ids_and_logs_one_count() {
    let r = Rig::new("idsfleet");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.ps("400 1 claude\n");
    let bad_win = set_fields(&row("%3", "claude", "running", "-", "400"), &[(Field::Win.i(), "@x")]);
    r.rows(&[
        row("%1x", "claude", "running", "-", "400"),
        bad_win,
        row("%1", "claude", "running", "-", "400"),
    ]);
    assert_eq!(
        ids(&list_panes().unwrap()),
        ["%1"],
        "fleet: a row whose ids are not tmux ids is a pane"
    );
    let want = ["fleet list-panes: skipped 2 rows whose ids are not tmux ids"];
    assert_eq!(list_counts(&log), want, "fleet: one count line");
}

/// #2544: a list read that drops no row logs no count, not a count of 0.
#[test]
fn a_fleet_read_that_drops_no_row_logs_no_count() {
    let r = Rig::new("idsnone");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.ps("400 1 claude\n");
    r.rows(&[row("%1", "claude", "running", "-", "400")]);
    assert_eq!(ids(&list_panes().unwrap()), ["%1"]);
    assert_eq!(list_counts(&log), Vec::<String>::new(), "no row dropped: no count line");
}

/// #2718: the Rig's tmux cuts each row of its first `n` listings, as tmux's format time limit does
/// ([`fake::LISTED`]), for as long as the guard lives.
fn cut_listings<'a>(r: &'a Rig, n: &str) -> Env<'a> {
    let cutn = r.dir.join("cutn").display().to_string();
    Env::set(fake::Held::Lent(r.held()), &[("STUB_CUTS", n.to_string()), ("STUB_CUTN", cutn)])
}

/// #2718: the board's read takes its rows through the one pane listing, so a listing tmux's format
/// time limit cut once is read again, and the pane is on the board. Before, the cut row was left
/// out: the pane's tile went, and a confirm on it closed as gone.
#[test]
fn a_fleet_listing_cut_once_is_read_again_and_keeps_the_pane() {
    let r = Rig::new("fleetcut1");
    let _cut = cut_listings(&r, "1");
    r.ps("400 1 claude\n");
    r.rows(&[row("%1", "claude", "running", "-", "400")]);
    let got = cockpit_tui::data::list_fleet(std::time::Duration::ZERO)
        .ok()
        .map(|f| ids(&f.panes).join(" "));
    assert_eq!(got.as_deref(), Some("%1"));
}

/// #2718: a fleet listing cut at each of its three reads is no read: the board keeps its last
/// tiles, as for a read tmux failed, and its card names why in the listing's words. Before, the
/// read came back whole with the pane left out.
#[test]
fn a_fleet_listing_cut_at_each_read_is_a_failed_read_that_says_why() {
    let r = Rig::new("fleetcut3");
    let _cut = cut_listings(&r, "99");
    r.ps("400 1 claude\n");
    r.rows(&[row("%1", "claude", "running", "-", "400")]);
    let got = cockpit_tui::data::list_fleet(std::time::Duration::ZERO)
        .err()
        .map(|e| e.to_string());
    assert_eq!(got.as_deref(), Some("tmux cut the pane listing three times"));
}

/// #2718: the sessions popup's read takes its rows through the one pane listing, so a listing cut
/// once is read again and the session is in it. Before, the cut row was left out, and its session
/// was missing from the popup.
#[test]
fn a_sessions_listing_cut_once_is_read_again_and_keeps_the_session() {
    let r = Rig::new("sesscut1");
    let _cut = cut_listings(&r, "1");
    let rec = ["$1", "1", "100", "0", "1", "%1", "1", "running", "", "", "win", "s"].join("\u{1f}");
    r.rows_as_is(&[rec]);
    let names: Vec<String> = cockpit_tui::data::sessions::fetch().into_iter().flatten().map(|s| s.name).collect();
    assert_eq!(names, ["s"]);
}

/// #2544: the work dir read drops a row whose pane id (`%1x`) breaks its rule, as it did, and
/// now logs one line that counts it. A row one field short of FIELDS (`%3x`, #1374) is dropped
/// uncounted, whatever its ids.
#[test]
fn the_work_dir_read_counts_the_row_whose_pane_id_is_not_a_tmux_id() {
    let r = Rig::new("idsdirs");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.ps("400 1 claude\n");
    let whole = fake::board_whole(&row("%3x", "claude", "running", "-", "400"));
    let short = whole.rsplit_once('\u{1f}').unwrap().0.to_string();
    r.rows_as_is(&[
        fake::board_whole(&row("%1x", "claude", "running", "-", "400")),
        short,
        fake::board_whole(&row("%2", "claude", "running", "-", "400")),
    ]);
    let got: Vec<String> = cockpit_tui::data::pane_dirs().unwrap().into_iter().map(|d| d.id).collect();
    assert_eq!(got, ["%2"], "workdir: a row whose pane id is not a tmux id has a work dir");
    let want = ["workdir list-panes: skipped 1 row whose ids are not tmux ids"];
    assert_eq!(list_counts(&log), want, "workdir: one count line");
}

/// #2544: the sessions popup's read drops a row whose session id (`$x`) breaks its rule, as it
/// did, and now logs one line that counts it.
#[test]
fn the_sessions_read_counts_the_row_whose_session_id_is_not_a_tmux_id() {
    let r = Rig::new("idssess");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    // the sessions format's twelve fields: id, attached, last, window index, active, pane,
    // agent, state, message, since, window name, session name
    let sess = |id: &str, name: &str| [id, "1", "100", "0", "1", "%1", "0", "", "", "", "win", name].join("\u{1f}");
    std::fs::write(r.dir.join("rows"), [sess("$x", "bad"), sess("$1", "main")].join("\n") + "\n").unwrap();
    let got: Vec<String> = cockpit_tui::data::sessions::fetch().unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(got, ["$1"], "sessions: a row whose session id is not a tmux id is a session");
    let want = ["sessions list-panes: skipped 1 row whose ids are not tmux ids"];
    assert_eq!(list_counts(&log), want, "sessions: one count line");
}

/// #291: past `LOG_CAP` the log moves to `.1` and the line starts a new one;
/// under it the line is appended. One generation is kept: `.1` is replaced.
#[test]
fn the_log_rotates_past_its_cap() {
    let r = Rig::new("logrot");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    let rot = r.dir.join("tui.log.1");
    std::fs::write(&rot, "older\n").unwrap();
    let full = "x".repeat(cockpit_tui::data::LOG_CAP as usize + 1);
    std::fs::write(&log, &full).unwrap();
    cockpit_tui::data::log("after");
    assert_eq!(std::fs::read_to_string(&rot).unwrap(), full);
    let now = std::fs::read_to_string(&log).unwrap();
    assert!(now.ends_with(" after\n") && now.lines().count() == 1, "{now:?}");
    cockpit_tui::data::log("again");
    let now = std::fs::read_to_string(&log).unwrap();
    assert!(now.lines().count() == 2 && now.ends_with(" again\n"), "{now:?}");
    assert_eq!(std::fs::metadata(&rot).unwrap().len(), full.len() as u64);
}

/// #2024: the logged text is escaped as `layout::restore::escaped` escapes it, so a newline, a carriage
/// return or a U+2028 in it stays on its event's line, written as `escape_debug` writes it. The log
/// is one line, `<unix_micros> <text>`.
#[test]
fn a_line_break_in_the_logged_text_stays_on_its_events_line() {
    let r = Rig::new("logbreak");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    cockpit_tui::data::log("zz2024 a\nb\rc\u{2028}d end");
    let now = std::fs::read_to_string(&log).unwrap();
    let us = now.strip_suffix(" zz2024 a\\nb\\rc\\u{2028}d end\n").unwrap_or_default();
    assert!(
        now.matches('\n').count() == 1 && !us.is_empty() && us.bytes().all(|b| b.is_ascii_digit()),
        "{now:?}"
    );
}

/// #294: `claude agents --json` runs on the fetch thread, so one that hangs
/// (here a script whose child holds stdout open) is killed at the deadline
/// and the read goes on without it, instead of never returning.
#[test]
fn a_hanging_claude_agents_does_not_hang_the_read() {
    let r = Rig::new("agents-hang");
    let d = r.dir.display();
    write_exec(
        &r.dir.join("bin/claude"),
        &format!("#!/bin/sh\necho $$ > {d}/claude.pid\nsleep 60\nprintf '[]'\n"),
    );
    r.ps("400 1 claude\n");
    r.rows(&[row("%1", "claude", "running", "-", "400")]);
    let t = std::time::Instant::now();
    let ps = list_panes().unwrap();
    let took = t.elapsed();
    assert_eq!(ids(&ps), ["%1"]);
    assert_eq!(get(&ps, "%1").sess, "");
    assert!(took < std::time::Duration::from_secs(8), "the read took {took:?}");
    // the fake ran (on its own thread, #492), so the deadline was what ended it
    for _ in 0..2000 {
        if r.dir.join("claude.pid").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(r.dir.join("claude.pid").exists());
}

// --- ended agents (#301) -----------------------------------------------------

/// Ended: the hooks marked the pane, no agent runs in it, and the agent list is
/// known, without which a live `claude` cannot be told from a shell.
#[test]
fn ended_needs_a_mark_no_agent_and_a_known_agent_list() {
    use cockpit_tui::data::ended;
    for (raw, live, glob, want) in [
        ("needs-input", false, true, true),
        ("running", false, true, true),
        ("running", true, true, false),
        ("", false, true, false),
        ("running", false, false, false),
    ] {
        assert_eq!(ended(raw, live, glob), want, "{raw:?} live={live} glob={glob}");
    }
}

// --- the prompt time past the 256 KB tail (#337) -----------------------------

fn prompt(text: &str) -> String {
    format!("{{\"type\":\"user\",\"timestamp\":\"2026-08-27T00:00:00.000Z\",\"message\":{{\"content\":\"{text}\"}}}}\n")
}

/// Tool rows after a prompt: `kb` KB of them, each one a `tool_use`, so the
/// tail never comes up empty and the 2 MB retry stays asleep, as mid-turn.
fn turn_output(kb: usize) -> String {
    let row = format!(
        "{{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:01:00.000Z\",\"message\":{{\"stop_reason\":\"tool_use\",\
         \"content\":[{{\"type\":\"tool_use\",\"id\":\"p\",\"name\":\"Bash\",\"input\":{{\"command\":\"{}\"}}}}]}}}}\n",
        "x".repeat(900)
    );
    row.repeat(kb * 1024 / row.len() + 1)
}

fn append(p: &Path, body: &str) {
    use std::io::Write;
    OpenOptions::new().append(true).open(p).unwrap().write_all(body.as_bytes()).unwrap();
}

fn asked_of(r: &Rig, id: &str) -> (String, Option<u64>) {
    r.rows(&[row(id, "claude", "running", &format!("s{}", &id[1..]), &format!("10{}", &id[1..]))]);
    let ps = list_panes().unwrap();
    let p = get(&ps, id);
    (p.asked.clone(), p.asked_since)
}

/// The mechanism: the newest human prompt is looked up in the last 256 KB only,
/// so output written after it pushes it out, and `asked_since` goes to None.
#[test]
fn the_prompt_time_outlives_256k_of_later_output() {
    let r = Rig::new("askedkeep");
    let p = r.transcript("s1", &(prompt("fix the build") + &turn_output(1)));
    let (asked, since) = asked_of(&r, "%1");
    assert_eq!(asked, "fix the build");
    assert!(since.is_some(), "the prompt is in the window at first");

    append(&p, &turn_output(300));
    let (asked, since) = asked_of(&r, "%1");
    assert_eq!(asked, "fix the build", "the prompt text goes with its time");
    assert!(since.is_some(), "asked_since lost the prompt once it left the tail");
}

/// A second case of the class: the output arrives in many ticks, none of which
/// holds the prompt, and the answer is still the one prompt.
#[test]
fn the_prompt_time_survives_many_reads_inside_a_long_turn() {
    let r = Rig::new("askedticks");
    let p = r.transcript("s1", &(prompt("long one") + &turn_output(1)));
    asked_of(&r, "%1");
    for _ in 0..4 {
        append(&p, &turn_output(100));
        let (asked, since) = asked_of(&r, "%1");
        assert_eq!((asked.as_str(), since.is_some()), ("long one", true));
    }
}

/// #1887: the board's asked text is cleaned by `pick::clean`: a bidi character, U+2028 and
/// U+2029 go, as `--rows` and `--json` print it.
#[test]
fn the_asked_prompt_drops_bidi_and_line_separators() {
    let r = Rig::new("askedclean");
    r.transcript("s1", &(prompt("fix\u{202e} the\u{2028} build\u{2029}") + &turn_output(1)));
    assert_eq!(asked_of(&r, "%1").0, "fix the build");
}

/// One-shot callers (`--json`, `--rows`) read each transcript once in a fresh
/// process, so nothing is remembered: a prompt already past the tail is None.
#[test]
fn a_first_read_past_the_tail_has_no_prompt_time() {
    let r = Rig::new("askedcold");
    r.transcript("s1", &(prompt("buried") + &turn_output(300)));
    assert_eq!(asked_of(&r, "%1"), (String::new(), None));
}

/// The gap between two reads can hold a whole new prompt and more than 256 KB
/// behind it. The window grows to the gap, so the newer prompt wins.
#[test]
fn a_new_prompt_buried_between_two_reads_is_found() {
    let r = Rig::new("askedgap");
    let p = r.transcript("s1", &(prompt("one") + &turn_output(1)));
    asked_of(&r, "%1");
    append(&p, &(prompt("two") + &turn_output(300)));
    assert_eq!(asked_of(&r, "%1").0, "two");
}

/// A prompt in the tail replaces what was remembered.
#[test]
fn a_newer_prompt_replaces_the_remembered_one() {
    let r = Rig::new("askednew");
    let p = r.transcript("s1", &(prompt("one") + &turn_output(1)));
    asked_of(&r, "%1");
    append(&p, &(prompt("two") + &turn_output(1)));
    assert_eq!(asked_of(&r, "%1").0, "two");
}

/// A file that shrinks was rewritten: what was remembered of it is stale.
#[test]
fn a_shrunk_transcript_forgets_the_prompt() {
    let r = Rig::new("askedshrink");
    let p = r.transcript("s1", &(prompt("old") + &turn_output(40)));
    asked_of(&r, "%1");
    std::fs::write(&p, turn_output(5)).unwrap();
    assert_eq!(asked_of(&r, "%1"), (String::new(), None));
}

/// A replaced file (another inode) is another transcript even when it is longer.
#[test]
fn a_replaced_transcript_forgets_the_prompt() {
    let r = Rig::new("askedswap");
    let p = r.transcript("s1", &(prompt("old") + &turn_output(40)));
    asked_of(&r, "%1");
    let next = p.with_extension("new");
    std::fs::write(&next, turn_output(300)).unwrap();
    std::fs::rename(&next, &p).unwrap();
    assert_eq!(asked_of(&r, "%1"), (String::new(), None));
}

/// The memory is per transcript: a pane that never had a prompt gets none.
#[test]
fn the_remembered_prompt_belongs_to_its_own_transcript() {
    let r = Rig::new("askedown");
    let p = r.transcript("s1", &(prompt("mine") + &turn_output(1)));
    r.transcript("s2", &turn_output(1));
    asked_of(&r, "%1");
    append(&p, &turn_output(300));
    assert!(asked_of(&r, "%1").1.is_some());
    assert_eq!(asked_of(&r, "%2"), (String::new(), None));
    // %2's read must not have taken %1's slot: one shared slot would lose it here
    append(&p, &turn_output(300));
    assert_eq!(asked_of(&r, "%1").0, "mine");
}

/// Two transcripts, each with its own prompt, each read past the window: each
/// keeps its own. One slot that remembers its path passes the test above, since a
/// read with no prompt there clears nothing, and loses one prompt here (#367).
#[test]
fn each_transcript_keeps_its_own_prompt() {
    let r = Rig::new("askedtwo");
    let p1 = r.transcript("s1", &(prompt("mine") + &turn_output(1)));
    let p2 = r.transcript("s2", &(prompt("yours") + &turn_output(1)));
    asked_of(&r, "%1");
    asked_of(&r, "%2");
    append(&p1, &turn_output(300));
    append(&p2, &turn_output(300));
    assert_eq!((asked_of(&r, "%1").0, asked_of(&r, "%2").0), ("mine".into(), "yours".into()));
}

/// A gap past what the window can scan may hold a newer prompt, so the older one
/// is no longer the answer: it reads as master did, with none.
#[test]
fn a_gap_past_the_scan_limit_forgets_the_prompt() {
    let r = Rig::new("askedhuge");
    let p = r.transcript("s1", &(prompt("one") + &turn_output(1)));
    asked_of(&r, "%1");
    append(&p, &(prompt("two") + &turn_output(2200)));
    assert_eq!(asked_of(&r, "%1"), (String::new(), None));
}

/// A prompt that carries an image is an array of blocks, not a string, and is
/// still the human's turn: it replaces the kept one.
#[test]
fn an_image_prompt_replaces_the_remembered_one() {
    let r = Rig::new("askedimage");
    let p = r.transcript("s1", &(prompt("one") + &turn_output(1)));
    asked_of(&r, "%1");
    append(
        &p,
        "{\"type\":\"user\",\"timestamp\":\"2026-08-27T00:02:00.000Z\",\"message\":{\"content\":[\
         {\"type\":\"image\",\"source\":{\"type\":\"base64\",\"data\":\"AA\"}},{\"type\":\"text\",\"text\":\"see this\"}]}}\n",
    );
    append(&p, &turn_output(300));
    assert_eq!(asked_of(&r, "%1").0, "see this");
}

/// Array rows that are not the human: a tool_result (also one with a text block
/// beside it), a meta row (a skill's text),
/// a harness tag and an interrupt. None of them moves `asked`.
#[test]
fn array_rows_that_are_not_a_prompt_leave_asked_alone() {
    let r = Rig::new("askedarray");
    let p = r.transcript("s1", &(prompt("one") + &turn_output(1)));
    for row in [
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"},{"type":"text","text":"beside a result"}]}}"#,
        r#"{"type":"user","isMeta":true,"message":{"content":[{"type":"text","text":"Base directory for this skill"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"text","text":"<task-notification>x"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
    ] {
        append(&p, &(row.to_string() + "\n"));
        assert_eq!(asked_of(&r, "%1").0, "one", "{row}");
    }
}

/// The window never shrinks below 256 KB for a small gap: `said` is an older row
/// that a window the size of the gap would not reach.
#[test]
fn a_small_gap_still_reads_the_256k_floor() {
    let r = Rig::new("askedfloor");
    let said = "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:30.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\
                \"content\":[{\"type\":\"text\",\"text\":\"working on it\"}]}}\n";
    let p = r.transcript("s1", &(prompt("go") + said + &turn_output(20)));
    asked_of(&r, "%1");
    append(&p, &turn_output(4));
    r.rows(&[row("%1", "claude", "running", "s1", "101")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").said, "working on it");
}

/// "YYYY-MM-DDTHH:MM:SS.000Z" for `secs` from now (negative: the past).
fn stamp(secs: i64) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + secs;
    let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
    // civil-from-days (Hinnant), the inverse of the reader's own
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn prompt_stamped(text: &str, secs: i64) -> String {
    format!(
        "{{\"type\":\"user\",\"timestamp\":\"{}\",\"message\":{{\"content\":\"{text}\"}}}}\n",
        stamp(secs)
    )
}

/// A slow read must not push the prompt later: the time is the row's, so a
/// prompt written 100 s ago is at least 100 s old however late it is read,
/// including from the remembered copy.
#[test]
fn the_prompt_age_is_counted_from_the_row_and_not_from_the_read() {
    let r = Rig::new("askedrow");
    let p = r.transcript("s1", &(prompt_stamped("go", -100) + &turn_output(1)));
    let first = asked_of(&r, "%1").1.expect("a prompt in the window has an age");
    assert!(first >= 100, "the age is {first}, under the 100 s the row says");
    append(&p, &turn_output(300));
    let kept = asked_of(&r, "%1").1.expect("the kept prompt has an age");
    assert!(kept >= 100, "the kept age is {kept}, under the 100 s the row says");
}

/// A wall clock stepped back leaves the prompt in the future. The reader says
/// nothing then, and never a kept 0 that hides a failure; the same on the kept path.
#[test]
fn a_prompt_dated_after_now_has_no_age_in_the_window_or_kept() {
    let r = Rig::new("askedfuture");
    let p = r.transcript("s1", &(prompt_stamped("go", 300) + &turn_output(1)));
    assert_eq!(asked_of(&r, "%1"), ("go".to_string(), None));
    append(&p, &turn_output(300));
    assert_eq!(asked_of(&r, "%1"), ("go".to_string(), None));
}

/// #452: a user row carrying `cwd`, main-thread or sidechain.
fn cwd_row(cwd: &str, side: bool) -> String {
    let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:00.000Z", "cwd": cwd,
        "isSidechain": side, "message": {"content": [{"type": "tool_result", "tool_use_id": "x"}]}});
    format!("{v}\n")
}

/// #452: pane %1 at `/w`, its `@cockpit_dir` `opt`, transcript s1 `body`; its `dir`.
fn dir_of(r: &Rig, opt: &str, body: &str) -> String {
    r.transcript("s1", body);
    r.rows(&[set_fields(&row("%1", "claude", "running", "s1", "100"), &[(Field::Dir.i(), opt)])]);
    get(&list_panes().unwrap(), "%1").dir.clone()
}

impl Rig {
    /// A directory under the rig, created, as a string.
    fn sub(&self, name: &str) -> String {
        let d = self.dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.display().to_string()
    }
}

/// #452: with no `@cockpit_dir`, the transcript's newest main-thread cwd is the
/// work dir: an agent that moved into a worktree is shown there.
#[test]
fn the_transcripts_newest_cwd_is_the_work_dir() {
    let r = Rig::new("dircwd");
    let (old, new, side) = (r.sub("old"), r.sub("wt"), r.sub("side"));
    let body = cwd_row(&old, false) + &cwd_row(&new, false) + &cwd_row(&side, true);
    assert_eq!(dir_of(&r, "", &body), new);
}

/// #452: `@cockpit_dir` naming a directory outranks the transcript's cwd.
#[test]
fn cockpit_dir_outranks_the_transcript_cwd() {
    let r = Rig::new("diropt");
    let (opt, said) = (r.sub("opt"), r.sub("said"));
    assert_eq!(dir_of(&r, &opt, &cwd_row(&said, false)), opt);
}

/// #452: rows: a dangling `@cockpit_dir` and a dangling transcript cwd, an
/// empty cwd, no transcript at all. Each falls through to pane_current_path.
#[test]
fn a_work_dir_that_is_not_a_directory_falls_through_to_the_pane_path() {
    let r = Rig::new("dirgone");
    let said = r.sub("said");
    assert_eq!(dir_of(&r, "/no/such/opt", &cwd_row(&said, false)), said, "dangling option");
    assert_eq!(dir_of(&r, "/no/such/opt", &cwd_row("/no/such/said", false)), "/w", "both dangling");
    assert_eq!(dir_of(&r, "", &cwd_row("", false)), "/w", "an empty cwd");
    assert_eq!(dir_of(&r, "", ""), "/w", "nothing in the transcript");
}

/// #452: the cwd seen is kept for the transcript, so 300 KB of rows that carry
/// none, past the 256 KB window, do not take the work dir back to the pane path.
#[test]
fn the_transcript_cwd_outlives_a_window_of_rows_without_one() {
    let r = Rig::new("dirkeep");
    let wt = r.sub("wt");
    assert_eq!(dir_of(&r, "", &cwd_row(&wt, false)), wt);
    append(&r.dir.join(".claude/projects/-w/s1.jsonl"), &turn_output(300));
    r.rows(&[set_fields(&row("%1", "claude", "running", "s1", "100"), &[(Field::Dir.i(), "")])]);
    assert_eq!(get(&list_panes().unwrap(), "%1").dir, wt);
}

/// #452: a file shorter than the last read is another file: its cwd is not kept.
#[test]
fn a_rewritten_transcript_keeps_no_cwd_from_the_old_one() {
    let r = Rig::new("dirshrink");
    let wt = r.sub("wt");
    assert_eq!(dir_of(&r, "", &(cwd_row(&wt, false) + &turn_output(1))), wt);
    assert_eq!(dir_of(&r, "", BASH_ROW), "/w");
}

/// #452: `--json` keeps `path`, the launch cwd, and adds `dir`, the work dir.
#[test]
fn the_json_rows_carry_the_work_dir_beside_the_launch_path() {
    let r = Rig::new("dirjson");
    let wt = r.sub("wt");
    dir_of(&r, "", &cwd_row(&wt, false));
    let v: serde_json::Value = serde_json::from_str(&cockpit_tui::fleet::rows_json(&list_panes().unwrap())).unwrap();
    assert_eq!((v[0]["path"].as_str(), v[0]["dir"].as_str()), (Some("/w"), Some(wt.as_str())));
}

/// #452 review: another file replacing the transcript at the same path, even a
/// longer one, is another session's: the old file's cwd is not kept.
#[test]
fn a_replaced_transcript_keeps_no_cwd_from_the_old_file() {
    let r = Rig::new("dirreplace");
    let wt = r.sub("wt");
    assert_eq!(dir_of(&r, "", &cwd_row(&wt, false)), wt);
    // created beside it while the old file still exists, so its inode differs,
    // then renamed over it
    let p = r.dir.join(".claude/projects/-w/s1.jsonl");
    std::fs::write(p.with_extension("new"), turn_output(1)).unwrap();
    std::fs::rename(p.with_extension("new"), &p).unwrap();
    r.rows(&[set_fields(&row("%1", "claude", "running", "s1", "100"), &[(Field::Dir.i(), "")])]);
    assert_eq!(get(&list_panes().unwrap(), "%1").dir, "/w");
}

/// #453: an assistant row asking `questions` through AskUserQuestion, as id `id`.
fn ask_row(id: &str, questions: serde_json::Value) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:01.000Z",
        "message": {"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": id,
        "name": "AskUserQuestion", "input": {"questions": questions}}]}});
    format!("{v}\n")
}

fn answer_row(id: &str) -> String {
    let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:09.000Z",
        "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": "A"}]}});
    format!("{v}\n")
}

/// A pane the Notification hook marked: state `state`, the hook's generic text.
fn hooked(id: &str, state: &str, sess: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, state),
        (Field::Title, "-"),
        (Field::Msg, "Claude needs your permission"),
        (Field::Sess, sess),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ])
}

fn q(question: &str, header: &str) -> serde_json::Value {
    serde_json::json!({"question": question, "header": header, "options": [], "multiSelect": false})
}

/// #453: an open AskUserQuestion's first question is the row's message, not the
/// hook's generic text, and its header is what the agent is doing.
#[test]
fn an_open_question_is_the_message_and_its_header_the_doing() {
    let r = Rig::new("askmsg");
    r.transcript("s1", &ask_row("tu1", serde_json::json!([q("Merge #445 now?", "Merge")])));
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    let ps = list_panes().unwrap();
    assert_eq!(get(&ps, "%1").msg, "Merge #445 now?");
    assert_eq!(get(&ps, "%1").doing, "AskUserQuestion: Merge");
}

/// #1504: "Q1 of N" leads the message when more than one question is asked: the board
/// cuts its end.
#[test]
fn more_questions_than_one_are_counted_on_the_message() {
    let r = Rig::new("askmore");
    let qs = serde_json::json!([q("Which runner?", "Runner"), q("b?", "B"), q("c?", "C")]);
    r.transcript("s1", &ask_row("tu1", qs));
    r.transcript("s2", &ask_row("tu1", serde_json::json!([q("Only?", "One")])));
    r.rows(&[hooked("%1", "needs-input", "s1"), hooked("%2", "needs-input", "s2")]);
    let ps = list_panes().unwrap();
    assert_eq!(get(&ps, "%1").msg, "Q1 of 3: Which runner?");
    assert_eq!(get(&ps, "%2").msg, "Only?", "one question carries no count");
}

/// #453: model-written text reaches the terminal, so its control and bidi
/// characters go, and only its first non-blank line is a row.
#[test]
fn the_question_is_cleaned_and_cut_to_its_first_line() {
    let r = Rig::new("askclean");
    let raw = "\n \u{202e}\n\u{1b}[31mPick\u{202e}\u{2066} one\u{7}\tnow\nsecond line";
    r.transcript("s1", &ask_row("tu1", serde_json::json!([q(raw, "H\u{202e}")])));
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    let p = list_panes().unwrap().into_iter().find(|p| p.id == "%1").unwrap();
    assert_eq!(p.msg, "[31mPick one now");
    assert_eq!(p.doing, "AskUserQuestion: H");
}

/// #453: an answered question says nothing: a later permission prompt keeps the hook's text.
#[test]
fn an_answered_question_leaves_the_hooks_message() {
    let r = Rig::new("askdone");
    r.transcript(
        "s1",
        &(ask_row("tu1", serde_json::json!([q("Merge?", "Merge")])) + &answer_row("tu1")),
    );
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").msg, "Claude needs your permission");
}

/// #453: only the newest tool_use's question shows: of two open asks the newer;
/// none when the newest was answered, though an older ask is still open.
#[test]
fn the_newest_open_question_is_the_one_shown() {
    let r = Rig::new("asknewest");
    let (old, new) = (
        ask_row("tu1", serde_json::json!([q("Old?", "O")])),
        ask_row("tu2", serde_json::json!([q("New?", "N")])),
    );
    r.transcript("s1", &(old.clone() + &new));
    r.transcript("s2", &(new + &old.replace("Old?", "Last?") + &answer_row("tu1")));
    r.rows(&[hooked("%1", "needs-input", "s1"), hooked("%2", "needs-input", "s2")]);
    let ps = list_panes().unwrap();
    let msgs = (get(&ps, "%1").msg.as_str(), get(&ps, "%2").msg.as_str());
    assert_eq!(msgs, ("New?", "Claude needs your permission"));
}

/// #453: the hooks said `running`, so nothing is owed: the message is left alone.
#[test]
fn a_running_pane_keeps_its_message_whatever_the_transcript_asks() {
    let r = Rig::new("askrun");
    r.transcript("s1", &ask_row("tu1", serde_json::json!([q("Merge?", "Merge")])));
    r.rows(&[hooked("%1", "running", "s1")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").msg, "Claude needs your permission");
}

/// #453: a pane no hook touched has no message; the open question is its message.
#[test]
fn a_question_is_the_message_of_a_pane_the_hooks_never_marked() {
    let r = Rig::new("asknohook");
    r.ps("100 1 claude\n");
    r.transcript("s1", &ask_row("tu1", serde_json::json!([q("Merge?", "Merge")])));
    r.rows(&[row("%1", "node", "-", "s1", "100")]);
    let ps = list_panes().unwrap();
    assert_eq!(
        (get(&ps, "%1").state.as_str(), get(&ps, "%1").msg.as_str()),
        ("needs-input", "Merge?")
    );
}

/// #453: input of the wrong shape names no question, so the hook's text stays.
/// Rows: no `questions`, an empty list, a string, a number question, a blank one.
#[test]
fn a_question_of_the_wrong_shape_leaves_the_hooks_message() {
    let r = Rig::new("askshape");
    let shapes = [
        serde_json::Value::Null,
        serde_json::json!([]),
        serde_json::json!("Merge?"),
        serde_json::json!([{"question": 7, "header": "Seven"}]),
        serde_json::json!([q(" \u{202e}\t", "Blank")]),
    ];
    let mut rows = vec![];
    for (i, s) in shapes.iter().enumerate() {
        r.transcript(&format!("s{i}"), &ask_row("tu1", s.clone()));
        rows.push(hooked(&format!("%{i}"), "needs-input", &format!("s{i}")));
    }
    r.rows(&rows);
    let ps = list_panes().unwrap();
    for (i, s) in shapes.iter().enumerate() {
        assert_eq!(get(&ps, &format!("%{i}")).msg, "Claude needs your permission", "row {i}: {s}");
    }
}

/// #1504: an ask missing a field of its shape, or holding one of the wrong type, is no
/// ask, so the hook's text stays. The last row is the whole shape, which shows.
#[test]
fn an_ask_missing_a_field_leaves_the_hooks_message() {
    let r = Rig::new("askfield");
    let opt = serde_json::json!({"label": "Yes", "description": "merge it now"});
    let whole = serde_json::json!({"question": "Merge?", "header": "Merge", "options": [opt, opt], "multiSelect": false});
    let mut shapes = vec![];
    for k in ["header", "options", "multiSelect"] {
        let mut q = whole.clone();
        q.as_object_mut().unwrap().remove(k);
        shapes.push((format!("no {k}"), serde_json::json!([q])));
    }
    for k in ["label", "description"] {
        let mut q = whole.clone();
        q["options"][1].as_object_mut().unwrap().remove(k);
        shapes.push((format!("an option with no {k}"), serde_json::json!([q])));
    }
    let (mut multi, mut preview, mut second) = (whole.clone(), whole.clone(), whole.clone());
    multi["multiSelect"] = serde_json::json!("yes");
    preview["options"][0]["preview"] = serde_json::json!(7);
    second.as_object_mut().unwrap().remove("options");
    shapes.push(("multiSelect a string".into(), serde_json::json!([multi])));
    shapes.push(("a preview that is a number".into(), serde_json::json!([preview])));
    shapes.push(("a second question with no options".into(), serde_json::json!([whole, second])));
    shapes.push(("whole".into(), serde_json::json!([whole])));
    let mut rows = vec![];
    for (i, (_, s)) in shapes.iter().enumerate() {
        r.transcript(&format!("s{i}"), &ask_row("tu1", s.clone()));
        rows.push(hooked(&format!("%{i}"), "needs-input", &format!("s{i}")));
    }
    r.rows(&rows);
    let ps = list_panes().unwrap();
    for (i, (what, _)) in shapes.iter().enumerate() {
        let want = if what == "whole" {
            "Merge?"
        } else {
            "Claude needs your permission"
        };
        assert_eq!(get(&ps, &format!("%{i}")).msg, want, "row {i}: {what}");
    }
}

/// #453: `--json` carries the question as `msg` and the header in `doing`.
#[test]
fn the_json_rows_carry_the_question_and_its_header() {
    let r = Rig::new("askjson");
    r.transcript("s1", &ask_row("tu1", serde_json::json!([q("Merge?", "Merge")])));
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    let v: serde_json::Value = serde_json::from_str(&cockpit_tui::fleet::rows_json(&list_panes().unwrap())).unwrap();
    assert_eq!(
        (v[0]["msg"].as_str(), v[0]["doing"].as_str()),
        (Some("Merge?"), Some("AskUserQuestion: Merge"))
    );
}

fn typed_row(text: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:05.000Z", "message": {"content": text}})
    )
}

fn interrupt_row() -> String {
    let c = serde_json::json!([{"type": "text", "text": "[Request interrupted by user for tool use]"}]);
    format!(
        "{}\n",
        serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:04.000Z", "message": {"content": c}})
    )
}

fn bash_row(cmd: &str) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:06.000Z",
        "message": {"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "b1", "name": "Bash",
        "input": {"command": cmd}}]}});
    format!("{v}\n")
}

/// #453 review: an interrupted ask, then a typed prompt and a Bash permission.
/// The pane waits on the Bash, so the hook's text stays and the old question never shows.
#[test]
fn a_question_the_agent_moved_on_from_is_not_the_message() {
    let r = Rig::new("askstale");
    let body = ask_row("tu1", serde_json::json!([q("Old question?", "Old")]))
        + &interrupt_row()
        + &typed_row("do something else")
        + &bash_row("rm -rf build");
    r.transcript("s1", &body);
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    let p = list_panes().unwrap().into_iter().find(|p| p.id == "%1").unwrap();
    assert_eq!(
        (p.msg.as_str(), p.doing.as_str()),
        ("Claude needs your permission", "Bash: rm -rf build")
    );
}

/// #453 review: a typed prompt closes an interrupted ask, so a pane the hooks
/// never marked is running its new turn, not waiting on the old question.
#[test]
fn a_typed_prompt_closes_an_interrupted_question() {
    let r = Rig::new("askprompt");
    r.ps("100 1 claude\n");
    let body = ask_row("tu1", serde_json::json!([q("Old?", "Old")])) + &interrupt_row() + &typed_row("go on");
    r.transcript("s1", &body);
    r.rows(&[row("%1", "node", "-", "s1", "100")]);
    let p = list_panes().unwrap().into_iter().find(|p| p.id == "%1").unwrap();
    assert_eq!((p.state.as_str(), p.msg.as_str()), ("running", ""));
}

/// #1330 A3: a turn Esc stopped mid-tool. Claude Code writes the interrupt marker and
/// fires no hook (#1332), so `@panestate` still says running.
fn stopped_turn() -> String {
    typed_row("go") + &bash_row("sleep 30") + &interrupt_row()
}

/// #1330 A3: an interrupt as the newest row overrides a stale running. The pane reads
/// idle, the unset state, on the board and in `--json` alike (docs/reference/states.md,
/// "States", #61 note).
#[test]
fn an_interrupt_as_the_newest_row_overrides_a_stale_running() {
    let r = Rig::new("a3stale");
    r.transcript("s1", &stopped_turn());
    r.rows(&[hooked("%1", "running", "s1")]);
    let ps = list_panes().unwrap();
    assert_eq!(get(&ps, "%1").state, State::Unknown, "the interrupt is the newest turn row");
    let json = cockpit_tui::fleet::rows_json(&ps);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json[0]["state"], "", "--json carries the board's state");
}

/// #1330 A3: a prompt after the interrupt keeps running: the marker is stale then, and
/// so is it after an assistant row or a tool_result.
#[test]
fn a_prompt_after_the_interrupt_keeps_running() {
    let r = Rig::new("a3prompt");
    let result = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:07.000Z",
        "message": {"content": [{"type": "tool_result", "tool_use_id": "b1", "content": "x"}]}});
    r.transcript("s1", &(stopped_turn() + &typed_row("try again")));
    r.transcript("s2", &(stopped_turn() + &bash_row("ls")));
    r.transcript("s3", &(stopped_turn() + &format!("{result}\n")));
    let ids = ["%1", "%2", "%3"];
    r.rows(&ids.map(|id| hooked(id, "running", &format!("s{}", &id[1..]))));
    let ps = list_panes().unwrap();
    let got: Vec<&str> = ids.iter().map(|id| get(&ps, id).state.as_str()).collect();
    assert_eq!(got, ["running"; 3], "a prompt, an assistant row, a tool_result after it");
}

/// #1333: a harness row after the interrupt starts a turn too, so the hooks' running stands
/// for the model's whole latency. Rows: a `<task-notification>`, a message from another
/// session. Neither is what the human asked.
#[test]
fn a_task_notification_after_the_interrupt_keeps_running() {
    let r = Rig::new("a3harness");
    let say = |t: &str| {
        let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:08.000Z",
            "message": {"content": t}});
        format!("{v}\n")
    };
    let note = say("<task-notification>a background task finished</task-notification>");
    r.transcript("s1", &(stopped_turn() + &note));
    r.transcript("s2", &(stopped_turn() + &say("Another Claude session sent a message: hi")));
    let ids = ["%1", "%2"];
    r.rows(&ids.map(|id| hooked(id, "running", &format!("s{}", &id[1..]))));
    let ps = list_panes().unwrap();
    let got = ids.map(|id| (get(&ps, id).state.as_str(), get(&ps, id).asked.as_str()));
    assert_eq!(got, [("running", "go"); 2], "(state, asked): a turn, not a prompt");
}

/// #1333: only a user or assistant row clears the interrupt. Attachment and system rows
/// are no turn and land after a turn ends, so the override holds over them.
#[test]
fn an_attachment_or_system_row_after_the_interrupt_keeps_the_override() {
    let r = Rig::new("a3other");
    let attachment = r#"{"type":"attachment","timestamp":"2026-08-27T00:00:08.000Z"}"#;
    let system = r#"{"type":"system","subtype":"init","timestamp":"2026-08-27T00:00:08.000Z"}"#;
    r.transcript("s1", &(stopped_turn() + attachment + "\n"));
    r.transcript("s2", &(stopped_turn() + system + "\n"));
    let ids = ["%1", "%2"];
    r.rows(&ids.map(|id| hooked(id, "running", &format!("s{}", &id[1..]))));
    let ps = list_panes().unwrap();
    assert_eq!(ids.map(|id| get(&ps, id).state.as_str()), [""; 2], "attachment, system");
}

/// #1333: a local slash command and shell mode start no model turn, so their harness rows
/// keep the override. Rows: a command and its stdout, a shell command and its stdout, the
/// isMeta caveat a local command writes.
#[test]
fn local_commands_and_shell_mode_after_the_interrupt_keep_the_override() {
    let r = Rig::new("a3local");
    let say = |t: &str, meta: bool| {
        let v = serde_json::json!({"type": "user", "isMeta": meta,
            "timestamp": "2026-08-27T00:00:08.000Z", "message": {"content": t}});
        format!("{v}\n")
    };
    let model = say("<command-name>/model</command-name>", false) + &say("<local-command-stdout>Set model</local-command-stdout>", false);
    let shell = say("<bash-input>ls</bash-input>", false) + &say("<bash-stdout>x</bash-stdout>", false);
    let caveat = say("<local-command-caveat>Caveat: generated</local-command-caveat>", true);
    r.transcript("s1", &(stopped_turn() + &model));
    r.transcript("s2", &(stopped_turn() + &shell));
    r.transcript("s3", &(stopped_turn() + &caveat));
    let ids = ["%1", "%2", "%3"];
    r.rows(&ids.map(|id| hooked(id, "running", &format!("s{}", &id[1..]))));
    let ps = list_panes().unwrap();
    let got = ids.map(|id| get(&ps, id).state.as_str());
    assert_eq!(got, [""; 3], "local command, shell mode, isMeta caveat");
}

/// #1330 A3: needs-input from the hooks is not overridden, nor are error and done: only
/// a stale running gives way to the interrupt.
#[test]
fn needs_input_from_the_hooks_is_not_overridden() {
    let r = Rig::new("a3needs");
    r.transcript("s1", &stopped_turn());
    let ids = [("%1", "needs-input"), ("%2", "error"), ("%3", "done")];
    r.rows(&ids.map(|(id, st)| hooked(id, st, "s1")));
    let ps = list_panes().unwrap();
    let got: Vec<&str> = ids.iter().map(|(id, _)| get(&ps, id).state.as_str()).collect();
    assert_eq!(got, ["needs-input", "error", "done"]);
}

/// #1330 A3 and #448: a pane bound to a background job shows the poller's state, which
/// the job's transcript never overrides, an interrupt included.
#[test]
fn a_job_bound_pane_keeps_the_pollers_running_after_an_interrupt() {
    let r = Rig::new("a3job");
    r.transcript("s1", &stopped_turn());
    // no @cockpit_dir, subs or transcript, then the job's name in Field::Job
    r.rows(&[set_fields(&hooked("%1", "running", "s1"), &[(Field::Job.i(), "alpha")])]);
    let p = get(&list_panes().unwrap(), "%1").clone();
    assert_eq!((p.job.as_str(), p.state.as_str()), ("alpha", "running"));
}

/// #1330 A3's known gap, pinned so a fix shows up as a change here (the mod's turn
/// start, #1330 T5): Enter after an interrupt sets running before Claude Code writes the
/// prompt row, so the pane reads idle until that row lands, then running.
#[test]
fn a_prompt_not_yet_written_after_an_interrupt_reads_idle_until_its_row_lands() {
    let r = Rig::new("a3gap");
    let t = r.transcript("s1", &stopped_turn());
    r.rows(&[hooked("%1", "running", "s1")]);
    let before = get(&list_panes().unwrap(), "%1").state;
    std::fs::write(&t, stopped_turn() + &typed_row("next")).unwrap();
    let after = get(&list_panes().unwrap(), "%1").state;
    assert_eq!((before, after), (State::Unknown, State::Running), "(before the row, after it)");
}

/// #453 review: the newest tool_use is an open ask with no readable question:
/// no older open question stands in for it.
#[test]
fn an_unreadable_newest_question_does_not_fall_back_to_an_older_one() {
    let r = Rig::new("asknofall");
    let body = ask_row("tu1", serde_json::json!([q("Old?", "O")])) + &ask_row("tu2", serde_json::json!([]));
    r.transcript("s1", &body);
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").msg, "Claude needs your permission");
}

/// #453 review: what the model said and the human asked are drawn too: their
/// bidi controls go, as the question's do.
#[test]
fn said_and_asked_drop_bidi_controls() {
    let r = Rig::new("askbidi");
    let said = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:06.000Z",
        "message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "do\u{202e}ne"}]}});
    r.transcript("s1", &(typed_row("fi\u{2066}x it") + &format!("{said}\n")));
    r.rows(&[hooked("%1", "done", "s1")]);
    let p = list_panes().unwrap().into_iter().find(|p| p.id == "%1").unwrap();
    assert_eq!((p.said.as_str(), p.asked.as_str()), ("done", "fix it"));
}

/// #453 review: the question shows only while its ask is the newest tool_use.
/// One turn asking and then running a Bash that waits on a permission: the hook's
/// text is about the Bash, so it stays.
#[test]
fn a_tool_use_after_the_open_question_keeps_the_hooks_message() {
    let r = Rig::new("askthenbash");
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:01.000Z",
        "message": {"stop_reason": "tool_use", "content": [
            {"type": "tool_use", "id": "tu1", "name": "AskUserQuestion", "input": {"questions": [q("Merge?", "M")]}},
            {"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": "rm -rf build"}}]}});
    r.transcript("s1", &format!("{v}\n"));
    r.rows(&[hooked("%1", "needs-input", "s1")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").msg, "Claude needs your permission");
}

/// #460: `@cockpit_job_name`, Field::Job, is the bound job's name, cleaned: it comes
/// from a pane title. A row with it empty has no job.
#[test]
fn the_bound_job_name_is_read_cleaned_and_absent_is_none() {
    let r = Rig::new("jobname");
    let base = row("%1", "claude", "running", "-", "100");
    let job = "night\u{202e}ly\u{1b}[31m sweep";
    r.rows(&[
        set_fields(&base, &[(Field::Job.i(), job)]),
        row("%2", "claude", "running", "-", "101"),
    ]);
    let ps = list_panes().unwrap();
    assert_eq!(
        (get(&ps, "%1").job.as_str(), get(&ps, "%2").job.as_str()),
        ("nightly[31m sweep", "")
    );
    let v: serde_json::Value = serde_json::from_str(&cockpit_tui::fleet::rows_json(&ps)).unwrap();
    let job_of = |id: &str| v.as_array().unwrap().iter().find(|o| o["id"] == id).unwrap()["job"].clone();
    assert_eq!((job_of("%1"), job_of("%2")), ("nightly[31m sweep".into(), "".into()));
}

/// #448: a viewer pane bound to job `alpha`: `sess` is @cockpit_session (Field::Sess),
/// `job_sess` the job's session the poller recorded, @cockpit_job_session (Field::JobSess).
fn bound_row(state: &str, sess: &str, job_sess: &str) -> String {
    let base = row("%1", "claude", state, sess, "100");
    set_fields(&base, &[(Field::Job.i(), "alpha"), (Field::JobSess.i(), job_sess)])
}

/// #448: a bound viewer's job transcript, under the job's own project dir, says it
/// works in `wt` and runs `make`; the pane itself has no session. Pane %1.
fn bound_viewer(r: &Rig, wt: &str) -> Pane {
    r.transcript_in("-job", "sjob", &(cwd_row(wt, false) + &bash_row("make")));
    r.rows(&[bound_row("running", "-", "sjob")]);
    get(&list_panes().unwrap(), "%1").clone()
}

/// #448: the viewer's work dir is its job's transcript cwd, not the viewer's launch dir.
#[test]
fn a_bound_viewer_works_in_its_jobs_transcript_cwd() {
    let r = Rig::new("jobdir");
    let wt = r.sub("wt");
    assert_eq!(bound_viewer(&r, &wt).dir, wt);
}

/// #448: the viewer's doing line is its job's last tool, from the same transcript.
#[test]
fn a_bound_viewer_shows_what_its_job_is_doing() {
    let r = Rig::new("jobdoing");
    let wt = r.sub("wt");
    assert_eq!(bound_viewer(&r, &wt).doing, "Bash: make");
}

/// #448: the job's session is a fallback only: the pane's own session outranks it.
#[test]
fn the_panes_own_session_outranks_the_job_session() {
    let r = Rig::new("jobrank");
    let (own, job) = (r.sub("own"), r.sub("job"));
    r.transcript("s1", &cwd_row(&own, false));
    r.transcript_in("-job", "sjob", &cwd_row(&job, false));
    r.rows(&[bound_row("running", "s1", "sjob")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").dir, own);
}

/// #448: a bound pane's state is the poller's alone: with no @panestate (a stopped
/// job) a transcript stopped mid-tool does not make it running.
#[test]
fn a_bound_pane_takes_no_state_from_its_jobs_transcript() {
    let r = Rig::new("jobstate");
    r.transcript_in("-job", "sjob", &bash_row("make"));
    r.rows(&[bound_row("-", "-", "sjob")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").state, State::Unknown);
}

/// #448: `o` resumes an ended agent's session; an ended pane still bound to a job
/// shows the job's session, which is not the pane's to resume. Rows: bound, unbound.
#[test]
fn an_ended_bound_viewer_is_not_offered_resume() {
    let sess = "0123abcd-0123-4567-89ab-0123456789ab".to_string();
    let p = |job: &str| Pane {
        ended: true,
        sess: sess.clone(),
        job: job.into(),
        ..Default::default()
    };
    let offered = |job| cockpit_tui::board::resumable(&p(job));
    assert_eq!((offered("alpha"), offered("")), (false, true));
}

/// #477: the board's message and the info screen's ask row agree on whether a
/// row after an open question was the human moving on. Rows: the interrupt string,
/// which is not a prompt, so the question still shows on both; an image prompt,
/// which is one, so neither shows it.
#[test]
fn the_board_and_info_agree_on_what_closes_an_open_question() {
    let r = Rig::new("askagree");
    let image = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:05.000Z", "message": {"content": [
        {"type": "image", "source": {"type": "base64", "data": "AA=="}}, {"type": "text", "text": "look at this"}]}});
    let cases = [
        ("s1", typed_row("[Request interrupted by user]"), true),
        ("s2", format!("{image}\n"), false),
    ];
    let mut rows = vec![];
    for (sess, after, _) in &cases {
        r.transcript(sess, &(ask_row("tu1", serde_json::json!([q("Merge?", "M")])) + after));
        rows.push(hooked(&format!("%{}", &sess[1..]), "needs-input", sess));
    }
    r.rows(&rows);
    let ps = list_panes().unwrap();
    for (sess, _, shown) in cases {
        let board = get(&ps, &format!("%{}", &sess[1..])).msg == "Merge?";
        let file = r.dir.join(format!(".claude/projects/-w/{sess}.jsonl"));
        let info = cockpit_tui::data::transcript::doing(&file)
            .unwrap_or_default()
            .contains("ask\tMerge?");
        assert_eq!((board, info), (shown, shown), "{sess}: (board shows it, info shows it)");
    }
}

/// #477 review: the board's `asked` and the info screen's `asked` row are the same
/// prompt after an open question: the interrupt string is not one, so both keep the
/// first prompt; an image prompt is one, so both name its text.
#[test]
fn the_board_and_info_agree_on_the_asked_prompt() {
    let r = Rig::new("askedagree");
    let image = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:05.000Z", "message": {"content": [
        {"type": "image", "source": {"type": "base64", "data": "AA=="}}, {"type": "text", "text": "look at this"}]}});
    // #351: the summary Claude Code writes after /compact is no prompt either
    let text = "This session is being continued from a previous one.";
    let summary = serde_json::json!({"role": "user", "content": text});
    let compact = serde_json::json!({"type": "user", "isCompactSummary": true,
        "timestamp": "2026-08-27T00:00:09.000Z", "message": summary});
    let cases = [
        ("s1", typed_row("[Request interrupted by user]"), "first prompt"),
        ("s2", format!("{image}\n"), "look at this"),
        ("s3", format!("{compact}\n"), "first prompt"),
    ];
    let mut rows = vec![];
    for (sess, after, _) in &cases {
        let body = typed_row("first prompt") + &ask_row("tu1", serde_json::json!([q("Merge?", "M")])) + after;
        r.transcript(sess, &body);
        rows.push(hooked(&format!("%{}", &sess[1..]), "needs-input", sess));
    }
    r.rows(&rows);
    let ps = list_panes().unwrap();
    for (sess, _, want) in cases {
        let board = get(&ps, &format!("%{}", &sess[1..])).asked.clone();
        let file = r.dir.join(format!(".claude/projects/-w/{sess}.jsonl"));
        let doing = cockpit_tui::data::transcript::doing(&file).unwrap_or_default();
        let info = doing
            .lines()
            .find_map(|l| l.strip_prefix("asked\t"))
            .and_then(|l| l.split('\t').next());
        assert_eq!((board.as_str(), info), (want, Some(want)), "{sess}: (board, info)");
    }
}

/// #2116: an agent's label is its name in the tab's own format, Field::AgentName, the plugin's
/// @cockpit_agent_name, which holds the order: its session's name, else its folder's. The board
/// keeps no order of its own, so @cockpit_title, Field::Title, names no pane. Rows: a name, and a
/// title with no name, as on a server without the plugin's formats, named by its window.
#[test]
fn the_label_is_the_name_the_tab_shows_else_the_window() {
    let r = Rig::new("folder");
    let base = |id: &str, title: &str| set_fields(&row(id, "claude", "running", "-", "100"), &[(Field::Title.i(), title)]);
    let with = |f: String, name: &str| set_fields(&f, &[(Field::AgentName.i(), name)]);
    r.rows(&[with(base("%1", "-"), "fix-2116-labels"), with(base("%3", "fix it"), "")]);
    let ps = list_panes().unwrap();
    let labels: Vec<&str> = ["%1", "%3"].iter().map(|id| get(&ps, id).label()).collect();
    assert_eq!(labels, ["fix-2116-labels", "win"]);
}

/// #454 item 12, the owner's pick: a pane knows when its last tool_use came back
/// with `is_error` (a denial or a failed command alike), the flag only. Rows: an
/// ok result, an error result, an unanswered tool_use (an interrupt), and an
/// older failure before a newer tool that came back fine.
#[test]
fn the_last_tool_uses_error_flag_is_read() {
    let r = Rig::new("toolerr");
    let call = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:01.000Z", "message": {"content": [
        {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ssh nuc"}}]}});
    let result = |err: bool| {
        let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:02.000Z", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "is_error": err, "content": "x"}]}});
        format!("{v}\n")
    };
    let end = "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:03.000Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"The permission check blocked it.\"}]}}\n";
    r.transcript("s1", &(format!("{call}\n") + &result(false) + end));
    r.transcript("s2", &(format!("{call}\n") + &result(true) + end));
    r.transcript("s3", &(format!("{call}\n") + &typed_row("[Request interrupted by user]")));
    // an earlier failure, then a newer tool that came back fine
    let later = call.to_string().replace("\"t1\"", "\"t2\"");
    let ok2 = result(false).replace("\"t1\"", "\"t2\"");
    r.transcript("s4", &(format!("{call}\n") + &result(true) + &later + "\n" + &ok2 + end));
    let ids = ["%1", "%2", "%3", "%4"];
    r.rows(&ids.map(|id| hooked(id, "done", &format!("s{}", &id[1..]))));
    let ps = list_panes().unwrap();
    let got: Vec<bool> = ids.iter().map(|id| get(&ps, id).doing_failed).collect();
    assert_eq!(got, [false, true, false, false], "ok, is_error, unanswered, an older failure");
}

/// #2671: the fetch reads whether a claude's last turn was cut with Esc off its transcript, so `m`
/// is not offered on a claude with no state from its hooks whose newest turn row is the interrupt
/// marker. Rows: such a claude, pid 4242 as `@cockpit_claude_pid` names it, after a turn that
/// ended, which is offered, and after one cut with Esc, which is not.
#[test]
fn a_claude_whose_last_turn_was_cut_is_not_offered_switch() {
    let r = Rig::new("cutswitch");
    let pid = r.dir.join("proc/4242");
    std::fs::create_dir_all(r.dir.join("proc/self/task")).unwrap();
    std::fs::create_dir_all(pid.join("task/4242")).unwrap();
    std::fs::write(pid.join("task/4242/children"), "").unwrap();
    std::fs::write(pid.join("comm"), "claude\n").unwrap();
    let stat = "4242 (claude) S 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654 0 0\n";
    std::fs::write(pid.join("stat"), stat).unwrap();
    let prompt = typed_row("run the build in the background");
    let end = "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:06.000Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"Started it.\"}]}}\n";
    r.transcript("s1", &(prompt.clone() + end));
    r.transcript("s2", &(prompt + &typed_row("[Request interrupted by user]")));
    let mark = [(Field::Pid.i(), "4242"), (Field::ClaudePid.i(), "4242:987654")];
    let fresh = |id: &str, sess: &str| set_fields(&hooked(id, "-", sess), &mark);
    r.rows(&[fresh("%1", "s1"), fresh("%2", "s2")]);
    let ps = list_panes().unwrap();
    let offered: Vec<bool> = ["%1", "%2"].iter().map(|id| cockpit_tui::board::switchable(get(&ps, id))).collect();
    assert_eq!(offered, [true, false], "a turn that ended, then one cut with Esc");
}

/// #657 review (review657g): the tracked-only stat over each shape a tree can take.
/// `g` is committed with six lines; each row is (name, setup, diffstat's line).
#[test]
fn the_tracked_only_stat_over_renames_staging_and_odd_names() {
    let six = "1\n2\n3\n4\n5\n6\n";
    type Setup = fn(&Repo);
    let rows: [(&str, Setup, &str); 10] = [
        (
            "a plain mv: g gone, h untracked",
            |r| {
                std::fs::rename(r.dir.join("g"), r.dir.join("h")).unwrap();
            },
            "0\t6\t1\t+0 -6  ?1 new\n",
        ),
        (
            "a plain mv and a new line",
            |r| {
                std::fs::rename(r.dir.join("g"), r.dir.join("h")).unwrap();
                r.write("h", "1\n2\n3\n4\n5\n6\n7\n");
            },
            "0\t6\t1\t+0 -6  ?1 new\n",
        ),
        (
            "a staged git mv is a rename",
            |r| {
                r.git(&["mv", "g", "h"]);
            },
            "0\t0\t0\t+0 -0\n",
        ),
        (
            "a git mv under diff.renames=false is still a rename",
            |r| {
                r.git(&["config", "diff.renames", "false"]);
                r.git(&["mv", "g", "h"]);
            },
            "0\t0\t0\t+0 -0\n",
        ),
        (
            "git rm --cached: g deleted, untracked again",
            |r| {
                r.git(&["rm", "-q", "--cached", "g"]);
            },
            "0\t6\t1\t+0 -6  ?1 new\n",
        ),
        (
            "a staged new file",
            |r| {
                r.write("n", "x\ny\n");
                r.git(&["add", "n"]);
            },
            "2\t0\t0\t+2 -0\n",
        ),
        (
            "a staged new file with a tab, a quote and a non-UTF-8 byte",
            |r| {
                use std::os::unix::ffi::OsStrExt;
                let name = std::ffi::OsStr::from_bytes(b"n\t\"\\\xff");
                std::fs::write(r.dir.join(name), "x\ny\n").unwrap();
                r.git(&["add", "-A"]);
            },
            "2\t0\t0\t+2 -0\n",
        ),
        ("a staged q\"x.txt", |r| stage_one(r, b"q\"x.txt"), "1\t0\t0\t+1 -0\n"),
        ("a staged t<TAB>b.txt", |r| stage_one(r, b"t\tb.txt"), "1\t0\t0\t+1 -0\n"),
        ("a staged b\\377n.txt", |r| stage_one(r, b"b\xffn.txt"), "1\t0\t0\t+1 -0\n"),
    ];
    let mut bad = Vec::new();
    for (name, setup, want) in rows {
        let r = Repo::new("shapes");
        r.write("g", six);
        r.git(&["add", "g"]);
        r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "g"]);
        setup(&r);
        let got = diffstat(&[&r.path()]);
        if got != (want.to_string(), 0) {
            bad.push((name, got));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Writes one line to a file named by raw bytes and stages it.
fn stage_one(r: &Repo, name: &[u8]) {
    use std::os::unix::ffi::OsStrExt;
    std::fs::write(r.dir.join(std::ffi::OsStr::from_bytes(name)), "x\n").unwrap();
    r.git(&["add", "-A"]);
}

/// #657 review: an unborn repo with one staged file and one untracked one: the
/// staged lines count, the untracked file is `?1 new`.
#[test]
fn an_unborn_repo_counts_its_staged_lines_beside_an_untracked_file() {
    let r = Repo::new("unborn2");
    std::fs::remove_dir_all(r.dir.join(".git")).unwrap();
    std::fs::remove_file(r.dir.join("f")).unwrap();
    r.git(&["init", "-q", "-b", "main", "."]);
    r.write("s", "x\ny\n");
    r.git(&["add", "s"]);
    r.write("u", "z\n");
    assert_eq!(diffstat(&[&r.path()]), ("2\t0\t1\t+2 -0  ?1 new\n".into(), 0));
}

/// #1066: started by hand with a caller's COCKPIT_LOG kept, this binary's rig
/// refuses before a lookup can write a line there. The runner unsets it.
#[test]
fn a_kept_cockpit_log_is_refused() {
    let kept = [("COCKPIT_LOG", "/canary-1066/log")];
    let (code, said) = fake::run_by_hand("the_window_id_is_the_thirteenth_field", &kept);
    let refused = said.contains("the caller's state refused (#1066): COCKPIT_LOG set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("the_window_id_is_the_thirteenth_field", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1089: a rig checks under fake's environment lock, so a sibling's COCKPIT_LOG, set under
/// it as `the_log_rotates_past_its_cap` sets it, is never read as the caller's. Nothing in
/// the thread can sleep before `Rig::new`'s check: a send on an unbounded channel, then the
/// check's three `var_os` reads, whose env lock only a `set_var` holds, and every writer
/// here holds the lock. So "asleep" is the wait at the lock, and a check that read outside
/// it would panic. Since #1110 none can: the `_held` check needs the lock's token, and the
/// guard-less one takes the lock itself.
#[test]
fn a_rig_checks_only_once_it_holds_the_lock() {
    let held = Rig::new("held");
    let log = held.dir.join("tui.log").display().to_string();
    let env = Env::set(fake::Held::Lent(held.held()), &[("COCKPIT_LOG", log)]);
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        tx.send(unsafe { libc::gettid() }).unwrap();
        drop(Rig::new("waits"));
    });
    fake::asleep_or_done(&t, rx.recv().unwrap());
    // the variable goes back under the rig's lock, then the rig and the lock go
    drop(env);
    drop(held);
    // without the fix the payload is the refusal, naming COCKPIT_LOG
    let why = t.join().err().map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default());
    assert_eq!(why, None, "the waiting rig panicked");
}

// ------------------------------------------- model and context on the card (#1330 A2)

/// A main-thread model call: `model`, its usage (input, cache_read, cache_creation,
/// output) and an end_turn text row.
fn usage_row(model: &str, u: [u64; 4]) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:07.000Z",
        "message": {"model": model, "stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}],
        "usage": {"input_tokens": u[0], "cache_read_input_tokens": u[1],
            "cache_creation_input_tokens": u[2], "output_tokens": u[3]}}});
    format!("{v}\n")
}

/// The tile of `%1` read off `body` through the fetch, drawn alone on a 60x8 board:
/// its bottom border row.
fn card_foot(tag: &str, body: &str) -> String {
    card_foot_at(tag, body, "", 60)
}

/// [`card_foot`] on a board `w` columns wide, the pane's `@panestate_rl` (Field::Allowance,
/// #1600) `rl`.
fn card_foot_at(tag: &str, body: &str, rl: &str, w: u16) -> String {
    let r = Rig::new(tag);
    r.transcript("s1", body);
    foot_of(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), rl)]), w)
}

/// `row` with its fields `at` set, padded with empty ones up to the highest (#1600, #1601).
fn set_fields(row: &str, at: &[(usize, &str)]) -> String {
    let mut f: Vec<&str> = row.split('\u{1f}').collect();
    for &(i, v) in at {
        if f.len() <= i {
            f.resize(i + 1, "");
        }
        f[i] = v;
    }
    f.join("\u{1f}")
}

/// The tile of `%1`, the rig's one row `row`, read through the fetch and drawn alone on a
/// board `w` columns wide.
fn drawn(r: &Rig, row: String, w: u16) -> ratatui::Terminal<ratatui::backend::TestBackend> {
    use cockpit_tui::board::{self, View};
    use cockpit_tui::theme::Theme;
    r.rows(&[row]);
    let ps = list_panes().unwrap();
    let one = [get(&ps, "%1").clone()];
    let th = Theme::fixed();
    let pvs = [Some(String::new())];
    let v = View {
        panes: &one,
        pvs: &pvs,
        th: &th,
        sel: 0,
        top: 0,
        active: "",
        note: None,
        help: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: None,
        confirm: None,
        poll_err: "",
    };
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 8)).unwrap();
    t.draw(|f| board::render(f, f.area(), &v)).unwrap();
    t
}

/// [`drawn`]'s bottom border row.
fn foot_of(r: &Rig, row: String, w: u16) -> String {
    let t = drawn(r, row, w);
    let screen = t.backend().to_string();
    let rows: Vec<&str> = screen.lines().map(|l| l.trim_matches('"')).collect();
    rows.iter()
        .rev()
        .find(|l| l.starts_with(['└', '┗']))
        .unwrap_or_else(|| panic!("no bottom border:\n{screen}"))
        .to_string()
}

/// #1602: [`drawn`]'s bottom border row, cell by cell: each cell's symbol and foreground.
fn foot_cells(r: &Rig, row: String, w: u16) -> Vec<(String, Color)> {
    let t = drawn(r, row, w);
    let b = t.backend().buffer();
    let y = (0..b.area.height)
        .rev()
        .find(|&y| matches!(b[(0, y)].symbol(), "└" | "┗"))
        .unwrap_or_else(|| panic!("no bottom border:\n{}", t.backend()));
    (0..b.area.width).map(|x| (b[(x, y)].symbol().to_string(), b[(x, y)].fg)).collect()
}

/// #1330 A2: the newest assistant row's model and context (input + cache_read +
/// cache_creation, never output) show on the card's bottom border.
#[test]
fn the_newest_model_call_shows_its_model_and_context_on_the_card() {
    let foot = card_foot(
        "a2main",
        &(typed_row("go") + &usage_row("claude-opus-4-5-20251101", [10, 80_000, 4_000, 9_000])),
    );
    assert!(foot.contains("opus · 84k "), "{foot}");
}

/// #1330 A2: the newest row with usage wins, not the biggest.
#[test]
fn an_older_row_with_bigger_usage_does_not_win() {
    let body = usage_row("claude-opus-4-5", [5, 150_000, 0, 0]) + &usage_row("claude-opus-4-5", [5, 84_000, 0, 0]);
    let foot = card_foot("a2older", &body);
    assert!(foot.contains("opus · 84k "), "{foot}");
}

/// #1330 A2: a transcript with no usage puts nothing on the border.
#[test]
fn no_usage_puts_nothing_on_the_card_border() {
    let foot = card_foot("a2none", &(typed_row("go") + &bash_row("ls")));
    assert!(foot.chars().all(|c| "└┗─━┘┛ ".contains(c)), "{foot}");
}

/// #1330 A2: an id not of the `claude-<word>-` shape is shown raw, cut at 12 columns, its
/// control and bidi characters dropped; it is never turned into a family name.
#[test]
fn an_unknown_model_id_shows_raw_and_cut() {
    let foot = card_foot("a2raw", &usage_row("claude-3-5-son\u{202e}net\u{1b}-x", [1, 2_000, 0, 0]));
    assert!(foot.contains(" claude-3-5-… · 2k "), "{foot}");
    let foot = card_foot("a2raw2", &usage_row("g\u{202e}p\u{1b}t", [1, 2_000, 0, 0]));
    assert!(foot.contains(" gpt · 2k "), "{foot}");
}

/// #1330 A2: thousands are floored, never rounded up; under 1000 is the raw count.
#[test]
fn context_is_floored_to_thousands_and_raw_under_1000() {
    let foot = card_foot("a2floor", &usage_row("claude-sonnet-4-5", [999, 84_000, 0, 0]));
    assert!(foot.contains(" sonnet · 84k "), "{foot}");
    let foot = card_foot("a2small", &usage_row("claude-haiku-4-5", [950, 0, 0, 0]));
    assert!(foot.contains(" haiku · 950 "), "{foot}");
}

/// #1330 A2: a sidechain row, a subagent's, never speaks for the lead.
#[test]
fn a_sidechain_row_does_not_change_the_leads_model_or_context() {
    let side = serde_json::json!({"type": "assistant", "isSidechain": true, "timestamp": "2026-08-27T00:00:08.000Z",
        "message": {"model": "claude-haiku-4-5", "stop_reason": "end_turn", "content": [{"type": "text", "text": "x"}],
        "usage": {"input_tokens": 5, "cache_read_input_tokens": 3_000, "cache_creation_input_tokens": 0, "output_tokens": 1}}});
    let foot = card_foot("a2side", &(usage_row("claude-opus-4-5", [10, 84_000, 0, 0]) + &format!("{side}\n")));
    assert!(foot.contains(" opus · 84k "), "{foot}");
}

/// #1330 A2: a row whose usage sums to 0 made no model call; it does not hide the last one.
#[test]
fn a_zero_usage_row_does_not_hide_the_last_model_call() {
    let body = usage_row("claude-opus-4-5", [10, 84_000, 0, 0]) + &usage_row("<synthetic>", [0, 0, 0, 0]);
    let foot = card_foot("a2zero", &body);
    assert!(foot.contains(" opus · 84k "), "{foot}");
}

/// #1330 A2: a newer typed prompt does not clear the context: it stays the last turn's size.
#[test]
fn a_newer_prompt_keeps_the_last_turns_context() {
    let foot = card_foot("a2prompt", &(usage_row("claude-opus-4-5", [10, 84_000, 0, 0]) + &typed_row("next")));
    assert!(foot.contains(" opus · 84k "), "{foot}");
}

// ---------------------------------------------------- the allowance on the card (#1600)

const HOUR: i64 = 3600;
const DAY: i64 = 86400;

fn epoch_now() -> i64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    i64::try_from(t.as_secs()).unwrap()
}

/// `@panestate_rl` as scripts/agent-context writes it, read `age` seconds ago: each
/// window's used share and its reset, in seconds from now; `None` is a window the payload
/// lacked.
fn rl(age: i64, five: Option<(u8, i64)>, week: Option<(u8, i64)>) -> String {
    let now = epoch_now();
    let w = |x: Option<(u8, i64)>| x.map_or("-_-".to_string(), |(u, r)| format!("{u}_{}", now + r));
    format!("{}_{}_{}", now - age, w(five), w(week))
}

/// The usage every allowance card draws with: `opus · 84k`.
fn opus_84k() -> String {
    usage_row("claude-opus-4-5", [10, 84_000, 0, 0])
}

/// 2h10m and 30 s of slack, so the countdown reads 2h10m however long the fetch takes.
const R5: i64 = 2 * HOUR + 10 * 60 + 30;

/// #1600: what is left of each window and the time to its reset show before the model and
/// the context.
#[test]
fn the_allowance_shows_before_the_model_and_context_on_the_card() {
    let foot = card_foot_at("rlmain", &opus_84k(), &rl(30, Some((42, R5)), Some((18, 3 * DAY + 2 * HOUR))), 60);
    assert!(foot.contains(" 5h 58% 2h10m · 7d 82% 3d · opus · 84k "), "{foot}");
}

/// #1600: a window whose reset has passed shows nothing: its share is the old window's.
#[test]
fn a_window_whose_reset_has_passed_shows_nothing() {
    let foot = card_foot_at("rlpast", &opus_84k(), &rl(30, Some((42, -1)), Some((18, 3 * DAY + 2 * HOUR))), 60);
    assert!(foot.contains(" 7d 82% 3d · opus · 84k "), "{foot}");
    assert!(!foot.contains("5h"), "{foot}");
}

/// #1600: a reset more than a week and an hour away is no window Claude Code has, so it
/// shows nothing; one just inside that bound shows.
#[test]
fn a_reset_more_than_a_week_and_an_hour_away_shows_nothing() {
    let far = rl(30, Some((42, R5)), Some((18, 7 * DAY + HOUR + 120)));
    let foot = card_foot_at("rlfar", &opus_84k(), &far, 60);
    assert!(foot.contains(" 5h 58% 2h10m · opus · 84k "), "{foot}");
    assert!(!foot.contains("7d"), "{foot}");
    let foot = card_foot_at("rlnear", &opus_84k(), &rl(30, None, Some((18, 7 * DAY + HOUR - 120))), 60);
    assert!(foot.contains(" 7d 82% 7d · opus · 84k "), "{foot}");
}

/// #1600: a reading 5 minutes old or more says how old it is; a fresher one does not.
#[test]
fn a_reading_five_minutes_old_says_its_age() {
    let foot = card_foot_at("rlage", &opus_84k(), &rl(12 * 60 + 30, Some((42, R5)), None), 60);
    assert!(foot.contains(" 5h 58% 2h10m · 12m ago · opus · 84k "), "{foot}");
    let foot = card_foot_at("rlage5", &opus_84k(), &rl(5 * 60 + 30, Some((42, R5)), None), 60);
    assert!(foot.contains(" ago · opus · 84k "), "{foot}");
    let foot = card_foot_at("rlfresh", &opus_84k(), &rl(4 * 60, Some((42, R5)), None), 60);
    assert!(foot.contains(" 5h 58% 2h10m · opus · 84k "), "{foot}");
}

/// #1600: a card too narrow for both keeps the allowance whole and drops the context, and
/// an allowance too wide for the card leaves the context alone.
#[test]
fn a_narrow_card_keeps_the_allowance_whole_then_the_context() {
    // 40 columns leave 36 for the line: the allowance is 26, both together 39
    let foot = card_foot_at("rlnarrow", &opus_84k(), &rl(30, Some((42, R5)), Some((18, 3 * DAY + 2 * HOUR))), 40);
    assert!(foot.contains(" 5h 58% 2h10m · 7d 82% 3d "), "{foot}");
    assert!(!foot.contains("84k"), "{foot}");
    // 5h 100% 4h59m · 7d 100% 6d · 59m ago is 38 with its spaces
    let wide = rl(59 * 60 + 30, Some((0, 4 * HOUR + 59 * 60 + 30)), Some((0, 6 * DAY + HOUR)));
    let foot = card_foot_at("rlwide", &opus_84k(), &wide, 40);
    assert!(foot.contains(" opus · 84k "), "{foot}");
    assert!(!foot.contains('%'), "{foot}");
}

/// #1600: a value not of the shim's shape shows nothing, and the context still does.
#[test]
fn a_bad_allowance_value_shows_nothing() {
    let (now, soon) = (epoch_now(), epoch_now() + R5);
    let bad = [
        "x".to_string(),
        format!("{now}_42_{soon}"),
        format!("{now}_101_{soon}_-_-"),
        format!("{now}_+4_{soon}_-_-"),
        format!("{now}_-_-_-_-"),
        format!("-{now}_42_{soon}_-_-"),
    ];
    for (i, v) in bad.iter().enumerate() {
        let foot = card_foot_at(&format!("rlbad{i}"), &opus_84k(), v, 60);
        assert!(foot.contains(" opus · 84k ") && !foot.contains('%'), "{v}: {foot}");
    }
}

/// #1600: a window not of the shim's shape spoils the whole value, the other window too:
/// `-_-` is the one spelling of a window the payload lacked.
#[test]
fn a_malformed_window_hides_the_whole_allowance() {
    let (now, soon) = (epoch_now(), epoch_now() + R5);
    let bad = [
        format!("{now}_101_{soon}_18_{soon}"),
        format!("{now}_42_x_18_{soon}"),
        format!("{now}_-_{soon}_18_{soon}"),
    ];
    for (i, v) in bad.iter().enumerate() {
        let foot = card_foot_at(&format!("rlmal{i}"), &opus_84k(), v, 60);
        assert!(foot.contains(" opus · 84k ") && !foot.contains('%'), "{v}: {foot}");
    }
}

/// #1600: with every window shut, past or too far ahead, nothing of the allowance shows, not
/// even the age of the reading.
#[test]
fn every_window_shut_shows_nothing_of_the_allowance() {
    let shut = rl(12 * 60 + 30, Some((42, -1)), Some((18, 7 * DAY + HOUR + 120)));
    let foot = card_foot_at("rlshut", &opus_84k(), &shut, 60);
    assert!(
        foot.contains(" opus · 84k ") && !foot.contains('%') && !foot.contains("ago"),
        "{foot}"
    );
}

// ------------------------------------------------ warning lines and the weekly pace (#1602)
//
// The board reads @cockpit_warn_5h and @cockpit_warn_7d at the first reading it parses. Each
// thread keeps each of them once its read answered (#1709), so a test that sets them holds one rig
// and fetches on its own thread.

/// The weekly window's length, in seconds.
const WEEK: i64 = 7 * DAY;
/// Half the week gone: 3d12h left.
const HALF: i64 = WEEK / 2;
/// A weekly reset 2 hours past, too fresh for the pace mark: 6d22h left.
const FRESH: i64 = WEEK - 2 * HOUR;

/// The text of a row of cells.
fn text_of(cells: &[(String, Color)]) -> String {
    cells.iter().map(|(s, _)| s.as_str()).collect()
}

/// The colours of the cells that spell `needle` in `cells`, where it first shows.
fn fg_of(cells: &[(String, Color)], needle: &str) -> Vec<Color> {
    let n = needle.chars().count();
    let at = cells
        .windows(n)
        .position(|w| w.iter().map(|(s, _)| s.as_str()).collect::<String>() == needle);
    let at = at.unwrap_or_else(|| panic!("{needle:?} is not on {:?}", text_of(cells)));
    cells[at..at + n].iter().map(|(_, c)| *c).collect()
}

/// The bottom border of a card whose transcript gives `opus · 84k` and whose reading is `rl`,
/// cell by cell, with `@cockpit_warn_5h` and `@cockpit_warn_7d` `lines` (`None`: unset).
fn warn_foot(tag: &str, rl: &str, lines: Option<(&str, &str)>) -> Vec<(String, Color)> {
    let r = Rig::new(tag);
    if let Some((five, week)) = lines {
        r.lines(five, week);
    }
    r.transcript("s1", &opus_84k());
    foot_cells(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), rl)]), 60)
}

/// #1602: a window at its warning line takes the warning colour, the 5-hour one at 10% left and
/// the weekly one at 3%, and the rest of the border keeps the meta colour.
#[test]
fn a_window_at_its_warning_line_takes_the_warning_colour() {
    let th = cockpit_tui::theme::Theme::fixed();
    let cells = warn_foot("warnat", &rl(30, Some((90, R5)), Some((97, FRESH))), None);
    let text = text_of(&cells);
    assert!(text.contains(" 5h 10% 2h10m · 7d 3% 6d · opus · 84k "), "{text}");
    assert_eq!(fg_of(&cells, "5h 10% 2h10m"), vec![th.error; 12], "{text}");
    assert_eq!(fg_of(&cells, "7d 3% 6d"), vec![th.error; 8], "{text}");
    assert_eq!(fg_of(&cells, " · opus · 84k "), vec![th.meta; 14], "{text}");
}

/// #1602: a window over its line keeps the meta colour: the 5-hour one at 11% left, the weekly
/// one at 4%.
#[test]
fn a_window_over_its_warning_line_keeps_the_meta_colour() {
    let th = cockpit_tui::theme::Theme::fixed();
    let cells = warn_foot("warnover", &rl(30, Some((89, R5)), Some((96, FRESH))), None);
    let text = text_of(&cells);
    assert_eq!(fg_of(&cells, "5h 11% 2h10m"), vec![th.meta; 12], "{text}");
    assert_eq!(fg_of(&cells, "7d 4% 6d"), vec![th.meta; 8], "{text}");
}

/// #1602: the lines are `@cockpit_warn_5h` and `@cockpit_warn_7d`, the share left in whole percent:
/// at 20 the 5-hour window at 20% left warns, and at 0 the weekly one at 1% does not.
#[test]
fn the_warning_lines_follow_their_options() {
    let th = cockpit_tui::theme::Theme::fixed();
    let cells = warn_foot("warnopt", &rl(30, Some((80, R5)), Some((99, FRESH))), Some(("20", "0")));
    let text = text_of(&cells);
    assert_eq!(fg_of(&cells, "5h 20% 2h10m"), vec![th.error; 12], "{text}");
    assert_eq!(fg_of(&cells, "7d 1% 6d"), vec![th.meta; 8], "{text}");
}

/// #1602: a line that is not a whole number from 0 to 100 is refused, and the log says why. That
/// window takes no warning colour, even at 0% left, and the other line keeps its default.
#[test]
fn a_bad_warning_line_is_refused_and_logged() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnbad");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.lines("101", "");
    r.transcript("s1", &opus_84k());
    let rl = rl(30, Some((100, R5)), Some((97, FRESH)));
    let cells = foot_cells(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), &rl)]), 60);
    let (text, said) = (text_of(&cells), std::fs::read_to_string(&log).unwrap_or_default());
    assert_eq!(fg_of(&cells, "5h 0% 2h10m"), vec![th.meta; 11], "{text}");
    assert_eq!(fg_of(&cells, "7d 3% 6d"), vec![th.error; 8], "{text}");
    assert!(
        said.contains(" @cockpit_warn_5h refused: \"101\" is not a whole number from 0 to 100\n"),
        "{said:?}"
    );
}

/// #1602: a line the board cannot read is no line, and the log says so: neither window takes the
/// warning colour at 0% left, where either default would give it.
#[test]
fn a_warning_line_the_board_cannot_read_is_no_line_and_is_logged() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnfail");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.lines_unreadable();
    r.transcript("s1", &opus_84k());
    let rl = rl(30, Some((100, R5)), Some((100, FRESH)));
    let cells = foot_cells(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), &rl)]), 60);
    let (text, said) = (text_of(&cells), std::fs::read_to_string(&log).unwrap_or_default());
    assert_eq!(fg_of(&cells, "5h 0% 2h10m"), vec![th.meta; 11], "{text}");
    assert_eq!(fg_of(&cells, "7d 0% 6d"), vec![th.meta; 8], "{text}");
    assert!(said.contains(" @cockpit_warn_5h could not be read\n"), "{said:?}");
    assert!(said.contains(" @cockpit_warn_7d could not be read\n"), "{said:?}");
}

/// #1709: the fetch's colours of two windows at their default lines, the 5-hour one at 10% left
/// and the weekly one at 3%.
fn at_the_lines(r: &Rig) -> [Vec<Color>; 2] {
    let rl = rl(30, Some((90, R5)), Some((97, FRESH)));
    let cells = foot_cells(r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), &rl)]), 60);
    [fg_of(&cells, "5h 10% 2h10m"), fg_of(&cells, "7d 3% 6d")]
}

/// #1709: a line whose read failed is read again at the next fetch. Until then its window takes no
/// warning colour, and two failed reads log one line. Once tmux answers, each unset line is its
/// default.
#[test]
fn a_warning_line_whose_read_failed_is_read_again() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnagain");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.transcript("s1", &opus_84k());
    r.lines_unreadable();
    for n in 1..=2 {
        let [five, week] = at_the_lines(&r);
        assert_eq!(five, vec![th.meta; 12], "fetch {n}, the 5-hour line unread");
        assert_eq!(week, vec![th.meta; 8], "fetch {n}, the weekly line unread");
    }
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    for name in ["@cockpit_warn_5h", "@cockpit_warn_7d"] {
        let line = format!(" {name} could not be read\n");
        assert_eq!(said.matches(&line).count(), 1, "two failed reads of {name}: {said:?}");
    }
    r.line_answers("5h");
    r.line_answers("7d");
    let [five, week] = at_the_lines(&r);
    assert_eq!(five, vec![th.error; 12], "the 5-hour line was not read again");
    assert_eq!(week, vec![th.error; 8], "the weekly line was not read again");
    assert_eq!(r.lines_read(), "5h\n7d\n5h\n7d\n5h\n7d\n", "each fetch reads an unread line once");
}

/// #1709: a line that was read is kept. Both options change after the first fetch, and read again
/// each would turn its window's colour.
#[test]
fn a_warning_line_that_was_read_is_not_read_again() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnkept");
    r.transcript("s1", &opus_84k());
    for (n, (line5, line7)) in (1..).zip([("10", "2"), ("9", "3")]) {
        r.lines(line5, line7);
        let [five, week] = at_the_lines(&r);
        assert_eq!(five, vec![th.error; 12], "fetch {n}, the 5-hour line is 10");
        assert_eq!(week, vec![th.meta; 8], "fetch {n}, the weekly line is 2");
        assert_eq!(r.lines_read(), "5h\n7d\n", "fetch {n}");
    }
}

/// #1709: the 5-hour line's read fails twice and then answers. The weekly line works from the first
/// fetch, and only the 5-hour one is read again.
#[test]
fn a_failed_5_hour_read_leaves_the_weekly_line_alone() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnfive");
    r.transcript("s1", &opus_84k());
    r.line_fails("5h");
    for n in 1..=2 {
        let [five, week] = at_the_lines(&r);
        assert_eq!(five, vec![th.meta; 12], "fetch {n}, the 5-hour line unread");
        assert_eq!(week, vec![th.error; 8], "fetch {n}, the weekly line read");
    }
    r.line_answers("5h");
    let [five, week] = at_the_lines(&r);
    assert_eq!(five, vec![th.error; 12], "the 5-hour line was not read again");
    assert_eq!(week, vec![th.error; 8], "the weekly line was lost");
    assert_eq!(r.lines_read(), "5h\n7d\n5h\n5h\n", "the weekly line is read once");
}

/// #1709: the same the other way round: the weekly line's read fails twice and then answers.
#[test]
fn a_failed_weekly_read_leaves_the_5_hour_line_alone() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnweek");
    r.transcript("s1", &opus_84k());
    r.line_fails("7d");
    for n in 1..=2 {
        let [five, week] = at_the_lines(&r);
        assert_eq!(five, vec![th.error; 12], "fetch {n}, the 5-hour line read");
        assert_eq!(week, vec![th.meta; 8], "fetch {n}, the weekly line unread");
    }
    r.line_answers("7d");
    let [five, week] = at_the_lines(&r);
    assert_eq!(five, vec![th.error; 12], "the 5-hour line was lost");
    assert_eq!(week, vec![th.error; 8], "the weekly line was not read again");
    assert_eq!(r.lines_read(), "5h\n7d\n7d\n7d\n", "the 5-hour line is read once");
}

/// #1709: a refused line is an answer. Over two fetches each is read once and logged once, and
/// neither window takes the warning colour.
#[test]
fn a_refused_warning_line_is_read_and_logged_once() {
    let th = cockpit_tui::theme::Theme::fixed();
    let r = Rig::new("warnrefused");
    let log = r.dir.join("tui.log");
    let _env = Env::set(fake::Held::Lent(r.held()), &[("COCKPIT_LOG", log.display().to_string())]);
    r.transcript("s1", &opus_84k());
    r.lines("101", "3%");
    for n in 1..=2 {
        let [five, week] = at_the_lines(&r);
        assert_eq!(five, vec![th.meta; 12], "fetch {n}, the 5-hour line refused");
        assert_eq!(week, vec![th.meta; 8], "fetch {n}, the weekly line refused");
    }
    assert_eq!(r.lines_read(), "5h\n7d\n", "a refused line is read once");
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    for (name, v) in [("@cockpit_warn_5h", "101"), ("@cockpit_warn_7d", "3%")] {
        let line = format!(" {name} refused: {v:?} is not a whole number from 0 to 100\n");
        assert_eq!(said.matches(&line).count(), 1, "two fetches with {name} refused: {said:?}");
    }
}

/// #1602: only the fetch that draws the tile reads the warning lines. Goto's work dirs read the
/// same row and read neither, and the board's fetch then reads each once.
#[test]
fn only_the_board_fetch_reads_the_warning_lines() {
    let r = Rig::new("warnreads");
    r.transcript("s1", &opus_84k());
    let rl = rl(30, Some((42, R5)), None);
    r.rows(&[set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), &rl)])]);
    assert_eq!(cockpit_tui::data::pane_dirs().map(|d| d.len()), Ok(1));
    assert_eq!(r.lines_read(), "", "goto read a warning line");
    assert_eq!(list_panes().unwrap().len(), 1);
    assert_eq!(r.lines_read(), "5h\n7d\n", "the board's fetch reads each line once");
}

/// #1602: the pace mark holds the used share against the week gone when the reading was taken,
/// as claude-swap measures it at its snapshot: a reading 4 days old, 2 days into the week, at 50%
/// used, still runs ahead, though the week gone at the fetch is 6 days.
#[test]
fn an_old_reading_is_held_against_the_week_at_its_own_time() {
    let rl = rl(4 * DAY + 30, None, Some((50, DAY + HOUR)));
    let foot = card_foot_at("paceold", &opus_84k(), &rl, 60);
    assert!(foot.contains(" 7d 50% 1d ahead · 4d ago · opus · 84k "), "{foot}");
}

/// #1602: a weekly window 15 points or more over the share of the week gone carries `ahead`,
/// claude-swap's pace rule: at half the week, 66% used is 16 points over.
#[test]
fn a_weekly_window_ahead_of_its_pace_is_marked() {
    let foot = card_foot_at("paceahead", &opus_84k(), &rl(30, None, Some((66, HALF))), 60);
    assert!(foot.contains(" 7d 34% 3d ahead · opus · 84k "), "{foot}");
}

/// #1602: a weekly window under 15 points over carries no mark: at half the week, 64% used is
/// 14 points over.
#[test]
fn a_weekly_window_on_its_pace_is_not_marked() {
    let foot = card_foot_at("paceon", &opus_84k(), &rl(30, None, Some((64, HALF))), 60);
    assert!(foot.contains(" 7d 36% 3d · opus · 84k "), "{foot}");
}

/// #1602: no mark in the first 24 hours after a reset, however much is used, and none on the
/// 5-hour window.
#[test]
fn no_pace_mark_in_the_first_day_after_a_reset() {
    let rl = rl(30, Some((100, R5)), Some((100, WEEK - 23 * HOUR)));
    let foot = card_foot_at("paceday", &opus_84k(), &rl, 60);
    assert!(foot.contains(" 5h 0% 2h10m · 7d 0% 6d · opus · 84k "), "{foot}");
}

/// #1602: a day after its reset, a weekly window far over its pace carries the mark.
#[test]
fn a_pace_mark_shows_a_day_after_a_reset() {
    let foot = card_foot_at("paceday1", &opus_84k(), &rl(30, None, Some((100, WEEK - 25 * HOUR))), 60);
    assert!(foot.contains(" 7d 0% 5d ahead · opus · 84k "), "{foot}");
}

// ------------------------------------------------ the account a pane runs under (#1601)
//
// The accounts are the config folders under HOME (#1814): `.claude` is `main`, each
// `.claude-<name>` is `<name>`. A tile names one only when there are two or more to tell apart.

/// #2039: a session id as the hooks save one in `@cockpit_session`, a lowercase UUID.
const SID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

/// The card of a pane whose transcript gives `opus · 84k`, with the accounts `main` and those in
/// `names`, and its FIELDS `at` set, `$HOME` in a value being the rig's: its bottom border row.
/// The pane holds [`SID`] unless `at` sets Field::Sess, and the transcript is its session's.
fn acct_foot(tag: &str, names: &[&str], at: &[(usize, &str)]) -> String {
    let r = Rig::new(tag);
    r.accounts(names);
    let home = r.dir.display().to_string();
    let at: Vec<(usize, String)> = at.iter().map(|(i, v)| (*i, v.replace("$HOME", &home))).collect();
    let at: Vec<(usize, &str)> = at.iter().map(|(i, v)| (*i, v.as_str())).collect();
    let row = set_fields(&hooked("%1", "done", SID), &at);
    r.transcript(row.split('\u{1f}').nth(Field::Sess.i()).unwrap(), &opus_84k());
    foot_of(&r, row, 60)
}

/// No account name on a card: the model and the context come first.
fn unnamed(foot: &str) -> bool {
    foot.contains(" opus · 84k ") && !foot.contains(" · opus")
}

/// #1601: the card names the account whose dir the pane's hooks recorded, `@cockpit_cfg`
/// (Field::Cfg), before the model and the context.
#[test]
fn the_tile_names_the_account_its_hooks_saw() {
    let foot = acct_foot("acct2", &["2"], &[(Field::Cfg.i(), "$HOME/.claude-2")]);
    assert!(foot.contains(" 2 · opus · 84k "), "{foot}");
}

/// #2013: the hooks unset @panestate (Field::State) for `off` (SessionStart, SessionEnd,
/// idle_prompt), `interrupted` and `input-ended` while the claude runs on. A pane that runs claude,
/// by its name or its version title, and holds a session id (Field::Sess) is named the account its
/// hooks saw all the same.
#[test]
fn a_claude_with_no_panestate_is_named_the_account_its_hooks_saw() {
    for cmd in ["claude", "2.1.318"] {
        let foot = acct_foot(
            "acctunset",
            &["2"],
            &[(Field::Cmd.i(), cmd), (Field::State.i(), "-"), (Field::Cfg.i(), "$HOME/.claude-2")],
        );
        assert!(foot.contains(" 2 · opus · 84k "), "{cmd}: {foot}");
    }
}

/// #2013: a claude with @panestate unset and a session id whose hooks recorded no dir, Field::Cfg
/// empty and no unseen mark in Field::CfgUnseen, runs on Claude Code's default, `~/.claude`:
/// `main`.
#[test]
fn a_claude_with_no_panestate_and_no_recorded_dir_is_named_the_default_account() {
    let foot = acct_foot("acctunsetmain", &["2"], &[(Field::State.i(), "-")]);
    assert!(foot.contains(" main · opus · 84k "), "{foot}");
}

/// #2013: SessionEnd unsets @panestate and leaves @cockpit_session and @cockpit_cfg on the pane. A
/// pane that holds them and now runs another agent is named nothing: its claude ended.
#[test]
fn a_pane_whose_claude_ended_and_that_runs_another_agent_is_named_nothing() {
    let foot = acct_foot(
        "acctended",
        &["2"],
        &[
            (Field::Cmd.i(), "codex"),
            (Field::State.i(), "-"),
            (Field::Cfg.i(), "$HOME/.claude-2"),
        ],
    );
    assert!(unnamed(&foot), "{foot}");
}

/// #2013: a claude with @panestate unset whose hooks marked its dir unseen (Field::CfgUnseen) is
/// named `?`, as a marked one is: its dir is not known to be the default.
#[test]
fn a_claude_with_no_panestate_and_an_unseen_dir_is_named_unseen() {
    let foot = acct_foot("acctunsetq", &["2"], &[(Field::State.i(), "-"), (Field::CfgUnseen.i(), "1")]);
    assert!(foot.contains(" ? · opus · 84k ") && !foot.contains("main"), "{foot}");
}

/// #2039: a claude with @panestate unset whose @cockpit_session is no session id, as only a hand
/// sets one, holds no session: it is named no account, though its hooks recorded a dir.
#[test]
fn a_claude_with_no_panestate_and_no_session_id_is_named_nothing() {
    let foot = acct_foot(
        "acctnosid",
        &["2"],
        &[
            (Field::State.i(), "-"),
            (Field::Sess.i(), "s1"),
            (Field::Cfg.i(), "$HOME/.claude-2"),
        ],
    );
    assert!(unnamed(&foot), "{foot}");
}

/// #1601: a pane whose hooks recorded no dir runs on Claude Code's default, `~/.claude`, `main`.
#[test]
fn a_pane_with_no_recorded_dir_is_named_the_default_account() {
    let foot = acct_foot("acct1", &["2"], &[]);
    assert!(foot.contains(" main · opus · 84k "), "{foot}");
}

/// #1601: no name for a dir no account has: `.claude-9.old`'s name is outside the rule (#1814).
#[test]
fn a_pane_on_a_folder_that_is_no_account_is_named_nothing() {
    let foot = acct_foot("acctnone", &["2"], &[(Field::Cfg.i(), "$HOME/.claude-9.old")]);
    assert!(unnamed(&foot), "{foot}");
}

/// #1601: the account goes before the allowance, which goes before the model and the context.
#[test]
fn the_account_goes_before_the_allowance_on_the_card() {
    let rl = rl(30, Some((42, R5)), Some((18, 3 * DAY + 2 * HOUR)));
    let foot = acct_foot(
        "acctrl",
        &["2"],
        &[(Field::Allowance.i(), &rl), (Field::Cfg.i(), "$HOME/.claude-2")],
    );
    assert!(foot.contains(" 2 · 5h 58% 2h10m · 7d 82% 3d · opus · 84k "), "{foot}");
}

/// #1814: with `main` the one account a pane the hooks marked unseen is named nothing either.
#[test]
fn a_marked_pane_is_named_nothing_with_one_account() {
    let foot = acct_foot("acctmarkone", &[], &[(Field::CfgUnseen.i(), "1")]);
    assert!(unnamed(&foot), "{foot}");
}

/// #1814: with `main` the one account there is none to tell it from, so no name.
#[test]
fn no_account_is_named_with_one_account() {
    let foot = acct_foot("acctone", &[], &[]);
    assert!(unnamed(&foot), "{foot}");
}

/// #1601: a pane the hooks never marked, an agent by its command alone, has no record of its
/// dir: no name, not the default account's. No hook saved a session id on it either (#2013), so a
/// claude with @panestate unset and an empty @cockpit_cfg is not taken for one on the default.
#[test]
fn a_pane_the_hooks_never_marked_is_named_nothing() {
    let r = Rig::new("acctnohook");
    r.accounts(&["2"]);
    r.rows(&[row("%1", "claude", "-", "-", "100")]);
    assert_eq!(get(&list_panes().unwrap(), "%1").account, None);
}

/// #1814: the board reads the folders at each refresh, so a folder made while it runs names its
/// pane at the next one, with no restart.
#[test]
fn a_folder_made_while_the_board_runs_is_named_at_the_next_refresh() {
    let r = Rig::new("acctnew");
    r.accounts(&["2"]);
    r.transcript("s1", &opus_84k());
    let cfg = r.dir.join(".claude-3").display().to_string();
    r.rows(&[set_fields(&hooked("%1", "done", "s1"), &[(Field::Cfg.i(), cfg.as_str())])]);
    let account = || get(&list_panes().unwrap(), "%1").account.clone();
    assert_eq!(account(), None, "no such account yet");
    r.claude_dir("3");
    assert_eq!(account().as_deref(), Some("3"));
}

/// #1814: a fetch reads the accounts once, for all its panes' names, transcripts and subagents: a
/// HOME it refuses is logged once a fetch, not again for each pane.
#[test]
fn a_fetch_reads_the_accounts_once_for_all_its_panes() {
    let r = Rig::new("acctonce");
    let log = r.dir.join("tui.log");
    let _env = Env::set(
        fake::Held::Lent(r.held()),
        &[("COCKPIT_LOG", log.display().to_string()), ("HOME", "rel".into())],
    );
    r.rows(&[hooked("%1", "done", "s1"), hooked("%2", "done", "s2")]);
    assert_eq!(list_panes().map(|ps| ps.len()), Ok(2));
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(said.matches(" no account: HOME is not an absolute path\n").count(), 1, "{said:?}");
}

/// #1814: a HOME the board may not list names no account, and the board's log says why with the
/// OS error, never an empty list it says nothing of. The board draws no line for it.
#[test]
fn a_home_the_board_cannot_read_names_no_account_and_the_log_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let r = Rig::new("acctshut");
    let log = r.dir.join("tui.log");
    let home = r.dir.join("home");
    for d in [".claude", ".claude-2"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    let _env = Env::set(
        fake::Held::Lent(r.held()),
        &[("COCKPIT_LOG", log.display().to_string()), ("HOME", home.display().to_string())],
    );
    let cfg = home.join(".claude-2").display().to_string();
    r.rows(&[set_fields(&hooked("%1", "done", "s1"), &[(Field::Cfg.i(), cfg.as_str())])]);
    // the fetch with HOME at 0300, which lets the board look in it but not list it
    let mode = |m: u32| std::fs::set_permissions(&home, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o300);
    let listed = std::fs::read_dir(&home).is_ok();
    let account = (!listed).then(|| get(&list_panes().unwrap(), "%1").account.clone());
    mode(0o755);
    let Some(account) = account else {
        return; // root lists every folder
    };
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    let why = format!(" HOME {} cannot be read, Permission denied (os error 13)\n", home.display());
    assert_eq!((account, said.matches(&why).count()), (None, 1), "{said:?}");
}

/// #1601: a pane whose hooks ran under Claude Code's env scrub saw no dir, and they marked it
/// (`@cockpit_cfg_unseen`, Field::CfgUnseen): its card says `?`, never the default account's name.
#[test]
fn a_pane_whose_hooks_ran_under_the_env_scrub_is_not_named_the_default_account() {
    let foot = acct_foot("acctscrub", &["2"], &[(Field::CfgUnseen.i(), "1")]);
    assert!(foot.contains(" ? · opus · 84k ") && !foot.contains("main"), "{foot}");
}

/// #1601: the doing line of a pane whose transcript sits under `folder` in the rig's HOME, with the
/// accounts `main` and `2`, the board's own dir being `~/.claude`. `with_path`: the hook passed its
/// path (Field::Transcript); else it refused it, as under the env scrub, and only the session id is
/// there.
fn second_account_doing(tag: &str, folder: &str, with_path: bool) -> String {
    let r = Rig::new(tag);
    r.accounts(&["2"]);
    let t = r.transcript_under(folder, "-w", "s1", BASH_ROW).display().to_string();
    let cfg = r.dir.join(folder).display().to_string();
    let at = [
        (Field::Transcript.i(), if with_path { t.as_str() } else { "" }),
        (Field::Cfg.i(), cfg.as_str()),
    ];
    r.rows(&[set_fields(&hooked("%1", "running", "s1"), &at)]);
    get(&list_panes().unwrap(), "%1").doing.clone()
}

#[test]
fn a_transcript_under_a_second_account_gives_the_doing_line() {
    assert_eq!(second_account_doing("acctpath", ".claude-2", true), "Bash: echo one");
}

/// #1601: under the env scrub the hook refused the path, and the session id finds the file.
#[test]
fn a_session_under_a_second_account_is_found_by_its_id() {
    assert_eq!(second_account_doing("acctsid", ".claude-2", false), "Bash: echo one");
}

/// #1601: a folder that is no account, as its name is outside the rule (#1814), is still not read.
#[test]
fn a_transcript_under_a_folder_that_is_no_account_is_still_refused() {
    assert_eq!(second_account_doing("acctoff", ".claude-9.old", true), "");
}

/// #1374: tmux prints every field of the format the board passes, so a row one short of
/// FIELDS is not that format: it makes no pane and names no session.
#[test]
fn a_row_one_field_short_of_fields_makes_no_pane_and_no_session() {
    let r = Rig::new("short");
    r.ps("400 1 claude\n401 1 claude\n");
    let short = fake::board_whole(&row_at("%2", "lone:0", "claude", "running", "-", "401", "/w"));
    let short = short.rsplit_once('\u{1f}').unwrap().0.to_string();
    r.rows_as_is(&[fake::board_whole(&row("%1", "claude", "running", "-", "400")), short]);
    let got = list_fleet(std::time::Duration::ZERO).unwrap();
    assert_eq!(ids(&got.panes), ["%1"]);
    assert_eq!(got.sessions.into_iter().collect::<Vec<_>>(), ["w"]);
}

/// #1738: the fleet read gives @cockpit_poll_err, the global every FIELDS row holds, and ""
/// while it is unset.
#[test]
fn the_fleet_read_gives_why_the_agent_view_cannot_poll() {
    let r = Rig::new("pollerr");
    r.ps("400 1 claude\n");
    let pane = row("%1", "claude", "running", "-", "400");
    let set = |why: &str| r.rows(&[set_fields(&pane, &[(Field::PollErr.i(), why)])]);
    set("no claude on PATH");
    let got = list_fleet(std::time::Duration::ZERO).unwrap();
    assert_eq!((ids(&got.panes), got.poll_err.as_str()), (vec!["%1"], "no claude on PATH"), "set");
    set("");
    let got = list_fleet(std::time::Duration::ZERO).unwrap();
    assert_eq!((ids(&got.panes), got.poll_err.as_str()), (vec!["%1"], ""), "unset");
}

// ------------------------------------------------ a pane's own name before its title (#1409)

/// A running claude's FIELDS row to Field::AgentName: its `@cockpit_title` `title`, which is its
/// name too, Field::AgentName, as the plugin's format gives it (#2116).
fn titled_row(id: &str, wher: &str, pid: &str, title: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, wher),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "running"),
        (Field::Title, title),
        (Field::Msg, "-"),
        (Field::Sess, "-"),
        (Field::Path, "/w"),
        (Field::Pid, pid),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::AgentName, title),
    ])
}

/// [`titled_row`] and its `@cockpit_role`, Field::Role, `role`.
fn named_row(id: &str, wher: &str, pid: &str, title: &str, role: &str) -> String {
    set_fields(&titled_row(id, wher, pid, title), &[(Field::Role.i(), role)])
}

/// `ps` drawn `w` by `h`: the tiles, or the list with `sel` selected and its pane. Each row
/// as text, unquoted.
fn drawn_board(ps: &[Pane], sel: Option<&str>, w: u16, h: u16) -> Vec<String> {
    use cockpit_tui::board::{self, Nav, Sel, View};
    use cockpit_tui::theme::Theme;
    let nav = sel.map(|id| {
        let mut n = Nav::new(Sel::Pane(id.into()), Default::default());
        n.settle(ps, h.into());
        n
    });
    let th = Theme::fixed();
    let pvs: Vec<Option<String>> = ps.iter().map(|_| Some(String::new())).collect();
    let v = View {
        panes: ps,
        pvs: &pvs,
        th: &th,
        sel: 0,
        top: 0,
        active: "",
        note: None,
        help: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: nav.as_ref(),
        confirm: None,
        poll_err: "",
    };
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    t.draw(|f| board::render(f, f.area(), &v)).unwrap();
    t.backend().to_string().lines().map(|l| l.trim_matches('"').to_string()).collect()
}

/// The first row that opens a frame: a tile's title, or the list's and its pane's.
fn frame_top(rows: &[String]) -> &str {
    rows.iter()
        .find(|l| l.starts_with(['┌', '┏']))
        .unwrap_or_else(|| panic!("no frame:\n{}", rows.join("\n")))
}

/// #1409: a pane's own name, Field::Role, goes before its title in its label, cleaned as
/// a title is: `session:window · name · title`. A pane with no name reads as before.
#[test]
fn a_panes_own_name_goes_before_its_title_in_its_label() {
    let r = Rig::new("rolelabel");
    r.ps("400 1 claude\n401 1 claude\n402 1 claude\n");
    r.rows(&[
        named_row("%1", "w:0", "400", "fix the tests", "lead"),
        named_row("%2", "w:1", "401", "fix the tests", ""),
        named_row("%3", "w:2", "402", "fix the tests", "le\u{7}a\u{202e}d"),
    ]);
    let ps = list_panes().unwrap();
    let spelled = |id: &str| get(&ps, id).full_label().spelled("·");
    assert_eq!(spelled("%1"), "w:0 · lead · fix the tests");
    assert_eq!(spelled("%2"), "w:1 · fix the tests");
    assert_eq!(spelled("%3"), "w:2 · lead · fix the tests");
}

/// #1409: a named pane reads `name · title` after its `session:window` on its tile and on the
/// title of the list's pane.
#[test]
fn a_named_pane_reads_name_dot_title_on_its_tile_and_its_pane() {
    let r = Rig::new("roletile");
    r.ps("400 1 claude\n");
    r.rows(&[named_row("%1", "w:0", "400", "fix the tests", "lead")]);
    let ps = list_panes().unwrap();
    let tiles = drawn_board(&ps, None, 60, 8);
    assert!(frame_top(&tiles).contains("w:0 · lead · fix the tests"), "{tiles:#?}");
    let list = drawn_board(&ps, Some("%1"), 120, 12);
    assert!(frame_top(&list).contains("w:0 · lead · fix the tests"), "{list:#?}");
}

/// #1409: a named row's name and its dot are width the name column adds, as a bound row's
/// mark is (#460), so the title keeps its share: `lead · tests` is whole in the list.
#[test]
fn a_named_row_keeps_the_titles_share_of_the_name_column() {
    let r = Rig::new("rolerow");
    r.ps("400 1 claude\n");
    r.rows(&[named_row("%1", "w:0", "400", "tests", "lead")]);
    let ps = list_panes().unwrap();
    let rows = drawn_board(&ps, Some("%1"), 180, 12);
    // the list's 64 columns, never the pane beside it, whose title holds the label too
    let list: Vec<String> = rows.iter().map(|l| l.chars().take(64).collect()).collect();
    assert!(list.iter().any(|l| l.contains("lead · tests ")), "{list:#?}");
}

/// #1409: the kill's confirm names the pane with its name, in its title and its question.
#[test]
fn the_confirm_names_the_pane_with_its_name() {
    use cockpit_tui::board;
    let r = Rig::new("roleconfirm");
    r.ps("400 1 claude\n");
    r.rows(&[named_row("%1", "w:0", "400", "fix the tests", "lead")]);
    let ps = list_panes().unwrap();
    let c = board::Confirm::open(board::extra('x').unwrap(), get(&ps, "%1")).unwrap();
    assert_eq!(c.title, "kill · w:0 · lead · fix the tests");
    assert_eq!(c.ask, "kill pane w:0 · lead · fix the tests?");
}

/// #1409: a pane named, or renamed, redraws the board: its name is in the redraw gate's hash.
#[test]
fn a_new_name_redraws_the_board() {
    use cockpit_tui::data::hash_rows;
    let r = Rig::new("rolehash");
    r.ps("400 1 claude\n");
    let hash_with = |role: &str| {
        r.rows(&[named_row("%1", "w:0", "400", "fix the tests", role)]);
        hash_rows(&list_panes().unwrap(), "")
    };
    let none = hash_with("");
    assert_eq!(none, hash_with(""), "the same fetch twice");
    assert_ne!(none, hash_with("lead"));
}

/// #1409: find (`/`) reads a pane's name, as the row draws it.
#[test]
fn find_finds_a_pane_by_its_name() {
    use cockpit_tui::board::find_match;
    let r = Rig::new("rolefind");
    r.ps("400 1 claude\n401 1 claude\n");
    r.rows(&[
        named_row("%1", "w:0", "400", "fix the tests", "lead"),
        named_row("%2", "w:1", "401", "fix the tests", ""),
    ]);
    let ps = list_panes().unwrap();
    assert!(find_match(get(&ps, "%1"), "lead"));
    assert!(!find_match(get(&ps, "%2"), "lead"));
}

/// A place and a title holding a tab, a control and a bidi character, as a session name and a
/// fake's title can. ratatui draws none of the three, so a tab left in reads as no space.
const DIRTY_PLACE: &str = "a\tb:0\u{202e}";
const DIRTY_TITLE: &str = "fix\t\u{7}the\u{202e} tests";

/// #1409: the pane's header goes through the label, so its place and its title are cleaned: a
/// tab is a space and a control or bidi character is gone, as in every other label.
#[test]
fn the_pane_header_cleans_its_place_and_its_title() {
    let r = Rig::new("roleheadclean");
    r.ps("400 1 claude\n");
    r.rows(&[titled_row("%1", DIRTY_PLACE, "400", DIRTY_TITLE)]);
    let ps = list_panes().unwrap();
    let list = drawn_board(&ps, Some("%1"), 120, 12);
    assert!(frame_top(&list).contains("a b:0 · fix the tests "), "{list:#?}");
}

/// #1409: the confirm's title goes through the label too, cleaned as its question is.
#[test]
fn the_confirm_title_cleans_its_place_and_its_title() {
    use cockpit_tui::board;
    let r = Rig::new("roleconfirmclean");
    r.ps("400 1 claude\n");
    r.rows(&[titled_row("%1", DIRTY_PLACE, "400", DIRTY_TITLE)]);
    let ps = list_panes().unwrap();
    let c = board::Confirm::open(board::extra('x').unwrap(), get(&ps, "%1")).unwrap();
    assert_eq!(c.title, "kill · a b:0 · fix the tests");
    assert_eq!(c.ask, "kill pane a b:0 · fix the tests?");
}

// ------------------------------------------------ a hook count that is not a count (#2029)

/// #2029: `v` as the `@cockpit_subs` (Field::Subs) of a done claude's row `%1`, read by the fetch:
/// the pane's count, and what the fetch kept for the board's footer and the switch
/// ([`take_unread`]).
fn hook_count_read(r: &Rig, v: &str) -> (u32, Option<String>) {
    r.rows(&[set_fields(&row("%1", "claude", "done", "s1", "100"), &[(Field::Subs.i(), v)])]);
    (get(&list_panes().unwrap(), "%1").subs_n, take_unread())
}

/// #2029: a pane's `@cockpit_subs` (Field::Subs) that is set and is not a count reads 0, and the
/// fetch keeps it for the board's footer and the switch ([`take_unread`]) as it keeps a file the
/// reader cannot read (#1954), naming the pane and the value, cleaned and quoted. Nothing is
/// trimmed: a space, a fraction, a minus and a number past `u32::MAX` are no count. A count is
/// itself and keeps nothing.
#[test]
fn a_hook_count_that_is_not_a_count_reads_0_and_is_kept_with_the_pane_and_the_value() {
    let r = Rig::new("subs-nan");
    let fetch = |v: &str| hook_count_read(&r, v);
    for (v, shown) in [
        ("x", "x"),
        (" 2", " 2"),
        ("2.0", "2.0"),
        ("-1", "-1"),
        ("4294967296", "4294967296"),
        ("x\u{7}", "x"),
    ] {
        let want = format!("cannot read @cockpit_subs of %1: \"{shown}\" is not a count");
        assert_eq!(fetch(v), (0, Some(want)), "{v:?}");
    }
    assert_eq!(fetch("7"), (7, None), "a count");
}

/// #2029: `+2` is a count, 2, and keeps nothing: what counts is what `str::parse::<u32>` reads,
/// and Rust's `u32` parse takes one leading `+`.
#[test]
fn a_hook_count_with_a_plus_sign_reads_as_its_number_and_keeps_nothing() {
    let r = Rig::new("subs-plus");
    assert_eq!(hook_count_read(&r, "+2"), (2, None));
}
