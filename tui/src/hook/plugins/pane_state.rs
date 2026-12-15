//! pane-state (#2112): the plugin that writes a pane's agent state from its hooks, one guarded
//! call a dispatch. Its grants hold the pane, its sums and the boards' wake, as that one call writes
//! all three ([`crate::hook::plugin::Grant::states`]), and the dispatcher sends it after the pane
//! writes ([`crate::panestate::send_with`]), each but the wake with the pane's own part, as the
//! pane is the hook's own ([`crate::panestate::own_call`]). With no pane, as out of a tmux pane, it
//! plans nothing, and so it does for a pane that is gone: its read of the pane's id ([`READ`])
//! must be the pane's own, by the rule the session plugin's read follows
//! ([`crate::data::pane_answer`], #2336).
//! - TeammateIdle: an idle teammate's message wakes its lead with no hook of its own, so the lead's
//!   pane goes from done, or no state, to running ([`Req::Wake`]), and a pane that waits on a
//!   prompt, failed, or holds a review mark keeps it.
//! - UserPromptSubmit: a turn starts, running, after the held count is unset ([`Req::Prompt`]).
//! - SubagentStart: running, but an ask with a key waits for the agent that asked
//!   ([`Req::SubagentStart`], #1403).
//! - PreToolUse under `pre-tool` and PostToolUse under `post-tool`: running, and an ask with a key
//!   ends only on the asking agent's call, of the asked tool for PostToolUse ([`Req::PreTool`],
//!   [`Req::PostTool`], #1403, #1487, #1489).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::subs::plain_tool;
use crate::panestate::Req;

const STATE: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::TeammateIdle, matcher: None, caps: STATE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: STATE },
    Grant { event: Event::SubagentStart, matcher: None, caps: STATE },
    Grant { event: Event::PreToolUse, matcher: None, caps: STATE },
    Grant { event: Event::PostToolUse, matcher: None, caps: STATE },
];

/// The pane read: the pane's id, which a pane that is gone answers empty (#2336).
const READ: &str = "#{pane_id}";

/// The plugin, with no state of its own.
pub struct PaneState;

impl Plugin for PaneState {
    fn name(&self) -> &'static str {
        "pane-state"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn reads(&self) -> Option<&'static str> {
        Some(READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let r = match &ev.body {
            Body::TeammateIdle(_) => Req::Wake,
            Body::UserPromptSubmit(_) => Req::Prompt,
            Body::SubagentStart(_) => Req::SubagentStart,
            Body::PreToolUse(e) => Req::PreTool(e.caller.clone()),
            Body::PostToolUse(e) => Req::PostTool(e.caller.clone(), e.tool_name.and_then(plain_tool).unwrap_or_default().to_string()),
            _ => return Ok(Effects::default()),
        };
        let here = cx.pane.zip(cx.said).is_some_and(|(p, s)| crate::data::pane_answer(p, s).is_some());
        Ok(Effects {
            state: here.then_some(r),
            ..Effects::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};

    /// The context in `pane`, its read answered as tmux answers it for the pane itself.
    fn cx(pane: Option<&'static str>) -> Ctx<'static> {
        Ctx {
            now: 0,
            us: 0,
            pane,
            config: None,
            said: pane.map(|_| "%1\n"),
        }
    }

    /// #2112: a TeammateIdle in a tmux pane plans the wake on it, and one out of a pane plans
    /// nothing, as no server is there to write on.
    #[test]
    fn a_teammate_idle_plans_the_wake_in_a_pane_and_nothing_out_of_one() {
        let ev = event::read(Verb::SubIdle, br#"{"session_id":"s1","agent_id":"a1"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&ev, &cx(Some("%1"))).expect("no fault").state, Some(Req::Wake));
        assert_eq!(PaneState.on(&ev, &cx(None)).expect("no fault").state, None);
    }

    /// #2112: a UserPromptSubmit through session plans the prompt's running and a SubagentStart
    /// through sub-start the one that keeps a keyed ask, each in a pane alone. A CwdChanged, which
    /// session also types, plans nothing, as no grant names it.
    #[test]
    fn a_prompt_and_a_subagent_start_each_plan_their_running_in_a_pane() {
        let prompt = event::read(Verb::Session, br#"{"session_id":"s1","hook_event_name":"UserPromptSubmit"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&prompt, &cx(Some("%1"))).expect("no fault").state, Some(Req::Prompt));
        assert_eq!(PaneState.on(&prompt, &cx(None)).expect("no fault").state, None);
        let start = event::read(Verb::SubStart, br#"{"session_id":"s1","agent_id":"a1"}"#).expect("the payload types");
        assert_eq!(
            PaneState.on(&start, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::SubagentStart)
        );
        let moved = event::read(Verb::Session, br#"{"session_id":"s1","hook_event_name":"CwdChanged"}"#).expect("the payload types");
        assert_eq!(PaneState.on(&moved, &cx(Some("%1"))).expect("no fault").state, None);
    }

    /// #2112: a PreToolUse through `pre-tool` plans the tool call's running with the payload's caller,
    /// in a pane alone.
    #[test]
    fn a_pre_tool_use_plans_its_running_with_its_caller() {
        use crate::panestate::Caller;
        let pre = event::read(
            Verb::PreTool,
            br#"{"session_id":"s1","hook_event_name":"PreToolUse","agent_id":"a1"}"#,
        )
        .expect("the payload types");
        assert_eq!(
            PaneState.on(&pre, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::PreTool(Caller::Agent("a1".into())))
        );
        assert_eq!(PaneState.on(&pre, &cx(None)).expect("no fault").state, None);
    }

    /// #2112, #1489: a PostToolUse through `post-tool` plans the tool call's running with the
    /// payload's caller and its tool by the key's rule, in a pane alone: a tool name past 128 bytes
    /// names none.
    #[test]
    fn a_post_tool_use_plans_its_running_with_its_caller_and_tool() {
        use crate::panestate::Caller;
        let post = event::read(Verb::PostTool, br#"{"session_id":"s1","tool_name":"Bash"}"#).expect("the payload types");
        assert_eq!(
            PaneState.on(&post, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::PostTool(Caller::Main, "Bash".into()))
        );
        assert_eq!(PaneState.on(&post, &cx(None)).expect("no fault").state, None);
        let long = format!(r#"{{"session_id":"s1","tool_name":"{}"}}"#, "t".repeat(129));
        let past = event::read(Verb::PostTool, long.as_bytes()).expect("the payload types");
        assert_eq!(
            PaneState.on(&past, &cx(Some("%1"))).expect("no fault").state,
            Some(Req::PostTool(Caller::Main, String::new()))
        );
    }

    /// #2112, #2336: a pane that is gone answers its read with no id, or another pane's, and then
    /// the plugin plans nothing, with no fault, for each of its events. No answer plans nothing too.
    #[test]
    fn a_gone_pane_plans_nothing() {
        let evs = [
            event::read(Verb::SubIdle, br#"{"session_id":"s1","agent_id":"a1"}"#),
            event::read(Verb::Session, br#"{"session_id":"s1","hook_event_name":"UserPromptSubmit"}"#),
            event::read(Verb::SubStart, br#"{"session_id":"s1","agent_id":"a1"}"#),
            event::read(Verb::PreTool, br#"{"session_id":"s1","hook_event_name":"PreToolUse"}"#),
            event::read(Verb::PostTool, br#"{"session_id":"s1","hook_event_name":"PostToolUse"}"#),
        ];
        for ev in evs.map(|e| e.expect("the payload types")) {
            for said in [Some("\n"), Some(""), Some("%2\n"), None] {
                let cx = Ctx { said, ..cx(Some("%1")) };
                assert_eq!(PaneState.on(&ev, &cx).expect("no fault").state, None, "{said:?}");
            }
        }
    }
}
