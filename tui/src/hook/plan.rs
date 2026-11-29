//! What a verb writes, from its payload and the time: no IO and no clock. [`super::apply`]
//! makes the writes in the subagent log's dir.
use super::Verb;
use super::subs::{self, Members, Row};

/// `sub-end` sweeps the hook files nobody wrote for this long, 7 days: a session that never
/// ended (a killed pane), or a temp a killed hook left.
pub const SWEEP_AFTER: u64 = 7 * 24 * 3600;

/// One write in the subagent log's dir. A name is a plain session id and a suffix, so it names
/// a file in that dir and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `line`, its newline included, appended to `name` in one write.
    Append { name: String, line: String },
    /// `name` replaced whole by `text`: written beside it, then renamed into place.
    Replace { name: String, text: String },
    /// The files removed.
    Remove { names: Vec<String> },
    /// The hook files last written before `before`, a unix second, removed.
    Sweep { before: u64 },
}

/// The writes `verb` makes for `payload` at unix second `now`. Nothing for a payload without
/// what the verb needs: the hook drops that event. A session id is the one every file is named
/// by, so with none only `sub-end`'s sweep is left.
pub fn plan(verb: Verb, payload: &[u8], now: u64) -> Vec<Op> {
    let p = Members::of(payload);
    let sweep = Op::Sweep {
        before: now.saturating_sub(SWEEP_AFTER),
    };
    let Some(sid) = p.id("session_id") else {
        return if verb == Verb::SubEnd { vec![sweep] } else { vec![] };
    };
    let log = format!("{sid}.log");
    let row = |r: Row| Op::Append {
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
                name: format!("{sid}.live"),
                text: set.line(now),
            },
            Err(why) => row(Row::Bail(why)),
        }],
        Verb::SubEnd => vec![
            Op::Remove {
                names: vec![log.clone(), format!("{sid}.live")],
            },
            sweep,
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
                name: "s1.live".into(),
                text: format!("{T}\ta1\n")
            }]
        );
        assert_eq!(one(Verb::SubReconcile, r#"{"session_id":"s1"}"#), append("s1.log", "bail\tarray"));
    }

    #[test]
    fn session_end_drops_its_files_and_sweeps_with_or_without_a_session() {
        // 7 days as a figure: a change to SWEEP_AFTER fails this test
        let sweep = Op::Sweep { before: T - 604_800 };
        assert_eq!(
            one(Verb::SubEnd, r#"{"session_id":"s1"}"#),
            vec![
                Op::Remove {
                    names: vec!["s1.log".into(), "s1.live".into()]
                },
                sweep.clone()
            ]
        );
        assert_eq!(one(Verb::SubEnd, "{}"), vec![sweep]);
    }
}
