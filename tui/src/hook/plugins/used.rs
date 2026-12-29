//! used (#3238): the plugin that keeps the skills and MCP servers a session used, `used/<session_id>`
//! in the hook's state folder, whose numbers the status line shows ([`count`]). One line for each
//! name, at its first use: the unix second, `skill` or `mcp`, `claude` or `you`, and the name, a tab
//! between them. So the file stays small however long the session is, and two hooks at one moment
//! can only write a name twice, which counts once.
//!
//! Claude's call is a PostToolUse, which a refused or failed call has none of. A skill typed as
//! `/name` runs no tool, so its UserPromptExpansion tells. A subagent's call is not the session's
//! own. The file outlives its session, as a resumed one goes on in it, and SessionEnd sweeps the
//! files that took no new name for 30 days.
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plan::{Dir, Op, sweep};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::subs::{TOOL_MAX, plain_id_str};
use crate::panestate::Caller;
use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

const USED: &[Cap] = &[Cap::State(Scope::Files(Dir::Used))];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::PostToolUse, matcher: None, caps: USED },
    Grant { event: Event::UserPromptExpansion, matcher: None, caps: USED },
    Grant { event: Event::SessionEnd, matcher: None, caps: USED },
];

/// The most a file is read for, and past which it takes no line: some 400 of the longest names.
const FILE_MAX: u64 = 64 * 1024;

/// The plugin, with no state of its own.
pub struct Used;

impl Plugin for Used {
    fn name(&self) -> &'static str {
        "used"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let op = match ev.body {
            Body::SessionEnd(_) => Some(sweep(Dir::Used, cx.now)),
            _ => plan(ev, cx),
        };
        Ok(Effects {
            files: op.into_iter().collect(),
            ..Effects::default()
        })
    }
}

/// The server of `mcp__<server>__<tool>`, as Claude Code names a tool or a prompt of one.
fn server(name: &str) -> Option<&str> {
    name.strip_prefix("mcp__")?.split_once("__").map(|(s, _)| s)
}

/// The line `ev` adds to its session's file, or none for a call of no skill or server, a name that
/// is there, and one that is empty, too long or not safe to draw.
fn plan(ev: &HookEvent, cx: &Ctx) -> Option<Op> {
    let (kind, by, name) = match &ev.body {
        Body::PostToolUse(e) if e.caller == Caller::Main => match e.tool_name? {
            "Skill" => ("skill", "claude", e.tool_input.as_ref()?.skill?),
            tool => ("mcp", "claude", server(tool)?),
        },
        Body::UserPromptExpansion(e) => match (e.expansion_type?, e.command_name?) {
            ("slash_command", name) => ("skill", "you", name),
            ("mcp_prompt", name) => ("mcp", "you", server(name)?),
            _ => return None,
        },
        _ => return None,
    };
    if name.is_empty() || name.len() > TOOL_MAX || name.contains('\t') || crate::pick::clean(name) != name {
        return None;
    }
    let sid = ev.head.session_id?;
    let held = held(cx.root?, sid);
    let there = names(&held).any(|n| n == (kind, name));
    (!there && (held.len() as u64) < FILE_MAX).then(|| Op::Append {
        dir: Dir::Used,
        name: sid.into(),
        line: format!("{}\t{kind}\t{by}\t{name}\n", cx.now),
    })
}

/// The text of the session's file, empty with none, for an id that is not plain, and in a folder
/// that is not private.
fn held(root: &Path, sid: &str) -> String {
    let dir = root.join(Dir::Used.name());
    let mut text = Vec::new();
    if plain_id_str(sid).is_some()
        && crate::store::present_dir(&dir, crate::store::euid()) == Ok(true)
        && let Ok((f, m)) = crate::store::open_unfollowed(&dir.join(sid))
        && m.is_file()
    {
        let _ = f.take(FILE_MAX).read_to_end(&mut text);
    }
    String::from_utf8_lossy(&text).into_owned()
}

/// The kind and the name of each line.
fn names(held: &str) -> impl Iterator<Item = (&str, &str)> {
    held.lines().filter_map(|l| {
        let mut f = l.splitn(4, '\t').skip(1);
        let (kind, _, name) = (f.next()?, f.next()?, f.next()?);
        Some((kind, name))
    })
}

/// How many skills and how many MCP servers the session `sid` used.
pub(crate) fn count(root: &Path, sid: &str) -> [usize; 2] {
    let held = held(root, sid);
    let all: HashSet<_> = names(&held).collect();
    ["skill", "mcp"].map(|k| all.iter().filter(|(kind, _)| *kind == k).count())
}
