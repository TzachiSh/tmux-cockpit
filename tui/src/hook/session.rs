//! agent-state session and sub-reconcile: the pane's session id, its folder and its transcript as
//! pane options (#302, #312, #323, #1691, #1624). `session` takes all three from the payload of
//! SessionStart, UserPromptSubmit and CwdChanged, typed by the event it names
//! ([`super::event::read`], #2112). `sub-reconcile` takes the id alone from Stop's. Both go through
//! the session plugin under the dispatcher ([`super::plugins`]), which reads and plans with
//! [`READ`], [`had`], [`seen`] and [`calls`]. Every value is
//! untrusted: each is checked, then set with `set-option -p`, which expands no format, in a call
//! of its own. The pane comes in TMUX_PANE, which each thin entry sets, and the verbs write on it
//! only in a tmux pane, with TMUX set too ([`super::env::Env::tmux_pane`], #2069). A nested
//! claude's hook never gets here: the hook's gate stops it first (#1750, #1992).
use super::event::{Body, HookEvent};
use std::path::Path;

/// What the hook takes from a payload, each value checked.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// `session_id`, a session id by [`crate::board::is_session_id`].
    pub sid: Option<String>,
    /// CwdChanged's `new_cwd`, else `cwd`: a whole JSON string naming an existing folder by an
    /// absolute path with no control byte ([`crate::data::workdir::settable`]).
    pub dir: Option<String>,
    /// `transcript_path` resolved, when [`crate::data::transcript::under`] takes it below the
    /// projects dir of `config`.
    pub tp: Option<String>,
    /// The payload is a SessionStart that launched claude: `hook_event_name` `SessionStart` and
    /// `source` `startup` or `resume`, each a whole JSON string as `dir` is read (#2077). Its
    /// `cwd` is the folder claude was started in, where `claude --resume` found the session.
    /// `compact` runs in a claude that started before it, whose folder may have moved since.
    pub launch: bool,
    /// #2290: on a SessionStart, the claude process the hook runs under ([`claude_of`]), which
    /// [`calls`] writes as `@cockpit_claude_pid`, or `Some(None)` for none, which unsets it. `None`
    /// for any other event, which leaves the option as it is.
    pub claude: Option<Option<String>>,
}

/// #2290: the claude process a SessionStart's hook runs under, named by
/// [`crate::data::agents::proc_mark`] under the proc root `root`: `pid` is the hook's
/// `CLAUDE_PID`, which Claude Code sets "to its own process ID in the subprocesses it spawns:
/// Bash and PowerShell tool commands and hook commands" (<https://code.claude.com/docs/en/env-vars>).
/// `None` when there is none: no `CLAUDE_PID`, as from a Claude Code before 2.1.214, a value that
/// is no pid, or a pid whose `/proc` stat cannot be read. The hook says nothing then, and the
/// option is unset ([`calls`]).
pub fn claude_of(pid: Option<&str>, root: &Path) -> Option<String> {
    crate::data::agents::proc_mark(root, pid?)
}

/// The ids and the folder in `ev`, a typed payload, under the config dir `config`
/// ([`crate::data::config_dir_for`]): the one reader of a payload's session id. A Stop gives the
/// id alone (#1624), with no folder and no transcript, as review-gate's Stop saved it. Any other
/// event's body sees nothing.
pub fn seen(ev: &HookEvent<'_>, config: Option<&Path>) -> Seen {
    let sid = ev.head.session_id.filter(|s| crate::board::is_session_id(s)).map(str::to_string);
    let (cwd, new_cwd, tp, launch) = match &ev.body {
        Body::SessionStart(e) => (e.cwd, None, e.transcript_path, matches!(e.source, Some("startup" | "resume"))),
        Body::UserPromptSubmit(e) => (e.cwd, None, e.transcript_path, false),
        Body::CwdChanged(e) => (e.cwd, e.new_cwd, e.transcript_path, false),
        Body::Stop(_) => return Seen { sid, ..Seen::default() },
        _ => return Seen::default(),
    };
    let dir = new_cwd
        .filter(|v| !v.is_empty())
        .or(cwd)
        .filter(|d| crate::data::workdir::settable(d))
        .map(str::to_string);
    let tp = tp.and_then(|t| {
        let root = crate::data::transcript::projects_of(config?);
        crate::data::transcript::under(&root, t)?.to_str().map(str::to_string)
    });
    Seen {
        sid,
        dir,
        tp,
        launch,
        claude: None,
    }
}

/// The one read of the pane's options: the pane's own id, the claude process a SessionStart
/// named (#2290) and the account mod's mark (#2646), each \x1f in them a space so the fields
/// stay apart. \x1f alone, not `data::clean_option!`'s whole class: this is one display-message
/// record, which `data::options_and_reads` cuts only at a newline followed by the next read's key,
/// so a newline or a tab in a value stays in its field. Then the id saved before, the folder
/// the hooks saw last, the folder, and whether the folder as found at the session's start is
/// recorded. tmux answers display-message for a target it cannot find as for no pane, every field
/// empty (#2336), so the pane's id names the pane that answered. A read that tmux cut never gets
/// here: the dispatcher's one read fails on it ([`crate::data::options_and_reads`], #2414).
pub const READ: &str = "#{pane_id}\u{1f}#{s/\u{1f}/ /:#{@cockpit_claude_pid}}\u{1f}#{s/\u{1f}/ /:#{@cockpit_bill_mod}}\u{1f}#{@cockpit_session}\u{1f}#{@cockpit_cwd}\u{1f}#{@cockpit_dir}\u{1f}#{?#{@cockpit_dir_before},1,0}";

/// What [`READ`] found.
#[derive(Debug, PartialEq, Eq)]
pub struct Had {
    /// #2290: `@cockpit_claude_pid`, the claude process the last SessionStart named.
    pub pid: String,
    /// #2646: `@cockpit_bill_mod`, the account mod's mark.
    pub mark: String,
    pub cur: String,
    pub seen: String,
    pub was: String,
    /// @cockpit_dir_before is set.
    pub rec: bool,
}

/// [`READ`]'s answer for `pane`, when `pane` answered for itself ([`crate::data::pane_answer`]): a
/// pane that is gone answers with no id (#2336). The rest is parsed from the right first, since a
/// hand-set folder may hold any byte. The last field is 1 when the record is set.
pub fn had(out: &str, pane: &str) -> Option<Had> {
    let rest = crate::data::pane_answer(pane, out)?;
    let (rest, rec) = rest.rsplit_once('\u{1f}')?;
    let rec = rec == "1";
    let (pid, rest) = rest.split_once('\u{1f}')?;
    let (mark, rest) = rest.split_once('\u{1f}')?;
    let (cur, rest) = rest.split_once('\u{1f}')?;
    let (seen, was) = rest.split_once('\u{1f}')?;
    Some(Had {
        pid: pid.into(),
        mark: mark.into(),
        cur: cur.into(),
        seen: seen.into(),
        was: was.into(),
        rec,
    })
}

/// The folder a @cockpit_dir_before record names, read by the form [`calls`] writes (#323, #2112):
/// `Some(Some(d))` for "=" and a folder, `Some(None)` for "=" alone, and `None` for a value
/// that is no record, as an unset option reads.
pub fn record(v: &str) -> Option<Option<&str>> {
    v.strip_prefix('=').map(|d| Some(d).filter(|d| !d.is_empty()))
}

/// The tmux calls, in order, for `seen` on `pane` after the read `had`. `full` is false for a
/// Stop: the id alone, with no folder and no record. `folder` names a folder the hook
/// saw ([`crate::data::folder_name`] at the edge). The list says what each write is, and the
/// #2774 paragraph below the order they go in.
///
/// - @cockpit_dir_before (#323), the folder as this session found it, which the pane-state plugin
///   puts back at SessionEnd ([`record`]): written once, by the first hook with none. "=" and the
///   value, so an empty folder is a record too.
/// - A new id (#315, #1691): the old transcript and start folder dropped, which are not its own
///   (/clear, --resume), then the id, then the folder as @cockpit_resume_dir, so the pane never
///   has one session's folder with another's id. Last, @cockpit_layout_bump, so the new session
///   is in a layout save a second later.
/// - A launch of the id the pane holds ([`Seen::launch`], #2077), as `claude --resume` in the
///   pane that ran that session: its folder as @cockpit_resume_dir, then the bump, at each
///   launch, so a pane whose id was saved with no folder gets one. A launch with no folder
///   writes neither. Any other hook with the same id writes neither: every set-option redraws.
/// - @cockpit_dir and @cockpit_cwd when the agent moved or a new session began, not on every
///   prompt: an agent driving a hand-made worktree with `git -C` sets it itself (#323). With
///   @cockpit_cwd, in its call, @cockpit_folder (#2116): `folder`'s name for the new folder, which
///   the tab, the border and the board show for an agent with no session name. One call, so a
///   move makes no more calls than before.
/// - @cockpit_transcript.
/// - At a SessionStart of a claude process other than the one @cockpit_claude_pid names
///   ([`Seen::claude`], #2290), as after a crash with no SessionEnd: the account mod's bill, its
///   file, its mark and what it said ([`crate::data::BILL`]) dropped, as they were written for the
///   claude before, but for a loaded mark that names the claude starting (#2646): its mod may
///   write that mark before this SessionStart runs, and it is that claude's own. Then
///   @cockpit_claude_pid, or its unset for a SessionStart that names none,
///   which keeps no bill either: it cannot be the claude the bill was for. A /clear, /resume or
///   compact in the same process names the same one and writes neither, so the bill holds.
/// - [`crate::panestate::FRESH`] (#2671), the one write of it, after @cockpit_claude_pid: set to the claude a launch
///   ([`Seen::launch`]) names when that is another process than the one @cockpit_claude_pid named,
///   as a new process runs no task yet. Any other SessionStart leaves it. One of the same process,
///   as at /clear, /resume or /branch, finds it gone once a turn has run, as every write of running
///   unsets it, and kept while none has, which is true then: the process has run no turn. A new
///   process that is no launch, or a SessionStart that names no claude, leaves a mark that names
///   another claude.
///
/// A trailing `;` in a folder goes as `\\;`: tmux reads one as the end of its command
/// ([`crate::branch::semi_esc`]).
///
/// #2774: the writes go in two parts, in one tmux call with the state write after them
/// (`panestate::send_with`). tmux expands each option's name as a format whose time limit can cut
/// it: a plain set then fails and drops the rest of the call. So the short writes come first, each
/// twice with `-q` ([`crate::data::twice_q`]): a new id's two unsets and the id, then the bill's
/// unsets, @cockpit_claude_pid and @cockpit_fresh. One call takes one cut, and the other copy lands, so no cut
/// leaves a new claude the bill or the id of the one before. The writes that hold a path come
/// after them, once and plain: @cockpit_resume_dir and the bump, @cockpit_dir_before,
/// @cockpit_dir, @cockpit_cwd with @cockpit_folder, and @cockpit_transcript. A second copy of each
/// would grow the call by every path again, and a SessionStart with a folder of about 2 KB would
/// pass the 16384 bytes tmux's client takes in one command, as a 2235-byte one did. A cut on one
/// of them fails the call, as it did before #2774: it drops the path writes after it and the state
/// write, the dispatcher skips the state's check and the hook fails, which tui.log says. When
/// @cockpit_cwd is lost, the next prompt writes @cockpit_dir and @cockpit_cwd again, as the folder
/// no longer matches it, and the next hook with a transcript writes that again. A cut on
/// @cockpit_folder alone leaves @cockpit_cwd matching, so the name waits for the next move to
/// another folder or new id. @cockpit_resume_dir
/// and the bump, which only a new id or a launch writes, stay lost, so @cockpit_dir_before stands
/// after them, where a cut on it cannot take them too, and before @cockpit_dir. The bump's
/// run-shell is single: a second copy would bump twice, and a cut on it loses only its own bump,
/// never what follows (tmux 3.8, probed). The bump's own set carries -q (`ls_bump` in cockpit.tmux,
/// #2791), so a cut on its option name ends only that set: the seq stays as it was, its save still
/// runs, and the call goes on.
///
/// No read back follows, as accounts switch's does: it would add a tmux call to every hook that
/// writes. What is left is two stalls in one call that cut both copies of one short write: an
/// unset of the bill lost that way leaves the old bill with no word. A pane gone since the event
/// takes the `-q` writes quietly and fails the call at its first plain set, as before.
pub fn calls(pane: &str, seen: &Seen, had: &Had, full: bool, folder: &dyn Fn(&str) -> String) -> Vec<Vec<String>> {
    let set = |opt: &str, v: String| -> Vec<String> {
        crate::data::twice_q(pane, &[(opt, Some(v.as_str()))])
            .into_iter()
            .map(String::from)
            .collect()
    };
    let unset = |opt: &str| -> Vec<String> { crate::data::twice_q(pane, &[(opt, None)]).into_iter().map(String::from).collect() };
    let plain = |opt: &str, v: String| -> Vec<String> { ["set-option", "-p", "-t", pane, opt, v.as_str()].map(String::from).to_vec() };
    let mut c: Vec<Vec<String>> = Vec::new();
    // the short writes, each twice with -q
    let new = seen.sid.as_ref().filter(|s| **s != had.cur);
    if let Some(sid) = new {
        c.push(unset("@cockpit_transcript"));
        c.push(unset("@cockpit_resume_dir"));
        c.push(set("@cockpit_session", sid.clone()));
    }
    if let Some(claude) = seen.claude.as_ref().filter(|p| p.as_deref() != Some(had.pid.as_str())) {
        let own = claude.is_some() && crate::data::loaded_claude(&had.mark) == claude.as_deref();
        for o in crate::data::BILL {
            if own && o == crate::data::BILL_MOD {
                continue;
            }
            c.push(unset(o));
        }
        c.push(match claude {
            Some(p) => set("@cockpit_claude_pid", p.clone()),
            None => unset("@cockpit_claude_pid"),
        });
    }
    if seen.launch
        && let Some(Some(p)) = seen.claude.as_ref()
        && *p != had.pid
    {
        c.push(set(crate::panestate::FRESH, p.clone()));
    }
    // the writes that hold a path, once and plain, last
    let launched = seen.launch && seen.sid.is_some();
    if new.is_some() || (launched && seen.dir.is_some()) {
        if let Some(d) = &seen.dir {
            c.push(plain("@cockpit_resume_dir", crate::branch::semi_esc(d.clone())));
        }
        c.push(["run-shell", "-C", "#{@cockpit_layout_bump}"].map(String::from).to_vec());
    }
    if full && !had.rec {
        c.push(plain("@cockpit_dir_before", crate::branch::semi_esc(format!("={}", had.was))));
    }
    if let Some(d) = seen.dir.as_ref().filter(|d| **d != had.seen || new.is_some()) {
        c.push(plain("@cockpit_dir", crate::branch::semi_esc(d.clone())));
        let mut cwd = plain("@cockpit_cwd", crate::branch::semi_esc(d.clone()));
        cwd.push(";".into());
        cwd.extend(plain("@cockpit_folder", crate::branch::semi_esc(folder(d.as_str()))));
        c.push(cwd);
    }
    if let Some(t) = &seen.tp {
        c.push(plain("@cockpit_transcript", t.clone()));
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    /// A temp dir, removed when the test ends, pass or fail.
    struct Tmp(std::path::PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A fresh temp dir for `name`, this process and this thread.
    fn tmp(name: &str) -> Tmp {
        let t = std::env::temp_dir().join(format!("hook-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        Tmp(t)
    }

    /// `session`'s payload `p` typed ([`super::super::event::read`]), then what [`seen`] takes.
    fn typed(p: &str, config: Option<&Path>) -> Seen {
        let ev = super::super::event::read(super::super::Verb::Session, p.as_bytes()).expect("the payload types");
        seen(&ev, config)
    }

    /// A Stop's payload `p` typed, as `sub-reconcile` reads it, then what [`seen`] takes.
    fn stopped(p: &str, config: Option<&Path>) -> Seen {
        let ev = super::super::event::read(super::super::Verb::SubReconcile, p.as_bytes()).expect("the payload types");
        seen(&ev, config)
    }

    /// #323, #2112: a record is "=" and the folder [`calls`] wrote, "=" alone names no folder, and a
    /// value with no "=" first is no record, as an unset option reads.
    #[test]
    fn a_record_names_its_folder_none_or_is_no_record() {
        assert_eq!(record("=/w/a b"), Some(Some("/w/a b")));
        assert_eq!(record("="), Some(None));
        for v in ["", "/w", " =/w"] {
            assert_eq!(record(v), None, "{v:?}");
        }
    }

    /// #1624: an id with a control byte inside is no session id, and nothing strips it first.
    #[test]
    fn an_id_with_a_control_byte_is_refused() {
        let p = format!("{{\"session_id\":\"{}\u{1}{}\"}}", &ID[..10], &ID[10..]);
        assert_eq!(stopped(&p, None).sid, None);
    }

    #[test]
    fn the_folder_is_new_cwd_else_cwd_absolute_with_no_control_byte_and_there() {
        let t = tmp("session");
        std::fs::create_dir_all(t.0.join("a")).unwrap();
        let d = t.0.join("a").display().to_string();
        let dir = |e: &str, rest: String| typed(&format!(r#"{{"hook_event_name":"{e}",{rest}}}"#), None).dir;
        assert_eq!(dir("UserPromptSubmit", format!(r#""cwd":"{d}""#)), Some(d.clone()));
        let cd = |rest: String| dir("CwdChanged", rest);
        assert_eq!(cd(format!(r#""new_cwd":"","cwd":"{d}""#)), Some(d.clone()), "an empty new_cwd");
        assert_eq!(cd(format!(r#""new_cwd":"{d}/gone","cwd":"{d}""#)), None, "new_cwd chosen, and gone");
        assert_eq!(
            dir("UserPromptSubmit", format!(r#""new_cwd":"{d}/gone","cwd":"{d}""#)),
            Some(d.clone()),
            "new_cwd is CwdChanged's alone"
        );
        assert_eq!(dir("UserPromptSubmit", r#""cwd":"tmp""#.into()), None, "relative");
        assert_eq!(dir("UserPromptSubmit", format!("\"cwd\":\"{d}\t\"")), None, "a control byte");
    }

    #[test]
    fn the_read_is_its_fields_when_its_first_is_the_pane() {
        let h = had(
            "%3\u{1f}4242:987654\u{1f}loaded 4242:987654\u{1f}s\u{1f}/seen\u{1f}/a\u{1f}b\u{1f}1\n",
            "%3",
        )
        .unwrap();
        assert_eq!(
            h,
            Had {
                pid: "4242:987654".into(),
                mark: "loaded 4242:987654".into(),
                cur: "s".into(),
                seen: "/seen".into(),
                was: "/a\u{1f}b".into(),
                rec: true
            }
        );
        assert!(!had("%3\u{1f}\u{1f}\u{1f}s\u{1f}/x\u{1f}/y\u{1f}0", "%3").unwrap().rec);
        assert_eq!(had("", "%3"), None, "no answer");
        // #2336: tmux reads a gone pane as no pane, every field empty, and the record test 0
        assert_eq!(had("\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}0\n", "%3"), None, "a gone pane");
        assert_eq!(had("%4\u{1f}\u{1f}\u{1f}s\u{1f}/x\u{1f}/y\u{1f}0", "%3"), None, "another pane");
    }

    /// The options whose sets hold a path (#2774): each goes once and plain, after the short writes.
    const PATHS: [&str; 6] = [
        "@cockpit_resume_dir",
        "@cockpit_dir_before",
        "@cockpit_dir",
        "@cockpit_cwd",
        "@cockpit_folder",
        "@cockpit_transcript",
    ];

    /// Each call as one line, each set in it as written once. #2774: a set of a [`PATHS`] option
    /// must stand once and plain, and every other set or unset as two equal copies with `-q`
    /// ([`crate::data::twice_q`]), or the test fails here. Any other command, the bump, is one
    /// copy as it is.
    fn argv(c: &[Vec<String>]) -> Vec<String> {
        c.iter()
            .map(|a| {
                let mut cmds = a.split(|w| w == ";");
                let mut out: Vec<String> = Vec::new();
                while let Some(w) = cmds.next() {
                    if w[0] != "set-option" {
                        out.push(w.join(" "));
                        continue;
                    }
                    let path = w.len() == 6 && PATHS.contains(&w[4].as_str());
                    let mut w = w.to_vec();
                    if path {
                        assert_eq!(w[1], "-p", "a path set not plain: {a:?}");
                    } else {
                        assert_eq!(cmds.next(), Some(w.as_slice()), "a short write with no equal second copy: {a:?}");
                        assert!(w[1] == "-pq" || w[1] == "-pqu", "a short write with no -q: {a:?}");
                        w[1] = w[1].replace('q', "");
                    }
                    out.push(w.join(" "));
                }
                out.join(" ; ")
            })
            .collect()
    }

    /// A folder's name as the tests take it: its last part.
    fn name(d: &str) -> String {
        d.rsplit('/').next().unwrap_or(d).into()
    }

    /// The calls agent-state session made, in its order (#323, #315, #1691, #1744), with
    /// @cockpit_dir_before after the bump (#2774).
    #[test]
    fn a_new_id_saves_in_the_shells_order() {
        let s = Seen {
            sid: Some(ID.into()),
            dir: Some("/w;".into()),
            tp: Some("/p/t.jsonl".into()),
            launch: false,
            claude: None,
        };
        let h = Had {
            pid: String::new(),
            mark: String::new(),
            cur: "old".into(),
            seen: "/w;".into(),
            was: "/v;".into(),
            rec: false,
        };
        assert_eq!(
            argv(&calls("%1", &s, &h, true, &name)),
            [
                "set-option -pu -t %1 @cockpit_transcript",
                "set-option -pu -t %1 @cockpit_resume_dir",
                format!("set-option -p -t %1 @cockpit_session {ID}").as_str(),
                "set-option -p -t %1 @cockpit_resume_dir /w\\;",
                "run-shell -C #{@cockpit_layout_bump}",
                "set-option -p -t %1 @cockpit_dir_before =/v\\;",
                "set-option -p -t %1 @cockpit_dir /w\\;",
                "set-option -p -t %1 @cockpit_cwd /w\\; ; set-option -p -t %1 @cockpit_folder w\\;",
                "set-option -p -t %1 @cockpit_transcript /p/t.jsonl",
            ]
        );
    }

    #[test]
    fn the_same_id_writes_the_folder_only_when_it_moved() {
        let h = Had {
            pid: String::new(),
            mark: String::new(),
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: true,
        };
        let at = |d: &str| Seen {
            sid: Some(ID.into()),
            dir: Some(d.into()),
            tp: None,
            launch: false,
            claude: None,
        };
        assert!(calls("%1", &at("/w"), &h, true, &name).is_empty());
        assert_eq!(
            argv(&calls("%1", &at("/x"), &h, true, &name)),
            [
                "set-option -p -t %1 @cockpit_dir /x",
                "set-option -p -t %1 @cockpit_cwd /x ; set-option -p -t %1 @cockpit_folder x"
            ]
        );
    }

    /// The calls for one `session` payload of `ID` in `d`, with `rest` its event's keys, on a pane
    /// that holds `ID`, `d` its folder and a record of the folder before.
    fn same_id(d: &str, rest: &str) -> Vec<String> {
        let p = format!(r#"{{"session_id":"{ID}","cwd":"{d}",{rest}}}"#);
        let h = Had {
            pid: String::new(),
            mark: String::new(),
            cur: ID.into(),
            seen: d.into(),
            was: d.into(),
            rec: true,
        };
        argv(&calls("%1", &typed(&p, None), &h, true, &name))
    }

    /// #2077: `claude --resume <id>` in the pane that ran that session carries the id the pane
    /// holds, and so can `claude --session-id <id>`. A SessionStart that launched claude, `source`
    /// `resume` or `startup`, writes its folder, the one claude was started in, as
    /// @cockpit_resume_dir, then runs the bump: a pane that holds its id with no folder gets one.
    #[test]
    fn a_launch_of_the_id_the_pane_holds_saves_its_folder_then_the_bump() {
        let t = tmp("launch");
        let d = t.0.display().to_string();
        for source in ["resume", "startup"] {
            assert_eq!(
                same_id(&d, &format!(r#""hook_event_name":"SessionStart","source":"{source}""#)),
                [
                    format!("set-option -p -t %1 @cockpit_resume_dir {d}").as_str(),
                    "run-shell -C #{@cockpit_layout_bump}",
                ],
                "{source}"
            );
        }
    }

    /// #2077: the folder of any other hook with the id the pane holds follows the agent, so it is
    /// no start folder: SessionStart's `compact`, a prompt and a cd write none and run no bump. The
    /// prompt and the cd each carry a `source` that would count in a SessionStart: the event
    /// decides.
    #[test]
    fn a_compact_a_prompt_and_a_cd_of_the_id_the_pane_holds_save_no_start_folder() {
        let t = tmp("no-launch");
        let d = t.0.display().to_string();
        for rest in [
            r#""hook_event_name":"SessionStart","source":"compact""#,
            r#""hook_event_name":"UserPromptSubmit","source":"resume","prompt":"hi""#,
            r#""hook_event_name":"CwdChanged","source":"resume""#,
        ] {
            assert_eq!(same_id(&d, rest), Vec::<String>::new(), "{rest}");
        }
    }

    /// #2077: a launch whose folder or id the hook refuses writes no start folder and runs no
    /// bump. An id that is no session id saves no id, so its folder would sit beside the id of
    /// the session the pane held before.
    #[test]
    fn a_launch_with_no_usable_folder_or_id_saves_no_start_folder() {
        let t = tmp("launch-refused");
        let d = t.0.display().to_string();
        let launch = r#""hook_event_name":"SessionStart","source":"resume""#;
        assert_eq!(same_id(&format!("{d}/gone"), launch), Vec::<String>::new(), "a folder that is gone");
        let p = format!(r#"{{"session_id":"{}","cwd":"{d}",{launch}}}"#, &ID[1..]);
        let h = Had {
            pid: String::new(),
            mark: String::new(),
            cur: ID.into(),
            seen: d.clone(),
            was: d.clone(),
            rec: true,
        };
        assert_eq!(
            argv(&calls("%1", &typed(&p, None), &h, true, &name)),
            Vec::<String>::new(),
            "an id one digit short"
        );
    }

    /// #1624: a Stop sees the id alone in a payload that also holds a folder and a transcript
    /// under the projects dir: [`calls`] writes whatever [`seen`] holds.
    #[test]
    fn a_stop_sees_the_id_alone() {
        let t = tmp("stop");
        std::fs::create_dir_all(t.0.join("projects/-p")).unwrap();
        let tp = t.0.join(format!("projects/-p/{ID}.jsonl"));
        std::fs::write(&tp, "").unwrap();
        let p = format!(
            r#"{{"hook_event_name":"UserPromptSubmit","session_id":"{ID}","transcript_path":"{}","cwd":"/"}}"#,
            tp.display()
        );
        let all = typed(&p, Some(&t.0));
        assert_eq!((all.dir.as_deref(), all.tp.is_some()), (Some("/"), true), "session sees all three");
        assert_eq!(
            stopped(&p.replace("UserPromptSubmit", "Stop"), Some(&t.0)),
            Seen {
                sid: Some(ID.into()),
                ..Seen::default()
            }
        );
    }

    /// A Stop: the id alone, with no folder and no record of one.
    #[test]
    fn a_stop_saves_the_id_alone() {
        let s = Seen {
            sid: Some(ID.into()),
            ..Seen::default()
        };
        let h = Had {
            pid: String::new(),
            mark: String::new(),
            cur: String::new(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: false,
        };
        assert_eq!(
            argv(&calls("%1", &s, &h, false, &name)),
            [
                "set-option -pu -t %1 @cockpit_transcript",
                "set-option -pu -t %1 @cockpit_resume_dir",
                format!("set-option -p -t %1 @cockpit_session {ID}").as_str(),
                "run-shell -C #{@cockpit_layout_bump}",
            ]
        );
    }

    /// #2290: a SessionStart's claude is `CLAUDE_PID` and that process's start time, field 22 of its
    /// stat under the proc root. No `CLAUDE_PID`, a value that is no pid, and a pid whose stat is
    /// not there, are none.
    #[test]
    fn the_claude_process_is_claude_pid_and_its_start_time_or_none() {
        let t = tmp("claude-of");
        std::fs::create_dir(t.0.join("4242")).unwrap();
        let stat = "4242 (claude) S 1 4242 4242 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 987654 0\n";
        std::fs::write(t.0.join("4242/stat"), stat).unwrap();
        assert_eq!(claude_of(Some("4242"), &t.0).as_deref(), Some("4242:987654"));
        assert_eq!(claude_of(None, &t.0), None);
        assert_eq!(claude_of(Some("4343"), &t.0), None);
        assert_eq!(claude_of(Some("42x"), &t.0), None);
    }

    /// #2290: a SessionStart of a claude process other than the one the pane's
    /// @cockpit_claude_pid names drops the account mod's bill, its file, its mark and what it said,
    /// then writes its claude, last. One that names no claude drops the bill and unsets it. The
    /// same process, as at a /clear, writes neither, and any other event leaves both alone.
    #[test]
    fn a_session_start_of_another_claude_drops_the_bill_and_writes_its_claude() {
        let h = |pid: &str| Had {
            pid: pid.into(),
            mark: String::new(),
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: true,
        };
        let with = |claude| Seen {
            sid: Some(ID.into()),
            claude,
            ..Seen::default()
        };
        let drop: Vec<String> = ["@cockpit_bill", "@cockpit_bill_file", "@cockpit_bill_mod", "@cockpit_bill_said"]
            .map(|o| format!("set-option -pu -t %1 {o}"))
            .to_vec();
        let me = Some(Some("4242:987654".to_string()));
        let want = [drop.clone(), vec!["set-option -p -t %1 @cockpit_claude_pid 4242:987654".into()]].concat();
        assert_eq!(
            argv(&calls("%1", &with(me.clone()), &h(""), true, &name)),
            want,
            "none named before"
        );
        assert_eq!(
            argv(&calls("%1", &with(me.clone()), &h("4343:987654"), true, &name)),
            want,
            "another pid"
        );
        let none = [drop, vec!["set-option -pu -t %1 @cockpit_claude_pid".into()]].concat();
        assert_eq!(argv(&calls("%1", &with(Some(None)), &h("4242:987654"), true, &name)), none);
        assert!(calls("%1", &with(me), &h("4242:987654"), true, &name).is_empty(), "the same claude");
        assert!(calls("%1", &with(None), &h("4343:1"), true, &name).is_empty(), "no SessionStart");
    }

    /// #2671: the fresh mark, a claude that has started no turn since its process started: a launch
    /// (startup, or resume as `claude --resume` runs it) of a new process sets it to that claude,
    /// whatever the claude before did, an Esc included. A SessionStart of the same process (clear,
    /// resume, fork, compact) writes none: after a turn, whose running unset the mark
    /// (`panestate::tests::every_write_of_running_drops_the_fresh_mark_inside_its_guard`), the
    /// claude stays refused, and before any turn it stays allowed. A new process that is no launch,
    /// a SessionStart that names no claude, and any other event write none either.
    #[test]
    fn the_fresh_mark_is_set_by_a_launch_of_a_new_claude_alone() {
        let h = |pid: &str| Had {
            pid: pid.into(),
            mark: String::new(),
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: true,
        };
        let me = "4242:987654".to_string();
        let fresh = |source: &str, claude: Option<Option<String>>, before: &str| -> Vec<String> {
            let s = Seen {
                sid: Some(ID.into()),
                launch: matches!(source, "startup" | "resume"),
                claude,
                ..Seen::default()
            };
            argv(&calls("%1", &s, &h(before), true, &name))
                .into_iter()
                .filter(|c| c.contains("@cockpit_fresh"))
                .collect()
        };
        let set = vec![format!("set-option -p -t %1 @cockpit_fresh {me}")];
        let none: Vec<String> = Vec::new();
        let new = || Some(Some(me.clone()));
        assert_eq!(fresh("startup", new(), ""), set, "a fresh start");
        assert_eq!(fresh("resume", new(), "4343:1"), set, "claude --resume after an Esc");
        for source in ["clear", "resume", "fork", "compact"] {
            assert_eq!(fresh(source, new(), &me), none, "{source} in the same process");
        }
        assert_eq!(fresh("compact", new(), "4343:1"), none, "a new process that is no launch");
        assert_eq!(fresh("startup", Some(None), &me), none, "no claude named");
        assert_eq!(fresh("startup", None, &me), none, "no SessionStart");
    }

    /// #2646: the account mod may mark its claude loaded before that claude's SessionStart runs. A
    /// SessionStart keeps a loaded mark that names the claude it starts, and drops the bill, its
    /// file and what the mod said. A loaded mark that names another claude, and a held one, which
    /// a turn of the claude before wrote, go with the rest. A SessionStart that names no claude
    /// keeps none.
    #[test]
    fn a_session_start_keeps_a_loaded_mark_that_names_its_own_claude() {
        let h = |mark: &str| Had {
            pid: "4343:987654".into(),
            mark: mark.into(),
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: true,
        };
        let with = |claude| Seen {
            sid: Some(ID.into()),
            claude,
            ..Seen::default()
        };
        let me = Some(Some("4242:987654".to_string()));
        let set = "set-option -p -t %1 @cockpit_claude_pid 4242:987654".to_string();
        let unset = |o: &str| format!("set-option -pu -t %1 {o}");
        let kept: Vec<String> = ["@cockpit_bill", "@cockpit_bill_file", "@cockpit_bill_said"].map(unset).to_vec();
        let all: Vec<String> = ["@cockpit_bill", "@cockpit_bill_file", "@cockpit_bill_mod", "@cockpit_bill_said"]
            .map(unset)
            .to_vec();
        let got = |claude, mark: &str| argv(&calls("%1", &with(claude), &h(mark), true, &name));
        assert_eq!(got(me.clone(), "loaded 4242:987654"), [kept, vec![set.clone()]].concat(), "its own");
        for other in ["loaded 4343:987654", "loaded 4242:987655", "held", "loaded"] {
            assert_eq!(got(me.clone(), other), [all.clone(), vec![set.clone()]].concat(), "{other}");
        }
        let none = [all, vec![unset("@cockpit_claude_pid")]].concat();
        assert_eq!(got(Some(None), "loaded 4242:987654"), none, "no claude named");
    }

    /// #2774: a SessionStart of a new id and another claude, on a pane with no record of its
    /// folder, writes the short writes first, each twice with `-q`: the id's two unsets, the id,
    /// the bill's unsets and the claude. Then each write that holds a path, once and plain:
    /// @cockpit_resume_dir and the bump, @cockpit_dir_before, @cockpit_dir, @cockpit_cwd with
    /// @cockpit_folder, and the transcript. [`argv`] fails a short write not doubled and a path
    /// set not plain, and the folder's value goes in as often as on master, three times.
    #[test]
    fn the_short_writes_go_twice_first_then_each_path_once() {
        let s = Seen {
            sid: Some(ID.into()),
            dir: Some("/w/a".into()),
            tp: Some("/p/t.jsonl".into()),
            launch: false,
            claude: Some(Some("4242:987654".into())),
        };
        let h = Had {
            pid: "4343:987654".into(),
            mark: String::new(),
            cur: "old".into(),
            seen: "/v".into(),
            was: "/v".into(),
            rec: false,
        };
        let c = calls("%1", &s, &h, true, &name);
        let unset = |o: &str| format!("set-option -pu -t %1 {o}");
        assert_eq!(
            argv(&c),
            [
                unset("@cockpit_transcript"),
                unset("@cockpit_resume_dir"),
                format!("set-option -p -t %1 @cockpit_session {ID}"),
                unset("@cockpit_bill"),
                unset("@cockpit_bill_file"),
                unset("@cockpit_bill_mod"),
                unset("@cockpit_bill_said"),
                "set-option -p -t %1 @cockpit_claude_pid 4242:987654".into(),
                "set-option -p -t %1 @cockpit_resume_dir /w/a".into(),
                "run-shell -C #{@cockpit_layout_bump}".into(),
                "set-option -p -t %1 @cockpit_dir_before =/v".into(),
                "set-option -p -t %1 @cockpit_dir /w/a".into(),
                "set-option -p -t %1 @cockpit_cwd /w/a ; set-option -p -t %1 @cockpit_folder a".into(),
                "set-option -p -t %1 @cockpit_transcript /p/t.jsonl".into(),
            ]
        );
        assert_eq!(c.iter().flatten().filter(|w| *w == "/w/a").count(), 3);
        assert_eq!(c.iter().flatten().filter(|w| *w == "/p/t.jsonl").count(), 1);
    }

    /// #2290: the kernel hands a pid on to a later process, so the same pid with another start
    /// time is another claude, and the bill goes.
    #[test]
    fn a_reused_pid_with_another_start_time_drops_the_bill() {
        let h = Had {
            pid: "4242:987654".into(),
            mark: String::new(),
            cur: ID.into(),
            seen: "/w".into(),
            was: "/w".into(),
            rec: true,
        };
        let s = Seen {
            sid: Some(ID.into()),
            claude: Some(Some("4242:987655".into())),
            ..Seen::default()
        };
        let got = argv(&calls("%1", &s, &h, true, &name));
        assert_eq!(
            got.first().map(String::as_str),
            Some("set-option -pu -t %1 @cockpit_bill"),
            "{got:?}"
        );
        assert_eq!(
            got.last().map(String::as_str),
            Some("set-option -p -t %1 @cockpit_claude_pid 4242:987655")
        );
    }
}
