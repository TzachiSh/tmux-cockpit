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
    let held = held(cx.root?, sid).unwrap_or_default();
    let there = parse(&held).iter().any(|u| (u.kind.as_str(), u.name.as_str()) == (kind, name));
    (!there && (held.len() as u64) < FILE_MAX).then(|| Op::Append {
        dir: Dir::Used,
        name: sid.into(),
        line: format!("{}\t{kind}\t{by}\t{name}\n", cx.now),
    })
}

/// The text of the session's file, empty with none, or why it can't be read.
fn held(root: &Path, sid: &str) -> Result<String, String> {
    plain_id_str(sid).ok_or("the session's id is not plain")?;
    let dir = root.join(Dir::Used.name());
    if !crate::store::present_dir(&dir, crate::store::euid())? {
        return Ok(String::new());
    }
    let path = dir.join(sid);
    let why = |e: std::io::Error| format!("cannot read {}: {e}", path.display());
    let (f, m) = match crate::store::open_unfollowed(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        opened => opened.map_err(why)?,
    };
    if !m.is_file() {
        return Err(format!("{} is no file", path.display()));
    }
    let mut text = Vec::new();
    f.take(FILE_MAX).read_to_end(&mut text).map_err(why)?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// A skill or an MCP server at its first use: a line of the file.
pub(crate) struct Use {
    /// The unix second.
    pub at: u64,
    /// `skill` or `mcp`
    pub kind: String,
    /// `claude` or `you`
    pub by: String,
    pub name: String,
}

/// The lines in order, each name once.
fn parse(held: &str) -> Vec<Use> {
    let mut seen = HashSet::new();
    let line = |l: &str| {
        let mut f = l.splitn(4, '\t').map(str::to_string);
        let (at, kind, by, name) = (f.next()?.parse().ok()?, f.next()?, f.next()?, f.next()?);
        Some(Use { at, kind, by, name })
    };
    let mut all: Vec<Use> = held.lines().filter_map(line).collect();
    all.retain(|u| seen.insert((u.kind.clone(), u.name.clone())));
    all
}

/// What the session `sid` used, in the order of first use, or why its file can't be read.
pub(crate) fn list(root: &Path, sid: &str) -> Result<Vec<Use>, String> {
    held(root, sid).map(|h| parse(&h))
}

/// How many skills and how many MCP servers the session `sid` used, 0 when its file can't be read.
pub(crate) fn count(root: &Path, sid: &str) -> [usize; 2] {
    let all = list(root, sid).unwrap_or_default();
    ["skill", "mcp"].map(|k| all.iter().filter(|u| u.kind == k).count())
}
