//! pane-state (#2112): the plugin that writes a pane's agent state from its hooks, one guarded
//! call a dispatch. Its grants hold the pane, its sums and the boards' wake, as that one call writes
//! all three ([`crate::hook::plugin::Grant::states`]), and the dispatcher sends it after the pane
//! writes ([`crate::panestate::send_with`]). With no pane, as out of a tmux pane, it plans nothing.
//! - TeammateIdle: an idle teammate's message wakes its lead with no hook of its own, so the lead's
//!   pane goes from done, or no state, to running ([`Req::Wake`]), and a pane that waits on a
//!   prompt, failed, or holds a review mark keeps it.
//! - UserPromptSubmit: a turn starts, running, after the held count is unset ([`Req::Prompt`]).
//! - SubagentStart: running, but an ask with a key waits for the agent that asked
//!   ([`Req::SubagentStart`], #1403).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::panestate::Req;

const STATE: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::TeammateIdle, matcher: None, caps: STATE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: STATE },
    Grant { event: Event::SubagentStart, matcher: None, caps: STATE },
];

/// The plugin, with no state of its own.
pub struct PaneState;

impl Plugin for PaneState {
    fn name(&self) -> &'static str {
        "pane-state"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let r = match ev.body {
            Body::TeammateIdle(_) => Req::Wake,
            Body::UserPromptSubmit(_) => Req::Prompt,
            Body::SubagentStart(_) => Req::SubagentStart,
            _ => return Ok(Effects::default()),
        };
        Ok(Effects {
            state: cx.pane.map(|_| r),
            ..Effects::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};

    fn cx(pane: Option<&'static str>) -> Ctx<'static> {
        Ctx {
            now: 0,
            pane,
            config: None,
            said: None,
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
}
