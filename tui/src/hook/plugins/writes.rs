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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};

    /// A context in `pane`, at a microsecond with a fraction of a second.
    fn cx(pane: Option<&'static str>) -> Ctx<'static> {
        Ctx {
            now: 1_793_700_000,
            us: 1_793_700_000_123_456,
            pane,
            config: None,
            said: None,
            tmux_review: None,
            root: None,
            tmux: None,
            rewake_cap: "",
            sets: true,
            faulted: false,
            claude_pid: None,
        }
    }

    /// The writes `p`, a PostToolUse of `tool` whose `tool_input` is `input`, plans in `pane`.
    fn planned(tool: &str, input: &str, pane: Option<&'static str>) -> Vec<Op> {
        let p = format!(r#"{{"session_id":"s1","tool_name":"{tool}","tool_input":{{{input}}}}}"#);
        let ev = event::read(Verb::PostTool, p.as_bytes()).expect("the payload types");
        Writes.on(&ev, &cx(pane)).expect("no fault").files
    }

    fn line(path: &str) -> Vec<Op> {
        vec![Op::Append {
            dir: Dir::Writes,
            name: "s1".into(),
            line: format!("1793700000123456\t{path}\n"),
        }]
    }

    /// #1658: a file tool's PostToolUse in a pane appends the microsecond, a tab and its path to its
    /// session's list, a NotebookEdit's notebook_path too.
    #[test]
    fn a_file_tool_lists_its_file_with_the_calls_microsecond() {
        for tool in ["Edit", "MultiEdit", "Write"] {
            assert_eq!(
                planned(tool, r#""file_path":"/a/f","content":"x""#, Some("%1")),
                line("/a/f"),
                "{tool}"
            );
        }
        assert_eq!(
            planned("NotebookEdit", r#""notebook_path":"/a/n.ipynb""#, Some("%1")),
            line("/a/n.ipynb")
        );
    }

    /// #1658: no line out of a tmux pane, for a path that is relative or holds an escape, with no
    /// path, or with no plain session id.
    #[test]
    fn no_line_without_a_pane_an_absolute_plain_path_or_a_session() {
        assert_eq!(planned("Edit", r#""file_path":"/a/f""#, None), vec![]);
        for input in [r#""file_path":"a/f""#, r#""file_path":"/a\"b""#, r#""content":"x""#] {
            assert_eq!(planned("Edit", input, Some("%1")), vec![], "{input}");
        }
        let p = br#"{"session_id":"../x","tool_name":"Edit","tool_input":{"file_path":"/a/f"}}"#;
        let ev = event::read(Verb::PostTool, p).expect("the payload types");
        assert_eq!(Writes.on(&ev, &cx(Some("%1"))).expect("no fault").files, vec![]);
    }
}
