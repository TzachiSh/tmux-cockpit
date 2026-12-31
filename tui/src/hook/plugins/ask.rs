//! ask (#1507): the plugin that lets the board answer an AskUserQuestion. On its PermissionRequest
//! it plans a wait ([`crate::ask::answer::Wait`]), which the dispatcher runs last, so `!` is on the
//! pane and the board is woken before it, and whose answer is the hook's decision on stdout. It
//! plans none for a subagent's ask, whose rows the board does not read, out of a tmux pane, with no
//! state folder, or for a payload that was cut or does not read as an ask.
use crate::ask::answer::Wait;
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin};
use crate::panestate::Caller;
use std::path::Path;

static GRANTS: &[Grant] = &[Grant {
    event: Event::PermissionRequest,
    matcher: Some("AskUserQuestion"),
    caps: &[Cap::Decide],
}];

/// The plugin, with no state of its own.
pub struct Ask;

impl Plugin for Ask {
    fn name(&self) -> &'static str {
        "ask"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        Ok(Effects {
            wait: plan(ev, cx),
            ..Effects::default()
        })
    }
}

fn plan(ev: &HookEvent, cx: &Ctx) -> Option<Wait> {
    let (Body::PermissionRequest(e), Some(pane)) = (&ev.body, cx.pane) else {
        return None;
    };
    if e.caller != Caller::Main {
        return None;
    }
    let input = serde_json::from_str(e.input?.get()).ok()?;
    Some(Wait {
        store: cx.root?.join("store"),
        pane: pane.to_string(),
        session: crate::msg::sid_hex(ev.head.session_id?)?,
        transcript: Path::new(e.transcript_path?).to_path_buf(),
        // the ask's id is in the transcript alone: the payload has none
        ask: crate::ask::model::parse("", &input)?,
        input,
    })
}
