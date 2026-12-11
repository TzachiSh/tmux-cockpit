//! session (#302, #312, #1624, #2112): the plugin of agent-state's `session`, which keeps the
//! pane's session id, its folder and its transcript as pane options. Its grants are the pane's
//! options on SessionStart, UserPromptSubmit and CwdChanged. It names one pane read,
//! [`session::READ`], and plans its writes from that read with [`session::calls`]. With no pane, as
//! out of a tmux pane, it writes nothing. A read that failed, came back cut or is of no pane, as of
//! one that is gone, is its fault, so the trace line names it and nothing is written (#2112, S2
//! plan section 7). No older value stands in for it.
use crate::hook::event::{Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::session;

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: PANE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: PANE },
    Grant { event: Event::CwdChanged, matcher: None, caps: PANE },
];

/// The plugin, with no state of its own.
pub struct Session;

impl Plugin for Session {
    fn name(&self) -> &'static str {
        "session"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn reads(&self) -> Option<&'static str> {
        Some(session::READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let Some(pane) = cx.pane else {
            return Ok(Effects::default());
        };
        let had = cx.said.and_then(|o| session::had(o, pane)).ok_or(())?;
        let seen = session::seen(ev, cx.config);
        let folder = |d: &str| crate::data::folder_name(d, seen.tp.as_deref());
        Ok(Effects {
            tmux: session::calls(pane, &seen, &had, true, &folder),
            ..Effects::default()
        })
    }
}
