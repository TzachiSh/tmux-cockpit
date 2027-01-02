//! session (#302, #312, #1624, #2112): the plugin of agent-state's `session` and of Stop's
//! `sub-reconcile`, which keeps the pane's session id, its folder and its transcript as pane
//! options, and at a SessionStart the claude process its hook runs under (#2290). Its grants are
//! the pane's options on SessionStart, UserPromptSubmit, CwdChanged and Stop, which saves the id
//! alone, as review-gate's Stop did (#1624), and `msg/` on SessionStart, where a /clear links the
//! new session's inbox to the old one's (#2676), and on SessionEnd, whose sweep takes old messages (#3406). A SessionStart plans the start
//! note the dispatcher makes once the writes are in ([`crate::msg::start_note`], #2672, #3064), and a
//! prompt the reminder ([`crate::msg::Reminder`]), after a branch change (#3064) or once the description is 30
//! minutes old (#3281), and only where Claude Code runs the command without asking the user (#3404). A Stop plans cockpit's own
//! name and description for what the claude and the user did not give (#3112, #3230)
//! ([`crate::name::Fill`]). It names one
//! pane read,
//! [`session::READ`], and plans its writes from that read with [`session::calls`]. With no pane, as
//! out of a tmux pane, it writes nothing. A read that failed or is of no pane, as of one that is
//! gone, is its fault, so the trace line names it and nothing is written (#2112, S2 plan section
//! 7). No older value stands in for it. A read that tmux cut never gets here: the dispatcher's one
//! read fails on it (#2414).
use crate::hook::event::{Body, Event, HookEvent};
use crate::hook::plan::{Dir, Op};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::session;
use crate::name::{Desc, Fill, Named};

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];
/// A SessionStart's: the pane's options, and `msg/` for a /clear's link (#2676).
const START: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::Files(Dir::Msg))];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: START },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: PANE },
    Grant { event: Event::CwdChanged, matcher: None, caps: PANE },
    Grant { event: Event::Stop, matcher: None, caps: PANE },
    Grant { event: Event::SessionEnd, matcher: None, caps: &[Cap::State(Scope::Files(Dir::Msg))] },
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

    fn reads(&self, event: Event) -> Option<&'static str> {
        (event != Event::SessionEnd).then_some(session::READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        if let Body::SessionEnd(e) = &ev.body {
            // after a /clear or a /resume the agent goes on
            let closed = ev.head.session_id.filter(|_| !matches!(e.reason, Some("clear" | "resume")));
            let closed = closed.map(|s| Op::Closed {
                session: s.into(),
                pane: cx.pane.map(String::from),
            });
            return Ok(Effects {
                files: closed.into_iter().chain([Op::Mail { now: cx.now }]).collect(),
                ..Effects::default()
            });
        }
        let Some(pane) = cx.pane else {
            return Ok(Effects::default());
        };
        let had = cx.said.and_then(|o| session::had(o, pane)).ok_or(())?;
        let mut seen = session::seen(ev, cx.config);
        // #2290: a SessionStart names the claude its hook runs under, the CLAUDE_PID the verb's
        // one read of its environment took, for the account mod's loaded mark to copy
        // #2969: a new id at any other event is another claude's of the same shell, back in front with
        // fg, so it names its claude too, and the two options never tell of two claudes
        let anew = matches!(ev.body, Body::SessionStart(_)) || seen.sid.as_ref().is_some_and(|s| *s != had.cur);
        // so does one that finds no claude named, as when the other one's SessionEnd took the name
        // and the id was this claude's already
        if anew || had.pid.is_empty() {
            let claude = session::claude_of(cx.claude_pid, &crate::data::agents::proc_root(), &had);
            // #3043: whether it runs in a sandbox, asked while it runs, for the board's o after it
            // ended. One the hook cannot name leaves none, an older claude's neither.
            seen.trace = Some(claude.as_ref().map_or("", |m| crate::data::agents::trace(m, &had.pane_pid)));
            seen.claude = (anew || claude.is_some()).then_some(claude);
        }
        // #3009: a start and a prompt come from the claude in front, so tmux names the pane by it
        // then. A Stop or a folder change can end late, with another agent in front, and stores the
        // command only where none is. Nothing stores it with no claude named, for a claude the host
        // sees behind, or for one that another agent runs, by that agent's name.
        // A sandbox's own /proc does not show the pane's terminal, so it is not asked.
        let named = seen
            .claude
            .as_ref()
            .map_or(Some(&had.pid), Option::as_ref)
            .filter(|m| !m.is_empty());
        let front = matches!(ev.body, Body::SessionStart(_) | Body::UserPromptSubmit(_)) || had.stored.is_empty();
        let behind = |m: &str| !crate::data::agents::sandboxed(m) && cx.claude_pid.is_some_and(|p| crate::data::in_front(p) == Some(false));
        if front && !had.cmd.is_empty() && !crate::data::other_agent(&had.cmd) && named.is_some_and(|m| !behind(m)) {
            seen.cmd = Some(had.cmd.clone());
        }
        let folder = |d: &str| crate::data::folder_name(d, seen.tp.as_deref());
        let full = !matches!(ev.body, Body::Stop(_));
        let linked = match &ev.body {
            Body::SessionStart(e) if e.source == Some("clear") => link(&seen, &had),
            _ => None,
        };
        // #2672: a resume's note, or a /clear's, on the session the payload names. Claude Code fires
        // resume for --resume, --continue and an interactive /resume, which keeps its process, so a
        // new process is one the hook names and the pane's @cockpit_claude_pid does not. An unread
        // CLAUDE_PID names none, and is never taken for a new one. #2671: a new process in a pane
        // `resume restart` marked was restarted in place by cockpit.
        // #3064: each start says the pane's name too, a compaction's as well, since the note before
        // it is no longer in the context. A claude -p gets none, as it names no pane.
        let note = match &ev.body {
            Body::SessionStart(e) if matches!(e.source, Some("startup" | "resume" | "clear" | "compact" | "fork")) => {
                let new_process = e.source == Some("resume") && matches!(&seen.claude, Some(Some(p)) if *p != had.pid);
                let named = cx
                    .claude_pid
                    .filter(|p| !crate::name::prints(p))
                    .map(|_| session::named(&seen, &had));
                seen.sid.is_some().then(|| crate::msg::Note {
                    pane: pane.to_string(),
                    new_process,
                    by_cockpit: new_process && had.restarted == Some(true),
                    named,
                    // cockpit's own can hold a branch's name, which is not cockpit's text
                    desc: session::desc(&seen, &had).filter(|_| !had.desc_auto),
                })
            }
            _ => None,
        };
        let (named, held) = (session::named(&seen, &had), session::held(&seen, &had));
        // #3112: only the pane's own claude is filled in for or given a title (#3151), and no claude -p
        let missing = matches!(named, Named::No | Named::Cockpits) || held != Desc::Given;
        let ours = matches!(ev.body, Body::SessionStart(_) | Body::UserPromptSubmit(_)) || missing;
        let me = seen
            .claude
            .clone()
            .unwrap_or_else(|| Some(had.pid.clone()))
            .filter(|m| ours && !m.is_empty());
        let me = me.filter(|m| session::claude_of(cx.claude_pid, &crate::data::agents::proc_root(), &had).as_ref() == Some(m));
        if matches!(ev.body, Body::SessionStart(_) | Body::UserPromptSubmit(_)) {
            seen.socket = me.as_ref().zip(cx.socket).map(|(m, s)| format!("{m} {s}"));
        }
        let me = me.filter(|_| cx.claude_pid.is_some_and(|p| !crate::name::prints(p)));
        let retitle = me.as_ref().and_then(|_| session::retitle(ev, &seen, &had));
        let me = me.filter(|_| missing);
        let (mut remind, mut fill) = (None, None);
        match &ev.body {
            // #3064: a prompt says once that the description is of another branch, or is old. Only of one
            // a claude wrote: cockpit's own is made again at the next Stop. And only where the command it asks for
            // does not stop the turn for the user's yes (#3404)
            Body::UserPromptSubmit(e) if held == Desc::Given && e.runs_unasked() => {
                let moved = session::moved(&seen, &had);
                remind = session::desc(&seen, &had)
                    .filter(|_| moved.is_some() || session::old(&had, cx.now))
                    .map(|desc| crate::msg::Reminder {
                        named,
                        desc,
                        numbers: session::numbers(&seen, &had),
                        dir: session::folder(&seen, &had),
                        moved,
                        now: cx.now,
                    });
            }
            Body::Stop(_) => {
                let has = !matches!(named, Named::No);
                fill = me.and_then(|m| Fill::of(&m, &had.title, &session::folder(&seen, &had), has, held));
            }
            _ => {}
        }
        Ok(Effects {
            files: linked.into_iter().collect(),
            tmux: session::calls(pane, &seen, &had, full, &folder),
            note,
            // the reminder's and the title's writes, once the line is out, and the fill's
            calls: u32::from(remind.is_some())
                + fill.as_ref().map_or(0, Fill::calls)
                + retitle.as_ref().map_or(0, crate::name::Retitle::calls),
            unnamed: !had.role.is_empty() && matches!(session::named(&seen, &had), Named::No),
            remind,
            fill,
            retitle,
            ..Effects::default()
        })
    }
}

/// #2676: a /clear gives the pane a new session id, and cockpit-msg keys an inbox by the id, so the
/// old session's unread mail would drop out of sight. The link `msg/<new hex>.prev` holds the old
/// id, the pane's @cockpit_session before this write, and list and read follow it
/// ([`crate::msg`]). None when the pane held no session id, or the new one.
fn link(seen: &session::Seen, had: &session::Had) -> Option<Op> {
    let new = crate::msg::sid_hex(seen.sid.as_deref()?)?;
    crate::msg::sid_hex(&had.cur).filter(|old| *old != new)?;
    Some(Op::Create {
        dir: Dir::Msg,
        name: format!("{new}.prev"),
        text: format!("{}\n", had.cur),
    })
}
