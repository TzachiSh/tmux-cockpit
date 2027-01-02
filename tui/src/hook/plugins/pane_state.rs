//! pane-state (#2112): the plugin that writes a pane's agent state from its hooks, one guarded call
//! a dispatch. Its grants hold the pane, its sums and the boards' wake, as that one call writes all
//! three ([`crate::hook::plugin::Grant::states`]), and the dispatcher sends it after the pane
//! writes ([`crate::panestate::send_with`]), each but the wake with the pane's own part, as the
//! pane is the hook's own ([`crate::panestate::own_call`]). With no pane, as out of a tmux pane, it
//! plans nothing, and so it does for a pane that is gone: its read of the pane's id ([`READ`]) must
//! be the pane's own, by the rule the session plugin's read follows ([`crate::data::pane_answer`],
//! #2336). A read that tmux's format time limit cut never gets here: the dispatcher's one read fails
//! on it ([`crate::data::options_and_reads`], #2414), so an empty id is a pane that is gone.
//! - TeammateIdle: an idle teammate's message wakes its lead with no hook of its own, so the lead's
//!   pane goes from done, or no state, to running ([`Req::Wake`]), and a pane that waits on a
//!   prompt, failed, or holds a review mark keeps it.
//! - UserPromptSubmit: a turn starts, running, with its start ([`Req::Prompt`]).
//! - SubagentStart and SubagentStop: the agent goes into the record of what runs beside the turn, or leaves it
//!   ([`crate::behind`]). A start also gives the pane its state again, and ends no ask. An end ends the agent's own
//!   ([`Req::SubagentStart`], [`Req::AgentEnded`], #1403).
//! - PreToolUse under `pre-tool`, PostToolUse under `post-tool` and PostToolBatch under `tool-batch`: running for the
//!   main thread. The first ends no ask, the second the one of its call, and the last all of its agent's
//!   ([`Req::PreTool`], [`Req::PostTool`], [`Req::Batch`], #1403, #3477). The record gets the shell a call left running, and loses the task a
//!   TaskStop ended.
//! - PermissionRequest under `needs-input`: needs-input after the ask joins the open ones ([`Req::Asked`]), with the
//!   asking agent and the tool, for Bash its program alone ([`asked`], #1330, #1334, #1403).
//! - PostToolUseFailure under `error`: PostToolUse's running, as a tool's failure is not the turn's
//!   (#1331), and nothing for a tool the person stopped with Esc (#1330).
//! - StopFailure under `error`: the turn's error with auto mode's account-auto ([`Req::Failed`],
//!   #1604), and nothing for a subagent's failed call, which fires it on the parent session and
//!   names that agent, or an `agent_id` the plain rule refuses (#1704).
//! - Stop under `sub-reconcile`: the turn's end. With something it started still running, behind with the record of
//!   it ([`Req::Behind`], #310, #313, #1561), by [`subs::held`]. It ends the asks that are over with the turn ([`subs::over`], #3477). With nothing, done with auto mode's account-auto
//!   ([`Req::Stopped`], #1604).
//! - SessionStart under `session`: a new session, off with the review marks and the counts dropped
//!   ([`Req::Off`]), for a `source` of startup, resume or clear, the matcher of the off line it took
//!   over (#157, #2112). fork and compact keep the pane's state and its marks, and so does a source
//!   it does not name: the pane's own part alone goes with the id then ([`Req::Own`]). Off deletes the buffer of a review queued for the pane, which its read names
//!   ([`OFF_READ`]).
//! - SessionEnd under `sub-end`: the session ends, off with its marks and counts dropped,
//!   `@cockpit_fg` taken away and the folder it found put back ([`Req::Ended`], #323, #448,
//!   #1817), by the `reason` and the record the read carries ([`end`]), and the queued review's
//!   buffer deleted, as off's.
//! - Notification under `notify`: needs-input for a permission prompt, an elicitation dialog or,
//!   with no type, the permission text, with the ask's text ([`Req::Notice`]), and off at idle for
//!   an idle prompt or, with no type, the idle text ([`Req::Idle`]), by agent-state's rule
//!   ([`notice`], #157, #1330, #1561). A permission_prompt keeps the text a PermissionRequest left
//!   on a pane that already waits, by the read [`NOTICE`]. The agent view's relayed types mark the
//!   pane as the view's, unless `@cockpit_bg_poll` is off, and agent_needs_input writes needs-input
//!   with its text, with no own part ([`Req::Relayed`], #174). The dispatcher then starts the
//!   poller for the pane's config dir.
use crate::behind::Kind;
use crate::hook::event::{Began, Body, Event, HookEvent, Notification, PermissionRequest, PostToolUse};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::session;
use crate::hook::subs::{self, Moment, asked, call_mark};
use crate::panestate::{Ask, Caller, End, Msg, Req, Task, ask_text};
use serde_json::value::RawValue;

const STATE: &[Cap] = &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::TeammateIdle, matcher: None, caps: STATE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: STATE },
    Grant { event: Event::SubagentStart, matcher: None, caps: STATE },
    Grant { event: Event::SubagentStop, matcher: None, caps: STATE },
    Grant { event: Event::PreToolUse, matcher: None, caps: STATE },
    Grant { event: Event::PostToolUse, matcher: None, caps: STATE },
    Grant { event: Event::PostToolBatch, matcher: None, caps: STATE },
    Grant { event: Event::PermissionRequest, matcher: None, caps: STATE },
    Grant { event: Event::PostToolUseFailure, matcher: None, caps: STATE },
    Grant { event: Event::StopFailure, matcher: None, caps: STATE },
    Grant { event: Event::Stop, matcher: None, caps: STATE },
    Grant { event: Event::SessionStart, matcher: None, caps: STATE },
    Grant { event: Event::SessionEnd, matcher: None, caps: STATE },
    Grant { event: Event::Notification, matcher: None, caps: STATE },
];

/// The pane read: the pane's id, which a pane that is gone answers empty (#2336), then the folder
/// record a SessionEnd puts back (#323).
const READ: &str = "#{pane_id}\u{1f}#{@cockpit_dir_before}";

/// A Stop's pane read: the pane's id, then what [`subs::over`] reads.
const ASKS_READ: &str = concat!("#{pane_id}\u{1f}", subs::asks_read!());

/// A prompt's: [`ASKS_READ`]'s, with whether cockpit's mod is loaded after the pane's id.
const PROMPT_READ: &str = concat!("#{pane_id}\u{1f}", crate::msg::mod_loaded!(), "\u{1f}", subs::asks_read!());

/// A SessionStart's and a SessionEnd's pane read: [`READ`]'s, with the buffer a review queued for
/// the pane waits in after the pane's id, which off deletes (#2112).
const OFF_READ: &str = "#{pane_id}\u{1f}#{@cockpit_review_queued}\u{1f}#{@cockpit_dir_before}";

/// A Notification's pane read: the pane's id, then 1 when the pane waits on needs-input with a
/// text, as agent-state's one read for a permission_prompt asked it (#1330), then
/// `@cockpit_bg_poll`, whose off marks no agent view (#174), then what [`crate::panestate::ended_tasks`] reads.
const NOTICE: &str = concat!(
    "#{pane_id}\u{1f}#{?#{&&:#{==:#{@panestate},needs-input},#{@panestate_msg}},1,0}\u{1f}#{@cockpit_bg_poll}\u{1f}",
    crate::panestate::tasks_read!()
);

/// The plugin, with no state of its own.
pub struct PaneState;

impl Plugin for PaneState {
    fn name(&self) -> &'static str {
        "pane-state"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn reads(&self, event: Event) -> Option<&'static str> {
        Some(match event {
            Event::Notification => NOTICE,
            Event::Stop => ASKS_READ,
            Event::UserPromptSubmit => PROMPT_READ,
            Event::SessionStart | Event::SessionEnd => OFF_READ,
            _ => READ,
        })
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let Some((pane, rest)) = cx.pane.zip(cx.said).and_then(|(p, s)| Some((p, crate::data::pane_answer(p, s)?))) else {
            return Ok(Effects::default());
        };
        // OFF_READ's: the queued review's buffer, then the record
        let (buffer, record) = rest.split_once('\u{1f}').unwrap_or(("", rest.as_str()));
        let queued = || crate::hook::review::queued_named(pane, buffer);
        let r = match &ev.body {
            Body::TeammateIdle(e) => Req::Wake(e.agent_id.map(String::from)),
            Body::UserPromptSubmit(e) => match e.began() {
                // typed, or a turn that begins on its own. A loaded mod says which was typed ([`Req::Typed`])
                Began::NoFrame => {
                    let (loaded, asks) = rest.split_once('\u{1f}').unwrap_or_default();
                    let others = if loaded == "1" {
                        Vec::new()
                    } else {
                        subs::over(asks, Moment::Typed)
                    };
                    Req::Prompt(false, [String::new()].into_iter().chain(others).collect())
                }
                // what others send may come while an ask is open
                who => Req::Prompt(matches!(who, Began::Task(_)), Vec::new()),
            },
            Body::SubagentStart(e) => {
                let word = |w: Option<&str>| w.unwrap_or_default().to_string();
                Req::SubagentStart(word(e.agent_id), word(e.agent_type))
            }
            Body::SubagentStop(e) => match e.agent_id {
                Some(id) => Req::AgentEnded(id.to_string()),
                None => return Ok(Effects::default()),
            },
            Body::PreToolUse(e) => Req::PreTool(e.caller.clone()),
            Body::PostToolUse(e) => {
                let command = e.tool_input.as_ref().and_then(|i| i.command);
                post_tool(&e.caller, e.tool_name, command, e.input, task(e, cx.now))
            }
            Body::PostToolBatch(e) => Req::Batch(e.caller.clone()),
            Body::PermissionRequest(e) => Req::Asked(ask(e)),
            Body::PostToolUseFailure(e) if e.is_interrupt != Some(true) => {
                let command = e.tool_input.as_ref().and_then(|i| i.command);
                post_tool(&e.caller, e.tool_name, command, e.input, Task::Same)
            }
            Body::StopFailure(e) if e.caller == Caller::Main => Req::Failed(e.error == Some("rate_limit")),
            // its turn is over, and no SubagentStop may follow
            Body::StopFailure(e) => match &e.caller {
                Caller::Agent(id) => Req::AgentEnded(id.clone()),
                _ => return Ok(Effects::default()),
            },
            Body::Stop(e) => {
                let mut read = rest.splitn(3, '\u{1f}').skip(1);
                let (mates, was) = (read.next().unwrap_or(""), read.next().unwrap_or(""));
                let h = subs::held(e, was, mates, cx.now);
                let over = subs::over(&rest, Moment::Stop(h.agents.as_deref()));
                if h.record.is_empty() {
                    Req::Stopped(over)
                } else {
                    Req::Behind(h.subs, h.record, over)
                }
            }
            Body::SessionStart(e) if matches!(e.source, Some("startup" | "resume" | "clear")) => Req::Off(queued()),
            Body::SessionStart(_) => Req::Own,
            Body::SessionEnd(e) => {
                use crate::data::agents::{proc_mark, proc_root};
                let me = cx.claude_pid.and_then(|p| proc_mark(&proc_root(), p));
                Req::Ended(end(e.reason, record), queued(), me)
            }
            Body::Notification(e) => {
                let Some(r) = notice(e, &rest) else {
                    return Ok(Effects::default());
                };
                r
            }
            _ => return Ok(Effects::default()),
        };
        Ok(Effects {
            state: Some(r),
            ..Effects::default()
        })
    }
}

/// What a SessionEnd for `reason` does with the folder, from `record`, the read's
/// `@cockpit_dir_before`: [`End::Keep`] for `clear` and `resume`, else by the record
/// ([`session::record`]).
fn end(reason: Option<&str>, record: &str) -> End {
    if matches!(reason, Some("clear" | "resume")) {
        return End::Keep;
    }
    match session::record(record) {
        Some(Some(d)) => End::Back(d.to_string()),
        Some(None) => End::Bare,
        None => End::Unrecorded,
    }
}

/// What a Notification plans, by agent-state's rule (#157, #1330, #1561, #2112). Its type decides:
/// needs-input for permission_prompt and elicitation_dialog, idle for idle_prompt, the agent view's
/// relay for agent_needs_input and agent_completed, and nothing for any other. With no type, or an
/// empty one, the payload's whole text decides, as Claude versions that send no type are matched: "waiting for your input" first, idle, then "needs your
/// permission", needs-input, and nothing with neither. A needs-input's text is the message's raw
/// JSON text up to its first quote, as agent-state's json_str read it, by [`ask_text`], and an
/// empty one unsets the old text. A permission_prompt keeps the text when the keep field of
/// `rest`, the [`NOTICE`] read after the id, is 1. The relayed types plan [`Req::Relayed`], which
/// marks the pane unless the read's last field is off: agent_needs_input with its text, and
/// agent_completed with none, which plans nothing when it marks nothing. An idle takes the tasks that ended
/// ([`crate::panestate::ended_tasks`]).
fn notice(e: &Notification, rest: &str) -> Option<Req> {
    let mut f = rest.splitn(3, '\u{1f}');
    let (keep, every, tasks) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
    let has = |t: &[u8]| e.text.windows(t.len()).any(|w| w == t);
    let view = every != "off";
    let asks = match e.notification_type.filter(|t| !t.is_empty()) {
        Some("permission_prompt" | "elicitation_dialog") => true,
        Some("idle_prompt") => false,
        Some("agent_needs_input") => {
            return Some(Req::Relayed {
                msg: Some(msg_of(e)),
                view,
            });
        }
        Some("agent_completed") => return view.then_some(Req::Relayed { msg: None, view }),
        Some(_) => return None,
        None if has(b"waiting for your input") => false,
        None if has(b"needs your permission") => true,
        None => return None,
    };
    if !asks {
        return Some(Req::Idle(crate::panestate::ended_tasks(tasks)));
    }
    if e.notification_type == Some("permission_prompt") && keep == "1" {
        return Some(Req::Notice(Msg::Kept));
    }
    Some(Req::Notice(msg_of(e)))
}

/// A Notification's text for `@panestate_msg`: the message's raw JSON text up to its first quote,
/// by [`ask_text`], set, or unset when empty.
fn msg_of(e: &Notification) -> Msg {
    let raw = e.message.and_then(|m| m.get().strip_prefix('"')).unwrap_or("");
    let text = ask_text(raw.split('"').next().unwrap_or(""));
    if text.is_empty() { Msg::Unset } else { Msg::Set(text) }
}

/// A tool call's end, a PostToolUse's or a failed tool's PostToolUseFailure: running, which ends the ask that `caller` made
/// for this call, by the same words ([`asked`]) and input ([`call_mark`]), none for a name that rule refuses (#1331, #1403, #1489).
fn post_tool(caller: &Caller, tool: Option<&str>, command: Option<&RawValue>, input: Option<&RawValue>, task: Task) -> Req {
    let words = tool.and_then(|t| asked(t, command)).unwrap_or_default();
    Req::PostTool(caller.clone(), format!("{words}/{}", call_mark(tool, input)), task)
}

/// What the call of `e` did to the tasks beside the turn.
fn task(e: &PostToolUse, now: u64) -> Task {
    if let Some(b) = subs::shell(e, now) {
        return Task::Began(b);
    }
    if let Some((id, kind)) = subs::agent(e) {
        // only the main thread's own agents are in a Stop's list
        let kind = if e.caller == Caller::Main || kind != Kind::Agent {
            kind
        } else {
            Kind::Child
        };
        return Task::Named(id, kind);
    }
    let ended = e
        .tool_name
        .filter(|t| *t == "TaskStop")
        .and(e.tool_response.as_ref())
        .and_then(|r| r.task_id);
    ended.map_or(Task::Same, |id| Task::Ended(id.to_string()))
}

/// The ask of a PermissionRequest, none for a tool whose name [`asked`] refuses.
fn ask(e: &PermissionRequest) -> Option<Ask> {
    let command = e.tool_input.as_ref().and_then(|i| i.command);
    Some(Ask {
        caller: e.caller.clone(),
        text: asked(e.tool_name?, command)?,
        call: call_mark(e.tool_name, e.input),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};
    use crate::panestate::{Config, Own, own_call};

    /// Claim 6: a session's id goes to the pane at each SessionStart, so the config folder of its
    /// claude goes with it, by which the pane's account is named. A fork's start had left it out.
    #[test]
    fn each_session_start_writes_the_config_folder() {
        for source in ["startup", "resume", "clear", "compact", "fork"] {
            let p = format!(r#"{{"hook_event_name":"SessionStart","source":"{source}"}}"#);
            let ev = event::read(Verb::Session, p.as_bytes()).unwrap();
            let cx = Ctx {
                now: 1,
                us: 0,
                pane: Some("%1"),
                config: None,
                said: Some("%1\u{1f}\u{1f}"),
                tmux_review: None,
                root: None,
                tmux: None,
                rewake_cap: "",
                sets: true,
                faulted: false,
                claude_pid: None,
                socket: None,
                code_mode: false,
            };
            let r = PaneState.on(&ev, &cx).unwrap().state.unwrap();
            let own = Own {
                config: Config::Dir("/h/.claude-2".into()),
                scrub: false,
                login: false,
            };
            let call = own_call("%1", r, 1, &own, None).join(" ");
            assert!(call.contains("-t %1 @cockpit_cfg /h/.claude-2 ;"), "{source}: {call}");
            let off = call.contains("-t %1 @panestate");
            assert_eq!(off, !matches!(source, "compact" | "fork"), "{source}: {call}");
        }
    }
}
