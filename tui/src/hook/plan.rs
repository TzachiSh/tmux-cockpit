//! What a verb writes, from its payload and the time: no IO and no clock. [`super::apply`]
//! makes the writes, in the hook's folders of the state folder.
use super::Verb;
use super::subs::{self, Members, Row};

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
}

impl Dir {
    /// The folder's name in `tmux-cockpit/`.
    pub fn name(self) -> &'static str {
        match self {
            Dir::Subs => super::subs::DIR,
            Dir::Writes => "writes",
        }
    }

    /// Whether `sub-end`'s sweep takes a file of this name. In `subs/` only the hook's own,
    /// `*.log`, `*.live` and a temp's `.*.live.*`. In `writes/` every one: a list is named
    /// by its session id alone.
    pub fn swept(self, name: &[u8]) -> bool {
        match self {
            Dir::Subs => {
                name.ends_with(b".log")
                    || name.ends_with(b".live")
                    || name.strip_prefix(b".").is_some_and(|r| r.windows(6).any(|w| w == b".live."))
            }
            Dir::Writes => true,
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

/// The writes `verb` makes for `payload` at unix second `now`. Nothing for a payload without
/// what the verb needs: the hook drops that event. A session id is the one every file is named
/// by, so with none only `sub-end`'s sweeps are left.
pub fn plan(verb: Verb, payload: &[u8], now: u64) -> Vec<Op> {
    let p = Members::of(payload);
    let before = now.saturating_sub(SWEEP_AFTER);
    let [subs_swept, writes_swept] = [Dir::Subs, Dir::Writes].map(|dir| Op::Sweep { dir, before });
    let Some(sid) = p.id("session_id") else {
        return if verb == Verb::SubEnd {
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
    let agent = p.id("agent_id");
    match verb {
        Verb::SubStart => agent.map(|a| row(Row::Start(a))).into_iter().collect(),
        Verb::SubStop => agent.map(|a| row(Row::Stop(a))).into_iter().collect(),
        Verb::SubIdle => agent.map(|a| row(Row::Idle(a))).into_iter().collect(),
        Verb::SubTaskstop => subs::taskstop(&p).map(row).into_iter().collect(),
        Verb::SubReconcile => vec![match subs::set(&p) {
            Ok(set) => Op::Replace {
                dir: Dir::Subs,
                name: format!("{sid}.live"),
                text: set.line(now),
            },
            Err(why) => row(Row::Bail(why)),
        }],
        Verb::SubEnd => vec![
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

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_793_700_000;

    fn one(verb: Verb, payload: &str) -> Vec<Op> {
        plan(verb, payload.as_bytes(), T)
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
