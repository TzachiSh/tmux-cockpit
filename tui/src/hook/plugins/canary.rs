//! The release canary (#2119): a plugin whose `on` panics on every SubagentStart, built only with
//! the `hook-canary` feature. tests/tui-hook-canary.sh builds a release binary with it and checks
//! that the dispatcher catches the panic and the plugins after it still write. Only a profile that
//! unwinds can do that, and the test profile unwinds whatever the release profile says, so no
//! cargo test row can see it. The shipped build and cargo test use default features.
use crate::hook::event::{Event, HookEvent};
use crate::hook::plan::Dir;
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};

static GRANTS: &[Grant] = &[Grant {
    event: Event::SubagentStart,
    matcher: None,
    caps: &[Cap::State(Scope::Files(Dir::Subs))],
}];

/// The plugin, with no state of its own.
pub struct Canary;

impl Plugin for Canary {
    fn name(&self) -> &'static str {
        "canary"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, _: &HookEvent, _: &Ctx) -> Result<Effects, String> {
        panic!("the hook canary panics on every SubagentStart")
    }
}
