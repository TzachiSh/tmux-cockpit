//! pane-state (#2112): the plugin that writes a pane's agent state from its hooks. Its one grant
//! is TeammateIdle's: an idle teammate's message wakes its lead with no hook of its own, so the
//! lead's pane goes from done, or no state, to running ([`Req::Wake`]), and a pane that waits on
//! a prompt, failed, or holds a review mark keeps it. The grant holds the pane, its sums and the
//! boards' wake, as the one guarded call writes all three ([`crate::hook::plugin::Grant::states`]),
//! and the dispatcher sends it ([`crate::panestate::send`]). With no pane, as out of a tmux pane,
//! it plans nothing.
use crate::hook::event::{Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::panestate::Req;

const STATE: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::TeammateIdle, matcher: None, caps: STATE },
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

    fn on(&self, _: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        Ok(Effects {
            state: cx.pane.map(|_| Req::Wake),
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
}
