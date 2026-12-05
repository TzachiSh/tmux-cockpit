//! What a verb writes, from its typed payload ([`super::event`]) and the time: no IO and no
//! clock. [`super::apply`] makes the writes, in the hook's folders of the state folder.
use super::event::{Body, HookEvent};
use super::subs::{self, Row};

/// `sub-end` sweeps the hook files nobody wrote for this long, 7 days: a session that never
/// ended (a killed pane), or a temp a killed hook left.
pub const SWEEP_AFTER: u64 = 7 * 24 * 3600;

/// A folder of the hook's own, in the state folder's `tmux-cockpit/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// `subs/`: the subagent log and its `.live` files ([`super::subs`]).
    Subs,
    /// `writes/`: each session's list of the files its Edit and Write calls named (#1658).
    /// `scripts/lib/writes.sh` appends to it, and `sub-end` drops it.
    Writes,
    /// `accounts/`: each listed account's newest status-line reading (#1603), which `acct-note`
    /// replaces whole. Nothing sweeps it: it holds one small file per account.
    Accounts,
}

impl Dir {
    /// Each folder, in the order the board looks for one the store refuses (#1921).
    pub const ALL: [Dir; 3] = [Dir::Subs, Dir::Writes, Dir::Accounts];

    /// The folder's name in `tmux-cockpit/`.
    pub fn name(self) -> &'static str {
        match self {
            Dir::Subs => super::subs::DIR,
            Dir::Writes => "writes",
            Dir::Accounts => crate::data::accounts::DIR,
        }
    }

    /// Whether `sub-end`'s sweep takes a file of this name. In `subs/` only the hook's own,
    /// `*.log`, `*.live` and a temp's `.*.live.*`. In `writes/` every one: a list is named
    /// by its session id alone. In `accounts/` none.
    pub fn swept(self, name: &[u8]) -> bool {
        match self {
            Dir::Subs => {
                name.ends_with(b".log")
                    || name.ends_with(b".live")
                    || name.strip_prefix(b".").is_some_and(|r| r.windows(6).any(|w| w == b".live."))
            }
            Dir::Writes => true,
            Dir::Accounts => false,
        }
    }
}

/// One write in one of the hook's folders. A name is a plain session id, with a suffix in
/// `subs/`, so it names a file in that folder and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `line`, its newline included, appended to `name` in one write.
    Append { dir: Dir, name: String, line: String },
    /// `name` replaced whole by `text`: written beside it, then renamed into place.
    Replace { dir: Dir, name: String, text: String },
    /// The files removed.
    Remove { dir: Dir, names: Vec<String> },
    /// The files [`Dir::swept`] takes, last written before `before`, a unix second, removed.
    Sweep { dir: Dir, before: u64 },
}

/// The writes a sub verb makes for its typed payload `ev` at unix second `now`. Nothing for a
/// payload without what the verb needs: the hook drops that event. A session id is the one every
/// file is named by, so with none only `sub-end`'s sweeps are left.
pub fn plan(ev: &HookEvent<'_>, now: u64) -> Vec<Op> {
    let before = now.saturating_sub(SWEEP_AFTER);
    let [subs_swept, writes_swept] = [Dir::Subs, Dir::Writes].map(|dir| Op::Sweep { dir, before });
    let Some(sid) = ev.head.session_id else {
        return if matches!(ev.body, Body::SessionEnd) {
            vec![subs_swept, writes_swept]
        } else {
            vec![]
        };
    };
    let log = format!("{sid}.log");
    let row = |r: Row| Op::Append {
        dir: Dir::Subs,
        name: log.clone(),
        line: r.line(now),
    };
    match &ev.body {
        Body::SubagentStart(e) => e.agent_id.map(|a| row(Row::Start(a))).into_iter().collect(),
        Body::SubagentStop(e) => e.agent_id.map(|a| row(Row::Stop(a))).into_iter().collect(),
        Body::TeammateIdle(e) => e.agent_id.map(|a| row(Row::Idle(a))).into_iter().collect(),
        Body::PostToolUse(e) => subs::taskstop(e).map(row).into_iter().collect(),
        Body::Stop(e) => vec![match subs::set(e) {
            Ok(set) => Op::Replace {
                dir: Dir::Subs,
                name: format!("{sid}.live"),
                text: set.line(now),
            },
            Err(why) => row(Row::Bail(why)),
        }],
        Body::SessionEnd => vec![
            Op::Remove {
                dir: Dir::Subs,
                names: vec![log.clone(), format!("{sid}.live")],
            },
            subs_swept,
            Op::Remove {
                dir: Dir::Writes,
                names: vec![sid.to_string()],
            },
            writes_swept,
        ],
    }
}

/// `acct-note` (#1603): scripts/agent-context's line `<pane> <reading>`, the reading as it wrote
/// the pane's `@panestate_rl`, kept whole in `accounts/` in the file of the pane's account.
/// `account` names that account, by the board's rule. Nothing for a pane id not shaped `%<n>`, a
/// reading the board would not draw at `now`, or a pane with no listed account, the scrub's
/// unseen one included. `kept` reads the account's file as it is: a reading that gives a window a
/// lower share than the kept one under the same reset is older, from a pane whose last answer
/// came before the one that wrote the file, and is not kept either. Nor is any while that file
/// cannot be read: `cockpit-tui accounts` says so on that account's line. A kept reading names the
/// closing edge (#1604) when it closes the account and the one it replaces did not, both as
/// [`said`](crate::data::accounts::said) reads them at `now`
/// ([`Said::closed`](crate::data::accounts::Said::closed)). A first reading, with nothing kept
/// before it, closes nothing before it: the board has just learned the account is closed.
pub fn note(
    line: &[u8],
    now: u64,
    account: &dyn Fn(&str) -> Option<String>,
    kept: &dyn Fn(&str) -> crate::data::accounts::Kept,
) -> Option<Note> {
    let (pane, reading) = std::str::from_utf8(line).ok()?.split_once(' ')?;
    if !crate::panel::is_pane(pane) {
        return None;
    }
    crate::data::Allowance::parse(reading, now, crate::data::Lines::NONE)?;
    let name = account(pane).filter(|n| n != crate::data::accounts::UNSEEN)?;
    let was = kept(&name);
    match &was {
        Err(_) => return None,
        Ok(Some(k)) if lower(k, reading) => return None,
        Ok(_) => {}
    }
    let closed = |k: crate::data::accounts::Kept| crate::data::accounts::said(k, now, crate::data::Lines::NONE).closed().is_some();
    let edge = (!closed(was) && closed(Ok(Some(reading.to_string())))).then(|| (pane.to_string(), name.clone()));
    Some(Note {
        op: Op::Replace {
            dir: Dir::Accounts,
            name,
            text: format!("{reading}\n"),
        },
        edge,
    })
}

/// What [`note`] keeps for one line of agent-context's.
#[derive(Debug, PartialEq)]
pub struct Note {
    /// The reading, written whole into the file of the pane's account.
    pub op: Op,
    /// #1604: the pane and its account, when the reading kept closes the account at this write:
    /// the closing edge, where auto mode moves the account's idle panes.
    pub edge: Option<(String, String)>,
}

/// #1603: whether `new` gives a window a lower share than `kept` does under the same reset.
fn lower(kept: &str, new: &str) -> bool {
    let (Some((_, k)), Some((_, n))) = (crate::data::reading_fields(kept), crate::data::reading_fields(new)) else {
        return false;
    };
    k.iter()
        .zip(&n)
        .any(|w| matches!(w, (Some((ku, kr)), Some((nu, nr))) if kr == nr && ku > nu))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::event::read;

    const T: u64 = 1_793_700_000;

    /// #1603: a reading a minute old at T, its 5h window 40% used and the weekly 12%, both open.
    fn reading() -> String {
        format!("{}_40_{}_12_{}", T - 60, T + 3600, T + 86400)
    }

    /// `note` at T, whatever pane named `account`, with no file kept for it.
    fn noted(line: &str, account: Option<&str>) -> Option<Op> {
        note(line.as_bytes(), T, &|_: &str| account.map(String::from), &|_: &str| Ok(None)).map(|n| n.op)
    }

    /// `note` at T for account p2, whose file holds `kept`.
    fn noted_over(line: &str, kept: &str) -> Option<Op> {
        edge_over(line, Some(kept)).map(|n| n.op)
    }

    /// #1604: `note` at T for account p2, whose file holds `kept`, or none.
    fn edge_over(line: &str, kept: Option<&str>) -> Option<Note> {
        note(line.as_bytes(), T, &|_: &str| Some("p2".into()), &|_: &str| {
            Ok(kept.map(String::from))
        })
    }

    /// #1604: a reading a minute old at T whose 5h window is at 100%, so it closes its account.
    fn full() -> String {
        format!("{}_100_{}_12_{}", T - 60, T + 3600, T + 86400)
    }

    /// #1604: the edge `note` names for p2's line `%5 <new>` over `kept`.
    fn edge(new: &str, kept: Option<&str>) -> Option<(String, String)> {
        edge_over(&format!("%5 {new}"), kept).and_then(|n| n.edge)
    }

    #[test]
    fn a_note_that_closes_an_open_account_marks_the_edge() {
        let open = format!("{}_40_{}_12_{}", T - 120, T + 3600, T + 86400);
        assert_eq!(edge(&full(), Some(&open)), Some(("%5".into(), "p2".into())));
    }

    #[test]
    fn a_note_on_an_account_already_closed_marks_no_edge() {
        let was = format!("{}_100_{}_12_{}", T - 120, T + 3600, T + 86400);
        assert_eq!(
            edge_over(&format!("%5 {}", full()), Some(&was)).map(|n| n.op),
            Some(kept_as(&full()))
        );
        assert_eq!(edge(&full(), Some(&was)), None);
    }

    #[test]
    fn a_first_note_that_closes_the_account_marks_the_edge() {
        assert_eq!(edge(&full(), None), Some(("%5".into(), "p2".into())));
    }

    #[test]
    fn a_note_that_leaves_the_account_open_marks_no_edge() {
        let open = format!("{}_30_{}_12_{}", T - 120, T + 3600, T + 86400);
        assert_eq!(
            edge_over(&format!("%5 {}", reading()), Some(&open)).map(|n| n.op),
            Some(kept_as(&reading()))
        );
        assert_eq!(edge(&reading(), Some(&open)), None);
        assert_eq!(edge(&reading(), None), None, "nothing kept");
    }

    #[test]
    fn an_older_note_marks_no_edge() {
        // the 5h window lower under the same reset, so older, though its weekly one is full
        let was = format!("{}_50_{}_20_{}", T - 120, T + 3600, T + 86400);
        let old = format!("{}_40_{}_100_{}", T - 60, T + 3600, T + 86400);
        assert_eq!(edge_over(&format!("%5 {old}"), Some(&was)), None);
    }

    /// The write that keeps `r` for p2.
    fn kept_as(r: &str) -> Op {
        Op::Replace {
            dir: Dir::Accounts,
            name: "p2".into(),
            text: format!("{r}\n"),
        }
    }

    #[test]
    fn a_lower_share_under_the_same_reset_is_not_kept() {
        let full = format!("{}_100_{}_12_{}", T - 120, T + 3600, T + 86400);
        assert_eq!(noted_over(&format!("%5 {}", reading()), &full), None);
    }

    #[test]
    fn a_lower_weekly_share_under_the_same_reset_is_not_kept() {
        let full = format!("{}_40_{}_100_{}", T - 120, T + 3600, T + 86400);
        assert_eq!(noted_over(&format!("%5 {}", reading()), &full), None);
    }

    #[test]
    fn a_kept_file_it_cannot_read_keeps_it_from_writing() {
        let line = format!("%5 {}", reading());
        let gone = note(line.as_bytes(), T, &|_: &str| Some("p2".into()), &|_: &str| {
            Err("p2: Is a directory".into())
        });
        assert_eq!(gone, None);
    }

    #[test]
    fn a_share_under_a_new_reset_is_kept_over_a_full_one() {
        let r = reading();
        let full = format!("{}_100_{}_12_{}", T - 120, T + 60, T + 86400);
        assert_eq!(noted_over(&format!("%5 {r}"), &full), Some(kept_as(&r)));
        assert_eq!(
            noted_over(&format!("%5 {r}"), "garbage"),
            Some(kept_as(&r)),
            "a kept file not a reading"
        );
    }

    #[test]
    fn a_reading_is_kept_whole_for_its_panes_account() {
        let r = reading();
        let want = Op::Replace {
            dir: Dir::Accounts,
            name: "p2".into(),
            text: format!("{r}\n"),
        };
        assert_eq!(noted(&format!("%5 {r}"), Some("p2")), Some(want));
    }

    #[test]
    fn a_pane_with_no_listed_account_keeps_nothing() {
        let line = format!("%5 {}", reading());
        assert_eq!(noted(&line, None), None, "no account");
        assert_eq!(noted(&line, Some("?")), None, "the scrub's unseen account");
    }

    #[test]
    fn a_line_not_a_pane_and_a_reading_keeps_nothing() {
        let r = reading();
        let gone = format!("{}_100_{}_-_-", T - 60, T - 1);
        for line in [
            format!("5 {r}"),
            format!("%x {r}"),
            "%5".to_string(),
            format!("%5 {r}x"),
            format!("%5 {gone}"),
        ] {
            assert_eq!(noted(&line, Some("p2")), None, "{line}");
        }
    }

    fn one(verb: Verb, payload: &str) -> Vec<Op> {
        plan(&read(verb, payload.as_bytes()).expect("the payload types"), T)
    }

    fn append(name: &str, line: &str) -> Vec<Op> {
        vec![Op::Append {
            dir: Dir::Subs,
            name: name.into(),
            line: format!("{T}\t{line}\n"),
        }]
    }

    #[test]
    fn each_agent_event_is_one_row_in_the_sessions_log() {
        let p = r#"{"session_id":"s1","hook_event_name":"x","agent_id":"a1","agent_type":"x"}"#;
        assert_eq!(one(Verb::SubStart, p), append("s1.log", "start\ta1"));
        assert_eq!(one(Verb::SubStop, p), append("s1.log", "stop\ta1"));
        assert_eq!(one(Verb::SubIdle, p), append("s1.log", "idle\ta1"));
    }

    #[test]
    fn an_event_without_a_plain_id_writes_nothing() {
        for p in [
            r#"{"session_id":"s1"}"#,
            r#"{"agent_id":"a1"}"#,
            r#"{"session_id":"../x","agent_id":"a1"}"#,
            "garbage",
            "",
        ] {
            assert_eq!(one(Verb::SubStart, p), vec![], "{p}");
        }
    }

    #[test]
    fn a_stop_writes_its_set_or_a_bail_row() {
        let set = r#"{"session_id":"s1","background_tasks":[{"id":"a1","type":"subagent"}]}"#;
        assert_eq!(
            one(Verb::SubReconcile, set),
            vec![Op::Replace {
                dir: Dir::Subs,
                name: "s1.live".into(),
                text: format!("{T}\ta1\n")
            }]
        );
        assert_eq!(one(Verb::SubReconcile, r#"{"session_id":"s1"}"#), append("s1.log", "bail\tarray"));
    }

    #[test]
    fn session_end_drops_its_files_and_list_and_sweeps_with_or_without_a_session() {
        // 7 days as a figure: a change to SWEEP_AFTER fails this test
        let sweep = |dir| Op::Sweep { dir, before: T - 604_800 };
        assert_eq!(
            one(Verb::SubEnd, r#"{"session_id":"s1"}"#),
            vec![
                Op::Remove {
                    dir: Dir::Subs,
                    names: vec!["s1.log".into(), "s1.live".into()]
                },
                sweep(Dir::Subs),
                Op::Remove {
                    dir: Dir::Writes,
                    names: vec!["s1".into()]
                },
                sweep(Dir::Writes)
            ]
        );
        assert_eq!(one(Verb::SubEnd, "{}"), vec![sweep(Dir::Subs), sweep(Dir::Writes)]);
    }

    #[test]
    fn the_sweep_takes_the_hook_files_in_subs_and_every_list_in_writes() {
        for (name, subs) in [
            ("s.log", true),
            ("s.live", true),
            (".s.live.42", true),
            ("old.keep", false),
            ("s1", false),
        ] {
            assert_eq!(Dir::Subs.swept(name.as_bytes()), subs, "{name}");
            assert!(Dir::Writes.swept(name.as_bytes()), "{name}");
        }
    }
}
