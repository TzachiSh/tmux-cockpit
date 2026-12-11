//! wake (#2255, #2112 goal 3): the plugin that wakes the board when a session stops. Its grant is
//! the board's wake on Stop, and it asks for that wake on each one, so a job's turn that ends in an
//! agent-view worker, which has no tmux to reach, shows on the board without waiting for the
//! poller's tick. The dispatcher makes the wake through [`crate::push::poke`].
use crate::hook::event::{Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};

static GRANTS: &[Grant] = &[Grant {
    event: Event::Stop,
    matcher: None,
    caps: &[Cap::State(Scope::Board)],
}];

/// The plugin, with no state of its own.
pub struct Wake;

impl Plugin for Wake {
    fn name(&self) -> &'static str {
        "wake"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, _: &HookEvent, _: &Ctx) -> Result<Effects, ()> {
        Ok(Effects {
            wake: true,
            ..Effects::default()
        })
    }
}
