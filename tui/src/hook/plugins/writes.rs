//! writes (#1658, #1936): the plugin that keeps each session's list of the files its file tools
//! wrote, `writes/<session_id>` in the hook's state folder, which scripts/lib/writes.sh's
//! writes_elsewhere reads for review-gate and tmux-review, so a pane's ◆ in a shared checkout leaves
//! out a file only another session wrote. One line a write: the call's microsecond since the epoch,
//! a tab, and the absolute path the tool was given. Its grants are PostToolUse's, one for each file
//! tool, so a call that was denied or failed names nothing. It plans nothing out of a tmux pane, as
//! agent-state's running wrote no line there, with no plain session id, or for a path that is not
//! absolute or holds a JSON escape: a file in no list flags every pane on its tree, the safe side.
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plan::{Dir, Op};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};

const WRITES: &[Cap] = &[Cap::State(Scope::Files(Dir::Writes))];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::PostToolUse, matcher: Some("Edit"), caps: WRITES },
    Grant { event: Event::PostToolUse, matcher: Some("MultiEdit"), caps: WRITES },
    Grant { event: Event::PostToolUse, matcher: Some("Write"), caps: WRITES },
    Grant { event: Event::PostToolUse, matcher: Some("NotebookEdit"), caps: WRITES },
];

/// The plugin, with no state of its own.
pub struct Writes;

impl Plugin for Writes {
    fn name(&self) -> &'static str {
        "writes"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        Ok(Effects {
            files: plan(ev, cx).into_iter().collect(),
            ..Effects::default()
        })
    }
}

/// The line `ev` appends to its session's list, or none: a PostToolUse in a tmux pane with a plain
/// session id and the file its tool was given, `file_path` or a NotebookEdit's `notebook_path`.
fn plan(ev: &HookEvent, cx: &Ctx) -> Option<Op> {
    let (Body::PostToolUse(e), Some(sid), Some(_)) = (&ev.body, ev.head.session_id, cx.pane) else {
        return None;
    };
    let input = e.tool_input.as_ref()?;
    let path = input.file_path.or(input.notebook_path).filter(|p| p.starts_with('/'))?;
    Some(Op::Append {
        dir: Dir::Writes,
        name: sid.to_string(),
        line: format!("{}\t{path}\n", cx.us),
    })
}
