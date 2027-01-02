//! subagent-log (#361, #403, #1621): the plugin of agent-state's five `sub-*` verbs. It writes the
//! session's subagent log and its `.live` file in `subs/`. At SessionEnd it drops them and the
//! session's list of written files in `writes/` (#1658), and sweeps both folders. Its grants are
//! #2112's row with ruling 8 on #2119: `Files(Subs)` on each event, and `Files(Writes)` too at
//! SessionEnd. PostToolUse, under `post-tool`, runs it for TaskStop alone, by its matcher (#2112).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plan::{Dir, Op, sweep};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::subs::{self, Row};

const SUBS: &[Cap] = &[Cap::State(Scope::Files(Dir::Subs))];
const SUBS_AND_WRITES: &[Cap] = &[Cap::State(Scope::Files(Dir::Subs)), Cap::State(Scope::Files(Dir::Writes))];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SubagentStart, matcher: None, caps: SUBS },
    Grant { event: Event::SubagentStop, matcher: None, caps: SUBS },
    Grant { event: Event::TeammateIdle, matcher: None, caps: SUBS },
    Grant { event: Event::PostToolUse, matcher: Some("TaskStop"), caps: SUBS },
    Grant { event: Event::Stop, matcher: None, caps: SUBS },
    Grant { event: Event::SessionEnd, matcher: None, caps: SUBS_AND_WRITES },
];

/// The plugin, with no state of its own.
pub struct SubagentLog;

impl Plugin for SubagentLog {
    fn name(&self) -> &'static str {
        "subagent-log"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        Ok(Effects {
            files: plan(ev, cx.now),
            ..Effects::default()
        })
    }
}

/// The writes a sub verb makes for its typed payload `ev` at unix second `now`. Nothing for a
/// payload without what the verb needs: the hook drops that event. A session id is the one every
/// file is named by, so with none only `sub-end`'s sweeps are left.
fn plan(ev: &HookEvent<'_>, now: u64) -> Vec<Op> {
    let [subs_swept, writes_swept] = [Dir::Subs, Dir::Writes].map(|dir| sweep(dir, now));
    let Some(sid) = ev.head.session_id else {
        return if matches!(ev.body, Body::SessionEnd(_)) {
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
        Body::SessionEnd(_) => vec![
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
        // the session verb's events, pre-tool's, tool-batch's, needs-input's, error's and notify's, which no grant
        // of this plugin names (GRANTS)
        Body::SessionStart(_)
        | Body::UserPromptSubmit(_)
        | Body::UserPromptExpansion(_)
        | Body::CwdChanged(_)
        | Body::PreToolUse(_)
        | Body::PostToolBatch(_)
        | Body::PermissionRequest(_)
        | Body::PostToolUseFailure(_)
        | Body::StopFailure(_)
        | Body::Notification(_) => vec![],
    }
}
